pub mod components;
pub mod pages;

use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::{
    components::{Route, Router, Routes, A},
    path, StaticSegment,
};

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <AutoReload options=options.clone() />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    view! {
        <Stylesheet id="leptos" href="/pkg/jas.css" />
        <Title text="JAS - Jackson's App Sensei" />

        <Router>
            <nav class="nav">
                <span class="nav-brand">"JAS"</span>
                <A href="/" attr:class="nav-link">
                    "Dashboard"
                </A>
                <A href="/devices" attr:class="nav-link">
                    "Devices"
                </A>
                <A href="/accounts" attr:class="nav-link">
                    "Accounts"
                </A>
                <A href="/queue" attr:class="nav-link">
                    "Queue"
                </A>
                <A href="/settings" attr:class="nav-link">
                    "Settings"
                </A>
            </nav>
            <main class="main-content">
                <Routes fallback=|| view! { <p class="error">"Page not found."</p> }>
                    <Route path=StaticSegment("") view=pages::dashboard::Dashboard />
                    <Route path=StaticSegment("devices") view=pages::devices::Devices />
                    <Route path=path!("/devices/:id") view=pages::device_detail::DeviceDetail />
                    <Route path=StaticSegment("accounts") view=pages::accounts::Accounts />
                    <Route path=StaticSegment("queue") view=pages::queue::Queue />
                    <Route path=StaticSegment("settings") view=pages::settings::Settings />
                </Routes>
            </main>
            <footer class="footer">"On to eternal perfection"</footer>
        </Router>
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub udid: String,
    pub ip: String,
    pub port: i64,
    pub last_seen: Option<i64>,
    pub discovery: String,
    pub mdns_ip: Option<String>,
    pub mdns_seen_at: Option<i64>,
}

/// Per-device summary used by the Dashboard
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceSummary {
    pub device: DeviceInfo,
    pub app_count: usize,
    pub expiring_soon_count: usize,
    pub expired_count: usize,
    pub next_expires_at: Option<i64>,
    pub expiring_soon_threshold_secs: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AccountInfo {
    pub id: String,
    pub apple_id: String,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LcCertExport {
    pub p12_b64: String,
    pub serial: String,
    pub password: String,
}

/// A trusted phone number Apple offers as an SMS destination.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrustedNumberInfo {
    pub id: u32,
    /// Masked number as Apple formats it, e.g. "+1 (•••) •••-••89".
    pub number: String,
    pub last_two_digits: String,
}

/// What Apple is currently asking the user for during two-factor auth.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TwoFactorPrompt {
    #[serde(default)]
    pub last_error: Option<String>,
    /// The last method failed and Apple won't say which one to use; the user
    /// has to pick a different one rather than enter a code.
    pub unknown: bool,
    /// True when the pending code was sent by SMS rather than to trusted devices.
    pub sms: bool,
    pub numbers: Vec<TrustedNumberInfo>,
    /// Which number the pending SMS went to, when `sms` is set.
    pub selected_number_id: Option<u32>,
}

/// The user's answer to a [`TwoFactorPrompt`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TwoFactorAction {
    SubmitCode(String),
    /// Text a fresh code to the trusted number with this id.
    SendSms(u32),
    /// Push a fresh code to the account's trusted devices.
    SendToDevices,
    /// Re-send using whichever method is already in flight.
    ResendCode,
    Abort,
}

/// Where a login attempt currently stands.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LoginStep {
    /// Still talking to Apple; poll again.
    Pending,
    /// Blocked on the user, who should be shown `prompt`.
    TwoFactor { prompt: TwoFactorPrompt },
    /// Logged in and the account has been saved.
    Complete,
}

#[cfg(feature = "ssr")]
impl From<isideload::auth::apple_account::TwoFactorCallbackParams> for TwoFactorPrompt {
    fn from(p: isideload::auth::apple_account::TwoFactorCallbackParams) -> Self {
        Self {
            last_error: p.last_error,
            unknown: p.unknown,
            sms: p.sms,
            numbers: p
                .numbers
                .into_iter()
                .map(|n| TrustedNumberInfo {
                    id: n.id,
                    number: n.number_with_dial_code,
                    last_two_digits: n.last_two_digits,
                })
                .collect(),
            selected_number_id: p.selected_number_id,
        }
    }
}

#[cfg(all(test, feature = "ssr"))]
mod two_factor_prompt_tests {
    use super::TwoFactorPrompt;
    use isideload::auth::apple_account::{TrustedNumber, TwoFactorCallbackParams};

    #[test]
    fn sms_verification_keeps_apples_error_and_selected_number() {
        let prompt = TwoFactorPrompt::from(TwoFactorCallbackParams {
            last_error: Some("The code was incorrect.".into()),
            unknown: false,
            sms: true,
            numbers: vec![TrustedNumber {
                id: 7,
                number_with_dial_code: "+1 (•••) •••-••89".into(),
                last_two_digits: "89".into(),
                push_mode: "sms".into(),
            }],
            selected_number_id: Some(7),
        });
        let value = serde_json::to_value(prompt).unwrap();
        assert_eq!(value["last_error"], "The code was incorrect.");
        assert_eq!(value["selected_number_id"], 7);
        assert_eq!(value["sms"], true);
        assert_eq!(value["unknown"], false);
    }

    #[test]
    fn prompts_from_older_engines_remain_readable() {
        let prompt: TwoFactorPrompt = serde_json::from_value(serde_json::json!({
            "unknown": false, "sms": true, "numbers": [], "selected_number_id": 7
        })).unwrap();
        assert!(prompt.last_error.is_none());
        assert_eq!(prompt.selected_number_id, Some(7));
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppIdEntry {
    pub name: String,
    pub identifier: String,
    /// Unix timestamp (seconds) the App ID's certificate expires at.
    pub expiration_date: Option<i64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppIdsResult {
    pub entries: Vec<AppIdEntry>,
    pub max_quantity: Option<u64>,
    pub available_quantity: Option<i64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppInfo {
    pub id: String,
    pub device_id: String,
    pub bundle_id: String,
    pub display_name: String,
    pub version: Option<String>,
    pub has_ipa: bool,
    pub installed_at: Option<i64>,
    pub last_refreshed: Option<i64>,
    #[serde(default)]
    pub profile_expires_at: Option<i64>,
    pub refresh_enabled: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobInfo {
    pub id: String,
    pub app_id: String,
    pub kind: String,
    pub status: String,
    pub error: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub progress: i64,
    pub stage: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QueueEntry {
    pub id: String,
    pub app_id: String,
    pub app_name: String,
    pub device_id: String,
    pub device_name: String,
    pub kind: String,
    pub status: String,
    pub error: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub progress: i64,
    pub stage: Option<String>,
}

#[server(endpoint = "/list_devices11318273670462819093")]
pub async fn list_devices() -> Result<Vec<DeviceInfo>, ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let rows = db::list_devices(&state.db)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    Ok(rows
        .into_iter()
        .map(|r| DeviceInfo {
            id: r.id,
            name: r.name,
            udid: r.udid,
            ip: r.ip,
            port: r.port,
            last_seen: r.last_seen,
            discovery: r.discovery,
            mdns_ip: r.mdns_ip,
            mdns_seen_at: r.mdns_seen_at,
        })
        .collect())
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/apple_tv_devices11318273670462819093")]
pub async fn apple_tv_devices(udid: Option<String>) -> Result<serde_json::Value, ServerFnError> {
    let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
    if headers.get("X-SideRelay-Device").and_then(|value| value.to_str().ok()) != Some("1") {
        return Err(ServerFnError::new("Manage Apple TV in SideRelay."));
    }
    use crate::server::{tvos, state::AppState};
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    if let Some(udid) = udid {
        tvos::register(&state, &udid).await.map_err(|error| ServerFnError::new(error.to_string()))?;
        return Ok(serde_json::Value::Null);
    }
    let devices = tvos::discover().await.map_err(|error| ServerFnError::new(error.to_string()))?;
    Ok(serde_json::to_value(devices).map_err(|error| ServerFnError::new(error.to_string()))?)
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/ios_device_versions11318273670462819093")]
pub async fn ios_device_versions() -> Result<std::collections::BTreeMap<String, String>, ServerFnError> {
    use crate::server::{db, sideload, state::AppState};
    use std::{sync::Arc, time::Duration};
    use tokio::{sync::Semaphore, task::JoinSet, time::{Instant, timeout_at}};

    let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
    if headers.get("X-SideRelay-Device").and_then(|value| value.to_str().ok()) != Some("1") {
        return Err(ServerFnError::new("Open Devices in SideRelay."));
    }
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let devices = db::list_devices(&state.db).await.map_err(|error| ServerFnError::new(error.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let slots = Arc::new(Semaphore::new(6));
    let mut pending = JoinSet::new();
    for device in devices.into_iter().filter(|device| !device.is_tvos()) {
        let crypto = state.crypto.clone();
        let slots = slots.clone();
        pending.spawn(async move {
            let _slot = slots.acquire().await.ok()?;
            let version = sideload::product_version(&device, &crypto).await.ok()?;
            Some((device.id, version))
        });
    }
    let mut versions = std::collections::BTreeMap::new();
    while let Ok(Some(result)) = timeout_at(deadline, pending.join_next()).await {
        if let Ok(Some((id, version))) = result {
            versions.insert(id, version);
        }
    }
    Ok(versions)
}

#[server(endpoint = "/dashboard_summary11318273670462819093")]
pub async fn dashboard_summary() -> Result<Vec<DeviceSummary>, ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let devices = db::list_devices(&state.db)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    const CERT_LIFETIME_SECS: i64 = 7 * 86400;
    let window_secs = state.config.scheduler.refresh_window_days * 86400;
    let now = chrono::Utc::now().timestamp();

    let mut out = Vec::with_capacity(devices.len());
    for d in devices {
        let expiries: Vec<i64> = sqlx::query_scalar(
            "SELECT COALESCE(profile_expires_at, max(COALESCE(last_refreshed, installed_at), installed_at) + ?)
             FROM apps WHERE device_id = ? AND installed_at IS NOT NULL"
        ).bind(CERT_LIFETIME_SECS).bind(&d.id).fetch_all(&state.db)
            .await
            .map_err(|e| ServerFnError::new(e.to_string()))?;

        let app_count = expiries.len();
        let mut expiring_soon = 0usize;
        let mut expired = 0usize;
        let mut next_expires_at: Option<i64> = None;

        for expires_at in expiries {
            let remaining = expires_at - now;

            if remaining <= 0 {
                expired += 1;
            } else {
                if remaining <= window_secs {
                    expiring_soon += 1;
                }
                next_expires_at = Some(match next_expires_at {
                    Some(prev) => prev.min(expires_at),
                    None => expires_at,
                });
            }
        }

        out.push(DeviceSummary {
            device: DeviceInfo {
                id: d.id,
                name: d.name,
                udid: d.udid,
                ip: d.ip,
                port: d.port,
                last_seen: d.last_seen,
                discovery: d.discovery,
                mdns_ip: d.mdns_ip,
                mdns_seen_at: d.mdns_seen_at,
            },
            app_count,
            expiring_soon_count: expiring_soon,
            expired_count: expired,
            next_expires_at,
            expiring_soon_threshold_secs: window_secs,
        });
    }

    Ok(out)
}

#[server(endpoint = "/register_device11318273670462819093")]
pub async fn register_device(
    ip: String,
    pairing_blob_b64: String,
) -> Result<String, ServerFnError> {
    use crate::server::{db, sideload, state::AppState};
    use base64::Engine;
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let pairing_bytes = base64::engine::general_purpose::STANDARD
        .decode(&pairing_blob_b64)
        .map_err(|e| ServerFnError::new(format!("Invalid base64: {e}")))?;

    // Connect to the device, verify the pairing file, and auto-fetch its identity.
    let (udid, name) = sideload::fetch_device_identity(&ip, &pairing_bytes)
        .await
        .map_err(|e| ServerFnError::new(format!("Device connection failed: {e}")))?;

    let encrypted = state.crypto.encrypt(&pairing_bytes);

    let id = uuid::Uuid::new_v4().to_string();
    db::insert_device(
        &state.db, &id, &name, &udid, &ip, 49152, &encrypted, "static",
    )
    .await
    .map_err(|e| ServerFnError::new(e.to_string()))?;

    Ok(id)
}

#[server(endpoint = "/delete_device11318273670462819093")]
pub async fn delete_device(id: String) -> Result<(), ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    db::delete_device(&state.db, &id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))
}

#[server(endpoint = "/list_accounts11318273670462819093")]
pub async fn list_accounts() -> Result<Vec<AccountInfo>, ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let rows = db::list_accounts(&state.db, &state.crypto)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    Ok(rows
        .into_iter()
        .map(|r| AccountInfo {
            id: r.id,
            apple_id: r.apple_id,
            team_id: r.team_id,
            team_name: r.team_name,
        })
        .collect())
}

/// Begin an Apple ID login. Returns (session_key, needs_2fa).
#[server(endpoint = "/begin_login11318273670462819093")]
pub async fn begin_login(
    apple_id: String,
    password: String,
) -> Result<(String, LoginStep), ServerFnError> {
    use crate::server::sideload;
    use crate::server::state::{AppState, LoginData, PendingLogin};
    use isideload::{
        auth::apple_account::{AppleAccount, TwoFactorCallbackParams, TwoFactorCallbackResponse},
        dev::{developer_session::DeveloperSession, teams::TeamsApi},
    };
    use leptos::prelude::use_context;
    use std::sync::Arc;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let session_key = uuid::Uuid::new_v4().to_string();

    // Carries the user's chosen action to the login thread blocked in the 2FA callback.
    let (action_tx, action_rx) = std::sync::mpsc::sync_channel::<TwoFactorAction>(1);
    let result_cell: Arc<tokio::sync::Mutex<Option<Result<LoginData, String>>>> =
        Arc::new(tokio::sync::Mutex::new(None));

    let pending = Arc::new(PendingLogin {
        action_sender: action_tx,
        prompt: std::sync::Mutex::new(None),
        result: result_cell.clone(),
        finalized: std::sync::atomic::AtomicBool::new(false),
    });

    {
        let mut logins = state.pending_logins.lock().await;
        // Drop sessions that already reached a result but were never collected
        // (the user closed the tab mid-2FA), so the map can't grow without bound.
        logins.retain(|_, p| p.result.try_lock().map(|r| r.is_none()).unwrap_or(true));
        logins.insert(session_key.clone(), pending.clone());
    }

    let apple_id_clone = apple_id.clone();
    let password = zeroize::Zeroizing::new(password);
    let state_clone = state.clone();
    let result_clone = result_cell.clone();
    let pending_clone = pending.clone();

    // Spawn a thread with its own runtime so the sync 2FA callback doesn't block tokio threads.
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");

        // Catch panics so the UI gets an error instead of polling forever.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rt.block_on(async move {
                let anisette_url = state_clone.anisette_url.read().await.clone();
                let provider = sideload::build_anisette_provider(
                    &state_clone.db,
                    &apple_id_clone,
                    &anisette_url,
                    &state_clone.crypto,
                )
                .await
                .map_err(|e| format!("Anisette init: {e}"))?;

                let anisette_generator = isideload::anisette::AnisetteDataGenerator::new(Arc::new(
                    tokio::sync::RwLock::new(provider),
                ));

                let mut account =
                    AppleAccount::new(&apple_id_clone, anisette_generator, false, None, None)
                        .await
                        .map_err(|e| format!("Account init: {e}"))?;

                // The callback is re-entered for every 2FA round trip (wrong code, a
                // resend, switching methods), so the receiver lives behind a mutex to
                // satisfy the `Sync` bound on the callback type.
                let action_rx = Arc::new(std::sync::Mutex::new(action_rx));

                let login = account
                    .login(&password, move |params: TwoFactorCallbackParams| {
                        let action_rx = action_rx.clone();
                        let pending_clone = pending_clone.clone();
                        async move {
                            // Publish what Apple wants so the UI can render the right options.
                            *pending_clone.prompt.lock().unwrap() =
                                Some(TwoFactorPrompt::from(params));

                            // Block until the web UI answers (5-minute timeout). This runs on
                            // the dedicated login thread's runtime, so blocking here is fine.
                            let action = action_rx.lock().ok().and_then(|rx| {
                                rx.recv_timeout(std::time::Duration::from_secs(300)).ok()
                            });

                            Ok(match action {
                                Some(TwoFactorAction::SubmitCode(code)) => {
                                    TwoFactorCallbackResponse::SubmitCode(code)
                                }
                                Some(TwoFactorAction::SendSms(id)) => {
                                    TwoFactorCallbackResponse::SendSms(id)
                                }
                                Some(TwoFactorAction::SendToDevices) => {
                                    TwoFactorCallbackResponse::SendToDevices
                                }
                                Some(TwoFactorAction::ResendCode) => {
                                    TwoFactorCallbackResponse::ResendCode
                                }
                                // Explicit cancel, or the user walked away.
                                Some(TwoFactorAction::Abort) | None => {
                                    TwoFactorCallbackResponse::Abort
                                }
                            })
                        }
                    })
                    .await;
                drop(password);
                login.map_err(|e| format!("Login failed: {e}"))?;

                // Serialize session.
                let spd = account
                    .spd
                    .clone()
                    .ok_or_else(|| "No session after login".to_string())?;
                let mut spd_bytes = Vec::new();
                plist::to_writer_xml(&mut spd_bytes, &spd)
                    .map_err(|e| format!("Serialize SPD: {e}"))?;

                let xcode_token =
                    sideload::cache_xcode_token_from_account(&state_clone.db, &mut account, &state_clone.crypto)
                        .await
                        .map_err(|e| format!("Cache xcode token: {e}"))?;
                let adsid =
                    sideload::adsid_from_spd(&spd).map_err(|e| format!("Read adsid: {e}"))?;

                // Build developer session directly from the freshly-minted token.
                let mut dev_session = DeveloperSession::new(
                    xcode_token,
                    adsid,
                    account.grandslam_client.clone(),
                    account.anisette_generator.clone(),
                );

                let teams = dev_session
                    .list_teams()
                    .await
                    .map_err(|e| format!("ListTeams: {e}"))?;
                let first_team = teams.into_iter().next();

                Ok(LoginData {
                    apple_id: apple_id_clone,
                    session_plist: spd_bytes,
                    team_id: first_team.as_ref().map(|t| t.team_id.clone()),
                    team_name: first_team.as_ref().and_then(|t| t.name.clone()),
                })
            })
        }));
        let outcome: Result<LoginData, String> = outcome.unwrap_or_else(|panic| {
            let msg = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            Err(format!("Login crashed: {msg}"))
        });

        // Write result back. The session stays in the pending map until a caller
        // observes this result, otherwise a successful login could be dropped.
        rt.block_on(async {
            *result_clone.lock().await = Some(outcome);
        });
    });

    // Wait to see if it resolves without 2FA, or asks for a code.
    let step = await_login_step(&state, &session_key, &pending).await?;
    Ok((session_key, step))
}

/// Polls a login for its next step, returning [`LoginStep::Pending`] if it is
/// still working after `WAIT`. Finalizes (and cleans up) a login that finished.
#[cfg(feature = "ssr")]
async fn await_login_step(
    state: &crate::server::state::AppState,
    session_key: &str,
    pending: &std::sync::Arc<crate::server::state::PendingLogin>,
) -> Result<LoginStep, ServerFnError> {
    use std::sync::atomic::Ordering;

    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);
    const TICK: std::time::Duration = std::time::Duration::from_millis(150);

    let deadline = std::time::Instant::now() + WAIT;

    loop {
        let outcome = pending.result.lock().await.clone();
        if let Some(outcome) = outcome {
            state.pending_logins.lock().await.remove(session_key);
            let data = outcome.map_err(ServerFnError::new)?;
            // Guard against two in-flight pollers both inserting the account.
            if !pending.finalized.swap(true, Ordering::SeqCst) {
                finalize_login(state, &data).await?;
            }
            return Ok(LoginStep::Complete);
        }

        let prompt = pending.prompt.lock().unwrap().clone();
        if let Some(prompt) = prompt {
            return Ok(LoginStep::TwoFactor { prompt });
        }

        if std::time::Instant::now() >= deadline {
            return Ok(LoginStep::Pending);
        }
        tokio::time::sleep(TICK).await;
    }
}

#[cfg(feature = "ssr")]
fn lookup_login(
    logins: &std::collections::HashMap<
        String,
        std::sync::Arc<crate::server::state::PendingLogin>,
    >,
    session_key: &str,
) -> Result<std::sync::Arc<crate::server::state::PendingLogin>, ServerFnError> {
    logins
        .get(session_key)
        .cloned()
        .ok_or_else(|| ServerFnError::new("Session not found or expired"))
}

#[cfg(feature = "ssr")]
async fn finalize_login(
    state: &crate::server::state::AppState,
    data: &crate::server::state::LoginData,
) -> Result<(), ServerFnError> {
    use crate::server::db;

    let encrypted = state.crypto.encrypt(&data.session_plist);
    let id = uuid::Uuid::new_v4().to_string();

    db::insert_account(
        &state.db,
        &id,
        &data.apple_id,
        &encrypted,
        data.team_id.as_deref(),
        data.team_name.as_deref(),
        &state.crypto,
    )
    .await
    .map_err(|e| ServerFnError::new(e.to_string()))
}

/// Check on a login that reported [`LoginStep::Pending`].
#[server(endpoint = "/poll_login11318273670462819093")]
pub async fn poll_login(session_key: String) -> Result<LoginStep, ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let pending = {
        let logins = state.pending_logins.lock().await;
        lookup_login(&logins, &session_key)?
    };

    await_login_step(&state, &session_key, &pending).await
}

/// Answer the outstanding [`TwoFactorPrompt`] and wait for whatever comes next.
#[server(endpoint = "/submit_two_factor11318273670462819093")]
pub async fn submit_two_factor(
    session_key: String,
    action: TwoFactorAction,
) -> Result<LoginStep, ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let pending = {
        let logins = state.pending_logins.lock().await;
        lookup_login(&logins, &session_key)?
    };

    // Taking the prompt both clears it and proves a callback is actually waiting,
    // so a double submit can't leave a stale action buffered for the next round.
    let waiting = pending.prompt.lock().unwrap().take().is_some();
    if !waiting {
        return Err(ServerFnError::new("No two-factor request is pending"));
    }

    let aborting = action == TwoFactorAction::Abort;

    pending
        .action_sender
        .send(action)
        .map_err(|_| ServerFnError::new("Login session closed"))?;

    // Nothing more to wait for: the login thread will unwind on its own.
    if aborting {
        state.pending_logins.lock().await.remove(&session_key);
        return Ok(LoginStep::Pending);
    }

    await_login_step(&state, &session_key, &pending).await
}

#[server(endpoint = "/delete_account11318273670462819093")]
pub async fn delete_account(id: String) -> Result<(), ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    db::delete_account(&state.db, &id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))
}

#[server(endpoint = "/export_livecontainer_cert11318273670462819093")]
pub async fn export_livecontainer_cert(
    account_id: String,
) -> Result<LcCertExport, ServerFnError> {
    use base64::prelude::*;
    use crate::server::{db, sideload, state::AppState};
    use crate::server::db::storage::DbStorage;
    use isideload::{
        dev::{certificates::CertificatesApi, teams::TeamsApi},
        sideload::cert_identity::CertificateIdentity,
    };
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let _signing = state.signing.lock().await;

    let row = db::list_accounts(&state.db, &state.crypto)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .into_iter()
        .find(|r| r.id == account_id)
        .ok_or_else(|| ServerFnError::new("Account not found"))?;

    let encrypted_spd = sqlx::query_scalar!(
        "SELECT session_blob FROM apple_accounts WHERE id = ?",
        account_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(|e| ServerFnError::new(e.to_string()))?
    .ok_or_else(|| ServerFnError::new("No session blob found for account"))?;

    let anisette_url = state.anisette_url.read().await.clone();
    let mut dev_session =
        sideload::get_dev_session(
            &state.db,
            &row.apple_id,
            &encrypted_spd,
            &state.crypto,
            &anisette_url,
        )
            .await
            .map_err(|e| ServerFnError::new(e.to_string()))?;

    let teams = dev_session
        .list_teams()
        .await
        .map_err(|e| ServerFnError::new(sideload::signing_error(e).to_string()))?;
    let team = teams
        .into_iter()
        .next()
        .ok_or_else(|| ServerFnError::new("No developer team found for this account"))?;

    let db_storage = DbStorage::load(state.db.clone(), &sideload::account_storage_prefix(&row.apple_id, &state.crypto), &state.crypto)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;
    let certificates = dev_session.list_ios_certs(&team).await
        .map_err(|e| ServerFnError::new(e.to_string()))?;
    let cert = CertificateIdentity::reuse(&team, &db_storage, &row.apple_id, &certificates)
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("No reusable signing identity. Install an app before exporting a certificate."))?;
    cert.prepare_local_identity(&team).await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    let p12_bytes = cert
        .as_p12(&cert.machine_id)
        .await
        .map_err(|e| ServerFnError::new(format!("Failed to export P12: {e}")))?;

    Ok(LcCertExport {
        p12_b64: BASE64_STANDARD.encode(&p12_bytes),
        serial: cert.get_serial_number(),
        password: cert.machine_id.clone(),
    })
}

#[server(endpoint = "/list_account_app_ids11318273670462819093")]
pub async fn list_account_app_ids(account_id: String) -> Result<AppIdsResult, ServerFnError> {
    use crate::server::{db, sideload, state::AppState};
    use isideload::dev::{app_ids::AppIdsApi, teams::TeamsApi};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let row = db::list_accounts(&state.db, &state.crypto)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .into_iter()
        .find(|r| r.id == account_id)
        .ok_or_else(|| ServerFnError::new("Account not found"))?;

    let encrypted_spd = sqlx::query_scalar!(
        "SELECT session_blob FROM apple_accounts WHERE id = ?",
        account_id
    )
    .fetch_optional(&state.db)
    .await
    .map_err(|e| ServerFnError::new(e.to_string()))?
    .ok_or_else(|| ServerFnError::new("No session blob found for account"))?;

    let anisette_url = state.anisette_url.read().await.clone();
    let mut dev_session =
        sideload::get_dev_session(
            &state.db,
            &row.apple_id,
            &encrypted_spd,
            &state.crypto,
            &anisette_url,
        )
            .await
            .map_err(|e| ServerFnError::new(e.to_string()))?;

    let teams = dev_session
        .list_teams()
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;
    let team = teams
        .into_iter()
        .next()
        .ok_or_else(|| ServerFnError::new("No developer team found for this account"))?;

    let resp = dev_session
        .list_app_ids(&team, None)
        .await
        .map_err(|e| ServerFnError::new(sideload::signing_error(e).to_string()))?;

    let max_quantity = resp.max_quantity;
    let available_quantity = resp.available_quantity;
    let entries = resp
        .app_ids
        .into_iter()
        .map(|a| {
            let expiration_date = a.expiration_date.map(|d| {
                let st: std::time::SystemTime = d.into();
                let dt: chrono::DateTime<chrono::Utc> = st.into();
                dt.timestamp()
            });
            AppIdEntry {
                name: a.name,
                identifier: a.identifier,
                expiration_date,
            }
        })
        .collect();

    Ok(AppIdsResult {
        entries,
        max_quantity,
        available_quantity,
    })
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/manage_app_ids11318273670462819093")]
pub async fn manage_app_ids(account_id: String, operation: String, identifiers_json: Option<String>) -> Result<serde_json::Value, ServerFnError> {
    let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
    if headers.get("X-SideRelay-App-IDs").and_then(|value| value.to_str().ok()) != Some("manage")
        || !matches!(operation.as_str(), "inspect" | "remove" | "enable" | "disable")
    {
        return Err(ServerFnError::new("Use SideRelay’s Apple Accounts to manage App IDs."));
    }
    let identifiers: Vec<String> = serde_json::from_str(identifiers_json.as_deref().unwrap_or("[]"))
        .map_err(|_| ServerFnError::new("Invalid App ID selection."))?;
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    if operation == "disable" {
        let _operation = state.signing.lock().await;
        sqlx::query("DELETE FROM app_id_cleanup WHERE account_id = ?")
            .bind(&account_id).execute(&state.db).await
            .map_err(|error| ServerFnError::new(error.to_string()))?;
        return Ok(serde_json::json!({ "automatic": false }));
    }
    let report = crate::server::app_ids::manage(&state, &account_id, &operation, &identifiers).await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    serde_json::to_value(report).map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/list_apps11318273670462819093")]
pub async fn list_apps(device_id: String) -> Result<Vec<AppInfo>, ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let rows = db::list_apps_for_device(&state.db, &device_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;
    let expiries: std::collections::HashMap<String, Option<i64>> = sqlx::query_as::<_, (String, Option<i64>)>(
        "SELECT id, profile_expires_at FROM apps WHERE device_id=?"
    ).bind(&device_id).fetch_all(&state.db).await.map_err(|e| ServerFnError::new(e.to_string()))?.into_iter().collect();

    Ok(rows
        .into_iter()
        .map(|r| AppInfo {
            profile_expires_at: expiries.get(&r.id).copied().flatten(),
            id: r.id,
            device_id: r.device_id,
            bundle_id: r.bundle_id,
            display_name: r.display_name,
            version: r.version,
            has_ipa: r.ipa_path.as_ref().is_some_and(|path| std::path::Path::new(path).is_file()),
            installed_at: r.installed_at,
            last_refreshed: r.last_refreshed,
            refresh_enabled: r.refresh_enabled,
        })
        .collect())
}

/// Connect to the device, query instproxy, and remove any confirmed-installed
/// app rows whose bundle ID is no longer present. Returns the number of rows
/// pruned.
#[server(endpoint = "/reconcile_apps11318273670462819093")]
pub async fn reconcile_apps(device_id: String) -> Result<usize, ServerFnError> {
    use crate::server::{db, sideload, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    // A snapshot taken in the middle of an install can miss the app being replaced.
    let _operation = state.signing.try_lock()
        .map_err(|_| ServerFnError::new("Wait for signing to finish, then sync again."))?;

    let device = db::get_device(&state.db, &device_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("Device not found"))?;

    let installed = sideload::list_installed_bundle_ids(&device, &state.crypto)
        .await
            .map_err(|e| ServerFnError::new(format!("Device unreachable: {e}")))?;

    if installed.is_empty() {
        return Err(ServerFnError::new("Device returned no apps"));
    }

    let rows = db::list_apps_for_device(&state.db, &device_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    let mut pruned = 0usize;
    for r in rows {
        if r.installed_at.is_some() && !installed.contains(&r.bundle_id) {
            tracing::info!(
                "Pruning {} ({}): not present on device",
                r.display_name,
                r.bundle_id
            );
            let changed = sqlx::query("DELETE FROM apps WHERE id = ? AND NOT EXISTS (
                SELECT 1 FROM jobs WHERE app_id = apps.id AND status IN ('queued', 'pending', 'running'))")
                .bind(&r.id).execute(&state.db).await.map_err(|e| ServerFnError::new(e.to_string()))?;
            pruned += changed.rows_affected() as usize;
        }
    }
    Ok(pruned)
}

#[server(endpoint = "/install_ipa11318273670462819093")]
pub async fn install_ipa(
    device_id: String,
    account_id: String,
    ipa_bytes_b64: String,
    store: bool,
    use_main_profile: Option<bool>,
) -> Result<String, ServerFnError> {
    use crate::server::{library, sideload, state::AppState};
    use base64::Engine;
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let (info, bytes) = tokio::task::spawn_blocking(move || {
        let bytes = base64::engine::general_purpose::STANDARD.decode(ipa_bytes_b64)?;
        let info = sideload::read_ipa_info(&bytes)?;
        Ok::<_, anyhow::Error>((info, bytes))
    }).await.map_err(|error| ServerFnError::new(error.to_string()))?
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    let path = if store {
        library::archive(&state, &bytes, info.clone(), None).await.map(|(_, path)| path)
    } else {
        library::temporary_archive(&state, &bytes).await
    }.map_err(|error| ServerFnError::new(error.to_string()))?;
    let result = library::queue_install_with_options(&state, &device_id, &account_id, &path, !store, &info, None, None, use_main_profile).await;
    if result.is_err() && !store { let _ = tokio::fs::remove_file(&path).await; }
    result.map_err(|error| ServerFnError::new(error.to_string()))
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/remove_library_ipa11318273670462819093")]
pub async fn remove_library_ipa(package_id: String) -> Result<(), ServerFnError> {
    let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
    if headers.get("X-SideRelay-Library").and_then(|value| value.to_str().ok()) != Some("remove") {
        return Err(ServerFnError::new("Use SideRelay’s Library to remove an IPA."));
    }
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    crate::server::library::remove_package(&state, &package_id).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/install_library_ipa11318273670462819093")]
pub async fn install_library_ipa(
    package_id: String, device_id: String, account_id: String, target_app_id: String,
    use_main_profile: Option<bool>,
    reuse_app_id: Option<String>,
) -> Result<String, ServerFnError> {
    use crate::server::{library, state::AppState};
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let (path, info) = library::load_package(&state, &package_id).await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    if reuse_app_id.is_some() {
        let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
        if headers.get("X-SideRelay-App-IDs").and_then(|value| value.to_str().ok()) != Some("reuse") {
            return Err(ServerFnError::new("Choose the existing App ID in SideRelay."));
        }
    }
    library::queue_install_with_app_id(&state, &device_id, &account_id, &path, false, &info,
        Some(&target_app_id), None, use_main_profile, reuse_app_id.as_deref()).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/refresh_app11318273670462819093")]
pub async fn refresh_app(app_id: String) -> Result<String, ServerFnError> {
    use crate::server::{
        db,
        state::{AppState, JobKind, JobRequest},
    };
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let app = db::get_app(&state.db, &app_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("App not found"))?;

    if app.installed_at.is_none() {
        return Err(ServerFnError::new("Install the app before refreshing it."));
    }
    if !app.ipa_path.as_ref().is_some_and(|path| std::path::Path::new(path).is_file()) {
        return Err(ServerFnError::new("No stored IPA, cannot refresh"));
    }

    let account_id = app
        .account_id
        .ok_or_else(|| ServerFnError::new("No account linked to this app"))?;

    let job_id = uuid::Uuid::new_v4().to_string();
    db::insert_job(&state.db, &job_id, &app_id, "refresh")
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    let queued = state
        .job_tx
        .send(JobRequest {
            job_id: job_id.clone(),
            app_id: app_id.clone(),
            device_id: app.device_id,
            account_id,
            kind: JobKind::Refresh,
        })
        .await
        .map_err(|_| ServerFnError::new("The refresh queue is unavailable."));
    if let Err(error) = queued {
        let _ = db::update_job_status(&state.db, &job_id, "failed", Some("The refresh queue is unavailable.")).await;
        return Err(error);
    }

    Ok(job_id)
}

#[server(endpoint = "/start_ipa_batch11318273670462819093")]
pub async fn start_ipa_batch(mode: String, device_id: String, account_id: String, packages_json: String) -> Result<String, ServerFnError> {
    use crate::server::{batches, state::AppState};
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let packages = serde_json::from_str(&packages_json).map_err(|_| ServerFnError::new("Invalid IPA selection."))?;
    batches::start(&state, &mode, &device_id, &account_id, packages).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/ipa_batches11318273670462819093")]
pub async fn ipa_batches() -> Result<serde_json::Value, ServerFnError> {
    use crate::server::{batches, state::AppState};
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let rows = batches::list(&state).await.map_err(|error| ServerFnError::new(error.to_string()))?;
    serde_json::to_value(rows).map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/ipa_batch_status11318273670462819093")]
pub async fn ipa_batch_status(batch_id: String) -> Result<serde_json::Value, ServerFnError> {
    use crate::server::{batches, state::AppState};
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let status = batches::status(&state, &batch_id).await.map_err(|error| ServerFnError::new(error.to_string()))?;
    serde_json::to_value(status).map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/retry_ipa_batch11318273670462819093")]
pub async fn retry_ipa_batch(batch_id: String) -> Result<(), ServerFnError> {
    use crate::server::{batches, state::AppState};
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    batches::retry(&state, &batch_id).await.map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/account_signing_status11318273670462819093")]
pub async fn account_signing_status(account_id: String) -> Result<serde_json::Value, ServerFnError> {
    use crate::server::{certificates, state::AppState};
    let state = leptos::prelude::use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let status = certificates::signing_status(&state, &account_id).await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    serde_json::to_value(status).map_err(|error| ServerFnError::new(error.to_string()))
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/prepare_certificate_revocation11318273670462819093")]
pub async fn prepare_certificate_revocation(account_id: String, serial: String) -> Result<crate::server::certificates::Review, ServerFnError> {
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    crate::server::certificates::prepare_revocation(&state, &account_id, &serial).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/preview_app_ids11318273670462819093")]
pub async fn preview_app_ids(package_id: String, account_id: String, identifiers_json: Option<String>) -> Result<serde_json::Value, ServerFnError> {
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    crate::server::certificates::preview_app_ids(&state, &package_id, &account_id, identifiers_json.as_deref()).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/retry_failed_usb11318273670462819093")]
pub async fn retry_failed_usb(job_id: String) -> Result<String, ServerFnError> {
    let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
    if headers.get("X-SideRelay-Recovery").and_then(|value| value.to_str().ok()) != Some("1") {
        return Err(ServerFnError::new("Use Activity to retry a failed job."));
    }
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    crate::server::certificates::retry_over_usb(&state, &job_id).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/app_documents11318273670462819093")]
pub async fn app_documents(app_id: String, action: String, snapshot: String) -> Result<serde_json::Value, ServerFnError> {
    // A cross-origin form cannot perform document operations against loopback.
    let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
    if headers.get("X-SideRelay-Documents").and_then(|value| value.to_str().ok()) != Some("1") {
        return Err(ServerFnError::new("Open Documents in SideRelay to continue."));
    }
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    crate::server::documents::perform(&state, &app_id, &action, &snapshot).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

/// Enqueue a manual refresh job for every IPA-backed app on this
/// device that has an Apple account linked. Returns the number of jobs queued.
#[server(endpoint = "/refresh_device11318273670462819093")]
pub async fn refresh_device(device_id: String) -> Result<usize, ServerFnError> {
    use crate::server::{
        db,
        state::{AppState, JobKind, JobRequest},
    };
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let apps = db::list_apps_for_device(&state.db, &device_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    let mut queued = 0usize;
    for app in apps {
        if app.installed_at.is_none() || !app.ipa_path.as_ref().is_some_and(|path| std::path::Path::new(path).is_file()) {
            continue;
        }
        let Some(account_id) = app.account_id.clone() else {
            continue;
        };

        let job_id = uuid::Uuid::new_v4().to_string();
        if let Err(e) = db::insert_job(&state.db, &job_id, &app.id, "refresh").await {
            tracing::warn!("refresh_device: insert_job for {} failed: {e}", app.id);
            continue;
        }

        let req = JobRequest {
            job_id: job_id.clone(),
            app_id: app.id.clone(),
            device_id: app.device_id.clone(),
            account_id,
            kind: JobKind::Refresh,
        };

        match state.job_tx.send(req).await {
            Ok(()) => queued += 1,
            Err(_) => {
                let _ = db::update_job_status(&state.db, &job_id, "failed", Some("The refresh queue is unavailable.")).await;
                return Err(ServerFnError::new("The refresh queue is unavailable."));
            }
        }
    }

    Ok(queued)
}

#[server(endpoint = "/list_jobs11318273670462819093")]
pub async fn list_jobs() -> Result<Vec<QueueEntry>, ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let rows = db::list_jobs(&state.db, 20)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

    Ok(rows
        .into_iter()
        .map(|r| QueueEntry {
            id: r.id,
            app_id: r.app_id,
            app_name: r.app_name,
            device_id: r.device_id,
            device_name: r.device_name,
            kind: r.kind,
            status: r.status,
            error: r.error,
            started_at: r.started_at,
            finished_at: r.finished_at,
            progress: r.progress,
            stage: r.stage,
        })
        .collect())
}

#[server(endpoint = "/job_status11318273670462819093")]
pub async fn job_status(job_id: String) -> Result<JobInfo, ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let row = db::get_job(&state.db, &job_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("Job not found"))?;

    Ok(JobInfo {
        id: row.id,
        app_id: row.app_id,
        kind: row.kind,
        status: row.status,
        error: row.error,
        started_at: row.started_at,
        finished_at: row.finished_at,
        progress: row.progress,
        stage: row.stage,
    })
}

#[server(endpoint = "/set_refresh_enabled11318273670462819093")]
pub async fn set_refresh_enabled(app_id: String, enabled: bool) -> Result<(), ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    db::set_app_refresh(&state.db, &app_id, enabled)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))
}

#[server(endpoint = "/delete_app11318273670462819093")]
pub async fn delete_app(app_id: String) -> Result<(), ServerFnError> {
    use crate::server::{db, sideload, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let _operation = state.signing.try_lock()
        .map_err(|_| ServerFnError::new("Wait for signing to finish, then delete the app."))?;
    let busy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM jobs WHERE app_id=? AND status IN ('queued','pending','running'))")
        .bind(&app_id).fetch_one(&state.db).await.map_err(|e| ServerFnError::new(e.to_string()))?;
    if busy { return Err(ServerFnError::new("An operation is already in progress for this app.")); }

    let app = db::get_app(&state.db, &app_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("App not found"))?;

    // Skip the device round-trip when the install never finished. There's
    // nothing on the device to remove, so just drop the DB row.
    if app.installed_at.is_some() {
        let device = db::get_device(&state.db, &app.device_id)
            .await
            .map_err(|e| ServerFnError::new(e.to_string()))?
            .ok_or_else(|| ServerFnError::new("Device not found"))?;

        sideload::uninstall_app(&device, &state.crypto, &app.bundle_id)
        .await
        .map_err(|e| ServerFnError::new(format!("Uninstall failed: {e}")))?;
    }

    db::delete_app(&state.db, &app_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))
}

/// Return the decrypted pairing plist as base64 so the client can download it.
#[server(endpoint = "/export_pairing11318273670462819093")]
pub async fn export_pairing(device_id: String) -> Result<String, ServerFnError> {
    use base64::prelude::*;
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let device = db::get_device(&state.db, &device_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("Device not found"))?;

    let bytes = state
        .crypto
        .decrypt(&device.pairing_blob)
        .map_err(|_| ServerFnError::new("Failed to decrypt pairing"))?;

    Ok(BASE64_STANDARD.encode(&bytes))
}

/// Replace a device's pairing file after validating the new plist.
#[server(endpoint = "/reimport_pairing11318273670462819093")]
pub async fn reimport_pairing(
    device_id: String,
    pairing_blob_b64: String,
) -> Result<(), ServerFnError> {
    use base64::prelude::*;
    use crate::server::{db, sideload, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    db::get_device(&state.db, &device_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("Device not found"))?;

    let bytes = BASE64_STANDARD
        .decode(&pairing_blob_b64)
        .map_err(|e| ServerFnError::new(format!("Invalid base64: {e}")))?;

    sideload::validate_pairing_bytes(&bytes).map_err(|e| ServerFnError::new(e.to_string()))?;

    let encrypted = state.crypto.encrypt(&bytes);
    db::update_device_pairing(&state.db, &device_id, &encrypted)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))
}

/// Update the static IP stored for a device.
#[server(endpoint = "/change_device_ip11318273670462819093")]
pub async fn change_device_ip(device_id: String, ip: String) -> Result<(), ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let ip = ip.trim().to_string();
    if ip.is_empty() {
        return Err(ServerFnError::new("IP must not be empty"));
    }
    db::update_device_ip(&state.db, &device_id, &ip)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))
}

// Keep the legacy frontend route compatible while permanently disabling bulk revocation.
#[server(endpoint = "/revoke_all_certs11318273670462819093")]
pub async fn revoke_all_certs(account_id: String) -> Result<usize, ServerFnError> {
    let _ = account_id;
    Err(ServerFnError::new("Bulk certificate revocation is disabled in SideRelay."))
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/review_certificate11318273670462819093")]
pub async fn review_certificate(job_id: String) -> Result<crate::server::certificates::Review, ServerFnError> {
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    crate::server::certificates::review(&state, &job_id).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[cfg(feature = "ssr")]
#[server(endpoint = "/replace_certificate11318273670462819093")]
pub async fn replace_certificate(token: String, serial: String) -> Result<crate::server::certificates::Replacement, ServerFnError> {
    let headers: axum::http::HeaderMap = leptos_axum::extract().await?;
    let approval = headers.get("X-SideRelay-Approval").and_then(|value| value.to_str().ok())
        .ok_or_else(|| ServerFnError::new("Native confirmation is required."))?;
    crate::server::certificates::verify_confirmation(&token, &serial, approval)
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    let state = leptos::prelude::use_context::<crate::server::state::AppState>()
        .ok_or_else(|| ServerFnError::new("No state"))?;
    crate::server::certificates::replace(&state, &token, &serial).await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[server(endpoint = "/get_device_info11318273670462819093")]
pub async fn get_device_info(id: String) -> Result<DeviceInfo, ServerFnError> {
    use crate::server::{db, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let row = db::get_device(&state.db, &id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("Device not found"))?;

    Ok(DeviceInfo {
        id: row.id,
        name: row.name,
        udid: row.udid,
        ip: row.ip,
        port: row.port,
        last_seen: row.last_seen,
        discovery: row.discovery,
        mdns_ip: row.mdns_ip,
        mdns_seen_at: row.mdns_seen_at,
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceProbe {
    /// Round-trip time in ms if a live TCP probe to the device succeeded just now.
    pub reachable_ms: Option<u64>,
    pub mdns_seen_at: Option<i64>,
}

/// Actively TCP-probes the device (preferring its mDNS LAN IP, falling back
/// to the manual IP) so the UI can show real-time reachability instead of
/// relying solely on the last mDNS sighting, which never fires for
/// VPN-only devices.
#[server(endpoint = "/probe_device11318273670462819093")]
pub async fn probe_device(device_id: String) -> Result<DeviceProbe, ServerFnError> {
    use crate::server::{db, sideload, state::AppState};
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let device = db::get_device(&state.db, &device_id)
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?
        .ok_or_else(|| ServerFnError::new("Device not found"))?;

    let reachable_ms = sideload::probe_registered_device(&device)
        .await
        .ok();

    Ok(DeviceProbe {
        reachable_ms,
        mdns_seen_at: device.mdns_seen_at,
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ServerConfigInfo {
    pub bind: String,
    pub log_level: String,
    pub anisette_url: String,
    pub database_path: String,
    pub ipa_dir: String,
    pub interval_hours: u64,
    pub refresh_window_days: i64,
    pub worker_threads: usize,
    pub mdns_enabled: bool,
    pub mdns_interface: String,
}

#[server(endpoint = "/get_server_config11318273670462819093")]
pub async fn get_server_config() -> Result<ServerConfigInfo, ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;
    let cfg = &state.config;
    let anisette_url = state.anisette_url.read().await.clone();
    Ok(ServerConfigInfo {
        bind: cfg.server.bind.clone(),
        log_level: cfg.server.log_level.clone(),
        anisette_url,
        database_path: cfg.storage.database_path.clone(),
        ipa_dir: cfg.storage.ipa_dir.clone(),
        interval_hours: cfg.scheduler.interval_hours,
        refresh_window_days: cfg.scheduler.refresh_window_days,
        worker_threads: cfg.scheduler.worker_threads,
        mdns_enabled: cfg.discovery.mdns_enabled,
        mdns_interface: cfg.discovery.mdns_interface.clone(),
    })
}

#[server(endpoint = "/set_anisette_url11318273670462819093")]
pub async fn set_anisette_url(url: String) -> Result<(), ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::use_context;

    let state = use_context::<AppState>().ok_or_else(|| ServerFnError::new("No state"))?;

    let url = url.trim().to_string();
    if url.is_empty() {
        return Err(ServerFnError::new("URL must not be empty"));
    }

    sqlx::query!(
        "INSERT INTO sideload_storage (key, value) VALUES ('_server/anisette_url', ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        url
    )
    .execute(&state.db)
    .await
    .map_err(|e| ServerFnError::new(e.to_string()))?;

    *state.anisette_url.write().await = url;
    Ok(())
}
