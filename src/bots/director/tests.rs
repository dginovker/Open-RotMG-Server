use super::*;

#[test]
fn blue_heavy_targets_keep_all_slots_and_class_relative_boundaries() {
    assert_eq!(targets(40), [4, 16, 16, 4]);
    assert_eq!(targets(1), [0, 1, 0, 0]);
    for population in 0..=85 {
        assert_eq!(targets(population).iter().sum::<usize>(), population);
    }
    for (stars, band) in [(0, 1), (12, 1), (13, 2), (25, 2), (26, 3), (65, 3)] {
        assert_eq!(rank_band("persona:v1:test", stars, 13), band);
    }
    assert_eq!(rank_band("guest:v1:1", 5, 13), 0);
}

#[tokio::test]
async fn population_uses_persisted_ranks_and_never_fills_missing_bands_with_veterans() {
    for exhausted in [false, true] {
        let (_dir, mut app) = crate::server::test_app();
        (app.bot_population, app.max_players) = (10, 10 + HUMAN_HEADROOM);
        let classes = app.content.classes.len() as i32;
        if exhausted {
            for mut profile in persona::PERSONAS
                .iter()
                .copied()
                .filter(|p| p.stars < classes)
            {
                // Catalog labels must not override an account's preserved, later career.
                profile.stars += classes * 2;
                runtime::persona_character(&app, profile).await.unwrap();
            }
        }
        start(&app).await.unwrap();
        let expected = if exhausted {
            [1, 0, 4, 1]
        } else {
            [1, 4, 4, 1]
        };
        let mut accounts = Vec::new();
        for selector in crate::bots::profiles() {
            let guest = selector.starts_with("guest:v1:");
            let identity = if guest {
                selector.to_owned()
            } else {
                format!("persona:v1:{selector}")
            };
            if let Some(account) = app.store.shore_account(identity).await.unwrap() {
                accounts.push((guest, account));
            }
        }
        tokio::time::timeout(Duration::from_secs(15), async {
            while accounts
                .iter()
                .filter(|(_, account)| app.cctv.account_session(*account).is_some())
                .count()
                < expected.iter().sum::<usize>()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let mut counts = [0usize; 4];
        for &(guest, account) in &accounts {
            if app.cctv.account_session(account).is_some() {
                let stars = app.store.account_stars(account).await.unwrap();
                let band = if guest {
                    0
                } else if stars < classes {
                    1
                } else if stars < classes * 2 {
                    2
                } else {
                    3
                };
                counts[band] += 1;
            }
        }
        app.shutdown.send_replace(true);
        tokio::time::timeout(Duration::from_secs(15), async {
            while accounts
                .iter()
                .any(|(_, account)| app.cctv.account_session(*account).is_some())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(counts, expected, "exhausted low-rank pool: {exhausted}");
        assert!(app.world.supervisor.latest().unwrap().is_none());
    }
}

#[tokio::test]
async fn population_skips_a_persona_whose_earlier_session_still_holds_the_account() {
    let (_dir, mut app) = crate::server::test_app();
    app.bot_population = 1;
    let character = runtime::persona_character(&app, persona::PERSONAS[0])
        .await
        .unwrap();
    let held = app.claim(character.account).unwrap();
    let (done, _departed) = mpsc::channel(1);
    let mut online = BTreeMap::new();
    let resting = persona::PERSONAS[1..]
        .iter()
        .chain(persona::GUESTS.iter())
        .map(|p| (p.identity, app.world.clock.now() + Duration::from_secs(60)))
        .collect();
    // Live: "account already has an active session" here terminated the bot-population worker.
    fill(
        &app,
        &done,
        &mut online,
        &mut Veterans::new(),
        &Traders::default(),
        &resting,
    )
    .await
    .unwrap();
    assert!(online.is_empty());
    drop(held);
}

#[tokio::test]
async fn drain_blocks_population_writes_and_shutdown_is_not_a_critical_exit() {
    let (_dir, mut app) = crate::server::test_app();
    app.bot_population = 1;
    let profile = persona::PERSONAS[0];
    let character = runtime::persona_character(&app, profile).await.unwrap();
    let (done, mut departed) = mpsc::channel(1);
    done.send(Departure {
        profile,
        account: character.account,
        retire: true,
    })
    .await
    .unwrap();
    let mut online = BTreeMap::from([(profile.identity, character.account)]);
    let mut resting = BTreeMap::new();
    lifecycle::drain::prepare(&app);
    maintain(
        &app,
        &done,
        &mut departed,
        &mut online,
        &mut Veterans::new(),
        &mut Traders::default(),
        &mut resting,
    )
    .await
    .unwrap();
    assert_eq!(departed.len(), 1);
    assert!(online.contains_key(profile.identity));
    assert_eq!(
        app.store
            .shore_account(profile.identity.into())
            .await
            .unwrap(),
        Some(character.account)
    );
    let receivers = app.shutdown.receiver_count();
    start(&app).await.unwrap();
    assert_eq!(app.shutdown.receiver_count(), receivers + 1);
    app.shutdown.send_replace(true);
    tokio::time::timeout(Duration::from_secs(2), async {
        while app.shutdown.receiver_count() != receivers {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(app.world.supervisor.latest().unwrap().is_none());
}

fn saved_career(label: &str) -> (std::path::PathBuf, std::path::PathBuf, App) {
    let (scratch, mut app) = crate::server::test_app();
    let mut path = scratch.join("game.db");
    if let Some(results) = std::env::var_os("QA_RESULTS_DIR") {
        let dir = std::path::PathBuf::from(results).join(label);
        std::fs::create_dir(&dir).unwrap();
        path = dir.join("game.db");
        app.store = crate::store::Store::open(&path, &app.content).unwrap();
    }
    eprintln!("{label}: {}", path.display());
    (scratch, path, app)
}

#[tokio::test]
async fn ordinary_session_logout_and_reopen_preserve_career_and_selected_living_character() {
    let (scratch, path, mut app) = saved_career("ordinary-persona-session");
    app.bot_session_seconds = [0, 0];
    let profile = *persona::PERSONAS
        .iter()
        .find(|p| p.name == "Equrel")
        .unwrap();
    let first = runtime::persona_character(&app, profile).await.unwrap();
    let guid = app.store.account_guid(first.account).await.unwrap();
    // The newest living alt is never the deterministic default, so only the saved life selects it.
    let mut character = (app.store.list(guid).await.unwrap().characters.into_iter())
        .max_by_key(|ch| ch.id)
        .unwrap();
    assert_ne!(character.id, first.id);
    character.items[4] = -1;
    let mut vault = app.store.vault(character.account, 0).await.unwrap();
    vault.items[0] = -1;
    app.store
        .exchange(
            vec![crate::store::InventoryWrite {
                id: character.id,
                account: character.account,
                revision: character.revision,
                items: character.items.clone(),
            }],
            vec![vault],
        )
        .await
        .unwrap();
    character = app
        .store
        .load(character.account, character.id)
        .await
        .unwrap();
    character
        .gain_experience(&app.content, 10, &mut rand::thread_rng())
        .unwrap();
    app.store.progress(character.clone()).await.unwrap();
    let vaults = serde_json::to_value(app.store.vaults(character.account).await.unwrap()).unwrap();
    let mut mind = pursuits::Mind::new(character.account);
    mind.future_class = Some(character.class);
    let (_, mut view) = quest_tests::fixture();
    view.session.account = character.account;
    view.session.character = character.id;
    view.character.class = character.class;
    view.character.level = character.level;
    view.character.experience = character.exp;
    mind.intentions
        .as_mut()
        .unwrap()
        .observe(&view, &app.content, profile.identity)
        .unwrap();
    mind.social = serde_json::from_value(serde_json::json!({"episodes":[{
        "account":character.account + 1000,"name":"Peer","own_character":character.id,
        "interaction":"ReceivedHealth","amount":1
    }]}))
    .unwrap();
    app.store.save_bot_mind(mind.clone()).await.unwrap();
    let (done, mut departed) = mpsc::channel(1);
    for _ in 0..2 {
        let owner = app.claim(character.account).unwrap();
        runtime::launch(
            &app,
            profile,
            character.clone(),
            (-2, None),
            None,
            owner,
            Some(done.clone()),
        )
        .await
        .unwrap();
        let exit = tokio::time::timeout(Duration::from_secs(10), departed.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(exit.account, character.account);
        assert!(!exit.retire, "named careers do not retire on timed logout");
        done.send(exit).await.unwrap();
        let mut online = BTreeMap::from([(profile.identity, character.account)]);
        let mut resting = BTreeMap::new();
        maintain(
            &app,
            &done,
            &mut departed,
            &mut online,
            &mut Veterans::new(),
            &mut Traders::default(),
            &mut resting,
        )
        .await
        .unwrap();
        assert!(online.is_empty());
        assert!(resting[profile.identity] > app.world.clock.now() + Duration::from_secs(19 * 60));
        let wallet = app.store.presentation(character.account).await.unwrap();
        app.store = crate::store::Store::open(&path, &app.content).unwrap();
        assert_eq!(
            app.store
                .shore_account(profile.identity.into())
                .await
                .unwrap(),
            Some(character.account)
        );
        let saved = app
            .store
            .bot_mind(character.account)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.intentions, mind.intentions);
        assert_eq!(saved.social.episodes, mind.social.episodes);
        assert_eq!(
            app.store.presentation(character.account).await.unwrap(),
            wallet
        );
        assert_eq!(
            serde_json::to_value(app.store.vaults(character.account).await.unwrap()).unwrap(),
            vaults
        );
        let mut rng = rand::rngs::StdRng::seed_from_u64(persona::seed(profile.identity));
        let (roster, vault) = persona::life(&profile, &app.content, &mut rng).unwrap();
        let returned = app
            .store
            .persona_character(
                profile.identity.into(),
                roster,
                vault,
                persona::starting_stock(&profile, &app.content).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            returned.id, character.id,
            "saved life wins over the deterministic default"
        );
        assert_eq!(returned.name, character.name);
        assert_eq!(returned.items, character.items);
        assert_eq!(returned.revision, character.revision);
        assert_eq!(returned.exp, character.exp);
        assert_eq!(returned.base, character.base);
        character = returned;
    }
    app.shutdown.send_replace(true);
    lifecycle::drain::prepare(&app);
    lifecycle::drain::terminate(&app).await.unwrap();
    drop(app);
    std::fs::remove_dir_all(scratch).unwrap();
}

#[tokio::test]
async fn committed_persona_deaths_reopen_as_normal_starters_without_reseeding_wealth_or_history() {
    let (scratch, path, mut app) = saved_career("dead-persona-replacement");
    let profile = *persona::PERSONAS
        .iter()
        .find(|p| p.name == "Equrel")
        .unwrap();
    let original = runtime::persona_character(&app, profile).await.unwrap();
    let mut mind = pursuits::Mind::new(original.account);
    mind.future_class = Some(original.class);
    app.store.save_bot_mind(mind).await.unwrap();
    let mut vault = app.store.vault(original.account, 0).await.unwrap();
    vault.items.fill(-1);
    app.store
        .exchange(
            vec![crate::store::InventoryWrite {
                id: original.id,
                account: original.account,
                revision: original.revision,
                items: original.items.clone(),
            }],
            vec![vault],
        )
        .await
        .unwrap();
    let guid = app.store.account_guid(original.account).await.unwrap();
    for _ in 0..2 {
        let living = app.store.list(guid.clone()).await.unwrap().characters;
        let dead: Vec<_> = living.iter().map(|ch| ch.id).collect();
        for mut ch in living {
            ch.alive = false;
            ch.hp = 0;
            app.store
                .death(ch, "prepared lifecycle regression".into())
                .await
                .unwrap();
        }
        let wallet = app.store.presentation(original.account).await.unwrap();
        let vaults =
            serde_json::to_value(app.store.vaults(original.account).await.unwrap()).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        let history = || {
            db.query_row("SELECT json_group_array(json_array(id,stats,items,revision)) FROM (SELECT * FROM characters WHERE alive=0 ORDER BY id)", [], |r| r.get::<_, String>(0)).unwrap()
        };
        let before = history();
        app.store = crate::store::Store::open(&path, &app.content).unwrap();
        let replacement = runtime::persona_character(&app, profile).await.unwrap();
        let fresh =
            crate::store::Character::fresh(app.content.get(original.class).unwrap()).unwrap();
        assert_eq!(replacement.account, original.account);
        assert_eq!(replacement.name, original.name);
        assert!(!dead.contains(&replacement.id));
        assert_eq!(
            (
                replacement.class,
                replacement.level,
                replacement.exp,
                replacement.fame
            ),
            (original.class, 1, 0, 0)
        );
        assert_eq!(replacement.items, fresh.items);
        assert_eq!(replacement.base, fresh.base);
        assert_eq!(replacement.lifetime, fresh.lifetime);
        assert_eq!(
            app.store.list(guid.clone()).await.unwrap().characters.len(),
            1
        );
        assert_eq!(history(), before, "dead history is immutable");
        assert_eq!(
            app.store.presentation(original.account).await.unwrap(),
            wallet
        );
        assert_eq!(
            serde_json::to_value(app.store.vaults(original.account).await.unwrap()).unwrap(),
            vaults
        );
        for id in dead {
            assert!(app.store.load(original.account, id).await.is_err());
            assert!(db.query_row("SELECT EXISTS(SELECT 1 FROM deaths WHERE character=?1 AND receipt IS NOT NULL)", [id], |r| r.get::<_, bool>(0)).unwrap());
        }
        assert_eq!(
            runtime::persona_character(&app, profile).await.unwrap(),
            replacement
        );
    }
    drop(app);
    std::fs::remove_dir_all(scratch).unwrap();
}

#[tokio::test]
async fn all_dead_legacy_personas_initialize_missing_intent_from_real_death_not_synthetic_archive()
{
    let (scratch, path, mut app) = saved_career("legacy-persona-intent");
    let fresh =
        crate::store::Character::fresh(app.content.get(crate::content::WIZARD).unwrap()).unwrap();
    let mut archived =
        crate::store::Character::fresh(app.content.get(crate::content::PRIEST).unwrap()).unwrap();
    archived.alive = false;
    archived.hp = 0;
    archived.items.fill(-1);
    let roster = vec![fresh.clone(), archived];
    let identity = "persona:v1:LegacyCareer".to_owned();
    let mut character = app
        .store
        .persona_character(identity.clone(), roster.clone(), vec![[-1; 8]], None)
        .await
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let archived_class: u16 = db.query_row("SELECT json_extract(stats,'$.class') FROM characters WHERE account=?1 ORDER BY id DESC LIMIT 1", [character.account], |r| r.get(0)).unwrap();
    assert_ne!(archived_class, character.class);
    assert!(
        app.store
            .bot_mind(character.account)
            .await
            .unwrap()
            .is_none()
    );
    for legacy_mind in [false, true] {
        if legacy_mind {
            let mut mind = app
                .store
                .bot_mind(character.account)
                .await
                .unwrap()
                .unwrap();
            mind.schema = 1;
            mind.intentions = None;
            mind.future_class = None;
            app.store.save_bot_mind(mind).await.unwrap();
        }
        character.alive = false;
        character.hp = 0;
        app.store
            .death(character.clone(), "prepared legacy lifecycle".into())
            .await
            .unwrap();
        app.store = crate::store::Store::open(&path, &app.content).unwrap();
        let replacement = app
            .store
            .persona_character(identity.clone(), roster.clone(), vec![[-1; 8]], None)
            .await
            .unwrap();
        assert_eq!(replacement.account, character.account);
        assert_ne!(replacement.id, character.id);
        assert_eq!(
            (replacement.class, replacement.level, replacement.exp),
            (fresh.class, 1, 0)
        );
        assert_eq!(replacement.items, fresh.items);
        assert_eq!(
            app.store
                .bot_mind(character.account)
                .await
                .unwrap()
                .unwrap()
                .future_class,
            Some(fresh.class)
        );
        assert!(
            app.store
                .load(character.account, character.id)
                .await
                .is_err()
        );
        character = replacement;
    }
    drop(app);
    std::fs::remove_dir_all(scratch).unwrap();
}

#[tokio::test]
async fn veteran_slots_admit_only_level_20s_beyond_the_rank_mix() {
    let (_dir, mut app) = crate::server::test_app();
    (app.bot_population, app.bot_veterans) = (3, 2);
    let (done, _departed) = mpsc::channel(3);
    let (mut online, mut veterans) = (BTreeMap::new(), Veterans::new());
    fill(
        &app,
        &done,
        &mut online,
        &mut veterans,
        &Traders::default(),
        &BTreeMap::new(),
    )
    .await
    .unwrap();
    assert_eq!((online.len(), veterans.len()), (3, 2));
    for profile in persona::PERSONAS
        .iter()
        .filter(|p| veterans.contains_key(p.identity))
    {
        let seat = &veterans[profile.identity];
        let character = app.store.load(seat.account, seat.character).await.unwrap();
        assert_eq!(character.level, 20, "{}", profile.name);
        assert!(persona::rides_train(profile), "{}", profile.name);
    }
    assert_eq!(vacancy(&veterans), None, "one 8/8 and one at least 6/8");
    app.shutdown.send_replace(true);
}

#[tokio::test]
async fn missing_level_20s_do_not_starve_the_rank_bands() {
    let (_dir, mut app) = crate::server::test_app();
    (app.bot_population, app.bot_veterans) = (3, 2);
    let mut resting = BTreeMap::new();
    let later = app.world.clock.now() + Duration::from_secs(3600);
    for profile in persona::PERSONAS.iter() {
        if runtime::persona_character(&app, *profile)
            .await
            .unwrap()
            .level
            == 20
            || persona::maxed(profile.stars) >= CHAMPIONS[1]
        {
            resting.insert(profile.identity, later);
        }
    }
    let (done, _departed) = mpsc::channel(3);
    let (mut online, mut veterans) = (BTreeMap::new(), Veterans::new());
    fill(
        &app,
        &done,
        &mut online,
        &mut veterans,
        &Traders::default(),
        &resting,
    )
    .await
    .unwrap();
    assert!(veterans.is_empty());
    assert_eq!(online.len(), targets(1).iter().sum::<usize>());
    app.shutdown.send_replace(true);
}

#[tokio::test]
async fn bots_leave_admission_headroom_for_humans() {
    let (_dir, mut app) = crate::server::test_app();
    (app.bot_population, app.bot_veterans, app.max_players) = (3, 0, HUMAN_HEADROOM + 2);
    let (done, _departed) = mpsc::channel(3);
    let mut online = BTreeMap::new();
    fill(
        &app,
        &done,
        &mut online,
        &mut Veterans::new(),
        &Traders::default(),
        &BTreeMap::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        online.len(),
        2,
        "bots stop where only the human headroom remains"
    );
    assert!(
        app.try_claim(-7).unwrap().is_some(),
        "a human still finds a slot"
    );
    app.shutdown.send_replace(true);
}

#[tokio::test]
async fn a_refused_login_leaves_the_population_worker_running() {
    let (_dir, mut app) = crate::server::test_app();
    (app.bot_population, app.bot_veterans) = (3, 0);
    let (done, _departed) = mpsc::channel(3);
    let mut online = BTreeMap::new();
    for (slots, expected) in [(1, 1), (8, 3)] {
        app.world
            .in_world(-2)
            .call(move |w| {
                w.max_players = slots;
                Ok(())
            })
            .await
            .unwrap();
        fill(
            &app,
            &done,
            &mut online,
            &mut Veterans::new(),
            &Traders::default(),
            &BTreeMap::new(),
        )
        .await
        .unwrap();
        assert_eq!(online.len(), expected);
        assert_eq!(app.owners.lock().unwrap().len(), expected);
    }
    app.shutdown.send_replace(true);
}

#[test]
fn bots_yield_exactly_the_human_headroom_deficit() {
    let online = BTreeMap::from([("a", 1), ("b", 2), ("c", 3), ("d", 4)]);
    let mut traders = Traders::default();
    let none = BTreeSet::new();
    assert!(yielders(72 - HUMAN_HEADROOM, 72, 0, &online, &traders, 8, &none).is_empty());
    assert!(yielders(60, 72, 0, &online, &traders, 8, &none).is_empty());
    let full = 72 - HUMAN_HEADROOM;
    assert_eq!(
        yielders(full + 4, 72, 0, &online, &traders, 8, &none),
        [1, 2, 3, 4]
    );
    assert_eq!(
        yielders(full + 2, 72, 0, &online, &traders, 8, &none),
        [1, 2]
    );
    assert_eq!(
        yielders(full + 2, 72, 0, &online, &traders, 8, &BTreeSet::from([1])),
        [2],
        "bots already yielding count toward the deficit"
    );
    traders
        .seated
        .extend([("e", (5, BTreeSet::new())), ("f", (6, BTreeSet::new()))]);
    assert_eq!(
        yielders(full + 3, 72, 0, &online, &traders, 8, &none),
        [5, 6, 1],
        "traders leave before adventurers"
    );
    assert_eq!(
        yielders(full, 72, 1, &online, &traders, 8, &none),
        [5],
        "a trader makes room for an adventurer who cannot log in, an adventurer does not"
    );
    assert_eq!(yielders(9, 72, 0, &online, &traders, 1, &none), [5]);
    assert!(
        yielders(9, 72, 0, &online, &traders, 1, &BTreeSet::from([5])).is_empty(),
        "a cut asks each extra trader once, with slots to spare"
    );
}

#[tokio::test]
async fn yielding_bot_session_becomes_due_before_its_deadline() {
    let (_dir, mut app) = crate::server::test_app();
    app.max_players = HUMAN_HEADROOM;
    let _claim = app.try_claim(5).unwrap().unwrap();
    let later = Some(app.world.clock.now() + Duration::from_secs(3600));
    assert!(!session_due(&app, later, 5));
    yield_capacity(&app, &BTreeMap::from([("a", 5)]), &Traders::default());
    assert!(session_due(&app, later, 5));
    assert!(
        !session_due(&app, None, 5),
        "human sessions have no deadline"
    );
    app.shutdown.send_replace(true);
}

#[tokio::test]
async fn trader_seats_come_on_top_of_a_full_population_and_only_go_to_merchants_with_goods() {
    let (dir, mut app) = crate::server::test_app();
    app.world.clock.set_paused(true);
    (app.bot_population, app.bot_veterans) = (50, 10);
    (app.bot_traders, app.max_players) = (8, 80);
    app.world
        .in_world(-2)
        .call(|w| {
            w.max_players = 80;
            Ok(())
        })
        .await
        .unwrap();
    let (done, _departed) = mpsc::channel(58);
    let (mut online, mut veterans) = (BTreeMap::new(), Veterans::new());
    let (mut traders, resting) = (Traders::default(), BTreeMap::new());
    fill(&app, &done, &mut online, &mut veterans, &traders, &resting)
        .await
        .unwrap();
    seat_traders(&app, &done, &online, &mut traders, &resting)
        .await
        .unwrap();
    assert_eq!(
        (online.len(), veterans.len(), traders.seated.len()),
        (50, 10, 8)
    );
    assert_eq!(app.owners.lock().unwrap().len(), 58);
    let kinds: BTreeSet<_> = traders
        .seated
        .values()
        .flat_map(|(_, kinds)| kinds)
        .collect();
    assert!(kinds.len() >= 3, "traders sell a mix: {kinds:?}");
    let mut free = Vec::new();
    for profile in persona::PERSONAS.iter() {
        let merchant = profile.role == persona::Role::Merchant;
        assert!(!merchant || !online.contains_key(profile.identity));
        assert!(merchant || !traders.seated.contains_key(profile.identity));
        if !merchant {
            continue;
        }
        if let Some((character, _)) = tradeable(&app, *profile).await.unwrap() {
            assert!(!traders.seated.contains_key(profile.identity));
            free.push((*profile, character));
        }
    }
    let (profile, character) = free.pop().expect("an offline owner of goods");
    let mut items = character.items.clone();
    items[4..].fill(-1);
    let db = rusqlite::Connection::open(dir.join("game.db")).unwrap();
    db.execute(
        "UPDATE vaults SET items='[-1,-1,-1,-1,-1,-1,-1,-1]' WHERE account=?1",
        [character.account],
    )
    .unwrap();
    db.execute(
        "UPDATE characters SET items=?2 WHERE id=?1",
        rusqlite::params![character.id, serde_json::to_string(&items).unwrap()],
    )
    .unwrap();
    assert!(
        tradeable(&app, profile).await.unwrap().is_none(),
        "worn gear is not stock"
    );
    // Nobody left to seat: the next attempts skip the scan until someone could have changed that.
    app.bot_traders = persona::PERSONAS.len();
    app.max_players = 85;
    let waiting = persona::PERSONAS
        .iter()
        .map(|p| (p.identity, app.world.clock.now() + Duration::from_secs(60)))
        .collect();
    seat_traders(&app, &done, &online, &mut traders, &waiting)
        .await
        .unwrap();
    assert!(traders.exhausted.is_some());
    seat_traders(&app, &done, &online, &mut traders, &resting)
        .await
        .unwrap();
    assert_eq!(traders.seated.len(), 8);
    app.shutdown.send_replace(true);
}

#[tokio::test]
async fn trader_seats_follow_the_config_file_and_survive_a_bad_one() {
    let (dir, mut app) = crate::server::test_app();
    (app.bot_population, app.max_players, app.bot_traders) = (60, 120, 8);
    let file = dir.join("config.json");
    app.config_file = Some(file.clone());
    let write = |seats: serde_json::Value, max_players: usize| {
        let config = serde_json::json!({
            "bind": "127.0.0.1:18923", "origin": "http://127.0.0.1:18923", "data": dir, "client": dir, "state": dir,
            "max_players": max_players, "behind_proxy": false, "bot_population": 50, "bot_traders": seats
        });
        std::fs::write(&file, config.to_string()).unwrap();
    };
    for (seats, max_players, expected) in [
        (38.into(), 72, 38),
        (60.into(), 128, 38),
        ("9".into(), 72, 38),
        (0.into(), 72, 0),
    ] {
        write(seats, max_players);
        reread_trader_seats(&mut app);
        assert_eq!(app.bot_traders, expected);
    }
    std::fs::write(&file, "{").unwrap();
    reread_trader_seats(&mut app);
    assert_eq!(
        (app.bot_traders, app.max_players, app.bot_population),
        (0, 120, 60)
    );
    app.shutdown.send_replace(true);
}

#[tokio::test]
async fn a_mind_is_rewritten_only_when_its_saved_part_changed() {
    let (_dir, app) = crate::server::test_app();
    let character = runtime::persona_character(&app, persona::PERSONAS[0])
        .await
        .unwrap();
    let mut mind = pursuits::Mind::new(character.account);
    mind.revision = app.store.save_bot_mind(mind.clone()).await.unwrap();
    mind.market.next_message_ms += 1;
    assert_eq!(
        app.store.save_bot_mind(mind.clone()).await.unwrap(),
        mind.revision,
        "the next message time is never saved"
    );
    mind.character = Some(character.id);
    let changed = app.store.save_bot_mind(mind.clone()).await.unwrap();
    assert_eq!(changed, mind.revision + 1);
    mind.character = None;
    assert!(
        app.store.save_bot_mind(mind).await.is_err(),
        "a stale writer is still refused"
    );
    app.shutdown.send_replace(true);
}
