use std::{collections::HashSet, time::Duration};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

use crate::server::{
    certificates, db, sideload,
    state::{AppState, JobKind, JobRequest},
};

pub async fn run_scheduler(state: AppState) {
    let settings = &state.config.scheduler;
    let retry_interval = Duration::from_secs(settings.interval_hours.max(1) * 3600);
    let reachability_interval = settings.reachability_interval_minutes
        .map(|minutes| Duration::from_secs(minutes.max(1) * 60))
        .unwrap_or(retry_interval);
    let mut ticker = tokio::time::interval(reachability_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut app_id_cleanup = None::<tokio::task::JoinHandle<()>>;
    let mut next_repairs = tokio::time::Instant::now();

    info!("Refresh scheduler started, checking every {} minutes", reachability_interval.as_secs() / 60);

    let mut usb_scan = tokio::time::interval(Duration::from_secs(3));
    usb_scan.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut connected_usb = HashSet::new();
    let retry_secs = retry_interval.as_secs() as i64;

    loop {
        tokio::select! {
            now = ticker.tick() => {
                if now >= next_repairs {
                    if let Err(error) = certificates::enqueue_repairs(&state).await {
                        error!("Could not schedule certificate repairs: {error}");
                    }
                    if app_id_cleanup.as_ref().is_none_or(|task| task.is_finished()) {
                        app_id_cleanup = Some(tokio::spawn(super::app_ids::run_automatic_cleanup(state.clone())));
                    }
                    next_repairs = now + retry_interval;
                }
                check_and_enqueue(&state, retry_secs, None).await;
            }
            _ = usb_scan.tick() => {
                let Ok(devices) = sideload::usb_devices().await else { continue };
                let present: HashSet<_> = devices.iter()
                    .map(|device| sideload::normalized_udid(&device.udid)).collect();
                connected_usb.retain(|udid| present.contains(udid));
                let mut attached = HashSet::new();
                for device in &devices {
                    let udid = sideload::normalized_udid(&device.udid);
                    if !connected_usb.contains(&udid) && sideload::usb_installation_ready(device).await {
                        connected_usb.insert(udid.clone());
                        attached.insert(udid);
                    }
                }
                if !attached.is_empty() {
                    if let Err(error) = certificates::enqueue_repairs_for_usb(&state, &attached).await {
                        error!("Could not schedule certificate repairs over USB: {error}");
                    }
                    check_and_enqueue(&state, retry_secs, Some(&attached)).await;
                }
            }
        }
    }
}

async fn check_and_enqueue(state: &AppState, retry_secs: i64, usb: Option<&HashSet<String>>) {
    let now = chrono::Utc::now().timestamp();
    let window = state.config.scheduler.refresh_window_days;
    let apps = match db::apps_needing_refresh(&state.db, now, window, retry_secs).await {
        Ok(apps) => apps,
        Err(error) => {
            error!("Scheduler: failed to query apps: {error}");
            return;
        }
    };

    if apps.is_empty() {
        info!("Scheduler: no apps need refresh");
        return;
    }

    info!(
        "Scheduler: {} app(s) need refresh, verifying device state",
        apps.len()
    );

    // Group by device so we only open one instproxy connection per device.
    let mut apps_by_device: std::collections::HashMap<String, Vec<db::AppRow>> =
        std::collections::HashMap::new();
    for app in apps {
        apps_by_device
            .entry(app.device_id.clone())
            .or_default()
            .push(app);
    }

    let mut verified_apps = Vec::new();
    for (device_id, device_apps) in apps_by_device {
        let device = match db::get_device(&state.db, &device_id).await {
            Ok(Some(d)) => d,
            Ok(None) => {
                warn!("Scheduler: device {device_id} not found");
                continue;
            }
            Err(e) => {
                error!("Scheduler: failed to get device {device_id}: {e}");
                continue;
            }
        };

        if usb.is_some_and(|attached| !attached.contains(&sideload::normalized_udid(&device.udid))) {
            continue;
        }

        let installed = match sideload::list_installed_bundle_ids(&device, &state.crypto).await
        {
            Ok(ids) => ids,
            Err(e) => {
                warn!("Scheduler: device {device_id} unreachable, skipping: {e}");
                if e.is::<crate::server::sideload::PairingUnreachable>() {
                    let message = e.to_string();
                    for app in device_apps {
                        if let Err(error) = db::record_unreachable_refresh(&state.db, &app.id, &message, now, retry_secs).await {
                            warn!("Scheduler: failed to record pairing failure: {error}");
                        }
                    }
                }
                continue;
            }
        };

        if installed.is_empty() {
            warn!("Scheduler: device {device_id} returned no apps, skipping prune");
            verified_apps.extend(device_apps);
            continue;
        }

        for app in device_apps {
            if installed.contains(&app.bundle_id) {
                verified_apps.push(app);
            } else {
                warn!("Scheduler: app {} not listed on its device; skipped without removing its saved IPA or record", app.id);
            }
        }
    }

    if verified_apps.is_empty() {
        info!("Scheduler: no apps verified for refresh");
        return;
    }

    info!(
        "Scheduler: {} app(s) verified for refresh",
        verified_apps.len()
    );

    for app in verified_apps {
        let account_id = match app.account_id {
            Some(ref id) => id.clone(),
            None => {
                warn!("Scheduler: no account for app {}", app.id);
                continue;
            }
        };

        let job_id = uuid::Uuid::new_v4().to_string();
        if let Err(e) = db::insert_job(&state.db, &job_id, &app.id, "refresh").await {
            error!("Scheduler: failed to insert job: {e}");
            continue;
        }

        let req = JobRequest {
            job_id: job_id.clone(),
            app_id: app.id.clone(),
            device_id: app.device_id.clone(),
            account_id,
            kind: JobKind::Refresh,
        };

        if let Err(e) = state.job_tx.send(req).await {
            error!("Scheduler: failed to enqueue job {job_id}: {e}");
            let _ = db::update_job_status(&state.db, &job_id, "failed", Some("The refresh queue is unavailable.")).await;
        } else {
            info!(
                "Scheduler: enqueued refresh job {job_id} for app {}",
                app.id
            );
        }
    }
}

pub async fn run_workers(state: AppState, mut rx: mpsc::Receiver<JobRequest>) {
    let workers = state.config.scheduler.worker_threads;
    info!("Job worker pool started with {workers} workers");

    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(workers));

    while let Some(req) = rx.recv().await {
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        let state = state.clone();

        tokio::spawn(async move {
            let _permit = permit;
            execute_job(state, req).await;
        });
    }
}

async fn execute_job(state: AppState, req: JobRequest) {
    let job_id = &req.job_id;
    info!(
        "Running job {job_id} ({:?})",
        match &req.kind {
            JobKind::Install { .. } => "install",
            JobKind::Refresh => "refresh",
            JobKind::Repair => "re-sign",
        }
    );

    if let Err(e) = db::update_job_status(&state.db, job_id, "running", None).await {
        error!("Job {job_id}: failed to mark running: {e}");
        return;
    }

    let _signing = state.signing.lock().await;
    let result = async {
        if db::get_job(&state.db, job_id).await?.is_none() { return Ok(None); }
        let Some(job) = run_job(&state, &req).await? else { return Ok(None) };
        let signer = job.signature.as_ref().map(|info| (info.team.as_str(), info.serial.as_str()));
        let installation = match (&req.kind, &job.package) {
            (JobKind::Install { ipa_path, temporary, .. }, Some(info)) => Some(db::Installation {
                info, account_id: &req.account_id, archive: (!temporary).then_some(ipa_path.as_str()),
                use_main_profile: job.signature.as_ref().is_some_and(|sig| sig.use_main_profile),
            }),
            _ => None,
        };
        db::mark_app_installed(&state.db, &req.app_id, &job.bundle, signer, job.profile_expires_at,
            job.signature.as_ref().map(|info| info.extension_ids.as_slice()), &job.profiles, installation).await?;
        let signature = job.signature;
        if signature.as_ref().is_some_and(|info| info.new_repairs > 0) {
            if let Err(error) = certificates::enqueue_repairs(&state).await {
                error!("Could not queue apps for re-signing; they will retry: {error}");
            }
        }
        Ok::<_, anyhow::Error>(Some(job.bundle))
    }.await;

    if let JobKind::Install { ipa_path, temporary: true, .. } = &req.kind {
        if let Err(error) = tokio::fs::remove_file(ipa_path).await {
            warn!("Could not remove the temporary IPA: {error}");
        }
    }
    match result {
        Ok(bundle) => {
            let _ = db::update_job_status(&state.db, job_id, if bundle.is_some() { "done" } else { "cancelled" }, None).await;
            info!("Job {job_id} finished");
        }
        Err(e) => {
            let msg = e.to_string();
            error!("Job {job_id} failed: {msg}");
            let _ = db::update_job_status(&state.db, job_id, "failed", Some(&msg)).await;
        }
    }
}

struct JobResult {
    bundle: String,
    signature: Option<crate::server::sideload::InstalledSignature>,
    profile_expires_at: i64,
    profiles: Vec<sideload::ProfileDetail>,
    package: Option<sideload::IpaInfo>,
}

async fn run_job(state: &AppState, req: &JobRequest) -> anyhow::Result<Option<JobResult>> {
    let app = db::get_app(&state.db, &req.app_id).await?
        .ok_or_else(|| anyhow::anyhow!("App no longer exists"))?;
    let (serial, repair, extensions): (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT signing_serial, signing_repair, signed_extension_ids FROM apps WHERE id = ?"
    ).bind(&req.app_id).fetch_one(&state.db).await?;
    let (use_main_profile, usb_only): (bool, bool) = sqlx::query_as(
        "SELECT COALESCE(j.use_main_profile, a.use_main_profile), j.usb_only
         FROM jobs j JOIN apps a ON a.id=j.app_id WHERE j.id=?"
    ).bind(&req.job_id).fetch_one(&state.db).await?;
    if matches!(req.kind, JobKind::Repair) && repair.is_none() {
        return Ok(None);
    }
    let device = db::get_device(&state.db, &req.device_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Device {} not found", req.device_id))?;

    let account_row = sqlx::query!(
        "SELECT apple_id, session_blob FROM apple_accounts WHERE id = ?",
        req.account_id
    )
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| anyhow::anyhow!("Account {} not found", req.account_id))?;

    let apple_id = state.crypto.open_account_name(&account_row.apple_id)?;
    let anisette_url = state.anisette_url.read().await.clone();

    let extension_ids = if !device.is_tvos() && matches!(req.kind, JobKind::Refresh) && repair.is_none() {
        match extensions {
            Some(ids) => serde_json::from_str::<Vec<String>>(&ids).ok(),
            None => {
                let path = app.ipa_path.clone();
                if tokio::task::spawn_blocking(move || path.is_some_and(|path|
                    matches!(sideload::archive_has_extensions(&path), Ok(false)))).await? {
                    Some(Vec::new())
                } else {
                    // A legacy install with extensions needs one full install to discover the signed IDs.
                    None
                }
            }
        }
    } else { None };
    if let Some(extension_ids) = extension_ids {
        let job_id = req.job_id.clone();
        let _ = db::update_job_progress(&state.db, &job_id, 0, "refreshing").await;

        match crate::server::sideload::refresh_provisioning_profile(
            &state.db,
            &state.crypto,
            &apple_id,
            &account_row.session_blob,
            &device,
            &app.bundle_id,
            &extension_ids,
            use_main_profile,
            usb_only,
            serial.as_deref(),
            &anisette_url,
        )
        .await
        {
            Ok(profiles) => {
                let profile_expires_at = sideload::earliest_profile(&profiles)?;
                let _ = db::update_job_progress(&state.db, &job_id, 100, "refreshing").await;
                return Ok(Some(JobResult { bundle: app.bundle_id, signature: None, profile_expires_at,
                    profiles, package: None }));
            }
            Err(e) if e.is::<sideload::PairingUnreachable>() || sideload::is_account_failure(&e) => return Err(e),
            Err(e) => {
                warn!("Job {job_id}: profile refresh failed, falling back to full install: {e}");
            }
        }
    }

    let ipa_path = match &req.kind {
        JobKind::Install { ipa_path, .. } => ipa_path.clone(),
        JobKind::Refresh | JobKind::Repair => app.ipa_path
            .ok_or_else(|| anyhow::anyhow!("App has no stored IPA"))?,
    };

    let package = if matches!(req.kind, JobKind::Install { .. }) {
        Some(crate::server::library::package_on_disk(&ipa_path).await?)
    } else { None };
    let expected_bundle = match &req.kind {
        JobKind::Install { expected_bundle, .. } => expected_bundle.as_deref(),
        _ => app.installed_at.map(|_| app.bundle_id.as_str()),
    };
    let db = state.db.clone();
    let job_id = req.job_id.clone();
    let signed = crate::server::sideload::install_ipa(
        &state.db,
        &state.crypto,
        &apple_id,
        &account_row.session_blob,
        &device,
        &ipa_path,
        expected_bundle,
        &anisette_url,
        use_main_profile,
        usb_only,
        move |progress, stage| {
            let db = db.clone();
            let job_id = job_id.clone();
            tokio::spawn(async move {
                let _ =
                    crate::server::db::update_job_progress(&db, &job_id, progress as i64, stage)
                        .await;
            });
        },
    ) .await?;
    Ok(Some(JobResult {
        bundle: signed.bundle_id.clone(),
        profile_expires_at: signed.profile_expires_at,
        profiles: signed.profiles.clone(),
        package,
        signature: Some(signed),
    }))
}


#[cfg(test)]
mod usb_scheduling_tests {
    use super::*;
    use crate::server::{config::Config, crypto::Crypto};

    #[tokio::test]
    #[ignore = "requires a trusted iPhone; does not sign or install anything"]
    async fn attached_phone_enqueues_only_due_apps_in_isolated_database() {
        let udid = std::env::var("TAILSCALERELAY_TEST_UDID").expect("Set TAILSCALERELAY_TEST_UDID");
        let usb = sideload::usb_devices().await.unwrap().into_iter()
            .find(|device| sideload::normalized_udid(&device.udid) == sideload::normalized_udid(&udid))
            .expect("Registered iPhone is not on USB");
        assert!(sideload::usb_installation_ready(&usb).await);
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for (id, serial) in [("phone", udid.as_str()), ("other", "unattached-fixture")] {
            sqlx::query("INSERT INTO devices (id, name, udid, ip, pairing_blob) VALUES (?, 'Test', ?, '127.0.0.1', X'00')")
                .bind(id).bind(serial).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO apple_accounts (id, apple_id, session_blob) VALUES ('account', 'test@example.invalid', X'00')")
            .execute(&pool).await.unwrap();
        let phone = db::get_device(&pool, "phone").await.unwrap().unwrap();
        let mut installed: Vec<_> = sideload::list_installed_bundle_ids(&phone, &Crypto::new([0; 32]))
            .await.unwrap().into_iter().collect();
        installed.sort_unstable();
        assert!(installed.len() >= 2);
        let now = chrono::Utc::now().timestamp();
        for (id, device, bundle, days) in [("due", "phone", &installed[0], 2),
                                            ("fresh", "phone", &installed[1], 6),
                                            ("other-due", "other", &installed[0], 2)] {
            sqlx::query("INSERT INTO apps (id, device_id, bundle_id, display_name, ipa_path, account_id, installed_at, profile_expires_at)
                         VALUES (?, ?, ?, 'Test', 'test.ipa', 'account', ?, ?)")
                .bind(id).bind(device).bind(bundle).bind(now).bind(now + days * 86400).execute(&pool).await.unwrap();
        }
        let (tx, mut rx) = mpsc::channel(8);
        let state = AppState::new(pool, Config::default(), [0; 32], tx, String::new());
        let attached = HashSet::from([sideload::normalized_udid(&udid)]);
        check_and_enqueue(&state, 7200, Some(&attached)).await;
        let job = rx.try_recv().expect("The due app must be scheduled immediately");
        assert_eq!(job.app_id, "due");
        assert!(matches!(job.kind, JobKind::Refresh));
        assert!(rx.try_recv().is_err(), "Fresh and unattached apps must stay out of the queue");
        check_and_enqueue(&state, 7200, Some(&attached)).await;
        assert!(rx.try_recv().is_err(), "Do not queue duplicate refreshes");
    }
}
