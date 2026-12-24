use apple_codesign_quick::ProvisioningProfile;
use hex::ToHex;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_RSA_SHA256};
use rootcause::{option_ext::OptionExt, prelude::*};
use rsa::{
    RsaPrivateKey,
    pkcs1::EncodeRsaPublicKey,
    pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding},
};

use sha1::Sha1;
use sha2::{Digest, Sha256};
use tracing::error;
use x509_cert::{
    Certificate,
    der::{Decode, Encode},
};

use crate::{
    SideloadError,
    dev::{
        certificates::{CertificatesApi, DevelopmentCertificate},
        developer_session::DeveloperSession,
        teams::DeveloperTeam,
    },
    sideload::builder::MaxCertsBehavior,
    util::{callbacks::MaxCertsCallback, storage::SideloadingStorage},
};

pub const APPLE_ROOT: &[u8] = include_bytes!("../assets/apple_root.cer");
pub const APPLE_WWDR_G3_CERTIFICATE_DER: &[u8] = include_bytes!("../assets/AppleWWDRCAG3.cer");

#[derive(Debug)]
pub struct DevelopmentCertificateLimit;

impl std::fmt::Display for DevelopmentCertificateLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Apple rejected the development certificate request (7460).")
    }
}

pub struct CertificateIdentity {
    pub active_serials: Vec<String>,
    pub machine_id: String,
    pub machine_name: String,
    pub private_key: RsaPrivateKey,
    pub certificate: Certificate,
}

impl CertificateIdentity {
    // This implementation was mostly borrowed from Impactor (https://github.com/khcrysalis/Impactor/blob/main/crates/plume_core/src/utils/certificate.rs)
    /// Exports the certificate and private key as a PKCS#12 archive
    /// If you plan to import into SideStore/AltStore, use the machine id as the password
    pub async fn as_p12(&self, password: &str) -> Result<Vec<u8>, Report> {
        let cert_der = self.certificate.to_der()?;
        let cert_der_len = cert_der.len();
        let key_der = self.private_key.to_pkcs8_der()?.as_bytes().to_vec();
        let key_der_len = key_der.len();

        let cert = p12_keystore::Certificate::from_der(&cert_der)
            .map_err(|e| report!("Failed to parse certificate: {:?}", e))?;
        let cert_subject = cert.subject().to_string();
        let cert_issuer = cert.issuer().to_string();

        let local_key_id = {
            let mut hasher = Sha1::new();
            hasher.update(&key_der);
            let hash = hasher.finalize();
            hash[..8].to_vec()
        };

        let key_chain = p12_keystore::PrivateKeyChain::new(
            local_key_id,
            p12_keystore::PrivateKey::from_der(&key_der)?,
            vec![cert],
        );

        let mut keystore = p12_keystore::KeyStore::new();
        keystore.add_entry(
            "isideload",
            p12_keystore::KeyStoreEntry::PrivateKeyChain(key_chain),
        );

        let writer = keystore.writer(password);
        match writer.write() {
            Ok(p12) => Ok(p12),
            Err(e) => {
                let subject_codepoints = cert_subject
                    .chars()
                    .map(|c| format!("U+{:04X}", c as u32))
                    .collect::<Vec<_>>()
                    .join(" ");
                let has_non_bmp_subject_chars = cert_subject.chars().any(|c| (c as u32) > 0xFFFF);

                error!(
                    cert_subject = %cert_subject,
                    cert_issuer = %cert_issuer,
                    cert_subject_codepoints = %subject_codepoints,
                    has_non_bmp_subject_chars,
                    cert_der_len,
                    key_der_len,
                    password_char_len = password.chars().count(),
                    "Failed to write PKCS#12 archive"
                );

                let err = format!("Failed to write PKCS#12 archive: {:?}", e);
                Err(e).context(err)?
            }
        }
    }

    pub fn get_serial_number(&self) -> String {
        let serial: String = self
            .certificate
            .tbs_certificate
            .serial_number
            .as_bytes()
            .encode_hex::<String>();
        serial.trim_start_matches('0').to_string().to_uppercase()
    }

    pub async fn retrieve<C: MaxCertsCallback>(
        machine_name: &str,
        apple_email: &str,
        developer_session: &mut DeveloperSession,
        team: &DeveloperTeam,
        storage: &dyn SideloadingStorage,
        _max_certs_behavior: &MaxCertsBehavior<C>,
    ) -> Result<Self, Report> {
        let certificates = developer_session.list_ios_certs(team).await?;
        if let Some(mut identity) = Self::reuse(team, storage, apple_email, &certificates)? {
            identity.active_serials = Self::listed_serials(&certificates);
            identity.prepare_local_identity(team).await?;
            return Ok(identity);
        }

        let key = Self::retrieve_private_key(apple_email, storage).await?;
        let (entry, certificate, certificates) = Self::request_certificate(
            &key,
            machine_name.to_string(),
            developer_session,
            team,
        )
        .await?;
        let mut identity = Self::from_entry(&entry, certificate, key);
        identity.active_serials = Self::listed_serials(&certificates);
        identity.prepare_local_identity(team).await?;
        Ok(identity)
    }

    pub fn reuse(
        team: &DeveloperTeam,
        storage: &dyn SideloadingStorage,
        apple_email: &str,
        certificates: &[DevelopmentCertificate],
    ) -> Result<Option<Self>, Report> {
        let active = certificates.iter().filter_map(|entry| {
            let der = entry.cert_content.as_ref()?;
            let certificate = Certificate::from_der(der.as_ref()).ok()?;
            Self::matches_active_certificate(entry, &certificate).then_some((entry, certificate))
        }).collect::<Vec<_>>();

        if let Some((path, password)) = Self::local_archive(team)? {
            if let Some(archive) = Self::read_archive(&path)? {
                let (private_key, certs) = Self::decode_archive(&archive, &password)
                    .ok_or_else(|| report!("TailscaleRelay could not open its saved signing identity. Restore the encrypted .p12 or the service key."))?;
                for (entry, certificate) in &active {
                    if certs.iter().any(|der| entry.cert_content.as_ref().is_some_and(|c| c.as_ref() == der)) &&
                        Self::key_matches(&private_key, certificate)?
                    {
                        return Ok(Some(Self::from_entry(entry, certificate.clone(), private_key)));
                    }
                }
            }

            let legacy = path.with_file_name(format!("{}.p12", team.team_id));
            if let Some(archive) = Self::read_archive(&legacy)? {
                for (entry, certificate) in &active {
                    let Some(password) = entry.machine_id.as_deref() else { continue };
                    let Some((key, certs)) = Self::decode_archive(&archive, password) else { continue };
                    if certs.iter().any(|der| entry.cert_content.as_ref().is_some_and(|c| c.as_ref() == der)) &&
                        Self::key_matches(&key, certificate)?
                    {
                        return Ok(Some(Self::from_entry(entry, certificate.clone(), key)));
                    }
                }
            }
        }

        if let Some(key) = Self::stored_private_key(apple_email, storage)? {
            for (entry, certificate) in active {
                if Self::key_matches(&key, &certificate)? {
                    return Ok(Some(Self::from_entry(entry, certificate, key)));
                }
            }
        }
        Ok(None)
    }

    fn listed_serials(entries: &[DevelopmentCertificate]) -> Vec<String> {
        entries.iter().filter(|entry| !Self::explicitly_inactive(entry))
            .filter_map(|entry| entry.serial_number.as_deref())
            .map(|serial| serial.trim_start_matches('0').to_ascii_uppercase())
            .collect()
    }

    fn explicitly_inactive(entry: &DevelopmentCertificate) -> bool {
        entry.status.as_deref().is_some_and(|status| {
            matches!(status.to_ascii_lowercase().as_str(), "revoked" | "expired" | "invalid" | "suspended")
        }) || entry.expiration_date.is_some_and(|date| {
            std::time::SystemTime::from(date) <= std::time::SystemTime::now()
        })
    }

    pub fn matches_active_certificate(entry: &DevelopmentCertificate, cert: &Certificate) -> bool {
        let validity = &cert.tbs_certificate.validity;
        let now = std::time::SystemTime::now();
        let serial = cert.tbs_certificate.serial_number.as_bytes().encode_hex::<String>();
        !Self::explicitly_inactive(entry) && entry.serial_number.as_deref().is_some_and(|candidate|
            candidate.trim_start_matches('0').eq_ignore_ascii_case(serial.trim_start_matches('0'))
        ) && now >= validity.not_before.to_system_time()
          && now < validity.not_after.to_system_time()
    }

    fn from_entry(entry: &DevelopmentCertificate, certificate: Certificate, private_key: RsaPrivateKey) -> Self {
        Self {
            active_serials: Vec::new(),
            machine_id: entry.machine_id.clone().unwrap_or_default(),
            machine_name: entry.machine_name.clone().unwrap_or_default(),
            certificate,
            private_key,
        }
    }

    fn local_archive(team: &DeveloperTeam) -> Result<Option<(std::path::PathBuf, String)>, Report> {
        let Some(directory) = std::env::var_os("TAILSCALERELAY_ALTSERVER_CERTIFICATES_DIR") else {
            return Ok(None);
        };
        if team.team_id.is_empty() || !team.team_id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(report!("Invalid team identifier for the local signing identity"));
        }
        let secret = if let Some(path) = std::env::var_os("JAS_SECRET_KEY_FILE") { std::fs::read_to_string(path).ok() } else { std::env::var("JAS_SECRET_KEY").ok() }
            .ok_or_else(|| report!("TailscaleRelay service key is missing. Its signing identity cannot be opened."))?;
        let password = hex::encode(Sha256::digest(format!("TailscaleRelay PKCS12/{}:{secret}", team.team_id)));
        let path = std::path::PathBuf::from(directory).join(format!("{}-tailscalerelay.p12", team.team_id));
        Ok(Some((path, password)))
    }

    fn read_archive(path: &std::path::Path) -> Result<Option<Vec<u8>>, Report> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(report!("Could not read the encrypted signing identity: {error}")),
        }
    }

    fn decode_archive(archive: &[u8], password: &str) -> Option<(RsaPrivateKey, Vec<Vec<u8>>)> {
        let store = p12_keystore::KeyStore::from_pkcs12(
            archive, password, p12_keystore::Pkcs12ImportPolicy::Strict,
        ).ok()?;
        let (_, chain) = store.private_key_chain()?;
        let key = RsaPrivateKey::from_pkcs8_der(chain.key().as_der()).ok()?;
        Some((key, chain.certs().iter().map(|cert| cert.as_der().to_vec()).collect()))
    }

    fn key_matches(key: &RsaPrivateKey, cert: &Certificate) -> Result<bool, Report> {
        let public_key = key.to_public_key().to_pkcs1_der()?;
        Ok(cert.tbs_certificate.subject_public_key_info.subject_public_key.as_bytes() == Some(public_key.as_bytes()))
    }

    pub async fn prepare_local_identity(&self, team: &DeveloperTeam) -> Result<(), Report> {
        let Some((path, password)) = Self::local_archive(team)? else { return Ok(()) };
        let der = self.certificate.to_der()?;
        let saved = Self::read_archive(&path)?;
        let same = saved.as_ref().and_then(|bytes| Self::decode_archive(bytes, &password))
            .is_some_and(|(key, certs)| certs.contains(&der) && key == self.private_key);
        let _archive = if same {
            saved.ok_or_report()?
        } else {
            let bytes = self.as_p12(&password).await?;
            let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            let result = (|| -> std::io::Result<()> {
                use std::io::Write;
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&temp)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
                std::fs::rename(&temp, &path)?;
                #[cfg(unix)]
                std::fs::File::open(path.parent().expect("identity directory"))?.sync_all()?;
                Ok(())
            })();
            if let Err(error) = result {
                let _ = std::fs::remove_file(&temp);
                return Err(report!("Could not save the signing identity: {error}"));
            }
            bytes
        };

        #[cfg(target_os = "macos")]
        Self::verify_keychain_identity(&path, &password, &archive, &der)?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn verify_keychain_identity(path: &std::path::Path, password: &str, archive: &[u8], cert: &[u8]) -> Result<(), Report> {
        use security_framework::{
            import_export::Pkcs12ImportOptions,
            os::macos::keychain::{CreateOptions, SecKeychain},
        };
        let keychain_path = path.with_extension("keychain-db");
        let keychain_password = hex::encode(Sha256::digest(format!("TailscaleRelay Keychain:{password}")));
        let fingerprint = hex::encode_upper(Sha1::digest(cert));
        let _interaction = SecKeychain::disable_user_interaction()?;
        let mut keychain = if keychain_path.exists() {
            SecKeychain::open(&keychain_path)
        } else {
            CreateOptions::new().password(&keychain_password).create(&keychain_path)
        }.map_err(|e| report!("Could not open the TailscaleRelay signing keychain: {e}"))?;
        keychain.unlock(Some(&keychain_password))
            .map_err(|e| report!("Could not unlock the TailscaleRelay signing keychain: {e}"))?;

        let find_identity = || -> Result<bool, Report> {
            let output = std::process::Command::new("/usr/bin/security")
                .args(["find-identity", "-p", "codesigning"])
                .arg(&keychain_path)
                .output()
                .map_err(|e| report!("Could not verify the TailscaleRelay signing keychain: {e}"))?;
            Ok(output.status.success() && String::from_utf8_lossy(&output.stdout)
                .split_whitespace().any(|word| word == fingerprint))
        };

        if !find_identity()? {
            Pkcs12ImportOptions::new().passphrase(password).keychain(keychain)
                .import(archive)
                .map_err(|e| report!("Could not import the certificate and private key into the TailscaleRelay keychain: {e}"))?;
        }
        if !find_identity()? {
            return Err(report!("The Apple development certificate or its private key is missing from the TailscaleRelay signing keychain."));
        }
        Ok(())
    }

    pub fn profile_to_certificate_chain(
        &self,
        profile: &ProvisioningProfile,
    ) -> Result<Vec<Certificate>, Report> {
        let mut certificate_chain_der = Vec::with_capacity(profile.certificate_chain_der().len());

        certificate_chain_der.extend(profile.certificate_chain_der().iter().cloned());

        let mut certificate_candidates = Vec::new();

        for certificate_der in certificate_chain_der {
            let certificate = Certificate::from_der(certificate_der.as_ref())
                .context(format!("failed to decode chain certificate"))?;
            if !certificate_candidates.contains(&certificate) {
                certificate_candidates.push(certificate);
            }
        }

        for (name, certificate_der) in [
            ("Apple WWDR G3", APPLE_WWDR_G3_CERTIFICATE_DER),
            ("Apple Root CA", APPLE_ROOT),
        ] {
            let certificate = Certificate::from_der(certificate_der)
                .context(format!("failed to decode bundled {name} certificate"))?;
            if !certificate_candidates.contains(&certificate) {
                certificate_candidates.push(certificate);
            }
        }

        let certificate_chain = self.certificate_chain_for_signer(&certificate_candidates)?;
        Ok(certificate_chain)
    }

    fn certificate_chain_for_signer(
        &self,
        certificate_candidates: &[Certificate],
    ) -> Result<Vec<Certificate>, Report> {
        if self.certificate.tbs_certificate.subject == self.certificate.tbs_certificate.issuer {
            return Ok(Vec::new());
        }

        let mut issuer = self.certificate.tbs_certificate.issuer.clone();
        let mut certificate_chain = Vec::new();

        loop {
            let certificate = certificate_candidates
                .iter()
                .find(|candidate| candidate.tbs_certificate.subject == issuer)
                .ok_or_else(|| {
                    report!(
                        "missing issuer certificate {issuer} for the code-signing certificate chain"
                    )
                })?
                .clone();

            if certificate_chain.contains(&certificate) {
                bail!("certificate chain contains a cycle");
            }

            let is_root = certificate.tbs_certificate.subject == certificate.tbs_certificate.issuer;
            issuer = certificate.tbs_certificate.issuer.clone();
            certificate_chain.push(certificate);

            if is_root {
                return Ok(certificate_chain);
            }
        }
    }

    fn private_key_name(apple_email: &str) -> String {
        format!("{}/key", hex::encode(Sha256::digest(apple_email.as_bytes())))
    }

    fn stored_private_key(apple_email: &str, storage: &dyn SideloadingStorage) -> Result<Option<RsaPrivateKey>, Report> {
        let value = storage.retrieve_data(&Self::private_key_name(apple_email))?;
        value.map(|key| Ok(RsaPrivateKey::from_pkcs8_der(&key)?)).transpose()
    }

    async fn retrieve_private_key(
        apple_email: &str,
        storage: &dyn SideloadingStorage,
    ) -> Result<RsaPrivateKey, Report> {
        let key = match Self::stored_private_key(apple_email, storage)? {
            Some(key) => key,
            None => RsaPrivateKey::new(&mut rand::thread_rng(), 2048)?,
        };
        // Save the key before submitting a CSR, even if Apple's response is lost.
        storage.store_data(&Self::private_key_name(apple_email), key.to_pkcs8_der()?.as_bytes())?;
        Ok(key)
    }

    async fn request_certificate(
        private_key: &RsaPrivateKey,
        machine_name: String,
        developer_session: &mut DeveloperSession,
        team: &DeveloperTeam,
    ) -> Result<(DevelopmentCertificate, Certificate, Vec<DevelopmentCertificate>), Report> {
        let csr = Self::build_csr(private_key).context("Failed to generate CSR")?;
        let request = developer_session.submit_development_csr(team, csr, machine_name, None).await
            .map_err(|error| {
                let quota = error.iter_reports().any(|node| matches!(
                    node.downcast_current_context::<SideloadError>(),
                    Some(SideloadError::DeveloperError(7460, _))
                ));
                if quota { error.context(DevelopmentCertificateLimit).into_dynamic() } else { error }
            })?;
        let certificates = developer_session.list_ios_certs(team).await?;
        let entry = certificates.iter()
            .find(|entry| entry.certificate_id.as_ref() == Some(&request.cert_request_id))
            .ok_or_else(|| report!("Apple issued a certificate but did not return it in its list. The private key is saved."))?;
        let der = entry.cert_content.as_ref().ok_or_report()?;
        let certificate = Certificate::from_der(der.as_ref())?;
        if !Self::matches_active_certificate(&entry, &certificate) ||
            !Self::key_matches(private_key, &certificate)? {
            return Err(report!("Apple returned a development certificate that does not match the saved private key."));
        }
        Ok((entry.clone(), certificate, certificates))
    }

    fn build_csr(private_key: &RsaPrivateKey) -> Result<String, Report> {
        let mut params = CertificateParams::new(vec![])?;
        let mut dn = DistinguishedName::new();

        dn.push(DnType::CountryName, "US");
        dn.push(DnType::StateOrProvinceName, "STATE");
        dn.push(DnType::LocalityName, "LOCAL");
        dn.push(DnType::OrganizationName, "ORGNIZATION");
        dn.push(DnType::CommonName, "CN");
        params.distinguished_name = dn;

        let subject_key = KeyPair::from_pkcs8_pem_and_sign_algo(
            &private_key.to_pkcs8_pem(LineEnding::LF)?,
            &PKCS_RSA_SHA256,
        )?;

        Ok(params.serialize_request(&subject_key)?.pem()?)
    }
}
