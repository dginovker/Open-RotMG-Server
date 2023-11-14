use super::*;
use crate::bots::composer::Source;

#[tokio::test]
async fn composer_types_before_public_chat_v2_is_atomic_and_owned_ads_really_paste() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, mut output, mut brain) =
        tests::actor(&app, "composer", "Trader", [-1; 8]).await;
    let mut view = app.world.player_view(id).await.unwrap();
    let text = "wts def é😀";
    assert!(
        !brain
            .compose(&app, &view, Source::Call, text)
            .await
            .unwrap()
    );
    brain.mind.social.outgoing = Some("Realm is full, waiting here".into());
    assert!(
        !social::life(&app, &mut brain, &view).await.unwrap(),
        "another source cannot starve the current composer"
    );
    brain.mind.social.outgoing = None;
    let received = app.world.clock.now();
    assert!(
        app.world
            .directory(move |d| d.submit_bot_chat(id, text.into(), received))
            .await
            .is_err()
    );
    let said = |p: &wire::Packet| {
        p.id == wire::TEXT && p.body.windows(text.len()).any(|w| w == text.as_bytes())
    };
    let mut observed = Vec::new();
    for _ in 0..400 {
        app.world
            .for_player(id)
            .call(move |w| {
                w.step();
                Ok(())
            })
            .await
            .unwrap();
        view = app.world.player_view(id).await.unwrap();
        brain.advance_composition(&app, &view).await.unwrap();
        if !brain.typing() {
            brain
                .compose(&app, &view, Source::Call, text)
                .await
                .unwrap();
            continue;
        }
        let current = app.world.player_view(id).await.unwrap();
        let input = current.inputs.as_ref().unwrap();
        assert!(input.keys == [0, 0] && !input.fire);
        observed.push(input.composition.text.clone());
        let packets = app
            .world
            .spectator_inputs(
                view.session.world,
                id,
                view.session.account,
                view.session.character,
                2,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!((packets[0].id, packets[0].body.len()), (250, 29));
        let mut cursor = Reader::new(&packets[0].body);
        assert_eq!(cursor.i32().unwrap(), id);
        assert_eq!(cursor.i32().unwrap(), view.session.character);
        assert_eq!(cursor.i32().unwrap() as u32, view.tick as u32);
        assert_eq!(cursor.f32().unwrap(), input.cursor.unwrap().x);
        assert_eq!(cursor.f32().unwrap(), input.cursor.unwrap().y);
        assert_eq!(cursor.u8().unwrap(), 0);
        assert_eq!(cursor.f32().unwrap(), current.position.x);
        assert_eq!(cursor.f32().unwrap(), current.position.y);
        cursor.done().unwrap();
        let mut draft = Reader::new(&packets[1].body);
        assert_eq!(packets[1].id, 251);
        assert_eq!(draft.i32().unwrap(), id);
        assert_eq!(draft.i32().unwrap(), view.session.character);
        assert_eq!(draft.i32().unwrap() as u32, view.tick as u32);
        assert_eq!(draft.u8().unwrap(), 1);
        assert_eq!(draft.utf().unwrap(), input.composition.text);
        draft.done().unwrap();
        // Nearby NPC speech (e.g. a Sheep's "baa") is not the composer's chat.
        while let Ok(packet) = output.try_recv() {
            assert!(!said(&packet), "typing cannot publish chat");
        }
        if brain
            .compose(&app, &view, Source::Call, text)
            .await
            .unwrap()
        {
            break;
        }
    }
    assert!(observed[0].len() < text.len() && text.starts_with(&observed[0]));
    assert_eq!(observed.last().unwrap(), text);
    let received = app.world.clock.now();
    app.world
        .directory(move |d| d.submit_bot_chat(id, text.into(), received))
        .await
        .unwrap();
    brain.close_composition(&app, true).await.unwrap();
    assert!(std::iter::from_fn(|| output.try_recv().ok()).any(|p| said(&p)));
    let closed = app
        .world
        .spectator_inputs(
            view.session.world,
            id,
            view.session.account,
            view.session.character,
            2,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed[1].body[12], 0);
    assert_eq!(&closed[1].body[13..], &[0, 0]);
    assert_eq!(
        app.world
            .spectator_inputs(
                view.session.world,
                id,
                view.session.account,
                view.session.character,
                1
            )
            .await
            .unwrap()
            .unwrap()
            .len(),
        1
    );
    assert!(
        brain
            .compose(&app, &view, Source::Call, "/tell Secret hidden")
            .await
            .is_err()
    );
    assert!(
        brain
            .compose(&app, &view, Source::Call, " /g private")
            .await
            .is_err()
    );
    let message = pursuits::market::Message {
        text: text.into(),
        channel: pursuits::market::Channel::Local,
    };
    brain.mind.market.outgoing = Some(message.clone());
    brain.market_words = Some((message.clone(), text.into()));
    assert!(
        !brain
            .compose(&app, &view, Source::Market, text)
            .await
            .unwrap()
    );
    assert_eq!(
        app.world
            .player_view(id)
            .await
            .unwrap()
            .inputs
            .unwrap()
            .composition
            .phase,
        0,
        "the body is free until the end of the line"
    );
    // Completing a genuinely typed owned ad populates only this bot's clipboard.
    for _ in 0..400 {
        app.world
            .for_player(id)
            .call(move |w| {
                w.step();
                Ok(())
            })
            .await
            .unwrap();
        view = app.world.player_view(id).await.unwrap();
        brain.advance_composition(&app, &view).await.unwrap();
        if brain
            .compose(&app, &view, Source::Market, text)
            .await
            .unwrap()
        {
            break;
        }
    }
    let received = app.world.clock.now();
    app.world
        .directory(move |d| d.submit_bot_chat(id, text.into(), received))
        .await
        .unwrap();
    brain.close_composition(&app, true).await.unwrap();
    brain.market_words = Some((message, text.into()));
    assert!(
        !brain
            .compose(&app, &view, Source::Market, text)
            .await
            .unwrap()
    );
    let pasted = app
        .world
        .player_view(id)
        .await
        .unwrap()
        .inputs
        .unwrap()
        .composition;
    assert_eq!((pasted.phase, pasted.text.as_str()), (2, text));
    assert!(
        !brain
            .compose(&app, &view, Source::Market, text)
            .await
            .unwrap(),
        "paste must be observable before Enter"
    );
    app.world
        .for_player(id)
        .call(move |w| {
            w.players.get_mut(&id).unwrap().character.revision += 1;
            Ok(())
        })
        .await
        .unwrap();
    view = app.world.player_view(id).await.unwrap();
    brain.advance_composition(&app, &view).await.unwrap();
    assert!(brain.draft.is_none() && brain.mind.market.outgoing.is_none());
    assert_eq!(
        app.world
            .player_view(id)
            .await
            .unwrap()
            .inputs
            .unwrap()
            .composition
            .phase,
        0
    );
    app.world
        .for_player(id)
        .call(move |w| {
            w.players.get_mut(&id).unwrap().character.revision -= 1;
            Ok(())
        })
        .await
        .unwrap();
    lifecycle::finalize(&app, id, CloseReason::Controller)
        .unwrap()
        .wait()
        .await
        .unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_pending_dungeon_call_cannot_hold_a_retreat_potion_or_escape_while_typing() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, brain) = tests::actor_in(&app, "threat", "Trader", [-1; 8], -3).await;
    let mut revision = brain.mind.revision;
    let live = app.world.player_view(id).await.unwrap();
    for hp in [260, 200] {
        let mut baseline = None;
        for (called, typing, queued) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (true, true, true),
        ] {
            let (_, mut v) = quest_tests::second_volley();
            v.session.player = id;
            v.session.character = live.session.character;
            v.session.account = live.session.account;
            v.character.inventory_revision = live.character.inventory_revision;
            v.character.level = 20;
            v.character.hp = hp;
            v.objects[0].kind = 0x659;
            v.player_markers.push(crate::world::view::PlayerMarker {
                id: 77,
                account: 123,
                name: "Caller".into(),
                position: center((80, 80)),
            });
            let mut brain = Brain::new(ARCHETYPES[1], &v);
            brain.mind.revision = revision;
            if called {
                brain.mind.market.people.insert(77);
                brain
                    .receive_call(&v, &app.content, 77, "Caller", "", "sprite")
                    .unwrap();
                assert_eq!(
                    brain.calls.last.as_ref().unwrap()["reason"],
                    "health_or_weapon"
                );
            }
            if typing {
                let since = brain.compose_since(&app, &v, Source::Call, "coming", 0);
                since.await.unwrap();
                brain.attention.spent += 60_000;
                brain
                    .compose(&app, &v, Source::Call, "coming")
                    .await
                    .unwrap();
                assert!(brain.typing());
            }
            if queued {
                brain.remark = Some(("bag full".into(), v.time_ms + 5000));
            }
            let d = decide_before_social(&app, &mut brain, &v)
                .await
                .unwrap()
                .unwrap();
            revision = brain.mind.revision;
            public_call(&app, &mut brain, &v, &d).await.unwrap();
            assert_eq!(brain.activity, Activity::Survive);
            assert!(brain.draft.is_none(), "a draft suppresses all inputs");
            assert_eq!(d.goal, Goal::Recover);
            if hp == 260 {
                assert!(matches!(d.item, Some(Action::Use { slot: 4, .. })));
                assert!(
                    d.movement
                        .is_some_and(|to| to.distance(v.objects[0].position) > 6.)
                );
            } else {
                assert!(matches!(d.journey, Some(Journey::Nexus)));
            }
            let actions = format!("{:?} {:?} {:?}", d.movement, d.item, d.journey);
            assert_eq!(baseline.get_or_insert(actions.clone()), &actions);
        }
    }
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn company_never_holds_up_a_dodge_a_potion_or_an_escape() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, brain) =
        tests::actor_in(&app, "company", "Trader", [-1; 8], -3).await;
    let mut revision = brain.mind.revision;
    let live = app.world.player_view(id).await.unwrap();
    let member = |account, name: &str| adventures::Member {
        account,
        name: name.into(),
    };
    // Health, and whether that is an emergency: escape, back off with a potion, or just step aside.
    for (hp, emergency) in [(200, true), (260, true), (500, false)] {
        let mut alone = None;
        let company = ["alone", "with", "waiting", "door", "follow", "hurt"];
        for (company, source) in company
            .into_iter()
            .flat_map(|c| [(c, Source::Call), (c, Source::Dialogue)])
        {
            let (_, mut v) = quest_tests::second_volley();
            (v.session.player, v.session.account) = (id, live.session.account);
            v.session.character = live.session.character;
            v.character.inventory_revision = live.character.inventory_revision;
            (v.character.level, v.character.hp) = (20, hp);
            v.character.items[6] = 0xa22;
            v.objects[0].kind = 0x659;
            let near = Pos { x: 9., y: 13.5 };
            let mut friend = quest_tests::fixture().1.objects.remove(0);
            (friend.id, friend.account, friend.name) = (77, Some(50), "Rue".into());
            (friend.kind, friend.level) = (v.character.class, Some(20));
            (friend.equipped, friend.position) = (vec![-1; 4], near);
            friend.hp = if company == "hurt" {
                100
            } else {
                friend.max_hp
            };
            let mut door = quest_tests::fixture().1.objects.remove(0);
            (door.id, door.kind, door.usable) = (78, 0x718, true);
            (door.hp, door.position) = (0, v.position);
            let mut brain = Brain::new(ARCHETYPES[1], &v);
            brain.mind.revision = revision;
            if company != "alone" {
                v.objects.push(door);
                brain.portal = Some((78, u64::MAX - 1));
                brain.calls.guest = (company == "door").then_some(77);
            }
            if company != "waiting" && company != "alone" {
                v.player_markers.push(crate::world::view::PlayerMarker {
                    id: 77,
                    account: 50,
                    name: "Rue".into(),
                    position: near,
                });
                v.objects.push(friend);
            }
            if company == "follow" {
                brain.companion = Some(77);
                brain.invitation_until = u64::MAX;
                brain.agreement = Some(dialogue::Agreement {
                    partner: "Rue".into(),
                    player: 77,
                    waiting: None,
                });
            } else if company != "alone" {
                brain.group = Some(adventures::Adventure {
                    members: vec![member(v.session.account, "Trader"), member(50, "Rue")],
                    purpose: adventures::Purpose::Equipment,
                    until: u64::MAX,
                    finished: false,
                    guest: Some(50),
                    host: v.session.account,
                    looks: (0, 0),
                });
                brain.escort(&v);
            }
            if company != "alone" {
                brain.remark = Some(("over here".into(), v.time_ms + 5000));
                let since = brain.compose_since(&app, &v, source, "this one", 0);
                since.await.unwrap();
                brain.attention.spent += 1000;
                (brain.compose(&app, &v, source, "this one").await).unwrap();
                assert!(brain.draft.is_some());
            }
            let d = decide_before_social(&app, &mut brain, &v).await.unwrap();
            let d = d.expect("nothing social goes before a dodge");
            revision = brain.mind.revision;
            public_call(&app, &mut brain, &v, &d).await.unwrap();
            assert!(!brain.typing(), "{company} at {hp} hp keeps typing");
            assert_eq!(
                brain.draft.is_none(),
                company == "alone" || emergency && source == Source::Call
            );
            assert_eq!(brain.activity == Activity::Survive, emergency, "{company}");
            assert!(company == "alone" || hold_reply(&app, &mut brain, &mut None).await.unwrap());
            let actions = format!("{:?} {:?} {:?}", d.movement, d.item, d.journey);
            if emergency {
                assert_eq!(alone.get_or_insert(actions.clone()), &actions, "{company}");
            } else {
                assert!(
                    d.movement.is_some() && d.journey.is_none(),
                    "{company}: {actions}"
                );
            }
        }
    }
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Seconds from a line said beside a bot, or written to it, until its answer is out, and how long it stood still for it.
async fn answered_in(
    app: &App,
    brain: &mut Brain,
    reply: &str,
    (whisper, model_ms): (bool, u64),
    mut busy: impl FnMut(&mut Brain, u64),
) -> [f32; 2] {
    let id = brain.session.1;
    let peer = app.world.directory(|d| Ok(d.online("Asker"))).await;
    app.world
        .for_player(id)
        .call(|w| {
            w.step();
            Ok(())
        })
        .await
        .unwrap();
    let mut view = app.world.player_view(id).await.unwrap();
    brain.advance_composition(app, &view).await.unwrap();
    let peer = peer.unwrap().unwrap().0;
    brain.holiday.humans = [peer].into();
    let mut out = wire::Writer::new();
    out.utf("Asker")
        .i32(peer)
        .i32(0)
        .u8(5)
        .utf("")
        .utf("Trader def where")
        .utf("");
    let packet = Packet {
        id: wire::TEXT,
        body: out.0,
    };
    let mut request = brain
        .dialogue_request(
            &packet,
            &view,
            &app.content,
            &mut app.society.lock().unwrap(),
        )
        .unwrap()
        .unwrap();
    request.whisper = whisper;
    let reply = dialogue::Reply {
        intent: dialogue::Intent::Talk,
        reply: reply.into(),
    };
    let mut ready = Some((request, reply, "test".to_owned()));
    let mut waiting = None;
    let mut still = 0;
    for tick in 1..1200 {
        app.world
            .for_player(id)
            .call(|w| {
                w.step();
                Ok(())
            })
            .await
            .unwrap();
        view = app.world.player_view(id).await.unwrap();
        busy(brain, tick);
        brain.advance_composition(app, &view).await.unwrap();
        if tick * 50 >= model_ms && ready.is_some() {
            waiting = ready.take();
        }
        answer(app, brain, &view, &mut waiting).await.unwrap();
        still += u32::from(brain.typing());
        if ready.is_none() && waiting.is_none() {
            return [tick as f32 / 20., still as f32 / 20.];
        }
    }
    panic!("never answered");
}

#[tokio::test]
async fn an_answer_takes_as_long_as_its_bot_needs_to_read_and_type_it() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, mut brain) = tests::actor(&app, "typist", "Trader", [-1; 8]).await;
    let (_owner, _, mut heard, _) = tests::actor(&app, "asker", "Asker", [-1; 8]).await;
    let long = "gods in the middle drop it";
    let names = || (0..500).map(|n| format!("typist {n}"));
    let speed = |name: &String| composer::typing_speed(name);
    let mut speeds: Vec<_> = names().map(|n| speed(&n)).collect();
    speeds.sort_by(f32::total_cmp);
    let ordinary = speeds.iter().filter(|s| (3. ..5.7).contains(*s)).count();
    assert!(speeds[0] < 2.7 && speeds[499] > 6. && ordinary > 350);
    let slow = names().filter(|name| composer::slow(name)).count();
    assert!((50..150).contains(&slow), "{slow} of 500 keep it short");

    // Small talk nobody waits for gives way to an answer, which would be too late after it.
    brain.profile.identity = names().find(|n| speed(n) == speeds[0]).unwrap().leak();
    let view = app.world.player_view(id).await.unwrap();
    while heard.try_recv().is_ok() {}
    let idle = "does anyone here know how many sheep there are";
    assert!(
        !brain
            .compose(&app, &view, composer::Source::Chatter, idle)
            .await
            .unwrap()
    );
    let seconds = answered_in(&app, &mut brain, "gods drop it", (false, 0), |_, _| {}).await[0];
    assert!(seconds < 10., "{seconds}");
    assert!(std::iter::from_fn(|| heard.try_recv().ok()).any(|p| p.id == wire::TEXT));

    let mut took = Vec::new();
    for (n, pick) in [f32::min as fn(f32, f32) -> f32, f32::max]
        .into_iter()
        .enumerate()
    {
        let target = speeds.iter().copied().reduce(pick).unwrap();
        let typist = names().find(|name| speed(name) == target).unwrap();
        brain.profile.identity = typist.leak();
        for reply in ["k", long] {
            let [seconds, still] =
                answered_in(&app, &mut brain, reply, (n == 1, 0), |_, _| {}).await;
            println!(
                "{target:.1} characters a second: {reply:?} after {seconds} s, still {still} s"
            );
            let read = 1.6..3.4;
            let typing = reply.len() as f32 / target;
            assert!(read.contains(&(seconds - typing)), "{reply}: {seconds}");
            assert!(still <= 1.2, "{reply}: {still}");
            took.push(seconds);
        }
    }
    assert!(took[0] < 4. && took[2] < 4. && took[1] > took[3] + 3.);

    let whispered = (true, 0);
    let mut average = async |busy: fn(&mut Brain, u64), case| {
        let mut sum = 0.;
        for _ in 0..6 {
            sum += answered_in(&app, &mut brain, long, case, busy).await[0];
        }
        sum / 6.
    };
    let calm = average(|_, _| {}, whispered).await;
    let model = average(|_, _| {}, (true, 4000)).await;
    assert!(
        (model - calm).abs() < 1.,
        "the model's time counts: {model} {calm}"
    );
    let fight = average(|b, _| b.goal = Goal::Fight(1), whispered).await;
    assert!(fight > calm * 1.7, "{fight} {calm}");
    average(|b, _| b.goal = Goal::Wait, whispered).await;
    let saved = average(
        |b, tick| {
            b.activity = if tick < 100 {
                Activity::Survive
            } else {
                Activity::Adventure
            }
        },
        whispered,
    )
    .await;
    assert!(
        (saved - calm - 5.).abs() < 1.,
        "danger first: {saved} {calm}"
    );

    // Under fire the body never stops for the chat box; the line goes out in the first lull.
    brain.profile.identity = names().find(|n| speed(n) == speeds[499]).unwrap().leak();
    let [seconds, still] = answered_in(&app, &mut brain, long, (false, 0), |b, tick| {
        assert!(!b.pressed || !b.typing(), "typing under fire");
        b.pressed = tick < 300;
    })
    .await;
    assert!(
        (15. ..16.).contains(&seconds) && still < 0.5,
        "{seconds} {still}"
    );
    assert!(std::iter::from_fn(|| heard.try_recv().ok()).any(|p| p.id == wire::TEXT));
    lifecycle::finalize(&app, id, CloseReason::Controller)
        .unwrap()
        .wait()
        .await
        .unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
