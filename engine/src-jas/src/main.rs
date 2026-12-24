#[cfg(feature = "ssr")]
mod local_access;

#[cfg(feature = "ssr")]
#[tokio::main]
async fn main() {
    use axum::Router;
    use leptos::prelude::*;
    use leptos_axum::{generate_route_list, LeptosRoutes};
    use tokio::sync::mpsc;
    use tracing::info;

    use jas::{
        app::App,
        server::{
            config::Config,
            db::create_pool,
            mdns::run_mdns,
            scheduler::{run_scheduler, run_workers},
            state::AppState,
        },
    };

    // Both ring and aws-lc-rs end up enabled in the dependency tree, so rustls
    // can't pick a default and reqwest panics on first use without this.
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("Failed to install rustls crypto provider");

    // Load config.
    let config = Config::load();

    // Init logging.
    let log_level = config.server.log_level.clone();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(&log_level)),
        )
        .init();

    info!("JAS starting");

    // Create DB pool and run migrations.
    let pool = create_pool(&config).await.expect("Database init failed");
    info!("Database ready at {}", config.storage.database_path);
    sqlx::query(
        "UPDATE jobs SET status = 'failed', finished_at = unixepoch(),
                         error = 'TailscaleRelay restarted. Retry the operation from Apps.'
         WHERE status IN ('queued', 'running')",
    ).execute(&pool).await.expect("Could not recover interrupted jobs");

    let anisette_url = sqlx::query_scalar!(
        "SELECT value FROM sideload_storage WHERE key = '_server/anisette_url'"
    )
    .fetch_optional(&pool)
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| {
        std::env::var("TAILSCALERELAY_ANISETTE_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "https://new.ani.sidestore.io".to_string())
    });
    info!("Anisette server: {anisette_url}");

    // Derive encryption key.
    let key = config.secret_key_bytes().expect("Invalid TailscaleRelay service key");

    // Job queue channel.
    let (job_tx, job_rx) = mpsc::channel::<jas::server::state::JobRequest>(256);

    let app_state = AppState::new(pool, config.clone(), key, job_tx, anisette_url);

    jas::server::batches::recover(&app_state).await.expect("Could not recover interrupted batches");

    if let Some(inbox) = std::env::var_os("TAILSCALERELAY_IPA_INBOX_DIR") {
        let preference = std::env::var_os("TAILSCALERELAY_IPA_INBOX_CONFIG").map(std::path::PathBuf::from);
        tokio::spawn(jas::server::inbox::watch(app_state.clone(), inbox.into(), preference));
    }

    // Spawn the refresh scheduler.
    {
        let state = app_state.clone();
        tokio::spawn(run_scheduler(state));
    }

    // Spawn the job worker pool.
    {
        let state = app_state.clone();
        tokio::spawn(run_workers(state, job_rx));
    }

    // Spawn the mDNS browser. It self-exits if discovery.mdns_enabled = false.
    {
        let state = app_state.clone();
        tokio::spawn(run_mdns(state));
    }

    // Build Leptos + Axum router.
    let conf = get_configuration(None).unwrap();
    let addr: std::net::SocketAddr = config.server.bind.parse().expect("Invalid TailscaleRelay engine address");
    assert!(addr.ip() == std::net::Ipv4Addr::LOCALHOST, "TailscaleRelay engine requires a loopback address");
    let access = std::sync::Arc::new(local_access::LocalAccess::new(
        std::env::var("TAILSCALERELAY_ENGINE_TOKEN").expect("Missing TailscaleRelay engine credential"),
        addr.port(),
    ).expect("Invalid TailscaleRelay engine credential"));
    let leptos_options = conf.leptos_options;
    let routes = generate_route_list(App);

    {
        let state = app_state.clone();
        let leptos_options = leptos_options.clone();
        let export_state = app_state.clone();
        let app = Router::new()
            .route("/api/tailscalerelay/export-ipa", axum::routing::post(
                move |peer, headers, body| jas::server::export::export_ipa(export_state, peer, headers, body)
            ).layer(axum::extract::DefaultBodyLimit::max(512 * 1024 * 1024)))
            .leptos_routes_with_context(
                &leptos_options,
                routes,
                move || {
                    provide_context(state.clone());
                },
                {
                    let leptos_options = leptos_options.clone();
                    move || jas::app::shell(leptos_options.clone())
                },
            )
            .fallback(leptos_axum::file_and_error_handler(jas::app::shell))
            .with_state(leptos_options)
            .merge(jas::server::library::routes(app_state.clone()))
            .layer(axum::middleware::from_fn_with_state(access, local_access::require));

        info!("Listening on http://{addr}");
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
    }
}

#[cfg(not(feature = "ssr"))]
pub fn main() {}
