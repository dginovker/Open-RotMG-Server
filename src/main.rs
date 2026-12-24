mod account_save;
mod audit;
mod backup;
mod behavior;
mod bots;
mod clock;
mod condition;
mod config;
mod content;
mod crypto;
mod desktop_metadata;
mod dungeon;
mod encounter;
mod endgame;
mod lag_log;
mod loot;
mod navigation;
mod performance;
mod quest;
mod server;
mod state_lock;
mod store;
mod supervision;
mod terrain;
#[cfg(windows)]
mod windows_publication;
mod wire;
mod world;
use anyhow::{Context, Result, ensure};
use rand::RngCore;
use std::sync::Arc;

// Background saves may outlive a failed drain; only process exit releases desktop ownership.
static STATE_LOCK: std::sync::OnceLock<state_lock::StateLock> = std::sync::OnceLock::new();

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if desktop_metadata::run(&args)? {
        return Ok(());
    }
    if terrain::prepare::run(&args)? {
        return Ok(());
    }
    let runtime = tokio::runtime::Runtime::new()?;
    let thinking = bots::runtime::thinking_runtime()?;
    let result = runtime.block_on(serve(args, thinking.handle().clone()));
    thinking.shutdown_timeout(std::time::Duration::from_secs(5));
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    result
}
fn validate_client_assets(client: &std::path::Path) -> Result<()> {
    for file in ["index.html", "vendor/ruffle.js"] {
        ensure!(
            client.join(file).is_file(),
            "missing client asset {file}; run ./run.sh to download and prepare the local client"
        );
    }
    Ok(())
}
async fn serve(args: Vec<String>, thinking: tokio::runtime::Handle) -> Result<()> {
    if account_save::run(&args).await? {
        return Ok(());
    }
    if backup::run(&args).await? {
        return Ok(());
    }
    let started = std::time::Instant::now();
    let filter = match std::env::var("RUST_LOG") {
        Ok(v) => tracing_subscriber::EnvFilter::try_new(v)?,
        Err(std::env::VarError::NotPresent) => {
            tracing_subscriber::EnvFilter::new("openrotmg=info,lag=info")
        }
        Err(e) => return Err(e.into()),
    };
    use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};
    // Lag records also go to a capped file because journald drops messages under load.
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().json().with_filter(filter))
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(|| lag_log::Writer)
                .with_filter(
                    tracing_subscriber::filter::Targets::new()
                        .with_target("lag", tracing::Level::INFO),
                ),
        )
        .init();
    supervision::install_panic_hook();
    let (config, dev_control) = config::Config::load(&args)?;
    tracing::info!(
        platform = std::env::consts::OS,
        linux_host_metrics = cfg!(target_os = "linux"),
        linux_bot_thread_priority = cfg!(target_os = "linux"),
        "runtime platform capabilities"
    );
    let client = config.client;
    let state = config.state;
    tracing::info!(address=%config.bind, state=%state.display(), client=%client.display(), data=%config.data.display(), "local environment selected");
    std::fs::create_dir_all(&state)?;
    let dialogue = bots::dialogue::Service::configured(config.bot_llm, &state)?;
    if config.desktop {
        STATE_LOCK
            .set(state_lock::StateLock::acquire(&state)?)
            .map_err(|_| anyhow::anyhow!("desktop state lock already initialized"))?;
        tracing::info!(state=%state.display(), "desktop state lock acquired");
        account_save::forget_passwords(&state)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700))?;
    }
    let operational = match &config.operational_state {
        Some(path) => {
            std::fs::create_dir_all(path)?;
            ensure!(
                !std::fs::symlink_metadata(path)?.file_type().is_symlink(),
                "operational state directory must not be linked"
            );
            path.clone()
        }
        None => state.clone(),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&operational, std::fs::Permissions::from_mode(0o700))?;
    }
    let lag = lag_log::open(&operational)?;
    lag_log::observe_host(operational.clone())?;
    tracing::info!(directory=%lag.display(), "lag log opened");
    validate_client_assets(&client)?;
    ensure!(
        client.join("client.swf").is_file(),
        "missing reference client {}; run ./run.sh to download the pinned client",
        client.join("client.swf").display()
    );
    let mut content = content::Content::load(&config.data)?;
    let game_data = content::game::GameData::load(&config.data, &content)?;
    for definition in game_data.definitions.values() {
        behavior::validate(definition)?;
    }
    tracing::info!(fingerprint=%game_data.fingerprint, definitions=game_data.definitions.len(), reachable=game_data.reachable.len(), worlds=game_data.worlds.len(), "XML game data compiled and linked before store startup");
    content.game = Some(Arc::new(game_data));
    world::World::xml_validate_content(&content)?;
    if let Some(path) = std::env::var_os("OPENROTMG_REVIEWED_ACCOUNTS") {
        content::reviews::watch(path.into(), content.reviewed_accounts.clone())?;
    }
    let content = Arc::new(content);
    if let Some(backup) = &config.pre_migration_backup {
        account_save::pre_migration_backup(
            &state,
            backup,
            &content,
            STATE_LOCK
                .get()
                .context("startup backup requires the desktop state lock")?,
        )?;
    }
    let keys = Arc::new(crypto::Keys::load(&operational)?);
    let swf = Arc::new(keys.client(&client.join("client.swf"))?);
    if config.test_state {
        ensure!(
            !state.join("game.db").exists(),
            "--test-state refuses an existing game database; resume an owned prepared save with --state and --dev-control"
        );
        use std::io::Write;
        let mut marker = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(state.join("testing.json"))?;
        marker.write_all(br#"{"schema":1,"provenance":"prepared"}"#)?;
        marker.sync_all()?;
    }
    let testing = server::testing::Testing::open(&state)?;
    ensure!(
        testing.is_none() || dev_control,
        "prepared test state requires --dev-control"
    );
    ensure!(
        testing.is_none() || !config.shore_bots,
        "prepared sessions require --no-shore-bots or shore_bots:false; spawn every controller explicitly"
    );
    let store = store::Store::open(&state.join("game.db"), &content)?;
    let supervisor = supervision::Supervisor::recovered(
        operational.join("last-critical-incident.json"),
        &store,
    )?;
    let directory = match &testing {
        Some(_) => world::Directory::prepared(
            content.clone(),
            config.max_players,
            config.realm_seed,
            config.realm_count,
        )?,
        None => world::Directory::with_seed(
            content.clone(),
            config.max_players,
            config.realm_seed,
            config.realm_count,
        )?,
    };
    if let Some(testing) = &testing {
        directory.clock.set_paused(true);
        testing.bind_shared_active_clock(&directory.clock)?;
    }
    let world = world::Handle::supervised(directory, supervisor);
    let control = if dev_control {
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let path = state.join("control.token");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        opts.open(&path)?.write_all(token.as_bytes())?;
        tracing::info!(token_file=%path.display(),"loopback script control enabled");
        Some(token)
    } else {
        None
    };
    let app = server::App {
        started,
        thinking,
        testing,
        diagnostics: Arc::new(server::diagnostics::Diagnostics::open(
            operational.join("bug-reports"),
        )?),
        store,
        world,
        keys,
        content,
        swf,
        browser_links: Arc::new(server::browser_link::Service::from_env(&config.origin)?),
        email: server::email::Service::configured()?,
        origin: config.origin,
        native: config.native,
        bot_view_origin: config.bot_view_origin,
        sfx: config.data.join("sfx"),
        max_players: config.max_players,
        behind_proxy: config.behind_proxy,
        shore_bots: config.shore_bots,
        bot_population: config.bot_population,
        bot_veterans: config.bot_veterans,
        bot_session_seconds: config.bot_session_seconds,
        dialogue,
        society: Arc::default(),
        cctv: Arc::default(),
        requests: Arc::default(),
        picture_reads: Arc::default(),
        connections: Arc::new(tokio::sync::Semaphore::new(config.max_players * 2)),
        control,
        moderation: server::moderation::Moderation::configured()?,
        discord_link_token: match std::env::var("DISCORD_LINK_TOKEN_FILE") {
            Ok(path) => {
                let token = std::fs::read_to_string(path)?;
                ensure!(
                    token.trim().len() == 64 && token.trim().bytes().all(|b| b.is_ascii_hexdigit()),
                    "invalid Discord link API credential"
                );
                Some(token.trim().to_string())
            }
            Err(std::env::VarError::NotPresent) => None,
            Err(error) => return Err(error.into()),
        },
        owners: Arc::default(),
        admission_started: Arc::default(),
        admission: Arc::default(),
        authentication: Arc::default(),
        guild_actions: Arc::default(),
        gold_updates: Arc::default(),
        name_claims: Arc::default(),
        bots: Arc::default(),
        #[cfg(test)]
        persona_departure_gate: Arc::default(),
        shutdown: tokio::sync::watch::channel(false).0,
    };
    server::serve(
        app,
        config.bind,
        client,
        config.desktop,
        config.client_generation,
    )
    .await
}
