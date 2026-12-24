use sqlx::{migrate::MigrateDatabase, sqlite::SqliteConnectOptions, SqlitePool};
use std::str::FromStr;

use crate::server::{config::Config, crypto::Crypto};

pub mod storage;

pub async fn create_pool(cfg: &Config) -> sqlx::Result<SqlitePool> {
    let db_path = &cfg.storage.database_path;

    if !sqlx::Sqlite::database_exists(db_path)
        .await
        .unwrap_or(false)
    {
        sqlx::Sqlite::create_database(db_path).await?;
    }

    let opts = SqliteConnectOptions::from_str(&format!("sqlite:{db_path}"))?
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .foreign_keys(true);

    let pool = SqlitePool::connect_with(opts).await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub udid: String,
    pub ip: String,
    pub port: i64,
    pub pairing_blob: Vec<u8>,
    pub last_seen: Option<i64>,
    pub discovery: String,
    pub mdns_ip: Option<String>,
    pub mdns_seen_at: Option<i64>,
}

impl DeviceRow {
    pub fn is_tvos(&self) -> bool {
        self.discovery == super::tvos::DISCOVERY
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AccountRow {
    pub id: String,
    pub apple_id: String,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct AppRow {
    pub id: String,
    pub device_id: String,
    pub bundle_id: String,
    pub display_name: String,
    pub version: Option<String>,
    pub ipa_path: Option<String>,
    pub account_id: Option<String>,
    pub installed_at: Option<i64>,
    pub last_refreshed: Option<i64>,
    pub refresh_enabled: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobRow {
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

pub async fn list_devices(pool: &SqlitePool) -> sqlx::Result<Vec<DeviceRow>> {
    sqlx::query_as!(
        DeviceRow,
        r#"SELECT id, name, udid, ip, port, pairing_blob, last_seen, discovery, mdns_ip, mdns_seen_at
           FROM devices ORDER BY name"#
    )
    .fetch_all(pool)
    .await
}

pub async fn get_device(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<DeviceRow>> {
    sqlx::query_as!(
        DeviceRow,
        r#"SELECT id, name, udid, ip, port, pairing_blob, last_seen, discovery, mdns_ip, mdns_seen_at
           FROM devices WHERE id = ?"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub async fn update_device_mdns_ip(pool: &SqlitePool, id: &str, ip: &str) -> sqlx::Result<()> {
    let now = chrono::Utc::now().timestamp();
    sqlx::query!(
        "UPDATE devices SET mdns_ip = ?, mdns_seen_at = ? WHERE id = ?",
        ip,
        now,
        id
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_device(
    pool: &SqlitePool,
    id: &str,
    name: &str,
    udid: &str,
    ip: &str,
    port: i64,
    pairing_blob: &[u8],
    discovery: &str,
) -> sqlx::Result<()> {
    sqlx::query!(
        r#"INSERT INTO devices (id, name, udid, ip, port, pairing_blob, discovery)
           VALUES (?, ?, ?, ?, ?, ?, ?)"#,
        id,
        name,
        udid,
        ip,
        port,
        pairing_blob,
        discovery
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn update_device_ip(pool: &SqlitePool, id: &str, ip: &str) -> sqlx::Result<()> {
    sqlx::query!("UPDATE devices SET ip = ? WHERE id = ?", ip, id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn update_device_pairing(pool: &SqlitePool, id: &str, blob: &[u8]) -> sqlx::Result<()> {
    sqlx::query!("UPDATE devices SET pairing_blob = ? WHERE id = ?", blob, id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_device(pool: &SqlitePool, id: &str) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM devices WHERE id = ?", id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_accounts(pool: &SqlitePool, crypto: &Crypto) -> anyhow::Result<Vec<AccountRow>> {
    let mut accounts = sqlx::query_as!(
        AccountRow,
        r#"SELECT id, apple_id, team_id, team_name FROM apple_accounts ORDER BY apple_id"#
    )
    .fetch_all(pool)
    .await?;
    for account in &mut accounts {
        account.apple_id = crypto.open_account_name(&account.apple_id)?;
    }
    accounts.sort_by(|left, right| left.apple_id.cmp(&right.apple_id));
    Ok(accounts)
}

pub async fn get_account_session(
    pool: &SqlitePool,
    id: &str,
    crypto: &Crypto,
) -> sqlx::Result<Option<Vec<u8>>> {
    let row = sqlx::query!("SELECT session_blob FROM apple_accounts WHERE id = ?", id)
        .fetch_optional(pool)
        .await?;

    Ok(row.and_then(|r| crypto.decrypt(&r.session_blob).ok()))
}

pub async fn insert_account(
    pool: &SqlitePool,
    id: &str,
    apple_id: &str,
    session_blob: &[u8],
    team_id: Option<&str>,
    team_name: Option<&str>,
    crypto: &Crypto,
) -> sqlx::Result<()> {
    if std::env::var_os("TAILSCALERELAY_ENCRYPT_ACCOUNT_NAMES").is_some() {
        let name_prefix = crypto.account_name_prefix(apple_id);
        let protected = crypto.protect_account_name(apple_id);
        // Resolve the stable account ID inside this statement, including concurrent reconnects.
        sqlx::query(
            "INSERT INTO apple_accounts (id, apple_id, session_blob, team_id, team_name)
             VALUES (COALESCE((SELECT id FROM apple_accounts
                 WHERE apple_id = ? OR substr(apple_id, 1, 69) = ? LIMIT 1), ?), ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET apple_id = excluded.apple_id,
                 session_blob = excluded.session_blob, team_id = excluded.team_id,
                 team_name = excluded.team_name",
        ).bind(apple_id).bind(name_prefix).bind(id).bind(protected)
            .bind(session_blob).bind(team_id).bind(team_name).execute(pool).await?;
        return Ok(());
    }
    sqlx::query!(
        r#"INSERT INTO apple_accounts (id, apple_id, session_blob, team_id, team_name)
           VALUES (?, ?, ?, ?, ?)
           ON CONFLICT(apple_id) DO UPDATE SET
             session_blob = excluded.session_blob,
             team_id = excluded.team_id,
             team_name = excluded.team_name"#,
        id,
        apple_id,
        session_blob,
        team_id,
        team_name
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_account(pool: &SqlitePool, id: &str) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM apple_accounts WHERE id = ?", id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_apps_for_device(pool: &SqlitePool, device_id: &str) -> sqlx::Result<Vec<AppRow>> {
    sqlx::query_as!(
        AppRow,
        r#"SELECT id, device_id, bundle_id, display_name, version, ipa_path,
                  account_id, installed_at, last_refreshed,
                  refresh_enabled as "refresh_enabled: bool"
           FROM apps WHERE device_id = ? ORDER BY display_name"#,
        device_id
    )
    .fetch_all(pool)
    .await
}

pub async fn get_app(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<AppRow>> {
    sqlx::query_as!(
        AppRow,
        r#"SELECT id, device_id, bundle_id, display_name, version, ipa_path,
                  account_id, installed_at, last_refreshed,
                  refresh_enabled as "refresh_enabled: bool"
           FROM apps WHERE id = ?"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct Installation<'a> {
    pub use_main_profile: bool,
    pub info: &'a super::sideload::IpaInfo,
    pub account_id: &'a str,
    pub archive: Option<&'a str>,
}

/// Mark an app as successfully installed, rewriting `bundle_id` to the value
/// the device actually has (isideload appends the team ID to the original).
///
/// If another row on the same device already has the real bundle ID (e.g. a
/// prior install), the two rows are merged into that existing row and our row
/// is removed. Returns the surviving row's id. That way people can update.
pub async fn mark_app_installed(
    pool: &SqlitePool,
    app_id: &str,
    real_bundle_id: &str,
    signature: Option<(&str, &str)>,
    profile_expires_at: i64,
    extension_ids: Option<&[String]>,
    profiles: &[super::sideload::ProfileDetail],
    installation: Option<Installation<'_>>,
) -> sqlx::Result<String> {
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT device_id, bundle_id FROM apps WHERE id = ?",
    ).bind(app_id).fetch_optional(&mut *tx).await?;
    let Some((device_id, provisional_bundle_id)) = row else {
        return Ok(app_id.to_owned());
    };

    let mut target = app_id.to_owned();
    if provisional_bundle_id != real_bundle_id {
        if let Some(existing) = sqlx::query_scalar::<_, String>(
            "SELECT id FROM apps WHERE device_id = ? AND bundle_id = ? AND id != ?",
        ).bind(&device_id).bind(real_bundle_id).bind(app_id).fetch_optional(&mut *tx).await? {
            sqlx::query("UPDATE jobs SET app_id = ? WHERE app_id = ?")
                .bind(&existing).bind(app_id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM apps WHERE id = ?").bind(app_id).execute(&mut *tx).await?;
            target = existing;
        }
    }

    sqlx::query("UPDATE apps SET bundle_id = ?, installed_at = coalesce(installed_at, ?),
                                 last_refreshed = ?, profile_expires_at = ? WHERE id = ?")
        .bind(real_bundle_id).bind(now).bind(now).bind(profile_expires_at)
        .bind(&target).execute(&mut *tx).await?;
    if let Some(installation) = installation {
        sqlx::query("UPDATE apps SET display_name = ?, version = ?, ipa_path = ?, account_id = ?, use_main_profile = ? WHERE id = ?")
            .bind(&installation.info.display_name).bind(&installation.info.version)
            .bind(installation.archive).bind(installation.account_id).bind(installation.use_main_profile).bind(&target)
            .execute(&mut *tx).await?;
        if let Some(path) = installation.archive {
            sqlx::query(
                "INSERT INTO ipa_installations (app_id, package_id, installed_at)
                 SELECT ?, id, ? FROM ipa_packages WHERE path = ?
                 ON CONFLICT (app_id, package_id) DO UPDATE SET installed_at = excluded.installed_at",
            ).bind(&target).bind(now).bind(path).execute(&mut *tx).await?;
        }
    }
    if let Some((team, serial)) = signature {
        sqlx::query("UPDATE apps SET signing_team = ?, signing_serial = ?, signing_repair = NULL,
                                     signed_extension_ids = ? WHERE id = ?")
            .bind(team).bind(serial).bind(extension_ids.map(|ids| serde_json::json!(ids).to_string()))
            .bind(&target).execute(&mut *tx).await?;
    }
    if !profiles.is_empty() {
        sqlx::query("UPDATE apps SET profile_details = ? WHERE id = ?")
            .bind(serde_json::json!(profiles).to_string()).bind(&target).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(target)
}

pub async fn delete_app(pool: &SqlitePool, app_id: &str) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM apps WHERE id = ?", app_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_app_refresh(pool: &SqlitePool, app_id: &str, enabled: bool) -> sqlx::Result<()> {
    let v = enabled as i64;
    sqlx::query!(
        "UPDATE apps SET refresh_enabled = ? WHERE id = ?",
        v,
        app_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobWithContext {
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

/// Lists jobs for the queue view, most-recently-created first, with active
/// (running, then queued) jobs surfaced ahead of finished ones.
pub async fn list_jobs(pool: &SqlitePool, limit: i64) -> sqlx::Result<Vec<JobWithContext>> {
    let rows = sqlx::query(
        "SELECT j.id, j.app_id, a.display_name as app_name, a.device_id as device_id, \
                d.name as device_name, j.kind, j.status, j.error, j.started_at, \
                j.finished_at, j.progress, j.stage \
         FROM jobs j \
         JOIN apps a ON a.id = j.app_id \
         JOIN devices d ON d.id = a.device_id \
         ORDER BY CASE j.status WHEN 'running' THEN 0 WHEN 'queued' THEN 1 ELSE 2 END, \
                  j.rowid DESC \
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            use sqlx::Row;
            JobWithContext {
                id: r.get("id"),
                app_id: r.get("app_id"),
                app_name: r.get("app_name"),
                device_id: r.get("device_id"),
                device_name: r.get("device_name"),
                kind: r.get("kind"),
                status: r.get("status"),
                error: r.get("error"),
                started_at: r.get("started_at"),
                finished_at: r.get("finished_at"),
                progress: r.get("progress"),
                stage: r.get("stage"),
            }
        })
        .collect())
}

pub async fn get_job(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<JobRow>> {
    let row = sqlx::query(
        "SELECT id, app_id, kind, status, error, started_at, finished_at, progress, stage \
         FROM jobs WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| {
        use sqlx::Row;
        JobRow {
            id: r.get("id"),
            app_id: r.get("app_id"),
            kind: r.get("kind"),
            status: r.get("status"),
            error: r.get("error"),
            started_at: r.get("started_at"),
            finished_at: r.get("finished_at"),
            progress: r.get("progress"),
            stage: r.get("stage"),
        }
    }))
}

pub async fn update_job_progress(
    pool: &SqlitePool,
    id: &str,
    progress: i64,
    stage: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE jobs SET progress = ?, stage = ? WHERE id = ?")
        .bind(progress)
        .bind(stage)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn insert_job(pool: &SqlitePool, id: &str, app_id: &str, kind: &str) -> sqlx::Result<()> {
    let result = sqlx::query(
        "INSERT INTO jobs (id, app_id, kind, status)
         SELECT ?, ?, ?, 'queued' WHERE NOT EXISTS (
             SELECT 1 FROM jobs WHERE app_id = ? AND status IN ('queued', 'running', 'pending'))",
    ).bind(id).bind(app_id).bind(kind).bind(app_id).execute(pool).await?;
    if result.rows_affected() == 0 {
        return Err(sqlx::Error::Protocol("Another operation for this app is in progress.".into()));
    }
    Ok(())
}

pub async fn update_job_status(
    pool: &SqlitePool,
    id: &str,
    status: &str,
    error: Option<&str>,
) -> sqlx::Result<()> {
    let now = chrono::Utc::now().timestamp();
    if status == "running" {
        sqlx::query!(
            "UPDATE jobs SET status = ?, started_at = ? WHERE id = ?",
            status,
            now,
            id
        )
        .execute(pool)
        .await?;
    } else {
        sqlx::query!(
            "UPDATE jobs SET status = ?, error = ?, finished_at = ? WHERE id = ?",
            status,
            error,
            now,
            id
        )
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn apps_needing_refresh(
    pool: &SqlitePool,
    now: i64,
    window_days: i64,
    failure_backoff_secs: i64,
) -> sqlx::Result<Vec<AppRow>> {
    sqlx::query_as::<_, AppRow>(
        r#"SELECT id, device_id, bundle_id, display_name, version, ipa_path,
                  account_id, installed_at, last_refreshed, refresh_enabled
           FROM apps
           WHERE refresh_enabled = 1
             AND ipa_path IS NOT NULL
             AND account_id IS NOT NULL
             AND installed_at IS NOT NULL
             AND signing_repair IS NULL
             AND COALESCE(profile_expires_at, COALESCE(last_refreshed, installed_at) + 7 * 86400) < ?
             AND NOT EXISTS (
                 SELECT 1 FROM jobs WHERE app_id = apps.id AND status IN ('queued', 'running')
             )
             AND NOT EXISTS (
                 SELECT 1 FROM jobs WHERE app_id = apps.id AND kind = 'refresh' AND status = 'failed'
                   AND finished_at > ? AND instr(COALESCE(error, ''), ?) != 1
             )
           ORDER BY COALESCE(profile_expires_at, COALESCE(last_refreshed, installed_at) + 7 * 86400)"#,
    )
    .bind(now + window_days * 86400)
    .bind(now - failure_backoff_secs)
    .bind(crate::server::sideload::PAIRING_UNREACHABLE)
    .fetch_all(pool)
    .await
}

pub async fn record_unreachable_refresh(
    pool: &SqlitePool,
    app_id: &str,
    error: &str,
    now: i64,
    repeat_after_secs: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO jobs (id, app_id, kind, status, error, started_at, finished_at, stage)
         SELECT ?, ?, 'refresh', 'failed', ?, ?, ?, 'pairing-preflight'
         WHERE NOT EXISTS (
             SELECT 1 FROM jobs WHERE app_id = ? AND kind = 'refresh'
               AND (status IN ('queued', 'running') OR
                    (status = 'failed' AND instr(COALESCE(error, ''), ?) = 1 AND finished_at > ?))
         )",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(app_id)
    .bind(error)
    .bind(now)
    .bind(now)
    .bind(app_id)
    .bind(crate::server::sideload::PAIRING_UNREACHABLE)
    .bind(now - repeat_after_secs)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod renewal_tests {
    use super::*;
    use crate::server::sideload::PAIRING_UNREACHABLE;

    const NOW: i64 = 2_000_000_000;
    const DAY: i64 = 86_400;
    const RETRY: i64 = 7_200;

    async fn database() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query("INSERT INTO devices (id, name, udid, ip, pairing_blob) VALUES ('phone', 'Test', 'TEST', '127.0.0.1', X'00')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO apple_accounts (id, apple_id, session_blob) VALUES ('account', 'test@example.invalid', X'00')")
            .execute(&pool).await.unwrap();
        pool
    }

    async fn app(pool: &SqlitePool, id: &str, installed: i64, expires: Option<i64>) {
        sqlx::query("INSERT INTO apps (id, device_id, bundle_id, display_name, ipa_path, account_id, installed_at, profile_expires_at)
                     VALUES (?, 'phone', ?, ?, 'test.ipa', 'account', ?, ?)")
            .bind(id).bind(id).bind(id).bind(installed).bind(expires)
            .execute(pool).await.unwrap();
    }

    #[tokio::test]
    async fn profile_expiration_controls_the_three_day_window() {
        let pool = database().await;
        app(&pool, "legacy_due", NOW - 4 * DAY - 1, None).await;
        app(&pool, "legacy_boundary", NOW - 4 * DAY, None).await;
        app(&pool, "exact_due", NOW - DAY, Some(NOW + 3 * DAY - 1)).await;
        app(&pool, "exact_boundary", NOW - 5 * DAY, Some(NOW + 3 * DAY)).await;
        app(&pool, "exact_future", NOW - 5 * DAY, Some(NOW + 4 * DAY)).await;
        let due = apps_needing_refresh(&pool, NOW, 3, RETRY).await.unwrap();
        assert_eq!(due.len(), 2);
        assert!(due.iter().any(|app| app.id == "legacy_due"));
        assert!(due.iter().any(|app| app.id == "exact_due"));

        mark_app_installed(&pool, "exact_due", "exact_due", Some(("TEAM", "ABC")), NOW + 6 * DAY, Some(&["com.test.widget".into()]), &[], None)
            .await.unwrap();
        mark_app_installed(&pool, "exact_due", "exact_due", None, NOW + 7 * DAY, None, &[], None)
            .await.unwrap();
        let stored: (i64, String, String) = sqlx::query_as(
            "SELECT profile_expires_at, signing_serial, signed_extension_ids FROM apps WHERE id = 'exact_due'",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(stored, (NOW + 7 * DAY, "ABC".into(), r#"["com.test.widget"]"#.into()));
        assert_eq!(apps_needing_refresh(&pool, NOW, 3, RETRY).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn successful_library_installs_keep_the_previous_package() {
        use crate::server::sideload::{IpaInfo, ProfileDetail};
        let pool = database().await;
        app(&pool, "active", NOW, Some(NOW + DAY)).await;
        let mut info = IpaInfo {
            bundle_id: "active".into(), display_name: "Example".into(), version: None,
            build: None, minimum_os: None, platforms: Vec::new(), extensions: Vec::new(),
        };
        let profiles = [ProfileDetail { bundle_id: "active".into(), expires_at: NOW + 3 * DAY },
                        ProfileDetail { bundle_id: "active.widget".into(), expires_at: NOW + 2 * DAY }];
        for (version, path) in [("1.0", "first.ipa"), ("2.0", "second.ipa")] {
            sqlx::query("INSERT INTO ipa_packages (id, path, bundle_id, display_name, imported_at)
                         VALUES (?, ?, 'active', 'Example', ?)")
                .bind(version).bind(path).bind(NOW).execute(&pool).await.unwrap();
            info.version = Some(version.into());
            mark_app_installed(&pool, "active", "active", Some(("TEAM", "ABC")), NOW + 2 * DAY,
                Some(&["active.widget".into()]), &profiles,
                Some(Installation { info: &info, account_id: "account", archive: Some(path), use_main_profile: version == "2.0" }))
                .await.unwrap();
        }
        let current: (String, String, String, bool) = sqlx::query_as(
            "SELECT ipa_path, version, profile_details, use_main_profile FROM apps WHERE id = 'active'",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!((&current.0[..], &current.1[..]), ("second.ipa", "2.0"));
        assert!(current.2.contains("active.widget"));
        assert!(current.3);
        mark_app_installed(&pool, "active", "active", None, NOW + 6 * DAY, None, &profiles, None).await.unwrap();
        assert!(sqlx::query_scalar::<_, bool>("SELECT use_main_profile FROM apps WHERE id = 'active'").fetch_one(&pool).await.unwrap());
        let history: Vec<String> = sqlx::query_scalar(
            "SELECT package_id FROM ipa_installations WHERE app_id = 'active' ORDER BY package_id",
        ).fetch_all(&pool).await.unwrap();
        assert_eq!(history, vec!["1.0", "2.0"]);
    }

    #[tokio::test]
    async fn pairing_failure_does_not_block_next_poll_and_history_is_coalesced() {
        let pool = database().await;
        app(&pool, "due", NOW - 5 * DAY, Some(NOW + DAY)).await;
        let pairing = format!("{PAIRING_UNREACHABLE} Test TCP failure");
        record_unreachable_refresh(&pool, "due", &pairing, NOW, RETRY).await.unwrap();
        record_unreachable_refresh(&pool, "due", &pairing, NOW + 300, RETRY).await.unwrap();
        assert_eq!(apps_needing_refresh(&pool, NOW + 300, 3, RETRY).await.unwrap().len(), 1);
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(count, 1);
        record_unreachable_refresh(&pool, "due", &pairing, NOW + RETRY, RETRY).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(count, 2);

        insert_job(&pool, "job", "due", "refresh").await.unwrap();
        assert!(apps_needing_refresh(&pool, NOW + 300, 3, RETRY).await.unwrap().is_empty());
        sqlx::query("UPDATE jobs SET status = 'failed', error = 'Apple service unavailable', finished_at = ? WHERE id = 'job'")
            .bind(NOW).execute(&pool).await.unwrap();
        assert!(apps_needing_refresh(&pool, NOW + 300, 3, RETRY).await.unwrap().is_empty());
        assert_eq!(apps_needing_refresh(&pool, NOW + RETRY, 3, RETRY).await.unwrap().len(), 1);
    }
}
