use std::time::{Duration, Instant};

use anyhow::{anyhow, ensure, Context};
use isideload::{
    dev::{
        app_ids::AppIdsApi,
        certificates::{CertificatesApi, DevelopmentCertificate},
        developer_session::DeveloperSession,
        teams::{DeveloperTeam, TeamsApi},
    },
    sideload::{
        builder::MaxCertsBehavior,
        cert_identity::CertificateIdentity,
    },
    util::callbacks::MaxCertsCallbackBox,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::server::{
    db::{self, storage::DbStorage},
    sideload::{self, CERTIFICATE_LIMIT},
    state::{AppState, JobKind, JobRequest},
};

const PLAN_DURATION: Duration = Duration::from_secs(300);

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Impact {
    id: String,
    name: String,
    device: String,
    certain: bool,
    can_repair: bool,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Candidate {
    serial: String,
    label: String,
    apps: Vec<Impact>,
}

#[derive(Deserialize, Serialize)]
pub struct Review {
    token: String,
    certificates: Vec<Candidate>,
}

pub struct Plan {
    expires: Instant,
    account_id: String,
    failed_job: Option<(String, String)>,
    team_id: String,
    certificates: Vec<Candidate>,
}

pub(super) struct AppleContext {
    pub(super) session: DeveloperSession,
    storage: DbStorage,
    pub(super) team: DeveloperTeam,
    apple_id: String,
}

impl AppleContext {
    pub(super) async fn open(state: &AppState, account_id: &str) -> anyhow::Result<Self> {
        let (apple_id, session_blob, team_id): (String, Vec<u8>, Option<String>) = sqlx::query_as(
            "SELECT apple_id, session_blob, team_id FROM apple_accounts WHERE id = ?",
        ).bind(account_id).fetch_optional(&state.db).await?.context("Apple Account not found.")?;
        let anisette_url = state.anisette_url.read().await.clone();
        let apple_id = state.crypto.open_account_name(&apple_id)?;
        let mut session = sideload::get_dev_session(
            &state.db, &apple_id, &session_blob, &state.crypto, &anisette_url,
        ).await?;
        let team = session.list_teams().await.map_err(sideload::signing_error)?
            .into_iter().next().context("No developer team found.")?;
        ensure!(team_id.as_ref().is_none_or(|id| id == &team.team_id),
            "The Apple developer team changed. Sign in again before reviewing certificates.");
        let storage = DbStorage::load(state.db.clone(), &sideload::account_storage_prefix(&apple_id, &state.crypto), &state.crypto)
            .await?;
        Ok(Self { session, storage, team, apple_id })
    }

    async fn certificates(&mut self) -> anyhow::Result<Vec<DevelopmentCertificate>> {
        self.session.list_ios_certs(&self.team).await.map_err(sideload::signing_error)
    }

    async fn retrieve(&mut self) -> anyhow::Result<CertificateIdentity> {
        CertificateIdentity::retrieve(
            "TailscaleRelay", &self.apple_id, &mut self.session, &self.team, &self.storage,
            &MaxCertsBehavior::<MaxCertsCallbackBox>::Error,
        ).await.map_err(sideload::signing_error)
    }
}

async fn latest_limit_job(state: &AppState, job_id: &str) -> anyhow::Result<(String, String)> {
    sqlx::query_as(
        "SELECT j.app_id, a.account_id FROM jobs j JOIN apps a ON a.id = j.app_id
         WHERE j.id = ? AND j.status = 'failed' AND instr(j.error, ?) = 1 AND a.account_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM jobs newer WHERE newer.app_id = j.app_id
                           AND newer.rowid > j.rowid AND newer.status != 'cancelled')",
    ).bind(job_id).bind(CERTIFICATE_LIMIT).fetch_optional(&state.db).await?
        .context("Run the installation or refresh again to review a current certificate limit.")
}

async fn candidates(
    state: &AppState, account_id: &str, team_id: &str, entries: &[DevelopmentCertificate],
) -> anyhow::Result<Vec<Candidate>> {
    let mut result = Vec::new();
    for entry in entries {
        let Some(serial) = entry.serial_number.as_deref().filter(|serial| {
            !serial.is_empty() && serial.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) else { continue };
        let normalized = serial.trim_start_matches('0').to_ascii_uppercase();
        let rows = sqlx::query_as::<_, (String, String, String, Option<String>, Option<String>)>(
            "SELECT a.id, a.display_name, d.name, a.signing_serial, a.ipa_path
             FROM apps a JOIN devices d ON d.id = a.device_id
             LEFT JOIN apple_accounts c ON c.id = a.account_id
             WHERE a.installed_at IS NOT NULL AND
               ((a.signing_team = ? AND a.signing_serial = ?) OR
                (a.signing_serial IS NULL AND (c.team_id = ? OR a.account_id = ?)))
             ORDER BY a.display_name, d.name, a.id",
        ).bind(team_id).bind(&normalized).bind(team_id).bind(account_id)
            .fetch_all(&state.db).await?;
        let apps = rows.into_iter().map(|(id, name, device, signed, ipa)| Impact {
            id, name, device, certain: signed.is_some(),
            can_repair: ipa.as_deref().is_some_and(|path| std::path::Path::new(path).is_file()),
        }).collect();
        let label = entry.machine_name.as_deref().filter(|name| !name.trim().is_empty())
            .or(entry.name.as_deref()).unwrap_or("Apple Development");
        let label = match entry.expiration_date {
            Some(date) => {
                let expiration: chrono::DateTime<chrono::Utc> = std::time::SystemTime::from(date).into();
                format!("{label} (serial {serial}, expires {})", expiration.format("%Y-%m-%d"))
            }
            None => format!("{label} (serial {serial})"),
        };
        result.push(Candidate { serial: serial.to_owned(), label, apps });
    }
    result.sort_by(|left, right| left.serial.cmp(&right.serial));
    Ok(result)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificateStatus {
    pub serial: String,
    pub name: String,
    pub expires_at: Option<i64>,
    pub state: String,
    pub used: bool,
    pub apps: Vec<Impact>,
}

pub async fn signing_status(state: &AppState, account_id: &str) -> anyhow::Result<Vec<CertificateStatus>> {
    let _signing = state.signing.lock().await;
    let mut apple = AppleContext::open(state, account_id).await?;
    let entries = apple.certificates().await?;
    let used = CertificateIdentity::reuse(&apple.team, &apple.storage, &apple.apple_id, &entries)
        .map_err(sideload::signing_error)?.map(|identity| identity.get_serial_number());
    let now = chrono::Utc::now().timestamp();
    let mut status = Vec::new();
    for entry in entries {
        let Some(serial) = entry.serial_number.as_deref() else { continue };
        let serial = serial.trim_start_matches('0').to_ascii_uppercase();
        let expires_at = entry.expiration_date.map(|date|
            chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::from(date)).timestamp());
        let condition = if entry.status.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("revoked")) {
            "Revoked"
        } else if expires_at.is_some_and(|expiry| expiry <= now) {
            "Expired"
        } else if entry.status.as_deref().is_some_and(|s| !s.eq_ignore_ascii_case("active") && !s.eq_ignore_ascii_case("issued")) {
            "Status unknown"
        } else {
            "Listed by Apple"
        };
        let apps = tracked_apps(state, &apple.team.team_id, &serial).await?;
        status.push(CertificateStatus {
            used: used.as_deref() == Some(&serial),
            serial,
            name: entry.machine_name.filter(|value| !value.trim().is_empty())
                .or(entry.name).unwrap_or_else(|| "Apple Development".into()),
            expires_at,
            state: condition.into(),
            apps,
        });
    }
    let tracked: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT signing_serial FROM apps WHERE signing_team = ? AND installed_at IS NOT NULL
         AND signing_serial IS NOT NULL",
    ).bind(&apple.team.team_id).fetch_all(&state.db).await?;
    for serial in tracked {
        if status.iter().any(|entry| entry.serial == serial) { continue; }
        status.push(CertificateStatus {
            apps: tracked_apps(state, &apple.team.team_id, &serial).await?,
            serial, name: "Apple Development".into(), expires_at: None,
            state: "No longer listed by Apple".into(), used: false,
        });
    }
    status.sort_by_key(|entry| (!entry.used, entry.name.to_lowercase(), entry.serial.clone()));
    Ok(status)
}

async fn tracked_apps(state: &AppState, team: &str, serial: &str) -> anyhow::Result<Vec<Impact>> {
    let rows = sqlx::query_as::<_, (String, String, String, Option<String>)>(
        "SELECT a.id, a.display_name, d.name, a.ipa_path FROM apps a JOIN devices d ON a.device_id = d.id
         WHERE a.signing_team = ? AND a.signing_serial = ? AND a.installed_at IS NOT NULL
         ORDER BY a.display_name, d.name",
    ).bind(team).bind(serial).fetch_all(&state.db).await?;
    Ok(rows.into_iter().map(|(id, name, device, archive)| Impact {
        id, name, device, certain: true,
        can_repair: archive.as_deref().is_some_and(|path| std::path::Path::new(path).is_file()),
    }).collect())
}

pub async fn review(state: &AppState, job_id: &str) -> anyhow::Result<Review> {
    let _signing = state.signing.lock().await;
    let (app_id, account_id) = latest_limit_job(state, job_id).await?;
    let mut apple = AppleContext::open(state, &account_id).await?;
    let entries = apple.certificates().await?;
    ensure!(CertificateIdentity::reuse(&apple.team, &apple.storage, &apple.apple_id, &entries)
        .map_err(sideload::signing_error)?.is_none(),
        "TailscaleRelay now has a reusable certificate. Retry the installation or refresh.");
    let certificates = candidates(state, &account_id, &apple.team.team_id, &entries).await?;
    ensure!(!certificates.is_empty(), "Apple returned no certificate with a usable serial. Retry later.");
    Ok(save_plan(state, account_id, apple.team.team_id, Some((job_id.to_owned(), app_id)), certificates).await)
}

fn active(entry: &DevelopmentCertificate) -> bool {
    entry.status.as_deref().is_none_or(|status|
        status.eq_ignore_ascii_case("active") || status.eq_ignore_ascii_case("issued"))
        && entry.expiration_date.is_none_or(|date| std::time::SystemTime::from(date) > std::time::SystemTime::now())
}

pub async fn prepare_revocation(state: &AppState, account_id: &str, serial: &str) -> anyhow::Result<Review> {
    let _signing = state.signing.lock().await;
    let mut apple = AppleContext::open(state, account_id).await?;
    let entries = apple.certificates().await?;
    let entry = selected_entry(&entries, serial).context("Apple no longer lists this certificate as active. Check status again.")?;
    let certificates = candidates(state, account_id, &apple.team.team_id, std::slice::from_ref(entry)).await?;
    ensure!(certificates.len() == 1, "Apple did not provide a usable serial for this certificate.");
    Ok(save_plan(state, account_id.into(), apple.team.team_id, None, certificates).await)
}

fn selected_entry<'a>(entries: &'a [DevelopmentCertificate], serial: &str) -> Option<&'a DevelopmentCertificate> {
    entries.iter().find(|entry| active(entry) && entry.serial_number.as_deref()
        .is_some_and(|value| value.trim_start_matches('0').eq_ignore_ascii_case(serial.trim_start_matches('0'))))
}

async fn save_plan(state: &AppState, account_id: String, team_id: String, failed_job: Option<(String, String)>,
    certificates: Vec<Candidate>) -> Review {
    let mut plans = state.certificate_plans.lock().await;
    let now = Instant::now();
    plans.retain(|_, plan| plan.expires > now && plan.team_id != team_id);
    let token = Uuid::new_v4().to_string();
    plans.insert(token.clone(), Plan {
        expires: now + PLAN_DURATION, account_id, failed_job, team_id, certificates: certificates.clone(),
    });
    Review { token, certificates }
}

pub async fn preview_app_ids(state: &AppState, package_id: &str, account_id: &str, identifiers_json: Option<&str>) -> anyhow::Result<serde_json::Value> {
    let info = if let Some(metadata) = identifiers_json {
        ensure!(package_id.is_empty() && metadata.len() <= 32_768, "Invalid IPA metadata.");
        let info: sideload::IpaInfo = serde_json::from_str(metadata)?;
        ensure!(!info.bundle_id.is_empty() && info.extensions.len() <= 100, "Invalid IPA metadata.");
        info
    } else {
        let path: String = sqlx::query_scalar("SELECT path FROM ipa_packages WHERE id = ?")
            .bind(package_id).fetch_optional(&state.db).await?.context("IPA no longer in the library.")?;
        tokio::task::spawn_blocking(move || sideload::inspect_signing_bundles(std::fs::File::open(path)?)).await??
    };
    let _signing = state.signing.lock().await;
    let mut apple = AppleContext::open(state, account_id).await?;
    let identifiers = signing_identifiers(&info, &apple.team.team_id)?;
    let report = apple.session.list_app_ids(&apple.team, None).await.map_err(sideload::signing_error)?;
    let rows_for_app_id = |root: Option<&str>| -> anyhow::Result<_> {
        let mut rows = Vec::new();
        let mut new = 0;
        let default_root = format!("{}.{}", info.bundle_id, apple.team.team_id);
        for (name, identifier, extension) in &identifiers {
            let identifier = match root {
                Some(root) => {
                    let suffix = identifier.strip_prefix(&default_root).context("Invalid App ID suffix.")?;
                    format!("{root}{suffix}")
                }
                None => identifier.clone(),
            };
            let exists = report.app_ids.iter().any(|app_id| app_id.identifier == identifier);
            if !exists { new += 1; }
            rows.push(serde_json::json!({ "name": name, "identifier": identifier, "extension": extension, "registered": exists }));
        }
        Ok((rows, new))
    };
    let (rows, new) = rows_for_app_id(None)?;
    let shared = active_shared_id(&info, &apple.team.team_id, &report.app_ids);
    let shared_rows = shared.as_deref().map(|id| rows_for_app_id(Some(id))).transpose()?.map(|(rows, _)| rows);
    Ok(serde_json::json!({ "rows": rows, "new": new, "reused": rows.len() - new,
        "available": report.available_quantity.filter(|n| *n >= 0), "sharedIosId": shared,
        "sharedRows": shared_rows }))
}

fn active_shared_id(info: &sideload::IpaInfo, team: &str, ids: &[isideload::dev::app_ids::AppId]) -> Option<String> {
    info.shared_ios_identifier(team).filter(|shared| ids.iter().any(|id| &id.identifier == shared &&
        id.expiration_date.is_none_or(|date| std::time::SystemTime::from(date) > std::time::SystemTime::now())))
}

pub async fn check_tvos_app_id(state: &AppState, account: &str, info: &sideload::IpaInfo, identifier: &str) -> anyhow::Result<()> {
    let _signing = state.signing.lock().await;
    let mut apple = AppleContext::open(state, account).await?;
    let report = apple.session.list_app_ids(&apple.team, None).await.map_err(sideload::signing_error)?;
    ensure!(active_shared_id(info, &apple.team.team_id, &report.app_ids).as_deref() == Some(identifier),
        "Apple no longer lists a matching App ID for reuse. Review App IDs again.");
    Ok(())
}

fn signing_identifiers(info: &sideload::IpaInfo, team: &str) -> anyhow::Result<Vec<(String, String, bool)>> {
    let root = format!("{}.{team}", info.bundle_id);
    let mut rows = vec![(info.display_name.clone(), root.clone(), false)];
    for extension in &info.extensions {
        let suffix = extension.bundle_id.strip_prefix(&info.bundle_id).filter(|suffix| !suffix.is_empty())
            .with_context(|| format!("Extension {} is outside the main app’s Bundle ID.", extension.name))?;
        let identifier = format!("{root}{suffix}");
        ensure!(!rows.iter().any(|(_, id, _)| id == &identifier), "This IPA contains a duplicate App ID: {identifier}");
        rows.push((extension.name.clone(), identifier, true));
    }
    Ok(rows)
}

#[derive(Deserialize, Serialize)]
pub struct Replacement {
    pub revoked: bool,
    pub queued_repairs: usize,
    pub retry_job: Option<String>,
}

pub fn verify_confirmation(token: &str, serial: &str, approval: &str) -> anyhow::Result<()> {
    use hmac::{Hmac, KeyInit, Mac};
    let key = crate::server::config::service_secret()?.context("TailscaleRelay service key is missing.")?;
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes())?;
    mac.update(format!("TailscaleRelay certificate replacement\n{token}\n{serial}").as_bytes());
    let tag = hex::decode(approval).context("Native confirmation is required.")?;
    mac.verify_slice(&tag).map_err(|_| anyhow!("Native confirmation is required."))
}

pub async fn replace(state: &AppState, token: &str, serial: &str) -> anyhow::Result<Replacement> {
    let _signing = state.signing.lock().await;
    let plan = state.certificate_plans.lock().await.remove(token)
        .filter(|plan| plan.expires > Instant::now())
        .context("This review expired. Review the certificates again.")?;
    let selected = plan.certificates.iter().find(|entry| entry.serial == serial)
        .context("The selected certificate was not included in this review.")?;
    if let Some((job_id, app_id)) = &plan.failed_job {
        ensure!(latest_limit_job(state, job_id).await? == (app_id.clone(), plan.account_id.clone()),
            "The operation changed. Review the certificates again.");
        let app = db::get_app(&state.db, app_id).await?.context("App not found.")?;
        let device = db::get_device(&state.db, &app.device_id).await?.context("Device not found.")?;
        sideload::probe_registered_device(&device).await
            .map_err(|error| sideload::PairingUnreachable(error.to_string()))?;
    }

    let mut apple = AppleContext::open(state, &plan.account_id).await?;
    ensure!(apple.team.team_id == plan.team_id, "The developer team changed. Review the certificates again.");
    if plan.failed_job.is_none() {
        let entries = apple.certificates().await?;
        let entry = selected_entry(&entries, serial).context("Apple no longer lists this certificate as active.")?;
        ensure!(candidates(state, &plan.account_id, &plan.team_id, std::slice::from_ref(entry)).await? == plan.certificates,
            "The certificate or affected apps changed. Review the certificate again.");
        revoke_selected(state, &mut apple, selected).await?;
        let queued_repairs = enqueue_repairs(state).await
            .context("Certificate revoked, but recovery could not be queued. Affected apps are marked for recovery.")?;
        return Ok(Replacement { revoked: true, queued_repairs, retry_job: None });
    }

    // Retry first. A certificate may have become reusable, or a slot may now be free.
    let revoked = match apple.retrieve().await {
        Ok(identity) => {
            mark_orphans(&state.db, &plan.team_id, &identity.active_serials).await?;
            false
        }
        Err(error) if error.to_string().starts_with(CERTIFICATE_LIMIT) => {
            let entries = apple.certificates().await?;
            ensure!(candidates(state, &plan.account_id, &plan.team_id, &entries).await? == plan.certificates,
                "The certificate list or affected apps changed. Review the certificates again.");
            revoke_selected(state, &mut apple, selected).await?;
            let identity = apple.retrieve().await.map_err(|error| {
                tracing::error!("Certificate {serial} revoked; creating the replacement failed: {error}");
                anyhow!("The certificate was revoked. TailscaleRelay could not prepare its replacement: {error}. The affected apps are marked for recovery.")
            })?;
            mark_orphans(&state.db, &plan.team_id, &identity.active_serials).await?;
            true
        }
        Err(error) => return Err(error),
    };

    let queued_repairs = enqueue_repairs(state).await?;
    let retry_job = retry_failed_operation(state, &plan).await?;
    Ok(Replacement { revoked, queued_repairs, retry_job })
}

async fn revoke_selected(state: &AppState, apple: &mut AppleContext, selected: &Candidate) -> anyhow::Result<()> {
    let serial = selected.serial.as_str();
    let mut tx = state.db.begin().await?;
    let mut marked = Vec::new();
    for app in selected.apps.iter().filter(|app| app.certain) {
        let updated = sqlx::query("UPDATE apps SET signing_repair = ? WHERE id = ? AND signing_repair IS NULL")
            .bind(&selected.label).bind(&app.id).execute(&mut *tx).await?;
        if updated.rows_affected() == 1 { marked.push(&app.id); }
    }
    tx.commit().await?;
    let result = apple.session.revoke_development_cert(&apple.team, serial, None).await;
    if let Err(error) = result {
        tracing::error!("Apple did not confirm revocation of {serial}: {error}");
        if apple.certificates().await.is_ok_and(|entries| entries.iter().any(|entry|
            entry.serial_number.as_deref() == Some(serial)
                && !entry.status.as_deref().is_some_and(|status| status.eq_ignore_ascii_case("revoked"))
        )) {
            for id in marked {
                sqlx::query("UPDATE apps SET signing_repair = NULL WHERE id = ? AND signing_repair = ?")
                    .bind(id).bind(&selected.label).execute(&state.db).await?;
            }
            return Err(anyhow!("Apple still lists the certificate after the failed revocation. Revocation was stopped."));
        }
        return Err(anyhow!("Apple did not confirm whether the certificate was revoked. TailscaleRelay has kept the recovery status for affected apps."));
    }
    tracing::warn!("Revoked certificate {serial} after explicit confirmation");
    Ok(())
}

async fn retry_failed_operation(state: &AppState, plan: &Plan) -> anyhow::Result<Option<String>> {
    let Some((job, app_id)) = &plan.failed_job else { return Ok(None) };
    queue_retry(state, job, app_id, &plan.account_id, false).await
}

pub async fn retry_over_usb(state: &AppState, job: &str) -> anyhow::Result<String> {
    let (app_id, account_id, device_id, saved): (String, String, String, bool) = sqlx::query_as(
        "SELECT a.id, a.account_id, a.device_id, (j.kind <> 'install' OR j.install_ipa_path IS NOT NULL OR a.ipa_path IS NOT NULL)
         FROM jobs j JOIN apps a ON a.id=j.app_id
         WHERE j.id=? AND j.status='failed' AND j.error LIKE '[pairing-unreachable]%'
         AND j.kind IN ('install','refresh','repair') AND a.account_id IS NOT NULL
         AND NOT EXISTS (SELECT 1 FROM jobs newer WHERE newer.app_id=j.app_id AND newer.rowid>j.rowid)"
    ).bind(job).fetch_optional(&state.db).await?.context("Only a failed connection can be retried over USB.")?;
    ensure!(saved, "Drop the original IPA in Apps to retry this installation.");
    let device = db::get_device(&state.db, &device_id).await?.context("The iPhone is no longer registered.")?;
    sideload::require_trusted_usb(&device.udid).await?;
    queue_retry(state, job, &app_id, &account_id, true).await?
        .context("This operation can’t be retried. Check that the IPA is still saved and no other job is running.")
}

async fn queue_retry(state: &AppState, job: &str, app_id: &str, account_id: &str, usb_only: bool) -> anyhow::Result<Option<String>> {
    let Some(app) = db::get_app(&state.db, app_id).await? else { return Ok(None) };
    let (previous_kind, package, expected_bundle, use_main_profile, previous_usb): (String, Option<String>, Option<String>, Option<bool>, bool) = sqlx::query_as(
        "SELECT kind, install_ipa_path, expected_bundle_id, use_main_profile, usb_only FROM jobs WHERE id = ? AND status='failed'",
    ).bind(job).fetch_one(&state.db).await?;
    let job_id = Uuid::new_v4().to_string();
    let (kind, job_kind) = if previous_kind == "install" {
        let Some(ipa_path) = package.or_else(|| app.installed_at.is_none().then_some(app.ipa_path).flatten())
            .filter(|path| std::path::Path::new(path).is_file()) else { return Ok(None) };
        ("install", JobKind::Install { ipa_path, temporary: false, expected_bundle })
    } else {
        ("refresh", JobKind::Refresh)
    };
    let (package, bundle) = match &job_kind {
        JobKind::Install { ipa_path, expected_bundle, .. } => (Some(ipa_path.as_str()), expected_bundle.as_deref()),
        _ => (None, None),
    };
    let inserted = sqlx::query(
        "INSERT INTO jobs (id, app_id, kind, status, install_ipa_path, expected_bundle_id, use_main_profile, usb_only)
         SELECT ?, ?, ?, 'queued', ?, ?, ?, ? WHERE NOT EXISTS (
             SELECT 1 FROM jobs WHERE app_id = ? AND status IN ('queued', 'running', 'pending'))
         AND (NOT ? OR NOT EXISTS (SELECT 1 FROM jobs WHERE app_id=? AND rowid>(SELECT rowid FROM jobs WHERE id=?)))
         AND NOT EXISTS (SELECT 1 FROM ipa_packages WHERE path = ? AND removed_at IS NOT NULL)",
    ).bind(&job_id).bind(&app.id).bind(kind).bind(package).bind(bundle).bind(use_main_profile)
        .bind(usb_only || previous_usb).bind(&app.id).bind(usb_only).bind(&app.id).bind(job).bind(package)
        .execute(&state.db).await?;
    if inserted.rows_affected() == 0 { return Ok(None) }
    send_jobs(state, vec![JobRequest {
        job_id: job_id.clone(), app_id: app.id, device_id: app.device_id,
        account_id: account_id.to_owned(), kind: job_kind,
    }]);
    Ok(Some(job_id))
}

pub async fn mark_orphans(pool: &sqlx::SqlitePool, team: &str, active: &[String]) -> anyhow::Result<usize> {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT id, signing_serial FROM apps WHERE signing_team = ? AND signing_serial IS NOT NULL
           AND installed_at IS NOT NULL AND signing_repair IS NULL",
    ).bind(team).fetch_all(pool).await?;
    let mut count = 0;
    for (id, serial) in rows {
        if active.contains(&serial) { continue }
        sqlx::query("UPDATE apps SET signing_repair = ? WHERE id = ? AND signing_repair IS NULL")
            .bind(serial).bind(id).execute(pool).await?;
        count += 1;
    }
    Ok(count)
}

pub async fn enqueue_repairs(state: &AppState) -> anyhow::Result<usize> {
    enqueue_repairs_for(state, None).await
}

pub async fn enqueue_repairs_for_usb(
    state: &AppState,
    attached: &std::collections::HashSet<String>,
) -> anyhow::Result<usize> {
    enqueue_repairs_for(state, Some(attached)).await
}

async fn enqueue_repairs_for(
    state: &AppState,
    attached: Option<&std::collections::HashSet<String>>,
) -> anyhow::Result<usize> {
    let rows = sqlx::query_as::<_, (String, String, String, String, String)>(
        "SELECT a.id, a.device_id, COALESCE(
             (SELECT c.id FROM apple_accounts c WHERE c.id = a.account_id
                AND (a.signing_team IS NULL OR a.signing_team = c.team_id)),
             (SELECT c.id FROM apple_accounts c WHERE c.team_id = a.signing_team ORDER BY c.id LIMIT 1)
         ) AS account, a.ipa_path, d.udid
         FROM apps a JOIN devices d ON d.id = a.device_id WHERE a.signing_repair IS NOT NULL AND a.ipa_path IS NOT NULL AND account IS NOT NULL",
    ).fetch_all(&state.db).await?;
    let mut requests = Vec::new();
    for (app_id, device_id, account_id, ipa_path, udid) in rows {
        if attached.is_some_and(|ids| !ids.contains(&sideload::normalized_udid(&udid))) { continue }
        if !std::path::Path::new(&ipa_path).is_file() { continue }
        let job_id = Uuid::new_v4().to_string();
        let inserted = sqlx::query(
            "INSERT INTO jobs (id, app_id, kind, status)
             SELECT ?, ?, 're-sign', 'queued' WHERE NOT EXISTS (
                 SELECT 1 FROM jobs WHERE app_id = ? AND status IN ('queued', 'running'))",
        ).bind(&job_id).bind(&app_id).bind(&app_id).execute(&state.db).await?;
        if inserted.rows_affected() == 1 {
            requests.push(JobRequest { job_id, app_id, device_id, account_id, kind: JobKind::Repair });
        }
    }
    let count = requests.len();
    send_jobs(state, requests);
    Ok(count)
}

fn send_jobs(state: &AppState, requests: Vec<JobRequest>) {
    let state = state.clone();
    tokio::spawn(async move {
        for request in requests {
            let job = request.job_id.clone();
            if state.job_tx.send(request).await.is_err() {
                let _ = db::update_job_status(&state.db, &job, "failed", Some("Could not queue the operation.")).await;
            }
        }
    });
}

#[cfg(test)]
mod app_id_tests {
    #[test]
    fn app_id_preview_matches_signing_suffix_position() {
        let info = super::sideload::IpaInfo {
            bundle_id: "example.myapp".into(), display_name: "Example".into(),
            version: None, build: None, minimum_os: None, platforms: vec![],
            extensions: vec![super::sideload::IpaExtension {
                bundle_id: "example.myapp.widget".into(), name: "Widget".into(), point: None,
            }],
        };
        let ids = super::signing_identifiers(&info, "TEAM123").unwrap();
        assert_eq!(ids, vec![
            ("Example".into(), "example.myapp.TEAM123".into(), false),
            ("Widget".into(), "example.myapp.TEAM123.widget".into(), true),
        ]);
    }
}
