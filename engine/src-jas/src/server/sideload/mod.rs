use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use tracing::info;

use idevice::{
    afc::opcode::AfcFopenMode,
    afc::AfcClient,
    house_arrest::HouseArrestClient,
    installation_proxy::InstallationProxyClient,
    misagent::MisagentClient,
    remote_pairing::{
        connect_tls_psk_tunnel_native, RemotePairingClient, RpPairingFile, RpPairingSocket,
    },
    rsd::RsdHandshake,
    services::lockdown::LockdownClient,
    tcp, IdeviceService, RsdService,
    provider::UsbmuxdProvider,
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
};
use isideload::{
    anisette::{remote_v3::RemoteV3AnisetteProvider, AnisetteDataGenerator},
    auth::{
        apple_account::{AppToken, AppleAccount},
        grandslam::GrandSlam,
    },
    dev::{
        app_ids::AppIdsApi, certificates::CertificatesApi, developer_session::DeveloperSession, devices::DevicesApi,
        device_type::DeveloperDeviceType, teams::TeamsApi,
    },
    sideload::{
        builder::{ExtensionsBehavior, ExtensionsBehaviorSelection, MaxCertsBehavior},
        cert_identity::{CertificateIdentity, DevelopmentCertificateLimit},
        sideloader::{validate_profile, Sideloader}, SideloaderBuilder, TeamSelection,
    },
    util::{
        callbacks::{ExtensionsBehaviorCallbackBox, MaxCertsCallbackBox},
        storage::SideloadingStorage,
    },
};
use std::io::Write;

use crate::server::{crypto::Crypto, db::{DeviceRow, storage::DbStorage}};

pub const CERTIFICATE_LIMIT: &str = "[certificate-limit]";
pub const PAIRING_UNREACHABLE: &str = "[pairing-unreachable]";
pub const APP_ID_LIMIT: &str = "[app-id-limit]";
pub const APPLE_ACCOUNT: &str = "[apple-account]";
pub const APPLE_CONNECTION: &str = "[apple-connection]";
pub const INSTALL_LIMIT: &str = "[install-limit]";

#[derive(Debug, thiserror::Error)]
#[error("{PAIRING_UNREACHABLE} The device’s Apple pairing service is unreachable: {0}")]
pub struct PairingUnreachable(pub String);

pub fn signing_error(error: rootcause::Report) -> anyhow::Error {
    if error.iter_reports().any(|node| node.downcast_current_context::<DevelopmentCertificateLimit>().is_some()) {
        anyhow::anyhow!("{CERTIFICATE_LIMIT} Apple rejected the development certificate request (7460).")
    } else {
        let detail = error.to_string();
        let text = detail.to_ascii_lowercase();
        let tag = if text.contains("not enough available app ids") ||
            (text.contains("failed to add developer app id") && text.contains("maximum number of app ids")) {
            APP_ID_LIMIT
        } else if text.contains("401 unauthorized") || text.contains("session expired") ||
            text.contains("invalid session") || text.contains("app token request failed with status code 401") ||
            (text.contains("grandslam error during app token request") &&
              (text.contains("invalid token") || text.contains("auth error -20101"))) {
            APPLE_ACCOUNT
        } else if text.contains("anisette") || text.contains("failed to send app token request") ||
            (text.contains("developer request failed") && (text.contains("429 too many requests") ||
              text.contains("internal server error") || text.contains("service unavailable"))) {
            APPLE_CONNECTION
        } else { return anyhow::anyhow!("{detail}") };
        anyhow::anyhow!("{tag} {detail}")
    }
}

pub fn is_account_failure(error: &anyhow::Error) -> bool {
    let detail = error.to_string();
    detail.starts_with(APPLE_ACCOUNT) || detail.starts_with(APPLE_CONNECTION)
}

pub fn installation_error(error: idevice::IdeviceError, main_profile: bool) -> anyhow::Error {
    if let idevice::IdeviceError::ApplicationVerificationFailed(detail) = &error {
        if detail.to_ascii_lowercase().contains("maximum number of installed apps") {
            return anyhow::anyhow!("{INSTALL_LIMIT} {detail}");
        }
        if main_profile {
            return anyhow::anyhow!("[main-profile-verification] {detail}");
        }
    }
    if matches!(&error, idevice::IdeviceError::Socket(_) | idevice::IdeviceError::NoEstablishedConnection) {
        return PairingUnreachable(format!("Installation connection dropped: {error}")).into();
    }
    anyhow::anyhow!("instproxy install failed: {error:?}")
}

pub struct InstalledSignature {
    pub use_main_profile: bool,
    pub bundle_id: String,
    pub team: String,
    pub serial: String,
    pub new_repairs: usize,
    pub profile_expires_at: i64,
    pub extension_ids: Vec<String>,
    pub profiles: Vec<ProfileDetail>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDetail {
    pub bundle_id: String,
    pub expires_at: i64,
}

pub struct SignedIpa {
    pub bytes: Vec<u8>,
    pub signature: InstalledSignature,
}

async fn find_rppairing_client(
    device_ip: &str,
) -> anyhow::Result<RemotePairingClient<RpPairingSocket<tokio::net::TcpStream>>> {
    info!("Connecting to RPPairing at {device_ip}:49152");
    let first = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::TcpStream::connect((device_ip, 49152u16)),
    )
    .await
    .map_err(|_| PairingUnreachable(format!("TCP connect to {device_ip}:49152 timed out")))?;

    match first {
        Ok(stream) => {
            let mut rpc = RemotePairingClient::new(RpPairingSocket::new(stream), "jas");
            if rpc.attempt_pair_verify().await.is_ok() {
                return Ok(rpc);
            }
            info!("Port 49152 accepted TCP on {device_ip} but did not complete RPPairing; scanning fallback ports");
        }
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            info!("Port 49152 refused on {device_ip}; scanning fallback ports 49153..=65535");
        }
        Err(e) => {
            return Err(PairingUnreachable(format!("TCP connect to {device_ip}:49152 failed: {e}")).into());
        }
    }

    const BATCH: usize = 32;
    let ports: Vec<u16> = (49153u16..=65535u16).collect();
    for chunk in ports.chunks(BATCH) {
        let mut set = tokio::task::JoinSet::new();
        for &port in chunk {
            let ip = device_ip.to_string();
            set.spawn(async move {
                let stream = tokio::time::timeout(
                    std::time::Duration::from_millis(400),
                    tokio::net::TcpStream::connect((ip.as_str(), port)),
                )
                .await
                .ok()?
                .ok()?;
                Some((port, stream))
            });
        }
        while let Some(res) = set.join_next().await {
            if let Ok(Some((port, stream))) = res {
                let mut rpc = RemotePairingClient::new(RpPairingSocket::new(stream), "jas");
                let ok = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    rpc.attempt_pair_verify(),
                )
                .await;
                if matches!(ok, Ok(Ok(_))) {
                    info!("Found RPPairing listener at {device_ip}:{port}");
                    return Ok(rpc);
                }
            }
        }
    }

    Err(PairingUnreachable(format!(
        "TCP connect to {device_ip}:49152 failed: Connection refused (no fallback Remote Pairing port answered)"
    ))
    .into())
}

async fn open_cdtunnel(
    device_ip: &str,
    pairing_bytes: &[u8],
) -> anyhow::Result<(tcp::handle::AdapterHandle, RsdHandshake)> {
    let mut rpf = RpPairingFile::from_bytes(pairing_bytes)
        .map_err(|e| anyhow::anyhow!("Invalid pairing file: {e:?}"))?;

    let mut rpc = find_rppairing_client(device_ip).await?;
    rpc.validate_pairing(&mut rpf).await.map_err(|e| {
        anyhow::anyhow!("RPPairing verification failed (wrong pairing file?): {e:?}")
    })?;

    let tunnel_port = rpc
        .create_tcp_listener()
        .await
        .map_err(|e| anyhow::anyhow!("create_tcp_listener failed: {e:?}"))?;
    info!("CDTunnel listener on {device_ip}:{tunnel_port}");

    let tunnel_stream = tokio::net::TcpStream::connect((device_ip, tunnel_port))
        .await
        .map_err(|e| PairingUnreachable(format!("CDTunnel TCP connect to port {tunnel_port} failed: {e}")))?;

    let tunnel = connect_tls_psk_tunnel_native(tunnel_stream, rpc.encryption_key())
        .await
        .map_err(|e| anyhow::anyhow!("TLS-PSK tunnel failed: {e:?}"))?;

    let client_ip: std::net::IpAddr = tunnel
        .info
        .client_address
        .parse()
        .map_err(|e| anyhow::anyhow!("Invalid tunnel client IP: {e}"))?;
    let server_ip: std::net::IpAddr = tunnel
        .info
        .server_address
        .parse()
        .map_err(|e| anyhow::anyhow!("Invalid tunnel server IP: {e}"))?;
    let mtu = tunnel.info.mtu;
    let rsd_port = tunnel.info.server_rsd_port;
    info!("CDTunnel up: client={client_ip} server={server_ip} rsd={rsd_port} mtu={mtu}");

    let raw = tunnel.into_inner();
    let mut adapter = tcp::adapter::Adapter::new(Box::new(raw), client_ip, server_ip);
    adapter.set_mss((mtu as usize).saturating_sub(60));
    let mut handle: tcp::handle::AdapterHandle = adapter.to_async_handle();

    let rsd_stream = handle
        .connect(rsd_port)
        .await
        .map_err(|e| anyhow::anyhow!("RSD connect failed: {e:?}"))?;
    let handshake = RsdHandshake::new(rsd_stream)
        .await
        .map_err(|e| anyhow::anyhow!("RSD handshake failed: {e:?}"))?;

    Ok((handle, handshake))
}

async fn open_cdtunnel_preferring_mdns(
    manual_ip: &str,
    mdns_ip: Option<&str>,
    pairing_bytes: &[u8],
) -> anyhow::Result<(tcp::handle::AdapterHandle, RsdHandshake)> {
    if let Some(ip) = mdns_ip {
        if ip != manual_ip {
            match open_cdtunnel(ip, pairing_bytes).await {
                Ok(out) => return Ok(out),
                Err(e) => {
                    info!("mDNS IP {ip} failed ({e}); falling back to manual IP {manual_ip}");
                }
            }
        }
    }
    open_cdtunnel(manual_ip, pairing_bytes).await
}

const USB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

pub fn normalized_udid(udid: &str) -> String {
    udid.replace('-', "").to_ascii_lowercase()
}

pub async fn usb_devices() -> anyhow::Result<Vec<UsbmuxdDevice>> {
    let devices = tokio::time::timeout(USB_TIMEOUT, async {
        let mut mux = UsbmuxdConnection::default().await?;
        mux.get_devices().await
    }).await??;
    Ok(devices.into_iter().filter(|device| matches!(device.connection_type, Connection::Usb)).collect())
}

pub async fn usb_installation_ready(device: &UsbmuxdDevice) -> bool {
    let provider = device.to_provider(UsbmuxdAddr::default(), "TailscaleRelay");
    matches!(tokio::time::timeout(USB_TIMEOUT, InstallationProxyClient::connect(&provider)).await, Ok(Ok(_)))
}

pub async fn require_trusted_usb(udid: &str) -> anyhow::Result<()> {
    let expected = normalized_udid(udid);
    let connected = usb_devices().await.unwrap_or_default().into_iter()
        .find(|device| normalized_udid(&device.udid) == expected);
    if let Some(device) = connected {
        if usb_installation_ready(&device).await { return Ok(()); }
    }
    Err(PairingUnreachable("Connect this iPhone by USB, unlock it and approve Trust.".into()).into())
}

async fn usb_provider(udid: &str) -> Option<UsbmuxdProvider> {
    let expected = normalized_udid(udid);
    let device = usb_devices().await.ok()?.into_iter().find(|device| normalized_udid(&device.udid) == expected)?;
    Some(device.to_provider(UsbmuxdAddr::default(), "TailscaleRelay"))
}

enum DeviceConnection {
    Usb(UsbmuxdProvider),
    Network(tcp::handle::AdapterHandle, RsdHandshake),
}

impl DeviceConnection {
    async fn open(device: &DeviceRow, crypto: &Crypto) -> anyhow::Result<Self> {
        Self::open_for(device, crypto, false).await
    }

    async fn open_for(device: &DeviceRow, crypto: &Crypto, usb_only: bool) -> anyhow::Result<Self> {
        let mut usb_error = None;
        if let Some(provider) = usb_provider(&device.udid).await {
            match tokio::time::timeout(USB_TIMEOUT, InstallationProxyClient::connect(&provider)).await {
                Ok(Ok(_)) => {
                    info!("Using the trusted USB connection for device {}", device.id);
                    return Ok(Self::Usb(provider));
                }
                Ok(Err(error)) => usb_error = Some(format!("USB installation service did not open: {error}")),
                Err(_) => usb_error = Some("USB installation service did not respond in time".to_owned()),
            }
        }
        if usb_only {
            return Err(PairingUnreachable(usb_error.unwrap_or_else(|| "Connect this iPhone by USB, unlock it and approve Trust.".into())).into());
        }
        let network = async {
            let pairing = crypto.decrypt(&device.pairing_blob)
                .map_err(|_| anyhow::anyhow!("Failed to decrypt the network pairing file"))?;
            open_cdtunnel_preferring_mdns(&device.ip, device.mdns_ip.as_deref(), &pairing).await
        }.await;
        match (network, usb_error) {
            (Ok((handle, handshake)), _) => Ok(Self::Network(handle, handshake)),
            (Err(error), Some(usb)) => Err(PairingUnreachable(format!("{usb}; network connection: {error}")).into()),
            (Err(error), None) => Err(error),
        }
    }

    async fn installation_proxy(&mut self) -> anyhow::Result<InstallationProxyClient> {
        let result = match self {
            Self::Usb(provider) => InstallationProxyClient::connect(provider).await,
            Self::Network(handle, handshake) => InstallationProxyClient::connect_rsd(handle, handshake).await,
        };
        result.map_err(|error| PairingUnreachable(format!("InstallationProxy connect failed: {error}")).into())
    }

    async fn afc(&mut self) -> anyhow::Result<AfcClient> {
        let result = match self {
            Self::Usb(provider) => AfcClient::connect(provider).await,
            Self::Network(handle, handshake) => AfcClient::connect_rsd(handle, handshake).await,
        };
        result.map_err(|error| PairingUnreachable(format!("AFC connect failed: {error}")).into())
    }

    async fn misagent(&mut self) -> anyhow::Result<MisagentClient> {
        let result = match self {
            Self::Usb(provider) => MisagentClient::connect(provider).await,
            Self::Network(handle, handshake) => MisagentClient::connect_rsd(handle, handshake).await,
        };
        result.map_err(|error| anyhow::anyhow!("Misagent connect failed: {error}"))
    }
}

pub async fn shared_documents(device: &DeviceRow, crypto: &Crypto, bundle: &str) -> anyhow::Result<AfcClient> {
    anyhow::ensure!(!device.is_tvos(), "Apple File Sharing is unavailable on Apple TV.");
    let mut connection = DeviceConnection::open(device, crypto).await?;
    let client = match &mut connection {
        DeviceConnection::Usb(provider) => HouseArrestClient::connect(provider).await,
        DeviceConnection::Network(handle, handshake) => HouseArrestClient::connect_rsd(handle, handshake).await,
    }.map_err(|error| anyhow::anyhow!("Could not open Apple File Sharing. Unlock the device and try again: {error}"))?;
    let mut afc = client.vend_documents(bundle.to_owned()).await
        .map_err(|error| anyhow::anyhow!("iOS did not grant access to shared Documents. Check that the app enables Apple File Sharing and the iPhone is unlocked: {error}"))?;
    afc.list_dir("/Documents").await
        .map_err(|_| anyhow::anyhow!("The app’s shared Documents folder is unavailable. The app must enable Apple File Sharing."))?;
    Ok(afc)
}

pub async fn list_installed_bundle_ids(
    device: &DeviceRow,
    crypto: &Crypto,
) -> anyhow::Result<std::collections::HashSet<String>> {
    if device.is_tvos() {
        return super::tvos::installed_apps(device).await;
    }
    let mut connection = DeviceConnection::open(device, crypto).await?;
    let entries = connection.installation_proxy().await?.browse(None).await
        .map_err(|error| anyhow::anyhow!("Could not list installed apps: {error}"))?;

    Ok(entries.into_iter().filter_map(|entry| {
        entry.as_dictionary()?.get("CFBundleIdentifier")?.as_string().map(str::to_owned)
    }).collect())
}

// A partial InstallationProxy browse cannot establish that an App ID is unused.
pub async fn verified_installed_bundle_ids(
    device: &DeviceRow,
    crypto: &Crypto,
) -> anyhow::Result<std::collections::HashSet<String>> {
    if device.is_tvos() {
        return super::tvos::installed_apps(device).await;
    }
    let mut connection = DeviceConnection::open(device, crypto).await?;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut socket = connection.installation_proxy().await?.idevice.get_socket()
        .ok_or_else(|| anyhow::anyhow!("InstallationProxy closed the connection."))?;
    let options: plist::Dictionary = [
        ("ApplicationType".to_owned(), "Any".into()),
        ("ReturnAttributes".to_owned(), plist::Value::Array(vec!["CFBundleIdentifier".into()])),
    ].into_iter().collect();
    let request: plist::Dictionary = [
        ("Command".to_owned(), "Browse".into()),
        ("ClientOptions".to_owned(), plist::Value::Dictionary(options)),
    ].into_iter().collect();
    let mut payload = Vec::new();
    plist::to_writer_xml(&mut payload, &request)?;
    socket.write_u32(payload.len() as u32).await?;
    socket.write_all(&payload).await?;
    socket.flush().await?;

    let mut identifiers = std::collections::HashSet::new();
    loop {
        let size = socket.read_u32().await? as usize;
        anyhow::ensure!(size > 0 && size <= 4 * 1024 * 1024, "Invalid app inventory frame.");
        let mut payload = vec![0; size];
        socket.read_exact(&mut payload).await?;
        let mut reply: plist::Dictionary = plist::from_bytes(&payload)?;
        anyhow::ensure!(!reply.contains_key("Error"), "Could not verify installed apps.");
        let complete = reply.get("Status").and_then(plist::Value::as_string) == Some("Complete");
        match reply.remove("CurrentList") {
            Some(plist::Value::Array(entries)) => for entry in entries {
                let bundle = entry.as_dictionary().and_then(|entry| entry.get("CFBundleIdentifier"))
                    .and_then(plist::Value::as_string)
                    .ok_or_else(|| anyhow::anyhow!("An installed app was returned without its Bundle ID."))?;
                identifiers.insert(bundle.to_owned());
            },
            None if complete => {},
            _ => anyhow::bail!("The device returned an incomplete app inventory."),
        }
        if complete { return Ok(identifiers); }
    }
}

pub async fn uninstall_app(
    device: &DeviceRow,
    crypto: &Crypto,
    bundle_id: &str,
) -> anyhow::Result<()> {
    if device.is_tvos() {
        return super::tvos::uninstall(device, bundle_id).await;
    }
    let mut connection = DeviceConnection::open(device, crypto).await?;
    connection.installation_proxy().await?.uninstall(bundle_id, None).await
        .map_err(|error| anyhow::anyhow!("Could not uninstall the app: {error}"))
}

pub async fn probe_registered_device(device: &DeviceRow) -> anyhow::Result<u64> {
    let start = std::time::Instant::now();
    if device.is_tvos() {
        super::tvos::installed_apps(device).await?;
        return Ok(start.elapsed().as_millis() as u64);
    }
    if let Some(provider) = usb_provider(&device.udid).await {
        if matches!(tokio::time::timeout(USB_TIMEOUT, InstallationProxyClient::connect(&provider)).await, Ok(Ok(_))) {
            return Ok(start.elapsed().as_millis() as u64);
        }
    }
    tcp_ping(&device.ip, device.mdns_ip.as_deref()).await
}

/// Read the version through the same trusted transport used by installation.
pub async fn product_version(device: &DeviceRow, crypto: &Crypto) -> anyhow::Result<String> {
    let value = match DeviceConnection::open(device, crypto).await? {
        DeviceConnection::Usb(provider) => {
            let mut lockdown = LockdownClient::connect(&provider).await?;
            lockdown.get_value(Some("ProductVersion"), None::<&str>).await?
        }
        DeviceConnection::Network(mut handle, mut handshake) => {
            let mut lockdown = handshake.connect::<LockdownClient>(&mut handle).await?;
            lockdown.get_value(Some("ProductVersion"), None::<&str>).await?
        }
    };
    let version = value.as_string().unwrap_or_default();
    anyhow::ensure!(!version.is_empty() && version.len() <= 32 && version.split('.').all(
        |part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
    ), "The device did not return a numeric OS version.");
    Ok(version.to_owned())
}

/// Connect to a device, verify the pairing file, and return its UDID and name via lockdown
pub async fn fetch_device_identity(
    device_ip: &str,
    pairing_bytes: &[u8],
) -> anyhow::Result<(String, String)> {
    let (mut handle, mut handshake) = open_cdtunnel(device_ip, pairing_bytes).await?;

    let mut lockdown = handshake
        .connect::<LockdownClient>(&mut handle)
        .await
        .map_err(|e| anyhow::anyhow!("Lockdown connect via RSD failed: {e:?}"))?;

    let udid = lockdown
        .get_value(Some("UniqueDeviceID"), None::<&str>)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to read UDID from lockdown: {e:?}"))?
        .as_string()
        .ok_or_else(|| anyhow::anyhow!("UniqueDeviceID is not a string"))?
        .to_string();

    let name = lockdown
        .get_value(Some("DeviceName"), None::<&str>)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to read DeviceName from lockdown: {e:?}"))?
        .as_string()
        .ok_or_else(|| anyhow::anyhow!("DeviceName is not a string"))?
        .to_string();

    Ok((udid, name))
}

/// TCP-level reachability check on port 49152 against a single address.
/// Returns round-trip ms.
async fn tcp_ping_one(ip: &str) -> anyhow::Result<u64> {
    let start = std::time::Instant::now();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::TcpStream::connect((ip, 49152u16)),
    )
    .await
    .map_err(|_| anyhow::anyhow!("TCP connect to {ip}:49152 timed out"))?
    .map_err(|e| anyhow::anyhow!("TCP connect to {ip}:49152 failed: {e}"))?;
    Ok(start.elapsed().as_millis() as u64)
}

/// TCP-level reachability check on port 49152, preferring the mDNS-discovered
/// LAN IP and falling back to the manually configured IP when that fails. This
/// mirrors `open_cdtunnel_preferring_mdns` so a stale mDNS address never blocks
/// an operation that would have succeeded over the manual IP.
pub async fn tcp_ping(device_ip: &str, mdns_ip: Option<&str>) -> anyhow::Result<u64> {
    if let Some(ip) = mdns_ip.filter(|&m| m != device_ip) {
        match tcp_ping_one(ip).await {
            Ok(ms) => return Ok(ms),
            Err(e) => {
                info!("mDNS IP {ip} unreachable ({e}); falling back to manual IP {device_ip}");
                return tcp_ping_one(device_ip).await.map_err(|manual_err| {
                    anyhow::anyhow!("{manual_err} (mDNS IP also unreachable: {e})")
                });
            }
        }
    }
    tcp_ping_one(device_ip).await
}

/// Parse a pairing plist to confirm it is structurally valid.
pub fn validate_pairing_bytes(bytes: &[u8]) -> anyhow::Result<()> {
    RpPairingFile::from_bytes(bytes)
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!("Invalid pairing file: {e:?}"))
}

/// Storage prefix used to scope anisette state (and other sideload storage)
/// to a single Apple ID. Stable across runs so the persisted anisette identity
/// matches the one the cached SPD/GsIdmsToken was minted against.
pub fn account_storage_prefix(apple_id: &str, crypto: &Crypto) -> String {
    if std::env::var_os("TAILSCALERELAY_ENCRYPT_ACCOUNT_NAMES").is_some() {
        return crypto.account_name_lookup(apple_id);
    }
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(apple_id.as_bytes());
    hex::encode(h.finalize())
}

/// Build an anisette provider that persists its state in our SQLite DB,
/// scoped to `apple_id`
pub async fn build_anisette_provider(
    pool: &SqlitePool,
    apple_id: &str,
    anisette_url: &str,
    crypto: &Crypto,
) -> anyhow::Result<RemoteV3AnisetteProvider> {
    let prefix = account_storage_prefix(apple_id, crypto);
    let storage = DbStorage::load(pool.clone(), &prefix, crypto)
        .await
        .map_err(|e| anyhow::anyhow!("Anisette storage load failed: {e}"))?;

    Ok(RemoteV3AnisetteProvider::default()
        .map_err(|e| anyhow::anyhow!("Anisette init failed: {e}"))?
        .set_url(anisette_url)
        .set_storage(Box::new(storage)))
}

pub async fn restore_account(
    pool: &SqlitePool,
    apple_id: &str,
    encrypted_spd: &[u8],
    crypto: &Crypto,
    anisette_url: &str,
) -> anyhow::Result<AppleAccount> {
    let spd_bytes = crypto
        .decrypt(encrypted_spd)
        .map_err(|_| anyhow::anyhow!("{APPLE_ACCOUNT} Failed to decrypt account session"))?;

    let provider = build_anisette_provider(pool, apple_id, anisette_url, crypto).await
        .map_err(|e| anyhow::anyhow!("{APPLE_CONNECTION} {e}"))?;

    let anisette_generator = isideload::anisette::AnisetteDataGenerator::new(std::sync::Arc::new(
        tokio::sync::RwLock::new(provider),
    ));

    let mut account = AppleAccount::new(apple_id, anisette_generator, false, None, None)
        .await
        .map_err(|e| anyhow::anyhow!("AppleAccount init failed: {e}"))?;

    let spd: plist::Dictionary = plist::from_bytes(&spd_bytes)
        .map_err(|_| anyhow::anyhow!("{APPLE_ACCOUNT} The saved account session is invalid"))?;
    account.spd = Some(spd);

    Ok(account)
}

const XCODE_TOKEN_KEY: &str = "xcode_auth_token_v1";

#[derive(serde::Serialize, serde::Deserialize)]
struct CachedXcodeToken {
    token: String,
    adsid: String,
    expiry: u64,
    duration: u64,
}

impl CachedXcodeToken {
    fn is_fresh(&self) -> bool {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(u64::MAX);
        self.expiry > now_ms.saturating_add(60_000)
    }
}

async fn cache_xcode_token(
    pool: &SqlitePool,
    apple_id: &str,
    token: &AppToken,
    adsid: &str,
    crypto: &Crypto,
) -> anyhow::Result<()> {
    let storage = DbStorage::load(pool.clone(), &account_storage_prefix(apple_id, crypto), crypto)
        .await
        .map_err(|e| anyhow::anyhow!("Storage load failed: {e}"))?;
    let cached = CachedXcodeToken {
        token: token.token.clone(),
        adsid: adsid.to_string(),
        expiry: token.expiry,
        duration: token.duration,
    };
    let json = serde_json::to_vec(&cached)?;
    storage
        .store_data(XCODE_TOKEN_KEY, &json)
        .map_err(|e| anyhow::anyhow!("Failed to cache xcode token: {e}"))?;
    Ok(())
}

pub fn adsid_from_spd(spd: &plist::Dictionary) -> anyhow::Result<String> {
    spd.get("adsid")
        .and_then(|v| v.as_string())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("adsid missing from SPD"))
}

pub async fn cache_xcode_token_from_account(
    pool: &SqlitePool,
    account: &mut AppleAccount,
    crypto: &Crypto,
) -> anyhow::Result<AppToken> {
    let token = account
        .get_app_token("xcode.auth")
        .await
        .map_err(signing_error)?;
    let adsid = account
        .spd
        .as_ref()
        .map(adsid_from_spd)
        .transpose()?
        .ok_or_else(|| anyhow::anyhow!("SPD not loaded on account"))?;
    cache_xcode_token(pool, &account.email, &token, &adsid, crypto).await?;
    Ok(token)
}

pub async fn get_dev_session(
    pool: &SqlitePool,
    apple_id: &str,
    encrypted_spd: &[u8],
    crypto: &Crypto,
    anisette_url: &str,
) -> anyhow::Result<DeveloperSession> {
    let storage = DbStorage::load(pool.clone(), &account_storage_prefix(apple_id, crypto), crypto)
        .await
        .map_err(|e| anyhow::anyhow!("Storage load failed: {e}"))?;

    let provider = build_anisette_provider(pool, apple_id, anisette_url, crypto).await
        .map_err(|e| anyhow::anyhow!("{APPLE_CONNECTION} {e}"))?;
    let anisette_generator =
        AnisetteDataGenerator::new(std::sync::Arc::new(tokio::sync::RwLock::new(provider)));

    if let Ok(Some(blob)) = storage.retrieve_data(XCODE_TOKEN_KEY) {
        match serde_json::from_slice::<CachedXcodeToken>(&blob) {
            Ok(cached) if cached.is_fresh() => {
                let client_info = anisette_generator
                    .get_client_info()
                    .await
                    .map_err(|e| anyhow::anyhow!("{APPLE_CONNECTION} Anisette get_client_info failed: {e}"))?;
                let grandslam = std::sync::Arc::new(
                    GrandSlam::new(client_info, false, None)
                        .await
                        .map_err(|e| anyhow::anyhow!("GrandSlam init failed: {e}"))?,
                );
                let adsid = cached.adsid.clone();
                let token = AppToken {
                    token: cached.token,
                    duration: cached.duration,
                    expiry: cached.expiry,
                };
                info!("Using a cached Xcode session");
                return Ok(DeveloperSession::new(
                    token,
                    adsid,
                    grandslam,
                    anisette_generator,
                ));
            }
            Ok(_) => info!("Cached xcode.auth token expired, re-minting via SPD"),
            Err(e) => tracing::warn!("Cached xcode token unparseable, re-minting: {e}"),
        }
    }

    // if failure, remint xcode token
    let mut account = restore_account(pool, apple_id, encrypted_spd, crypto, anisette_url).await?;
    let token = match cache_xcode_token_from_account(pool, &mut account, crypto).await {
        Ok(t) => t,
        Err(e) => return Err(e),
    };
    let adsid = adsid_from_spd(
        account
            .spd
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SPD not loaded"))?,
    )?;
    Ok(DeveloperSession::new(
        token,
        adsid,
        account.grandslam_client.clone(),
        account.anisette_generator.clone(),
    ))
}

fn create_ipa(app_path: &Path) -> anyhow::Result<Vec<u8>> {
    let app_name = app_path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("app_path has no filename"))?
        .to_string_lossy();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    add_to_zip(&mut zip, app_path, &format!("Payload/{}", app_name))?;
    let cursor = zip
        .finish()
        .map_err(|e| anyhow::anyhow!("Failed to finalize IPA zip: {e}"))?;
    Ok(cursor.into_inner())
}

fn add_to_zip(
    zip: &mut zip::ZipWriter<std::io::Cursor<Vec<u8>>>,
    dir: &Path,
    prefix: &str,
) -> anyhow::Result<()> {
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = path.file_name().unwrap().to_string_lossy();
        let zip_path = format!("{}/{}", prefix, name);

        if path.is_dir() {
            zip.add_directory(&zip_path, options)
                .map_err(|e| anyhow::anyhow!("Failed to add directory to IPA zip: {e}"))?;
            add_to_zip(zip, &path, &zip_path)?;
        } else {
            zip.start_file(&zip_path, options)
                .map_err(|e| anyhow::anyhow!("Failed to start file in IPA zip: {e}"))?;
            let bytes = std::fs::read(&path)?;
            zip.write_all(&bytes)?;
        }
    }
    Ok(())
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpaInfo {
    pub bundle_id: String,
    pub display_name: String,
    pub version: Option<String>,
    pub build: Option<String>,
    pub minimum_os: Option<String>,
    pub platforms: Vec<String>,
    pub extensions: Vec<IpaExtension>,
}

impl IpaInfo {
    pub fn is_tvos(&self) -> bool {
        self.platforms.iter().any(|platform| platform == "AppleTVOS")
    }

    fn has_only_top_shelf_extension(&self) -> bool {
        let [extension] = self.extensions.as_slice() else { return false };
        extension.point.as_deref() == Some("com.apple.tv-top-shelf")
            && extension.bundle_id.strip_prefix(&self.bundle_id) == Some(".topshelf")
    }

    pub fn shared_ios_identifier(&self, team: &str) -> Option<String> {
        if !self.is_tvos() || team.is_empty()
            || (!self.extensions.is_empty() && !self.has_only_top_shelf_extension()) {
            return None;
        }
        let base = self.bundle_id.strip_suffix(".tvos")?;
        Some(format!("{base}.ios.{team}"))
    }

    pub fn check_device(&self, device: &DeviceRow) -> anyhow::Result<()> {
        if device.is_tvos() {
            anyhow::ensure!(self.is_tvos(), "Select an IPA built for Apple TV.");
        } else {
            anyhow::ensure!(!self.is_tvos(), "Select an Apple TV for this tvOS IPA.");
        }
        Ok(())
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpaExtension {
    pub bundle_id: String,
    pub name: String,
    pub point: Option<String>,
}

pub fn read_ipa_info(ipa_bytes: &[u8]) -> anyhow::Result<IpaInfo> {
    inspect_ipa(std::io::Cursor::new(ipa_bytes))
}

pub fn inspect_ipa(reader: impl std::io::Read + std::io::Seek) -> anyhow::Result<IpaInfo> {
    inspect_ipa_inner(reader, false)
}

pub(super) fn inspect_signing_bundles(reader: impl std::io::Read + std::io::Seek) -> anyhow::Result<IpaInfo> {
    inspect_ipa_inner(reader, true)
}

fn inspect_ipa_inner(reader: impl std::io::Read + std::io::Seek, signing_only: bool) -> anyhow::Result<IpaInfo> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(reader)?;
    let filenames = archive.file_names().collect::<Result<Vec<_>, _>>()?;
    let mut names = filenames.iter().filter(|name| {
        let Some(rest) = name.strip_prefix("Payload/") else { return false };
        rest.split_once('/').is_some_and(|(app, tail)| app.ends_with(".app") && tail == "Info.plist")
    });
    let info_name = names.next().ok_or_else(|| anyhow::anyhow!("This IPA has no main app."))?.to_string();
    anyhow::ensure!(names.next().is_none(), "This IPA contains multiple main apps.");
    drop(names);
    let root = info_name.strip_suffix("Info.plist").unwrap_or_default();
    let mut plugin_names = filenames.iter().filter(|name| {
        let Some(tail) = name.strip_prefix(root) else { return false };
        let mut parts = tail.split('/');
        (match parts.next() { Some("PlugIns") => true, Some("Extensions") => !signing_only, _ => false })
            && parts.next().is_some_and(|part| !part.is_empty() && (signing_only || part.ends_with(".appex")))
            && parts.next() == Some("Info.plist") && parts.next().is_none()
    }).map(|name| name.to_string()).collect::<Vec<_>>();
    anyhow::ensure!(plugin_names.len() <= 128, "This IPA contains too many extensions.");
    plugin_names.sort();
    let mut read_plist = |name: &str| -> anyhow::Result<plist::Dictionary> {
        let mut file = archive.by_name(name)?;
        anyhow::ensure!(file.size() <= 2 * 1024 * 1024, "An IPA metadata file is too large.");
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        Ok(plist::from_bytes(&data)?)
    };
    fn string(dict: &plist::Dictionary, key: &str) -> Option<String> {
        dict.get(key).and_then(plist::Value::as_string).filter(|s| !s.is_empty()).map(str::to_owned)
    }
    fn identifier(dict: &plist::Dictionary) -> anyhow::Result<String> {
        let id = string(dict, "CFBundleIdentifier").ok_or_else(|| anyhow::anyhow!("Bundle ID is missing."))?;
        anyhow::ensure!(id.len() <= 255 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
                        && id.split('.').all(|part| !part.is_empty()), "This IPA has an invalid Bundle ID.");
        Ok(id)
    }
    let dict = read_plist(&info_name)?;
    let bundle_id = identifier(&dict)?;
    let display_name = string(&dict, "CFBundleDisplayName").or_else(|| string(&dict, "CFBundleName"))
        .unwrap_or_else(|| bundle_id.clone());
    let mut extensions = Vec::new();
    for name in plugin_names {
        let info = read_plist(&name)?;
        let id = identifier(&info)?;
        let name = string(&info, "CFBundleDisplayName").or_else(|| string(&info, "CFBundleName"))
            .unwrap_or_else(|| id.clone());
        let point = info.get("NSExtension").and_then(plist::Value::as_dictionary)
            .and_then(|ext| string(ext, "NSExtensionPointIdentifier"));
        extensions.push(IpaExtension { bundle_id: id, name, point });
    }
    let build = string(&dict, "CFBundleVersion");
    Ok(IpaInfo {
        bundle_id, display_name,
        version: string(&dict, "CFBundleShortVersionString").or_else(|| build.clone()),
        build,
        minimum_os: string(&dict, "MinimumOSVersion"),
        platforms: dict.get("CFBundleSupportedPlatforms").and_then(plist::Value::as_array)
            .into_iter().flatten().filter_map(plist::Value::as_string).map(str::to_owned).collect(),
        extensions,
    })
}

fn read_bundle_id_from_app(app_path: &Path) -> anyhow::Result<String> {
    let info_path = app_path.join("Info.plist");
    let bytes = std::fs::read(&info_path)
        .map_err(|e| anyhow::anyhow!("read {}: {e}", info_path.display()))?;
    let dict: plist::Dictionary =
        plist::from_bytes(&bytes).map_err(|e| anyhow::anyhow!("parse Info.plist: {e}"))?;
    dict.get("CFBundleIdentifier")
        .and_then(|v| v.as_string())
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow::anyhow!("CFBundleIdentifier missing from Info.plist"))
}

struct SigningScratch(PathBuf);

impl SigningScratch {
    fn for_ipa(input: &Path) -> anyhow::Result<Self> {
        anyhow::ensure!(input.is_file(), "The saved IPA is missing.");
        let name = input.file_name().ok_or_else(|| anyhow::anyhow!("Invalid IPA filename."))?;
        let mut directory = name.to_os_string();
        directory.push("_extracted");
        Ok(Self(std::env::temp_dir().join(directory)))
    }
}

impl Drop for SigningScratch {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("Could not remove the signing work directory: {error}");
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn prepare_signed_app(
    pool: &SqlitePool,
    crypto: &Crypto,
    apple_id: &str,
    encrypted_spd: &[u8],
    device: &DeviceRow,
    ipa_path: &str,
    expected_bundle: Option<String>,
    anisette_url: &str,
    existing_identity_only: bool,
    use_main_profile: bool,
) -> anyhow::Result<(PathBuf, SigningScratch, InstalledSignature)> {
    let input = PathBuf::from(ipa_path);
    let source = input.clone();
    let metadata = tokio::task::spawn_blocking(move || inspect_ipa(std::fs::File::open(source)?)).await??;
    metadata.check_device(device)?;
    anyhow::ensure!(!device.is_tvos() || !use_main_profile, "Use individual profiles for Apple TV app extensions.");
    let db_storage = DbStorage::load(pool.clone(), &account_storage_prefix(apple_id, crypto), crypto)
        .await
        .map_err(|e| anyhow::anyhow!("Storage load failed: {e}"))?;

    let dev_session = get_dev_session(pool, apple_id, encrypted_spd, crypto, anisette_url).await?;

    let mut sideloader: Sideloader<MaxCertsCallbackBox, ExtensionsBehaviorCallbackBox> =
        SideloaderBuilder::new(dev_session, apple_id.to_string())
            .team_selection(TeamSelection::First)
            .max_certs_behavior(MaxCertsBehavior::Error)
            .storage(Box::new(db_storage.clone()))
            .machine_name("TailscaleRelay".to_string())
            .extensions_behavior(ExtensionsBehaviorSelection::Fixed(if use_main_profile {
                ExtensionsBehavior::ReuseMain
            } else { ExtensionsBehavior::RegisterAll }))
            .build();

    let team = sideloader
        .get_team()
        .await
        .map_err(signing_error)?;
    let team_id = team.team_id.clone();
    let mut expected_bundle = expected_bundle;
    let shared_app_id = metadata.shared_ios_identifier(&team_id);
    if expected_bundle.is_none() && metadata.has_only_top_shelf_extension() {
        if let Some(identifier) = shared_app_id.as_deref() {
            expected_bundle = sqlx::query_scalar(
                "SELECT a.bundle_id FROM apps a
                 JOIN apple_accounts account ON account.id = a.account_id
                 WHERE a.device_id = ? AND a.bundle_id = ? AND a.installed_at IS NOT NULL
                   AND (account.apple_id = ? OR substr(account.apple_id, 1, 69) = ?)",
            ).bind(&device.id).bind(identifier).bind(apple_id)
                .bind(crypto.account_name_prefix(apple_id)).fetch_optional(pool).await?;
        }
    }
    let existing_app_id = shared_app_id
        .filter(|id| expected_bundle.as_deref() == Some(id.as_str()));
    let require_existing_app_id = if let Some(identifier) = existing_app_id.as_deref() {
        let installed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM apps WHERE device_id = ? AND bundle_id = ? AND installed_at IS NOT NULL)",
        ).bind(&device.id).bind(identifier).fetch_one(pool).await?;
        !installed
    } else {
        false
    };
    let identity = if existing_identity_only {
        let certs = sideloader.get_dev_session().list_ios_certs(&team).await.map_err(signing_error)?;
        CertificateIdentity::reuse(&team, &db_storage, apple_id, &certs).map_err(signing_error)?
            .ok_or_else(|| anyhow::anyhow!("No active signing identity is saved for this Apple Account. Use an account with an existing TailscaleRelay signing identity."))?
    } else {
        CertificateIdentity::retrieve(
            "TailscaleRelay", apple_id, sideloader.get_dev_session(), &team, &db_storage,
            &MaxCertsBehavior::<MaxCertsCallbackBox>::Error,
        ).await.map_err(signing_error)?
    };
    let new_repairs = if existing_identity_only { 0 } else {
        crate::server::certificates::mark_orphans(pool, &team_id, &identity.active_serials).await?
    };
    // Apple's shared development portal registers Apple TVs under the same device API.
    sideloader.get_dev_session().ensure_device_registered(&team, &device.name, &device.udid, device.is_tvos().then_some(DeveloperDeviceType::Tvos))
        .await.map_err(signing_error)?;
    info!("Signing {ipa_path}");
    let scratch = SigningScratch::for_ipa(&input)?;
    let (signed_path, _special, serial) = sideloader
        .sign_app(
            input,
            Some(team),
            !device.is_tvos(),
            None::<fn(f32) -> std::future::Ready<()>>,
            None,
            Some(&device.udid),
            Some(identity),
            device.is_tvos(),
            existing_app_id.as_deref(),
            require_existing_app_id,
        )
        .await
        .map_err(signing_error)?;

    let real_bundle_id = read_bundle_id_from_app(&signed_path)?;
    anyhow::ensure!(!expected_bundle.is_some_and(|expected| real_bundle_id != expected),
        "The saved IPA would change the installed app’s bundle ID. Import the matching IPA to preserve its data.");
    let profiles = signed_profile_summary(&signed_path)?;
    let profile_expires_at = earliest_profile(&profiles)?;
    let extension_ids = profiles.iter().skip(1).map(|profile| profile.bundle_id.clone()).collect();
    Ok((signed_path, scratch, InstalledSignature { bundle_id: real_bundle_id, team: team_id,
        serial, use_main_profile, new_repairs, profile_expires_at, extension_ids, profiles }))
}

#[allow(clippy::too_many_arguments)]
pub async fn prepare_signed_ipa(
    pool: &SqlitePool,
    crypto: &Crypto,
    apple_id: &str,
    encrypted_spd: &[u8],
    device: &DeviceRow,
    ipa_path: &str,
    expected_bundle: Option<String>,
    anisette_url: &str,
    existing_identity_only: bool,
    use_main_profile: bool,
    on_zip: impl FnOnce(),
) -> anyhow::Result<SignedIpa> {
    let (signed_path, scratch, signature) = prepare_signed_app(
        pool, crypto, apple_id, encrypted_spd, device, ipa_path, expected_bundle,
        anisette_url, existing_identity_only, use_main_profile,
    ).await?;
    on_zip();
    tokio::task::spawn_blocking(move || {
        let _scratch = scratch;
        let bytes = create_ipa(&signed_path)?;
        Ok(SignedIpa { bytes, signature })
    }).await?
}

#[allow(clippy::too_many_arguments)]
pub async fn install_ipa(
    pool: &SqlitePool,
    crypto: &Crypto,
    apple_id: &str,
    encrypted_spd: &[u8],
    device: &DeviceRow,
    ipa_path: &str,
    expected_bundle: Option<&str>,
    anisette_url: &str,
    use_main_profile: bool,
    usb_only: bool,
    progress_cb: impl Fn(u64, &'static str) + Send + 'static,
) -> anyhow::Result<InstalledSignature> {
    if device.is_tvos() {
        anyhow::ensure!(!usb_only, "Apple TV uses the local network. Retry when it is reachable in Xcode.");
        super::tvos::installed_apps(device).await?;
        let (path, _scratch, signature) = prepare_signed_app(
            pool, crypto, apple_id, encrypted_spd, device, ipa_path, expected_bundle.map(str::to_owned),
            anisette_url, false, false,
        ).await?;
        progress_cb(0, "installing");
        super::tvos::install(device, &path).await?;
        progress_cb(100, "installing");
        return Ok(signature);
    }
    // Do not contact Apple if no device connection is available.
    DeviceConnection::open_for(device, crypto, usb_only).await?;
    let expected = expected_bundle.map(str::to_owned);
    let SignedIpa { bytes: ipa_bytes, signature } = prepare_signed_ipa(
        pool, crypto, apple_id, encrypted_spd, device, ipa_path, expected, anisette_url,
        false, use_main_profile, || progress_cb(0, "zipping"),
    ).await?;
    // Recheck the transport after signing, so cable changes while signing take effect.
    let mut connection = DeviceConnection::open_for(device, crypto, usb_only).await?;
    let afc_path = format!("PublicStaging/TailscaleRelay-{}.ipa", uuid::Uuid::new_v4());

    info!("Connecting AFC");
    let mut afc = connection.afc().await?;

    match afc.mk_dir("PublicStaging").await {
        Ok(()) | Err(idevice::IdeviceError::Afc(idevice::afc::errors::AfcError::ObjectExists)) => {}
        Err(error) => return Err(anyhow::anyhow!("AFC create public staging failed: {error:?}")),
    }

    let result = async {
        let mut fh = afc
            .open(afc_path.as_str(), AfcFopenMode::WrOnly)
            .await
            .map_err(|e| anyhow::anyhow!("AFC open {afc_path} failed: {e:?}"))?;

        {
            use tokio::io::AsyncWriteExt;
            let total = ipa_bytes.len();
            let chunk_size = (total / 20).max(256 * 1024);
            let mut written = 0usize;
            let mut last_pct = 0u64;
            for chunk in ipa_bytes.chunks(chunk_size) {
                fh.write_all(chunk)
                    .await
                    .map_err(|e| anyhow::anyhow!("AFC write {afc_path} failed: {e}"))?;
                written += chunk.len();
                let pct = (written * 90 / total) as u64;
                if pct > last_pct {
                    info!("AFC upload: {}%", pct);
                    progress_cb(pct, "uploading");
                    last_pct = pct;
                }
            }
        }

        fh.close()
            .await
            .map_err(|e| anyhow::anyhow!("AFC close {afc_path} failed: {e:?}"))?;

        info!("Connecting InstallationProxy");
        let mut instproxy = connection.installation_proxy().await?;

        let mut opts = plist::Dictionary::new();
        opts.insert(
            "PackageType".to_string(),
            plist::Value::String("Developer".to_string()),
        );

        let progress_cb = std::sync::Arc::new(progress_cb);
        info!("Installing {}", afc_path);
        instproxy
            .install_with_callback(
                afc_path.as_str(),
                Some(plist::Value::Dictionary(opts)),
                {
                    let progress_cb = progress_cb.clone();
                    move |(pct, _): (u64, ())| {
                        let cb = progress_cb.clone();
                        async move {
                            info!("Install: {}%", pct);
                            cb(90 + pct * 10 / 100, "installing");
                        }
                    }
                },
                (),
            )
            .await
            .map_err(|e| installation_error(e, use_main_profile))?;

        Ok::<_, anyhow::Error>(())
    }.await;
    if let Err(error) = afc.remove(afc_path).await {
        if !matches!(error, idevice::IdeviceError::Afc(idevice::afc::errors::AfcError::ObjectNotFound)) {
            tracing::warn!("Could not remove staged IPA: {error}");
        }
    }
    result?;
    info!("Install complete");
    Ok(signature)
}

#[allow(clippy::too_many_arguments)]
pub async fn refresh_provisioning_profile(
    pool: &SqlitePool,
    crypto: &Crypto,
    apple_id: &str,
    encrypted_spd: &[u8],
    device: &DeviceRow,
    bundle_id: &str,
    extension_ids: &[String],
    use_main_profile: bool,
    usb_only: bool,
    installed_serial: Option<&str>,
    anisette_url: &str,
) -> anyhow::Result<Vec<ProfileDetail>> {
    let mut connection = DeviceConnection::open_for(device, crypto, usb_only).await?;

    let mut dev_session = get_dev_session(pool, apple_id, encrypted_spd, crypto, anisette_url).await?;

    let teams = dev_session
        .list_teams()
        .await
        .map_err(signing_error)?;
    let team = teams
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("No developer team available"))?;

    let certificates = dev_session.list_ios_certs(&team).await.map_err(signing_error)?;
    let storage = DbStorage::load(pool.clone(), &account_storage_prefix(apple_id, crypto), crypto).await?;
    let identity = CertificateIdentity::reuse(&team, &storage, apple_id, &certificates)
        .map_err(signing_error)?
        .ok_or_else(|| anyhow::anyhow!("The saved signing certificate is no longer usable; this app requires re-signing."))?;
    anyhow::ensure!(installed_serial.is_none_or(|serial| serial == identity.get_serial_number()),
        "This app was installed with another certificate; it requires re-signing.");

    let app_ids = dev_session
        .list_app_ids(&team, None)
        .await
        .map_err(signing_error)?;

    let mut profiles = Vec::with_capacity(1 + extension_ids.len());
    let separately_signed = if use_main_profile { &[] } else { extension_ids };
    for identifier in std::iter::once(bundle_id).chain(separately_signed.iter().map(String::as_str)) {
        let app_id = app_ids.app_ids.iter().find(|app| app.identifier == identifier)
            .ok_or_else(|| anyhow::anyhow!("No App ID matching {identifier} on team {}", team.team_id))?;
        let profile = dev_session.download_team_provisioning_profile(&team, app_id, None).await
            .map_err(signing_error)?;
        validate_profile(&profile, identifier, &team, &identity, Some(&device.udid)).map_err(signing_error)?;
        let bytes: &[u8] = profile.encoded_profile.as_ref();
        profiles.push((identifier, profile_expiration(bytes)?, bytes.to_vec()));
    }

    // Validate the complete set before modifying any profiles on the iPhone.
    let mut misagent = connection.misagent().await?;
    let mut installed = Vec::with_capacity(profiles.len());
    for (identifier, expires_at, bytes) in profiles {
        misagent.install(bytes).await
            .map_err(|error| anyhow::anyhow!("Could not install the profile for {identifier}: {error:?}"))?;
        installed.push(ProfileDetail { bundle_id: identifier.to_owned(), expires_at });
    }
    if use_main_profile {
        let expires_at = installed[0].expires_at;
        installed.extend(extension_ids.iter().map(|bundle_id| ProfileDetail { bundle_id: bundle_id.clone(), expires_at }));
    }

    info!("Refresh complete");
    Ok(installed)
}

pub fn earliest_profile(profiles: &[ProfileDetail]) -> anyhow::Result<i64> {
    profiles.iter().map(|profile| profile.expires_at).min()
        .ok_or_else(|| anyhow::anyhow!("No provisioning profiles were returned"))
}

fn ensure_profile_validity(expiration: plist::Date) -> anyhow::Result<i64> {
    let expiration: std::time::SystemTime = expiration.into();
    let remaining = expiration.duration_since(std::time::SystemTime::now()).unwrap_or_default();
    anyhow::ensure!(
        remaining >= std::time::Duration::from_secs(5 * 24 * 60 * 60),
        "Apple did not return a provisioning profile valid for at least five days"
    );
    Ok(chrono::DateTime::<chrono::Utc>::from(expiration).timestamp())
}

fn signed_profile_summary(app: &Path) -> anyhow::Result<Vec<ProfileDetail>> {
    let mut profiles = vec![ProfileDetail {
        bundle_id: read_bundle_id_from_app(app)?,
        expires_at: profile_expiration(&std::fs::read(app.join("embedded.mobileprovision"))?)?,
    }];
    for dir in ["PlugIns", "Extensions"] {
        let entries = match std::fs::read_dir(app.join(dir)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let extension = entry?.path();
            if extension.extension().is_none_or(|suffix| suffix != "appex") { continue; }
            let id = read_bundle_id_from_app(&extension)?;
            let profile = std::fs::read(extension.join("embedded.mobileprovision"))
                .map_err(|error| anyhow::anyhow!("No readable provisioning profile for extension {id}: {error}"))?;
            profiles.push(ProfileDetail { bundle_id: id, expires_at: profile_expiration(&profile)? });
        }
    }
    profiles[1..].sort_by(|a, b| a.bundle_id.cmp(&b.bundle_id));
    Ok(profiles)
}

pub fn archive_has_extensions(path: &str) -> anyhow::Result<bool> {
    let archive = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    let filenames = archive.file_names().collect::<Result<Vec<_>, _>>()?;
    let found = filenames.iter().any(|name| {
        let mut parts = name.split('/');
        parts.next() == Some("Payload")
            && parts.next().is_some_and(|part| part.ends_with(".app"))
            && matches!(parts.next(), Some("PlugIns" | "Extensions"))
            && parts.next().is_some_and(|part| part.ends_with(".appex"))
    });
    Ok(found)
}

fn profile_expiration(bytes: &[u8]) -> anyhow::Result<i64> {
    let profile = apple_codesign_quick::ProvisioningProfile::parse(bytes)
        .map_err(|error| anyhow::anyhow!("Invalid signed provisioning profile: {error}"))?;
    let expiration = profile.plist().get("ExpirationDate")
        .and_then(plist::Value::as_date)
        .ok_or_else(|| anyhow::anyhow!("The signed provisioning profile has no expiration date"))?;
    ensure_profile_validity(expiration)
}


#[cfg(test)]
mod usb_verification {
    use super::*;

    #[test]
    fn troubleshooting_distinguishes_the_install_quota_from_other_verification_failures() {
        let error = |detail: &str| idevice::IdeviceError::ApplicationVerificationFailed(detail.into());
        assert!(installation_error(error("The maximum number of installed apps has been reached"), true)
            .to_string().starts_with(INSTALL_LIMIT));
        assert!(installation_error(error("Invalid provisioning profile"), true)
            .to_string().starts_with("[main-profile-verification]"));
        assert!(!installation_error(error("Invalid provisioning profile"), false).to_string().starts_with('['));
    }

    #[test]
    fn apple_quota_and_sign_in_have_independent_actions() {
        use rootcause::prelude::*;
        assert!(signing_error(report!("Not enough available app IDs. 2 required, 1 available.")).to_string().starts_with(APP_ID_LIMIT));
        assert!(signing_error(report!("Developer request failed: 401 Unauthorized")).to_string().starts_with(APPLE_ACCOUNT));
        assert!(signing_error(report!("Failed to get anisette headers")).to_string().starts_with(APPLE_CONNECTION));
        assert!(!signing_error(report!("TCP connection refused (port 7460)")).to_string().starts_with('['));
    }

    #[tokio::test]
    #[ignore = "requires a trusted iPhone connected via USB and its UDID"]
    async fn trusted_usb_can_read_apps_staging_and_profiles() {
        let udid = std::env::var("TAILSCALERELAY_TEST_UDID").expect("Set TAILSCALERELAY_TEST_UDID to a registered iPhone");
        let device = DeviceRow {
            id: "test-device".into(), name: "iPhone".into(), udid,
            // Deliberately no usable network pairing: any successful call must use USB.
            ip: "127.0.0.1".into(), port: 0, pairing_blob: vec![], last_seen: None,
            discovery: "ip".into(), mdns_ip: None, mdns_seen_at: None,
        };
        let crypto = Crypto::new([0; 32]);
        let mut connection = DeviceConnection::open(&device, &crypto).await.unwrap();
        assert!(matches!(connection, DeviceConnection::Usb(_)));
        let ids = list_installed_bundle_ids(&device, &crypto).await.unwrap();
        assert!(!ids.is_empty(), "InstallationProxy returned no installed apps");
        let _ = connection.afc().await.unwrap().list_dir("/").await.unwrap();
        let profiles = connection.misagent().await.unwrap().copy_all().await.unwrap();
        println!("USB only: read {} installed apps and {} profiles; AFC responded", ids.len(), profiles.len());
    }
}
