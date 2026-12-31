use std::net::SocketAddr;

use axum_server::tls_rustls::RustlsConfig;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use towncompute_service::{build_app, Config};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The helper agent needs no database and no .env file: dispatch it first.
    if std::env::args().nth(1).as_deref() == Some("helper-agent") {
        std::process::exit(towncompute_service::helper_agent::run().await);
    }
    // Machine-readable diagnostic check for agents and operators.
    if std::env::args().nth(1).as_deref() == Some("doctor") {
        let extra: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(doctor_command(&extra).await);
    }
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    // For the configure scripts: can the service listen on this text?
    if args.get(1).map(String::as_str) == Some("check-address") {
        let text = args.get(2).map(String::as_str).unwrap_or_default();
        std::process::exit(i32::from(text.parse::<SocketAddr>().is_err()));
    }
    if args.get(1).map(String::as_str) == Some("create-staff") {
        return create_staff_command(&args[2..]).await;
    }
    if args.get(1).map(String::as_str) == Some("reset-test-db") {
        return reset_test_db_command().await;
    }
    if args.get(1).map(String::as_str) == Some("restore") {
        return restore_command(&args[2..]).await;
    }

    let config = Config::from_env()?;
    let crypto = towncompute_service::crypto::Crypto::from_base64(&config.key_enc_key)?;

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    tracing::info!("migrations applied");

    // The installer starts LUCID on a free port and passes it here. Follow it
    // unless a staff member saved a different engine URL on purpose.
    if let Ok(lucid_url) = std::env::var("TOWNCOMPUTE_LUCID_URL") {
        towncompute_service::adopt_installer_lucid_url(&pool, &lucid_url).await?;
    }

    // HTTPS: env names win; otherwise the wizard's saved choice is used.
    type TlsRow = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<bool>,
    );
    let saved_tls: Option<TlsRow> = sqlx::query_as(
        "SELECT tls_mode, tls_cert_path, tls_key_path, acme_domain, acme_staging \
         FROM org_settings WHERE id",
    )
    .fetch_optional(&pool)
    .await?;
    let (mode, cert_path, key_path, acme_domain, acme_staging) =
        saved_tls.unwrap_or((None, None, None, None, None));
    // The port the quick-start sheet prints. With HTTPS on it is also the port
    // the service listens on (see `listen_addr`).
    let public_port: Option<i32> =
        sqlx::query_scalar("SELECT public_port FROM org_settings WHERE id")
            .fetch_optional(&pool)
            .await?
            .flatten();
    let tls = towncompute_service::choose_tls(
        config.tls_cert_path.clone(),
        config.tls_key_path.clone(),
        mode.as_deref(),
        cert_path.as_deref(),
        key_path.as_deref(),
        towncompute_service::AcmeChoice {
            domain: acme_domain.as_deref(),
            staging: acme_staging.unwrap_or(true),
        },
        &config.data_dir,
    );

    // Automatic HTTPS (ACME): one manager serves the http-01 challenges, the
    // admin routes and the renewal task.
    let acme = match towncompute_service::acme::AcmeSettings::load(&pool, &crypto).await? {
        Some(settings) if matches!(tls, towncompute_service::TlsChoice::Automatic { .. }) => {
            let manager = towncompute_service::acme::AcmeManager::new(
                pool.clone(),
                config.data_dir.clone(),
                settings,
            );
            manager.clone().spawn_challenge_listener();
            manager.spawn_renewal();
            towncompute_service::acme::AcmeSlot::new(Some(manager))
        }
        _ => towncompute_service::acme::AcmeSlot::new(None),
    };

    let state = towncompute_service::AppState {
        pool,
        crypto,
        default_model: config.default_model.clone(),
        cookie_secure: config.cookie_secure || tls.files().is_some(),
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()?,
        lucid_base_url: config.lucid_base_url.clone(),
        search_url: config.search_url.clone(),
        search_plan_model: config.search_plan_model.clone(),
        local_only_forced: config.local_only_forced,
        dashboard_dir: config.dashboard_dir.clone(),
        lucid_admin: towncompute_service::lucid_admin::LucidAdmin::from_env(),
        database_url: Some(config.database_url.clone()),
        data_dir: config.data_dir.clone(),
        trusted_proxies: towncompute_service::parse_trusted_proxies(
            &std::env::var("TOWNCOMPUTE_TRUSTED_PROXIES").unwrap_or_default(),
        ),
        tls: tls.clone(),
        acme: acme.clone(),
    };

    // Daily metrics and guest expiry at 00:05 local, checked every five minutes.
    let scheduler_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::metrics::run_scheduler(scheduler_state).await;
    });

    // System status and alerts every five minutes; the nightly backup check
    // looks at the clock once a minute.
    let health_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::health::run_scheduler(health_state).await;
    });
    let backup_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::backups::run_scheduler(backup_state).await;
    });
    // Chat retention: delete chats older than the organization's rule once an
    // hour, in batches, and write one records log line per run.
    let records_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::records::run_scheduler(records_state).await;
    });
    // Staff activity is kept for one year; the cleanup runs now and daily.
    let audit_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::audit::run_scheduler(audit_state).await;
    });
    // Read the release page once a day. It never downloads or installs.
    let update_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::updates::run_scheduler(update_state).await;
    });

    let app = build_app(state);
    let addr: SocketAddr = towncompute_service::listen_addr(&config.bind_addr, &tls, public_port)?;
    towncompute_service::lucid_control::set_served(tls.serving_files().is_some(), addr.port());
    match tls.serving_files() {
        Some((cert, key)) => {
            // Automatic HTTPS serves a self-signed certificate until the first
            // ACME certificate arrives; make sure the fallback exists.
            if let towncompute_service::TlsChoice::Automatic { domain, .. } = &tls {
                let (fallback_cert, fallback_key) =
                    towncompute_service::wizard::self_signed_paths(&config.data_dir);
                if !fallback_cert.is_file() || !fallback_key.is_file() {
                    towncompute_service::wizard::generate_self_signed(domain, &config.data_dir)?;
                }
            }
            towncompute_service::install_crypto_provider();
            let rustls = RustlsConfig::from_pem_file(cert, key).await?;
            // Let the ACME manager swap a new certificate in without a restart.
            if let Some(manager) = acme.get() {
                manager.set_reload(rustls.clone());
            }
            tracing::info!(%addr, "towncompute-service listening with TLS");
            axum_server::bind_rustls(addr, rustls)
                .serve(app.into_make_service_with_connect_info::<std::net::SocketAddr>())
                .await?;
        }
        _ => {
            let listener = TcpListener::bind(addr).await?;
            tracing::warn!(
                %addr,
                "towncompute-service is listening over plain HTTP; staff sign-in \
                 cookies and passwords can be read by anyone on this network. \
                 Turn on HTTPS in the setup wizard."
            );
            tracing::info!(%addr, "towncompute-service listening");
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await?;
        }
    }
    Ok(())
}

/// `towncompute-service doctor [--json] [--skip-db]`
///
/// Non-mutating readiness and sidecar integrity check. Never prints secrets.
async fn doctor_command(args: &[String]) -> i32 {
    let as_json = args.iter().any(|arg| arg == "--json");
    let skip_db = args.iter().any(|arg| arg == "--skip-db");
    if let Some(unknown) = args
        .iter()
        .find(|arg| arg.as_str() != "--json" && arg.as_str() != "--skip-db")
    {
        let msg = format!("unexpected argument {unknown}");
        if as_json {
            println!("{}", serde_json::json!({ "ok": false, "error": msg }));
        } else {
            eprintln!("doctor: {msg}");
        }
        return 2;
    }

    dotenvy::dotenv().ok();
    let data_dir = std::env::var("TOWNCOMPUTE_DATA_DIR")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("./data"));
    let access = towncompute_service::agent_access::AgentAccess::for_data_dir(&data_dir);
    let agent_check = access.doctor_status();
    let agent_ok = agent_check
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    let db_url = std::env::var("DATABASE_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let key_configured = std::env::var("TOWNCOMPUTE_KEY_ENC_KEY")
        .ok()
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let bind_addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let bind_addr_ok = bind_addr.parse::<SocketAddr>().is_ok();

    let (db_status, db_ok) = if skip_db {
        (
            serde_json::json!({ "checked": false, "configured": db_url.is_some(), "reachable": serde_json::Value::Null }),
            true,
        )
    } else if let Some(url) = db_url.as_deref() {
        let connect = async {
            let pool = PgPoolOptions::new()
                .max_connections(1)
                .acquire_timeout(std::time::Duration::from_secs(3))
                .connect(url)
                .await?;
            let _: i32 = sqlx::query_scalar("SELECT 1").fetch_one(&pool).await?;
            Ok::<(), sqlx::Error>(())
        };
        match tokio::time::timeout(std::time::Duration::from_secs(3), connect).await {
            Ok(Ok(())) => (
                serde_json::json!({ "checked": true, "configured": true, "reachable": true }),
                true,
            ),
            _ => (
                serde_json::json!({ "checked": true, "configured": true, "reachable": false }),
                false,
            ),
        }
    } else {
        (
            serde_json::json!({ "checked": true, "configured": false, "reachable": false }),
            false,
        )
    };

    let ok = agent_ok && bind_addr_ok && key_configured && db_ok;
    let report = serde_json::json!({
        "ok": ok,
        "product": "TownCompute",
        "version": env!("CARGO_PKG_VERSION"),
        "agent_ready_standard": towncompute_service::agent_access::STANDARD_VERSION,
        "bind_addr_valid": bind_addr_ok,
        "encryption_key_configured": key_configured,
        "database": db_status,
        "agent_access": agent_check,
    });

    if as_json {
        println!("{report}");
    } else {
        println!(
            "TownCompute {} doctor: {}",
            env!("CARGO_PKG_VERSION"),
            if ok { "OK" } else { "FAILED" }
        );
        println!(
            "  bind_addr valid: {}",
            if bind_addr_ok { "yes" } else { "no" }
        );
        println!(
            "  encryption key configured: {}",
            if key_configured { "yes" } else { "no" }
        );
        println!(
            "  database: {}",
            if skip_db {
                "skipped (--skip-db)"
            } else {
                match (
                    db_status["configured"].as_bool().unwrap_or(false),
                    db_status["reachable"].as_bool().unwrap_or(false),
                ) {
                    (true, true) => "reachable",
                    (true, false) => "configured, not reachable",
                    _ => "not configured",
                }
            }
        );
        println!(
            "  agent-access sidecar: {}",
            if agent_ok {
                "ok"
            } else {
                "corrupt or unreadable"
            }
        );
    }

    if ok {
        0
    } else {
        1
    }
}

/// `towncompute-service reset-test-db`
///
/// Test harness only: empties every app table in a *test* database so an
/// end-to-end run starts from a clean database. Refuses any other database.
async fn reset_test_db_command() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    let database = config
        .database_url
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default();
    if !database.contains("test") {
        return Err(format!("refusing to reset non-test database {database}").into());
    }
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    sqlx::query(
        "TRUNCATE password_resets, staff_invites, member_invites, member_credentials, \
         sessions, staff_credentials, encrypted_keys, accounts, guest_ledger, guests, \
         tool_api_keys, usage_receipts, allowance_log, credit_ledger, allowance_decisions, \
         chat_messages, chats, chat_keys, overflow_providers, router_events, daily_metrics, people, \
         backups, alert_events, problem_reports, records_log, lucid_actions, \
         lucid_peer_names, staff_two_step, staff_recovery_codes, login_challenges, \
         login_failures, login_lockouts, request_throttles, staff_audit_log, known_origins \
         RESTART IDENTITY CASCADE",
    )
    .execute(&pool)
    .await?;
    // A previous test may have pointed the local engine at a fake provider.
    // Put it back to the real local engine so end-to-end chats reach LUCID.
    let lucid_url = std::env::var("TOWNCOMPUTE_LUCID_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:11435/v1".to_string());
    sqlx::query(
        "UPDATE org_settings SET org_name = 'TownCompute', keep_chat_history = true, \
             chat_retention_days = NULL, local_only = false, \
             monthly_allowance_cents = 0, mode = 'report_only', \
             reminder_at_pct = 80, grace_days = 3, lucid_base_url = $1, \
             setup_step = 1, setup_completed_at = now(), public_host = NULL, \
             public_port = NULL, tls_mode = NULL, tls_cert_path = NULL, \
             tls_key_path = NULL, support_contact = NULL, \
             acme_domain = NULL, acme_email = NULL, acme_challenge = 'http-01', \
             acme_staging = true, acme_last_attempt_at = NULL, \
             acme_last_error = NULL, acme_cert_expires_at = NULL, \
             smtp_host = NULL, smtp_port = NULL, smtp_security = NULL, \
             smtp_username = NULL, smtp_password_ciphertext = NULL, \
             smtp_password_nonce = NULL, smtp_from_address = NULL, \
             smtp_from_name = NULL, \
             backup_folder = NULL, backup_keep_days = 14, \
             backup_daily_time = '02:30', backup_enabled = true, \
             email_last_ok_at = NULL, email_last_error = NULL, \
             email_last_error_at = NULL, reports_email_at = NULL, \
             require_two_step = false, \
             updated_at = now()",
    )
    .bind(&lucid_url)
    .execute(&pool)
    .await?;
    println!("reset test database {database}");
    Ok(())
}

/// `towncompute-service restore --file <dump> --into <new_db_name>`
///
/// Restores a backup into a database that does not exist yet, and prints the
/// steps to switch the service to it. Refuses to touch an existing database.
async fn restore_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = None;
    let mut into = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--file" => file = iter.next().cloned(),
            "--into" => into = iter.next().cloned(),
            other => return Err(format!("unexpected argument {other}").into()),
        }
    }
    let file = file.ok_or("restore requires --file")?;
    let into = into.ok_or("restore requires --into")?;

    let config = Config::from_env()?;
    towncompute_service::backups::restore_into_new_database(
        &config.database_url,
        std::path::Path::new(&file),
        &into,
    )
    .await?;

    println!("Restored {file} into the new database {into}.");
    println!("To use it:");
    println!("  1. Stop the TownCompute service.");
    println!("  2. Point its DATABASE_URL at the database {into} (keep the same host, user and password).");
    println!("  3. Start the service.");
    println!("Backups do not include the secret key TOWNCOMPUTE_KEY_ENC_KEY. Keep a copy of it in a safe place.");
    println!(
        "Without it, saved backup-provider keys and the email password must be entered again."
    );
    Ok(())
}

/// `towncompute-service create-staff --email <e> --name <n>`
///
/// The password is read from `TOWNCOMPUTE_NEW_STAFF_PASSWORD`, never from argv.
async fn create_staff_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut email = None;
    let mut display_name = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--email" => email = iter.next().cloned(),
            "--name" => display_name = iter.next().cloned(),
            other => return Err(format!("unexpected argument {other}").into()),
        }
    }
    let email = email.ok_or("create-staff requires --email")?;
    let display_name = display_name.ok_or("create-staff requires --name")?;
    let password = std::env::var("TOWNCOMPUTE_NEW_STAFF_PASSWORD")
        .map_err(|_| "create-staff requires TOWNCOMPUTE_NEW_STAFF_PASSWORD in the environment")?;
    if password.is_empty() {
        return Err("TOWNCOMPUTE_NEW_STAFF_PASSWORD must not be empty".into());
    }

    let config = Config::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;

    let person_id =
        towncompute_service::auth::create_staff(&pool, &email, &display_name, &password).await?;
    println!("created staff person {person_id} ({email})");
    Ok(())
}
