use super::*;

pub(crate) fn fixture() -> (PathBuf, App) {
    fixture_with_control(false)
}
pub(crate) fn fixture_with_native_control() -> (PathBuf, App) {
    fixture_with_control(true)
}
fn fixture_with_control(native: bool) -> (PathBuf, App) {
    let dir = std::env::temp_dir().join(format!("session-actions-{}", rand::random::<u64>()));
    std::fs::create_dir(&dir).unwrap();
    let content = Arc::new(crate::world::test_content());
    let testing = native.then(|| {
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        std::fs::write(
            dir.join("testing.json"),
            br#"{"schema":1,"provenance":"prepared"}"#,
        )
        .unwrap();
        super::super::testing::Testing::open(&dir).unwrap().unwrap()
    });
    let directory = if native {
        crate::world::Directory::fixture(content.clone(), 16, 12351, Some(12351), 2)
    } else {
        crate::world::Directory::test_with_seed(
            std::path::Path::new("data"),
            content.clone(),
            16,
            12351,
        )
    }
    .unwrap();
    if let Some(testing) = &testing {
        directory.clock.set_paused(true);
        testing.bind_shared_active_clock(&directory.clock).unwrap();
    }
    let app = App {
        diagnostics: Arc::new(
            super::super::diagnostics::Diagnostics::open(dir.join("bug-reports")).unwrap(),
        ),
        started: std::time::Instant::now(),
        thinking: tokio::runtime::Handle::current(),
        testing,
        society: Arc::default(),
        cctv: Arc::default(),
        store: Store::open(&dir.join("game.db"), &content).unwrap(),
        world: Handle::spawn(directory),
        keys: Keys::fixture(&dir),
        content,
        swf: Arc::default(),
        origin: "http://127.0.0.1:1".into(),
        native: None,
        bot_view_origin: Some("http://127.0.0.1:1".into()),
        sfx: "data/sfx".into(),
        max_players: 16,
        behind_proxy: false,
        shore_bots: false,
        bot_population: 0,
        bot_veterans: 0,
        bot_traders: 0,
        config_file: None,
        bot_session_seconds: [1800, 5400],
        dialogue: None,
        requests: Arc::default(),
        picture_reads: Arc::default(),
        connections: Arc::new(tokio::sync::Semaphore::new(32)),
        control: None,
        discord_link_token: Some("a".repeat(64)),
        moderation: None,
        email: None,
        browser_links: Arc::default(),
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
    (dir, app)
}

async fn discord_feed_client(
    app: &App,
    dir: &std::path::Path,
    route: &str,
) -> (reqwest::Client, String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/internal/discord/{route}",
        listener.local_addr().unwrap()
    );
    let router = super::super::routes(app, dir.join("client"));
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (
        reqwest::Client::builder().no_proxy().build().unwrap(),
        url,
        server,
    )
}

async fn assert_discord_feed_denied(client: &reqwest::Client, url: &str, token: &str) {
    for request in [
        client.post(url),
        client.post(url).bearer_auth("wrong-token"),
        client
            .post(url)
            .bearer_auth(token)
            .header("forwarded", "for=127.0.0.1"),
    ] {
        let denied = request.json(&serde_json::json!({})).send().await.unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            denied.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"error": "account API authorization denied"})
        );
    }
}

#[tokio::test]
async fn discord_realm_feed_routes_require_private_link_auth() {
    for (feed, key) in [("realm-liches", "realms"), ("realm-events", "events")] {
        discord_realm_feed_requires_private_link_auth(feed, key).await;
    }
}

async fn discord_realm_feed_requires_private_link_auth(feed: &str, key: &str) {
    let (dir, app) = fixture();
    let (client, url, server) = discord_feed_client(&app, &dir, feed).await;
    let token = app.discord_link_token.as_ref().unwrap();
    assert_discord_feed_denied(&client, &url, token).await;
    let response = client.post(&url).bearer_auth(token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<serde_json::Value>().await.unwrap(),
        serde_json::json!({"epoch": crate::audit::run_id(), key: []})
    );
    server.abort();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

async fn prepare_discord_death(
    app: &App,
    controller: crate::world::Controller,
) -> crate::world::PendingDeath {
    use rand::SeedableRng;
    let account = app
        .store
        .list(format!("discord-death-{controller:?}"))
        .await
        .unwrap()
        .id;
    let class = crate::content::WIZARD;
    let mut ch = app
        .store
        .create(account, app.content.get(class).unwrap())
        .await
        .unwrap();
    ch.gain_experience(
        &app.content,
        20_000,
        &mut rand::rngs::StdRng::seed_from_u64(1),
    )
    .unwrap();
    ch.base[1..4].copy_from_slice(&app.content.classes[&class].caps[1..4]);
    ch.hp = 65;
    app.store.progress(ch.clone()).await.unwrap();
    app.world
        .in_world(-1)
        .call(move |w| {
            let id = w.enter(ch, None)?;
            let p = w.players.get_mut(&id).unwrap();
            p.controller = controller;
            let pos = p.pos;
            let map = Arc::make_mut(&mut w.map);
            let tile = pos.y as usize * map.width as usize + pos.x as usize;
            map.cells[tile].ground = 0x70;
            let lava = Arc::make_mut(&mut w.content)
                .hazards
                .get_mut(&0x70)
                .unwrap();
            lava.min = 30;
            lava.max = 30;
            for now in [100, 1300, 1900] {
                w.now = now;
                w.ground_damage(id, now as i32, pos)?;
            }
            w.now = 5000;
            Ok(w.pending_deaths_where(|player, _| player == id)
                .pop()
                .unwrap())
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn discord_deaths_route_requires_private_link_auth_and_returns_committed_human_death() {
    let (dir, app) = fixture_with_native_control();
    let death = prepare_discord_death(&app, crate::world::Controller::Human).await;
    assert_eq!(
        app.store.discord_deaths().unwrap(),
        serde_json::json!({"deaths": []})
    );
    let ch = death.character.clone();
    super::super::persist_death_inner(&app, death)
        .await
        .unwrap();
    let fame_xml = app.store.fame(ch.account, ch.id).await.unwrap();
    let receipt = roxmltree::Document::parse(&fame_xml).unwrap();
    let fame_field = |key| {
        receipt
            .descendants()
            .find(|n| n.has_tag_name(key))
            .unwrap()
            .text()
            .unwrap()
    };
    let fame: i32 = fame_field("TotalFame").parse().unwrap();
    assert!(fame > ch.fame);
    let died_at: u64 = fame_field("CreatedOn").parse().unwrap();

    let (client, url, server) = discord_feed_client(&app, &dir, "deaths").await;
    let token = app.discord_link_token.as_ref().unwrap();
    assert_discord_feed_denied(&client, &url, token).await;
    let response = client
        .post(url)
        .bearer_auth(token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(
        body,
        serde_json::json!({"deaths": [{
            "character": ch.id, "account": ch.account, "name": ch.name, "class": "Wizard", "level": 20,
            "maxed": 3, "fame": fame, "killed_by": "Lava", "hp_lost_last_second": 35, "died_at": died_at,
            "cheater": false,
        }]})
    );
    println!("discord_deaths_contract_example={body}");
    server.abort();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn discord_deaths_excludes_committed_autonomous_death() {
    let (dir, app) = fixture_with_native_control();
    let death = prepare_discord_death(&app, crate::world::Controller::Autonomous).await;
    let (account, character) = (death.character.account, death.character.id);
    super::super::persist_death_inner(&app, death)
        .await
        .unwrap();
    assert!(app.store.fame(account, character).await.is_ok());
    assert_eq!(
        app.store.discord_deaths().unwrap(),
        serde_json::json!({"deaths": []})
    );
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
