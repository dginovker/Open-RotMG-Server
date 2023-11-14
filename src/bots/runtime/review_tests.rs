use super::*;
use crate::bots::composer::Source;

async fn step(app: &App, id: i32) -> PlayerView {
    app.world
        .for_player(id)
        .call(move |w| {
            w.step();
            Ok(())
        })
        .await
        .unwrap();
    app.world.player_view(id).await.unwrap()
}
async fn typed(app: &App, brain: &mut Brain, source: Source, text: &str) -> PlayerView {
    let mut view = app.world.player_view(brain.session.1).await.unwrap();
    assert!(!brain.compose(app, &view, source, text).await.unwrap());
    for _ in 0..800 {
        view = step(app, view.session.player).await;
        brain.advance_composition(app, &view).await.unwrap();
        if brain.compose(app, &view, source, text).await.unwrap() {
            return view;
        }
    }
    panic!("draft did not reach Enter");
}
fn text_sent(output: &mut mpsc::Receiver<Packet>, id: i32) -> bool {
    let mut sent = false;
    while let Ok(packet) = output.try_recv() {
        if packet.id == wire::TEXT {
            let mut r = Reader::new(&packet.body);
            r.utf().unwrap();
            sent |= r.i32().unwrap() == id;
        }
    }
    sent
}
fn swap(view: &PlayerView) -> Action {
    let from = if view.character.items[4] >= 0 { 4 } else { 5 };
    let slot = |slot| Slot {
        object: view.session.player,
        slot,
        kind: view.character.items[slot],
    };
    Action::Swap {
        from: slot(from),
        to: slot(9 - from),
    }
}
fn decision(goal: Goal, chat: Option<&'static str>) -> Decision {
    Decision {
        goal,
        chat,
        movement: None,
        aim: None,
        item: None,
        journey: None,
    }
}

#[tokio::test]
async fn dungeon_call_wait_starts_after_publication_and_cancellation_releases_it() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, mut output, mut brain) =
        tests::actor(&app, "portal-wait", "Trader", [-1; 8]).await;
    let view = app.world.player_view(id).await.unwrap();
    let portal = view.objects.iter().find(|o| o.usable).unwrap().id;
    brain.portal = Some((portal, u64::MAX));
    let ready = typed(&app, &mut brain, Source::Call, "here").await;
    brain.call_goal = Some(Goal::Portal(portal));
    assert_eq!(brain.portal, Some((portal, u64::MAX)));
    public_call(
        &app,
        &mut brain,
        &ready,
        &decision(Goal::Portal(portal), None),
    )
    .await
    .unwrap();
    assert!(text_sent(&mut output, id));
    let (target, until) = brain.portal.unwrap();
    assert_eq!(target, portal);
    assert!((4000..=8000).contains(&(until - ready.time_ms)));
    brain.portal = Some((portal, u64::MAX));
    brain
        .compose(&app, &ready, Source::Call, "here")
        .await
        .unwrap();
    brain.close_composition(&app, false).await.unwrap();
    assert!(brain.portal.is_none());
    lifecycle::finalize(&app, id, CloseReason::Controller)
        .unwrap()
        .wait()
        .await
        .unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn review_enter_revision_race_cancels_call_and_dialogue_before_text_or_society() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, mut output, mut brain) = tests::actor(
        &app,
        "enter-race",
        "Trader",
        [0xa22, -1, -1, -1, -1, -1, -1, -1],
    )
    .await;
    let (_peer_owner, peer, _peer_output, _) =
        tests::actor(&app, "enter-race-peer", "Peer", [-1; 8]).await;
    step(&app, id).await;
    brain.companion = Some(peer);
    brain.call_goal = Some(Goal::Follow(peer));
    let ready = typed(&app, &mut brain, Source::Call, "omw").await;
    brain.invitation_until = ready.time_ms + 60000;
    let action = swap(&ready);
    assert!(
        server::inventory(&app, id, move |w| w.autonomous_action(id, action))
            .await
            .unwrap()
            .unwrap()
    );
    let committed = app.world.player_view(id).await.unwrap();
    assert_eq!(
        committed.character.inventory_revision,
        ready.character.inventory_revision + 1
    );
    assert_eq!(committed.inputs.unwrap().composition.text, "omw");
    public_call(
        &app,
        &mut brain,
        &ready,
        &decision(Goal::Follow(peer), None),
    )
    .await
    .unwrap();
    let call_sent = text_sent(&mut output, id);

    let view = app.world.player_view(id).await.unwrap();
    let peer_account = app.world.player_view(peer).await.unwrap().session.account;
    let request = brain
        .adventure_request(
            adventures::Plan::Invite {
                peer: adventures::Member {
                    account: peer_account,
                    name: "Peer".into(),
                },
                purpose: adventures::Purpose::Equipment,
            },
            &view,
            &app.content,
            false,
        )
        .unwrap();
    let reply = dialogue::Reply {
        intent: dialogue::Intent::Invite,
        reply: "Peer, wanna pc?".into(),
    };
    let ready = typed(&app, &mut brain, Source::Dialogue, &reply.reply).await;
    let slow = dialogue::Request {
        created: std::time::Instant::now() - Duration::from_secs(16),
        ..request.clone()
    };
    brain.validate_dialogue(&slow, &reply, &ready).unwrap();
    let action = swap(&ready);
    assert!(
        server::inventory(&app, id, move |w| w.autonomous_action(id, action))
            .await
            .unwrap()
            .unwrap()
    );
    let result = dialogue::publish(&app, &mut brain, &request, &reply, &ready).await;
    let canceled = matches!(&result,Err(error) if error.is::<dialogue::Obsolete>());
    let dialogue_sent = text_sent(&mut output, id);
    let (offered, recorded) = {
        let mut society = app.society.lock().unwrap();
        (
            society
                .outgoing(view.session.account, view.elapsed_ms)
                .is_some(),
            society
                .speech
                .repeated(view.session.world, view.elapsed_ms, "wanna pc?"),
        )
    };
    brain.close_composition(&app, false).await.unwrap();
    let late = brain.validate_dialogue(&slow, &reply, &ready).unwrap_err();
    assert_eq!(late.to_string(), "response_expired", "not typed yet");
    for player in [id, peer] {
        lifecycle::finalize(&app, player, CloseReason::Controller)
            .unwrap()
            .wait()
            .await
            .unwrap();
    }
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        (call_sent, canceled, dialogue_sent, offered, recorded),
        (false, true, false, false, false)
    );
}

#[tokio::test]
async fn review_informational_event_calls_survive_planning_changes_and_reach_enter() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, mut output, mut brain) =
        tests::actor(&app, "info-call", "Trader", [-1; 8]).await;
    let (_peer_owner, peer, _peer_output, _) =
        tests::actor(&app, "info-peer", "Peer", [-1; 8]).await;
    app.world
        .for_player(id)
        .call(move |w| {
            w.name = "Renamed Lab".into();
            w.set_test_template("mad-lab");
            let p = w.players.get_mut(&id).unwrap();
            p.character.level = 20;
            p.character.exp = crate::store::level_start(20)?;
            p.character.base[3] = 10;
            p.character.items[0] = 0xa9e;
            Ok(())
        })
        .await
        .unwrap();
    for advice in [true, false] {
        brain.mind.events.bind();
        brain.mind.events.knows_blue = advice;
        if !advice {
            app.world
                .for_player(id)
                .call(move |w| w.apply_condition(id, crate::condition::HEXED, 10000))
                .await
                .unwrap();
        }
        let view = step(&app, id).await;
        brain.mind.events.observe(&view);
        if advice {
            let mut text = crate::wire::Writer::new();
            text.utf("Peer")
                .i32(peer)
                .i32(0)
                .u8(5)
                .utf("")
                .utf(events::HEXED)
                .utf("");
            brain
                .mind
                .events
                .receive(
                    &Packet {
                        id: wire::TEXT,
                        body: text.0,
                    },
                    &view,
                    "Trader",
                )
                .unwrap();
        }
        let initial = brain
            .mind
            .events
            .decide(
                &view,
                &app.content,
                &Grid::terrain(&view),
                brain.profile,
                true,
            )
            .unwrap()
            .unwrap();
        let text = if advice {
            events::BLUE_WATER
        } else {
            events::HEXED
        };
        assert_eq!(initial.chat, Some(text));
        assert_eq!(initial.goal, Goal::Wait);
        public_call(&app, &mut brain, &view, &initial)
            .await
            .unwrap();
        let mut changed = false;
        let mut sent = false;
        for _ in 0..400 {
            let view = step(&app, id).await;
            brain.advance_composition(&app, &view).await.unwrap();
            if view.tick >= brain.next_decision {
                let planned = brain.decide(&view, &app.content).unwrap();
                changed |= planned.goal != Goal::Wait;
                public_call(&app, &mut brain, &view, &planned)
                    .await
                    .unwrap();
            }
            sent |= text_sent(&mut output, id);
            if sent || brain.draft.is_none() {
                break;
            }
        }
        assert!(
            changed,
            "ordinary planning must change the placeholder goal"
        );
        assert!(
            sent,
            "still-valid one-shot information must reach Enter: {text}"
        );
    }
    brain.close_composition(&app, false).await.unwrap();
    for player in [id, peer] {
        lifecycle::finalize(&app, player, CloseReason::Controller)
            .unwrap()
            .wait()
            .await
            .unwrap();
    }
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn review_long_inventory_pending_keeps_sampled_cursor_without_gameplay_controls() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, _) = tests::actor(
        &app,
        "busy-cursor",
        "Trader",
        [0xa22, -1, -1, -1, -1, -1, -1, -1],
    )
    .await;
    let view = app.world.player_view(id).await.unwrap();
    let session = (id, view.session.account, view.session.character);
    let target = Pos {
        x: view.position.x + 3.,
        y: view.position.y,
    };
    app.world
        .for_player(id)
        .call(move |w| {
            w.bot_inputs(session, Some(target), Some(target), 4)?;
            w.step();
            Ok(())
        })
        .await
        .unwrap();
    let view = app.world.player_view(id).await.unwrap();
    let point = view.inputs.as_ref().unwrap().cursor.unwrap();
    let action = swap(&view);
    lifecycle::account(&app, vec![session.1], "inventory", move |app| async move {
        let plan = app
            .world
            .for_player(id)
            .call(move |w| w.autonomous_action(id, action))
            .await?
            .unwrap();
        app.world
            .for_player(id)
            .call(move |w| {
                assert!(w.bot_inputs(session, None, None, 4).is_err());
                Ok(())
            })
            .await?;
        let began = std::time::Instant::now();
        for _ in 0..26 {
            let packets = app
                .world
                .spectator_inputs(view.session.world, id, session.1, session.2, 2)
                .await?
                .expect("ordinary inventory busy must not hide retained actual cursor");
            assert_eq!(
                f32::from_be_bytes(packets[0].body[12..16].try_into().unwrap()),
                point.x
            );
            assert_eq!(
                f32::from_be_bytes(packets[0].body[16..20].try_into().unwrap()),
                point.y
            );
            assert_eq!(
                packets[0].body[20], 0,
                "busy sampling cannot show held fire"
            );
            assert_eq!(&packets[1].body[12..], &[0, 0, 0]);
            step(&app, id).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(began.elapsed() >= Duration::from_millis(1250));
        let revision = app
            .store
            .exchange(
                vec![crate::store::InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                }],
                vec![],
            )
            .await?
            .remove(0);
        app.world
            .directory(move |d| d.finish_inventory(plan, Ok(revision)))
            .await?;
        let after = app.world.player_view(id).await?;
        assert!(
            !after.lifecycle.busy
                && after.character.inventory_revision == view.character.inventory_revision + 1
        );
        assert!(!after.inputs.unwrap().fire);
        Ok(())
    })
    .await
    .unwrap();
    for (world, account, character) in [
        (view.session.world + 1, session.1, session.2),
        (view.session.world, session.1 + 1, session.2),
        (view.session.world, session.1, session.2 + 1),
    ] {
        assert!(
            app.world
                .spectator_inputs(world, id, account, character, 2)
                .await
                .unwrap()
                .is_none()
        );
    }
    lifecycle::finalize(&app, id, CloseReason::Controller)
        .unwrap()
        .wait()
        .await
        .unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn aftermath_request_composition_publishes_only_current_missing_own_goal() {
    for acquire in [None, Some(true), Some(false)] {
        let (dir, app) = server::test_app();
        app.world.clock.set_paused(true);
        let (_owner, id, mut output, mut brain) = tests::actor(
            &app,
            "aftermath-request",
            "Trader",
            [0xa9e, -1, -1, -1, -1, -1, -1, -1],
        )
        .await;
        let (_peer_owner, peer, _peer_output, _) =
            tests::actor(&app, "aftermath-audience", "Peer", [-1; 8]).await;
        app.world
            .for_player(id)
            .call(move |w| {
                w.name = "Renamed Cellar".into();
                w.set_test_template("wine-cellar");
                let p = w.players.get_mut(&id).unwrap();
                p.character.level = 20;
                p.character.items[0] = 0xa9e;
                p.character.base[3] = 10;
                Ok(())
            })
            .await
            .unwrap();
        brain.profile.identity = "Cedar";
        brain.profile.companions = 8.;
        brain.activity = Activity::Event;
        let mut view = step(&app, id).await;
        brain
            .mind
            .intentions
            .as_mut()
            .unwrap()
            .observe(&view, &app.content, "Mossy")
            .unwrap();
        let goal = brain.mind.intentions.as_ref().unwrap().item_goal().unwrap();
        // Only the event observation is prepared; publication still reads the actual world.
        let mut cue = crate::bots::quest_tests::fixture().1.objects.remove(0);
        cue.kind = crate::endgame::ORYX2;
        cue.position = view.position;
        view.objects.push(cue);
        brain.mind.events.observe(&view);
        let cue = view.objects.last_mut().unwrap();
        cue.kind = 0x71d;
        cue.hp = 0;
        cue.usable = true;
        brain.mind.events.observe(&view);
        for _ in 0..20 {
            view = step(&app, id).await;
        }
        let speech = brain
            .mind
            .events
            .speech(&view, &app.content, brain.profile, Some(goal), None)
            .unwrap()
            .unwrap();
        let text = speech.text.clone();
        assert!(
            !brain
                .compose(&app, &view, Source::Call, "snake here")
                .await
                .unwrap()
        );
        public_call(&app, &mut brain, &view, &decision(Goal::Wait, None))
            .await
            .unwrap();
        assert_eq!(brain.composing(Source::Call), Some("snake here"));
        brain.close_composition(&app, false).await.unwrap();
        brain.aftermath = Some(speech);
        let ready = typed(&app, &mut brain, Source::Call, &text).await;
        assert!(
            brain
                .aftermath
                .as_ref()
                .unwrap()
                .valid(
                    &brain.mind.events,
                    &ready,
                    &app.content,
                    brain.profile,
                    Some(goal)
                )
                .unwrap()
        );
        if acquire == Some(true) {
            app.world
                .for_player(id)
                .call(move |w| {
                    // Exercise current ownership independently of the composer's revision guard.
                    w.players.get_mut(&id).unwrap().character.items[5] = goal.1;
                    Ok(())
                })
                .await
                .unwrap();
        } else if acquire == Some(false) {
            brain.mind.intentions = Some(Default::default());
        }
        public_call(&app, &mut brain, &ready, &decision(Goal::Wait, None))
            .await
            .unwrap();
        assert_eq!(text_sent(&mut output, id), acquire.is_none());
        assert!(brain.draft.is_none());
        assert!(brain.aftermath.is_none());
        for player in [id, peer] {
            lifecycle::finalize(&app, player, CloseReason::Controller)
                .unwrap()
                .wait()
                .await
                .unwrap();
        }
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tokio::test]
async fn a_private_message_gets_a_private_answer_that_remembers_the_sender() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, mut brain) = tests::actor(&app, "teller", "Trader", [-1; 8]).await;
    let (_peer_owner, peer, mut heard, _) = tests::actor(&app, "asker", "Peer", [-1; 8]).await;
    let view = step(&app, id).await;
    let (_, account, class, level) = (app.world.directory(|d| Ok(d.online("Peer"))).await)
        .unwrap()
        .unwrap();
    let asker = conversation::Peer {
        id: peer,
        account,
        name: "Peer".into(),
        looks: Some((class, level)),
        near: false,
    };
    let request = brain
        .whisper_request(
            "do i know u",
            &asker,
            &view,
            &app.content,
            true,
            &mut app.society.lock().unwrap(),
        )
        .unwrap();
    let answer = request.answer.unwrap().reply;
    assert_eq!(answer.to_lowercase(), "we did a dungeon together");
    while heard.try_recv().is_ok() {}
    brain
        .whisper(&app, &view, "Peer", Some(peer), answer.clone())
        .await
        .unwrap();
    let packet = heard.try_recv().unwrap();
    assert_eq!(
        conversation::whispered(&packet, "Peer").unwrap(),
        Some(("Trader".into(), answer))
    );
    let follow_up = brain
        .whisper_request(
            "lol which one",
            &asker,
            &view,
            &app.content,
            true,
            &mut app.society.lock().unwrap(),
        )
        .unwrap();
    let scene = &follow_up.payload["scene"]["messages"];
    assert_eq!(scene[1]["content"], "Peer: do i know u");
    assert_eq!(scene[2]["role"], "assistant");
    for player in [id, peer] {
        lifecycle::finalize(&app, player, CloseReason::Controller)
            .unwrap()
            .wait()
            .await
            .unwrap();
    }
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_reply_outlasts_danger_unless_it_gets_old_or_the_person_goes_on() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, mut brain) = tests::actor(&app, "fighter", "Trader", [-1; 8]).await;
    let (_peer_owner, peer, mut heard, _) = tests::actor(&app, "asker", "Peer", [-1; 8]).await;
    let mut view = step(&app, id).await;
    brain.holiday.humans = [peer].into();
    let account = view.objects.iter().find(|o| o.id == peer).unwrap();
    let account = account.account.unwrap();
    let say = |brain: &mut Brain, view: &PlayerView, text: &str, seconds| {
        let mut out = wire::Writer::new();
        out.utf("Peer").i32(peer).i32(0).u8(5).utf("");
        out.utf(text).utf("");
        let packet = Packet {
            id: wire::TEXT,
            body: out.0,
        };
        let mut society = app.society.lock().unwrap();
        let request = brain.dialogue_request(&packet, view, &app.content, &mut society);
        let mut request = request.unwrap().unwrap();
        request.created -= Duration::from_secs(seconds);
        let reply = dialogue::Reply {
            intent: dialogue::Intent::Talk,
            reply: "ye".into(),
        };
        (request, reply, format!("asked {seconds} s ago"))
    };
    let partner = |view: &PlayerView| {
        let society = app.society.lock().unwrap();
        society.partner(account, view.elapsed_ms)
    };
    let log = dir.join("dropped.log");
    let _logs = crate::lag_log::capture(&log);
    let logged = |id: &str, how: &str| {
        let log = std::fs::read_to_string(&log).unwrap();
        for said in ["u ok", "whats that", "hello", "ye\"", "Peer", "Trader"] {
            assert!(!log.contains(said), "{log}");
        }
        (log.lines()).any(|l| l.contains(id) && l.contains(how) && l.contains("\"asked\":true"))
    };

    let mut waiting = Some(say(&mut brain, &view, "Trader u ok", 5));
    brain.activity = Activity::Survive;
    assert!(hold_reply(&app, &mut brain, &mut waiting).await.unwrap());
    answer(&app, &mut brain, &view, &mut waiting).await.unwrap();
    assert!(waiting.is_some() && brain.draft.is_none(), "danger first");
    brain.activity = Activity::Adventure;
    assert!(!hold_reply(&app, &mut brain, &mut waiting).await.unwrap());
    view.objects.clear();
    view.player_markers.clear();
    answer(&app, &mut brain, &view, &mut waiting).await.unwrap();
    view = step(&app, id).await;
    assert!(waiting.is_some() && !brain.typing(), "out of sight");
    for _ in 0..200 {
        answer(&app, &mut brain, &view, &mut waiting).await.unwrap();
        view = step(&app, id).await;
        brain.advance_composition(&app, &view).await.unwrap();
    }
    assert!(waiting.is_none() && text_sent(&mut heard, id));
    assert!(logged("asked 5 s ago", "bot answered aloud"));

    waiting = Some(say(&mut brain, &view, "whats that", 6));
    let newer = say(&mut brain, &view, "nvm that how do i heal", 0);
    assert!(outdate_reply(&app, &brain, &mut waiting, &newer.0));
    assert!(waiting.is_none() && logged("asked 6 s ago", "newer_line"));
    let messages = newer.0.payload["scene"]["messages"].to_string();
    assert!(messages.contains("whats that") && messages.contains("how do i heal"));
    assert_eq!(partner(&view), Some(brain.mind.account));

    // Shots keep coming in: how long the answer is due, whether the bot is hurt, and whether it stops to send it.
    waiting = Some(say(&mut brain, &view, "and now", 0));
    brain.last_tick = Some(1);
    brain.attention.spent = 100_000;
    for (due, shots, hurt, types) in [
        (1000, true, false, false),
        (4000, true, false, true),
        (4000, true, true, false),
        (4000, false, true, true),
    ] {
        brain.close_composition(&app, false).await.unwrap();
        waiting.as_mut().unwrap().0.heard = 100_000 - due;
        (brain.pressed, brain.recover_until) = (shots, if hurt { 2 } else { 0 });
        answer(&app, &mut brain, &view, &mut waiting).await.unwrap();
        assert_eq!(
            brain.typing(),
            types,
            "{due} ms, shots {shots}, hurt {hurt}"
        );
    }
    brain.close_composition(&app, false).await.unwrap();

    waiting = Some(say(&mut brain, &view, "hello", 21));
    brain.activity = Activity::Survive;
    assert!(hold_reply(&app, &mut brain, &mut waiting).await.unwrap());
    assert!(waiting.is_none() && logged("asked 21 s ago", "danger"));
    assert_eq!(partner(&view), None);
    drop(_logs);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_slow_typist_can_finish_a_long_answer_after_danger_but_not_after_a_change_of_subject() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, mut brain) = tests::actor(&app, "slow", "Trader", [-1; 8]).await;
    let (_peer, peer, _heard, _) = tests::actor(&app, "asker", "Peer", [-1; 8]).await;
    let (_other, _, _other_output, _) = tests::actor(&app, "other", "Other", [-1; 8]).await;
    let v = step(&app, id).await;
    brain.holiday.humans = [peer].into();
    brain.profile.identity = "persona:v1:Divalence";
    let say = |brain: &mut Brain, text: &str| {
        let mut out = wire::Writer::new();
        out.utf("Peer")
            .i32(peer)
            .i32(0)
            .u8(5)
            .utf("")
            .utf(text)
            .utf("");
        let packet = Packet {
            id: wire::TEXT,
            body: out.0,
        };
        brain
            .dialogue_request(&packet, &v, &app.content, &mut app.society.lock().unwrap())
            .unwrap()
    };
    let mut request = say(&mut brain, "Trader how do i get def").unwrap();
    let reply = dialogue::Reply {
        intent: dialogue::Intent::Talk,
        reply: "go to the middle and kill gods for def pots".into(),
    };
    // Half-speed under fire takes 37 seconds. The provider worked during that time, then a dodge held up Enter.
    brain
        .compose_since(&app, &v, Source::Dialogue, &reply.reply, request.heard)
        .await
        .unwrap();
    request.created -= Duration::from_secs(43);
    brain.validate_dialogue(&request, &reply, &v).unwrap();
    assert!(say(&mut brain, "Other come here").is_none());
    assert!(brain.validate_dialogue(&request, &reply, &v).is_err());
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Live, Dec 29 2026: three of ten answers were ready within 3 seconds and expired 12 seconds later.
#[tokio::test]
async fn an_answer_gets_out_under_fire_and_after_the_person_walks_off() {
    // The world, whether shots keep coming in, how far the person walks: Realm, Sprite World, Nexus.
    let mut answered = vec![];
    for (world, fight, walked) in [(-3, true, 0.), (-3, false, 30.), (-2, false, 20.)] {
        let (dir, app) = server::test_app();
        app.world.clock.set_paused(true);
        let (_owner, id, mut output, mut brain) =
            tests::actor_in(&app, "fighter", "Trader", [-1; 8], world).await;
        let (_peer_owner, peer, mut heard, _) =
            tests::actor_in(&app, "asker", "Peer", [-1; 8], world).await;
        let mut view = step(&app, id).await;
        brain.holiday.humans = [peer].into();
        let mut out = wire::Writer::new();
        out.utf("Peer").i32(peer).i32(0).u8(5).utf("");
        out.utf("Trader u ok").utf("");
        let packet = Packet {
            id: wire::TEXT,
            body: out.0,
        };
        let request = {
            let mut society = app.society.lock().unwrap();
            brain.dialogue_request(&packet, &view, &app.content, &mut society)
        };
        let mut request = request.unwrap().expect("addressed by name");
        request.created -= Duration::from_secs(5);
        let reply = dialogue::Reply {
            intent: dialogue::Intent::Talk,
            reply: "medusa".into(),
        };
        let mut waiting = Some((request, reply, "late".into()));
        if fight {
            brain.agreement = Some(dialogue::Agreement {
                partner: "Peer".into(),
                player: peer,
                waiting: None,
            });
        }
        app.world
            .for_player(peer)
            .call(move |w| {
                let middle = w.map.width as f32 / 2.;
                let at = &mut w.players.get_mut(&peer).unwrap().pos;
                at.x += if at.x < middle { walked } else { -walked };
                Ok(())
            })
            .await
            .unwrap();
        let (mut aloud, mut private) = (false, false);
        for _ in 0..500 {
            view = step(&app, id).await;
            brain.advance_composition(&app, &view).await.unwrap();
            (brain.activity, brain.pressed) = (Activity::Adventure, fight);
            stop_typing(&app, &mut brain).await.unwrap();
            (hold_reply(&app, &mut brain, &mut waiting).await).unwrap();
            answer(&app, &mut brain, &view, &mut waiting).await.unwrap();
            while output.try_recv().is_ok() {}
            while let Ok(packet) = heard.try_recv() {
                if packet.id == wire::TEXT {
                    let told = conversation::whispered(&packet, "Peer").unwrap();
                    private |= told == Some(("Trader".into(), "medusa".into()));
                    let mut r = Reader::new(&packet.body);
                    aloud |= r.utf().unwrap() == "Trader" && r.i32().unwrap() == id;
                }
            }
        }
        answered.push((aloud, private));
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
    // Out loud wherever the person can read that, else as a private message.
    assert_eq!(answered, [(true, false), (true, false), (false, true)]);
}

#[tokio::test]
async fn a_public_line_by_a_person_is_logged_without_its_words() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, person, _output, _) = tests::actor(&app, "asker", "Asker", [-1; 8]).await;
    let (_owner, bot, _heard, _) = tests::actor(&app, "other", "Other", [-1; 8]).await;
    let log = dir.join("said.log");
    let file = std::fs::File::create(&log).unwrap();
    let now = app.world.clock.now();
    app.world
        .in_world(-2)
        .call(move |w| {
            w.players.get_mut(&person).unwrap().controller = crate::world::Controller::Human;
            Ok(())
        })
        .await
        .unwrap();
    app.world
        .directory(move |d| {
            let _logs = tracing::subscriber::set_default(
                tracing_subscriber::fmt()
                    .with_ansi(false)
                    .with_writer(std::sync::Mutex::new(file))
                    .finish(),
            );
            let secret = [
                "/tell Other secret",
                "/t Other secret",
                "/g secret",
                " /yell secret",
                "/password secret",
            ];
            for (n, text) in secret.into_iter().enumerate() {
                let sent = d.chat(person, text.into(), now + Duration::from_secs(n as u64));
                assert_eq!(sent.is_ok(), n != 2 && n != 4, "{text}: {sent:?}");
            }
            d.chat(bot, "secret".into(), now)?;
            d.chat(person, "nice hat".into(), now + Duration::from_secs(9))
        })
        .await
        .unwrap();
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(!logged.contains("secret"), "{logged}");
    let said: Vec<_> = (logged.lines())
        .filter(|l| l.contains("person said"))
        .collect();
    assert_eq!(said.len(), 1, "{logged}");
    assert!(!logged.contains("nice hat"), "{logged}");
    for fact in [
        crate::lag_log::OUTCOME,
        "length=8",
        "recipients=2",
        "bots=1",
        "account=",
    ] {
        assert!(said[0].contains(fact), "{fact}: {logged}");
    }
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A real controller on its way into the Vault is spoken to aloud and in private.
#[tokio::test(flavor = "multi_thread")]
async fn a_banking_bot_answers_before_the_vault_and_then_lets_go() {
    use dialogue::MODEL;
    use serde_json::json;
    let (dir, mut app) = server::test_app();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let answer = async || {
        let call = json!({"intent":"talk","reply":"medusa"}).to_string();
        axum::Json(
            json!({"model":MODEL,"choices":[{"finish_reason":"tool_calls","message":{
            "provider_metadata":{"gateway":{"cost":"0","routing":{"canonicalSlug":MODEL,"finalProvider":"nvidia"}}},
            "tool_calls":[{"type":"function","function":{"name":"reply_to_player","arguments":call}}]}}]}),
        )
    };
    let provider = axum::Router::new().route("/", axum::routing::post(answer));
    tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let service = dialogue::Service::new("unused", &endpoint, Duration::from_secs(5)).unwrap();
    app.dialogue = Some(std::sync::Arc::new(service));
    app.world.clock.set_paused(true);
    let (_owner, person, mut heard, _) = tests::actor(&app, "asker", "Rue", [-1; 8]).await;
    let (_owner, friend, mut told, _) = tests::actor(&app, "friend", "Jo", [-1; 8]).await;
    let door = app
        .world
        .in_world(-2)
        .call(move |w| {
            let vault = w.entities.values().find(|e| e.kind == 0x720);
            let door = vault.context("no Vault portal")?.pos;
            for player in [person, friend] {
                w.players.get_mut(&player).unwrap().pos = door;
            }
            Ok(door)
        })
        .await
        .unwrap();

    let class = app.content.get(crate::content::WIZARD).unwrap();
    let mut character = Character::fresh(class).unwrap();
    character.items[4] = 0xa47;
    let character = app
        .store
        .persona_character(
            "persona:v1:Banker".into(),
            vec![character],
            vec![[-1; 8]],
            None,
        )
        .await
        .unwrap();
    let bot = character.account;
    let mut mind = pursuits::Mind::new(bot);
    mind.veteran_alt = true;
    app.store.save_bot_mind(mind).await.unwrap();
    let profile = Profile {
        name: "Banker",
        ..ARCHETYPES[0]
    };
    let owner = app.claim(bot).unwrap();
    launch(
        &app,
        profile,
        character,
        (-2, Some(door)),
        None,
        owner,
        None,
    )
    .await
    .unwrap();
    let (asker, received) = (
        app.world.player_view(person).await.unwrap().session.account,
        app.world.clock.now(),
    );
    app.world
        .directory(move |d| {
            d.chat(person, "Banker what killed ur knight".into(), received)?;
            d.chat(friend, "/tell Banker remember me".into(), received)
        })
        .await
        .unwrap();
    app.world.clock.set_paused(false);
    let asked = std::time::Instant::now();
    let (mut spoken, mut private, mut banked) = (None, None, false);
    let from_bot = |packet: &Packet| {
        packet.id == wire::TEXT && Reader::new(&packet.body).utf().unwrap() == "Banker"
    };
    while !banked && asked.elapsed() < Duration::from_secs(20) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        while let Ok(packet) = heard.try_recv() {
            let body = String::from_utf8_lossy(&packet.body).to_lowercase();
            if from_bot(&packet) && body.contains("medusa") {
                spoken.get_or_insert(asked.elapsed());
            }
        }
        while let Ok(packet) = told.try_recv() {
            if from_bot(&packet) && conversation::whispered(&packet, "Jo").unwrap().is_some() {
                private.get_or_insert(asked.elapsed());
            }
        }
        banked = app
            .world
            .directory(|d| {
                Ok(d.online("Banker")
                    .is_some_and(|b| !d.location(b.0).is_ok_and(|w| w == -2)))
            })
            .await
            .unwrap();
    }
    assert!(banked, "never banked");
    assert!(spoken.is_some(), "left in the middle of a talk");
    let private = private.expect("no private answer");
    assert!(private >= Duration::from_secs(1), "answered in {private:?}");
    let now = app.world.player_view(person).await.unwrap().elapsed_ms;
    let partner = app.society.lock().unwrap().partner(asker, now);
    assert_eq!(partner, None, "a bot in the Vault still owns the person");
    app.stop_persona(bot).await.unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// In the client, Dec 30 2026: a bot typed its price for ten seconds, sent it and stepped into a Realm portal at once.
#[tokio::test]
async fn nobody_asks_or_names_a_price_and_leaves_before_the_other_could_answer() {
    use pursuits::market::{short_name, text_packet};
    // What the person says, what the bot then writes, and how many seconds after that it may leave.
    for (heard, wrote, stays) in [
        ("wtb {} for 1 spd", "spd", 20),
        ("wtb ? for 1 spd", "spd", 20),
        ("Trader hi", "u coming?", 20),
        ("Trader hi", "yo", 12),
    ] {
        let (dir, app) = server::test_app();
        app.world.clock.set_paused(true);
        let (_owner, id, _out, mut brain) = tests::actor(&app, "asks", "Trader", [-1; 8]).await;
        let (_peer, peer, mut inbox, _) = tests::actor(&app, "person", "Peer", [-1; 8]).await;
        let second = async || {
            app.world
                .directory(move |d| {
                    d.tick += 20;
                    (0..20).for_each(|_| d.worlds.get_mut(&-2).unwrap().step());
                    d.player_view(id)
                })
                .await
        };
        let mut v = second().await.unwrap();
        // The slowest of all, back from the market and about to set off for a Realm.
        brain.profile.identity = "persona:v1:Divalence";
        brain
            .plan
            .start(plan::now(), plan::Owner::Trade, String::new());
        brain.plan.complete(plan::now(), "market visit finished");
        brain.nexus_until = 0;
        brain.holiday.humans = [peer].into();
        brain.mind.market.people = [peer].into();
        let c = app.content.clone();
        let said = |line: &str| text_packet("Peer", peer, "Trader", line);
        let mut line = heard.to_owned();
        if heard.contains("{}") {
            // Something no wizard wears, for which 1 Speed is too little.
            let kind = c.item_values.kinds().find(|kind| {
                let mut market = brain.mind.market.clone();
                let Ok(name) = short_name(*kind, &c) else {
                    return false;
                };
                let slot = c.objects[&(*kind as u16)].slot_type;
                v.character.items[4] = *kind;
                market.observe(&v);
                let ad = said(&heard.replace("{}", &name));
                !c.objects[&v.character.class].slots.contains(&slot)
                    && market.receive(&ad, &v, &c, None).is_ok_and(|heard| heard)
                    && {
                        v.elapsed_ms += 1000;
                        let mut society = adventures::Society::default();
                        market.take_turn(&mut society, &v, &c, None).unwrap();
                        v.elapsed_ms -= 1000;
                        (market.outgoing).is_some_and(|m| m.text.starts_with("nty wts"))
                    }
            });
            let kind = kind.expect("something worth more than 1 Speed");
            line = heard.replace("{}", &short_name(kind, &c).unwrap());
            (app.world.for_player(id))
                .call(move |w| {
                    w.players.get_mut(&id).unwrap().character.items[4] = kind;
                    Ok(())
                })
                .await
                .unwrap();
            v = second().await.unwrap();
        }
        brain.mind.market.observe(&v);
        let mut reply = None;
        if heard.starts_with("wtb") {
            assert!(
                brain
                    .mind
                    .market
                    .receive(&said(&line), &v, &c, None)
                    .unwrap()
            );
        } else {
            let mut out = wire::Writer::new();
            out.utf("Peer").i32(peer).i32(0).u8(5).utf("");
            out.utf(heard).utf("");
            let packet = Packet {
                id: wire::TEXT,
                body: out.0,
            };
            let mut society = app.society.lock().unwrap();
            let request = brain.dialogue_request(&packet, &v, &c, &mut society);
            let words = dialogue::Reply {
                intent: dialogue::Intent::Talk,
                reply: wrote.into(),
            };
            reply = Some((request.unwrap().unwrap(), words, "test".to_owned()));
        }
        while inbox.try_recv().is_ok() {}
        let (mut appeared, mut left) = (None, None);
        for now in 0..60 {
            v = second().await.unwrap();
            brain.advance_composition(&app, &v).await.unwrap();
            social::market(&app, &mut brain, &v).await.unwrap();
            answer(&app, &mut brain, &v, &mut reply).await.unwrap();
            while let Ok(packet) = inbox.try_recv() {
                let words = String::from_utf8_lossy(&packet.body).to_lowercase();
                if packet.id == wire::TEXT && words.contains("trader") && words.contains(wrote) {
                    appeared.get_or_insert(now);
                }
            }
            let decision = brain.decide(&v, &c).unwrap();
            if decision.movement.is_some() || decision.journey.is_some() {
                left = Some(now);
                break;
            }
        }
        let (appeared, left) = (appeared.expect(heard), left.expect("not for ever"));
        assert!(
            (stays - 1..=stays + 1).contains(&(left - appeared)),
            "{line}: {appeared} {left}"
        );
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
