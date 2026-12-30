use super::*;
use crate::world::view::PlayerMarker;

const SNAKE: Activity = Activity::Dungeon(0x718);

fn fixture() -> (Content, PlayerView, Brain) {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    let mut peer = v.objects.remove(0);
    v.quest = None;
    v.character.items[4] = 0xa22;
    peer.id = 3;
    peer.kind = crate::content::WIZARD;
    peer.account = Some(200);
    peer.name = "GuestObserved".into();
    peer.position = Pos { x: 22.5, y: 10.5 };
    peer.hp = 500;
    peer.max_hp = 500;
    peer.equipped = v.character.items[..4].to_vec();
    v.player_markers.push(PlayerMarker {
        id: peer.id,
        account: peer.account.unwrap(),
        name: peer.name.clone(),
        position: peer.position,
    });
    v.objects.push(peer);
    let mut b = Brain::new(ARCHETYPES[0], &v);
    b.mind
        .intentions
        .as_mut()
        .unwrap()
        .observe(&v, &c, b.profile.identity)
        .unwrap();
    observe_ground(&mut b, &mut v, &c);
    (c, v, b)
}
/// Calls teleport, so the caller must stand on ground already seen to hold only low-band enemies.
fn observe_ground(b: &mut Brain, v: &mut PlayerView, c: &Content) {
    let low = c
        .objects
        .values()
        .find(|o| o.enemy && (8..=10).contains(&o.terrain))
        .unwrap()
        .kind;
    let caller = std::mem::replace(&mut v.objects[0].kind, low);
    b.crowd
        .bands
        .observe(v, c, &mut b.mind.godlands, false, b.profile.identity);
    v.objects[0].kind = caller;
}
fn pending(b: &mut Brain, v: &PlayerView) {
    b.calls.opportunity = Some(Opportunity {
        world: v.session.world,
        actor: 3,
        account: 200,
        name: "GuestObserved".into(),
        activity: SNAKE,
        until: v.elapsed_ms + 30_000,
        reserve: None,
    });
}

#[test]
fn public_snake_words_share_the_existing_bot_emission_meaning() {
    let call = |text: &str| match phrases::understand(text) {
        Some(Meaning::Call(activity)) => Some(activity),
        _ => None,
    };
    for text in [
        "snake",
        " Snake Pit ",
        "snake here",
        "TP SNAKE",
        "snkae tp!!",
    ] {
        assert_eq!(call(text), Some(SNAKE), "{text}");
    }
    for text in ["train here", "TRAIN", "gods train", "tp train", "tp gods"] {
        assert_eq!(call(text), Some(Activity::Gods), "{text}");
    }
    for text in ["tp", "tp demon", "tp sphynix", "tp sphinx"] {
        assert!(call(text).is_some(), "{text}");
    }
    for text in [
        "snake?",
        "lets do snake",
        "tp tomb now",
        "snake here now",
        "train?",
        "no train here",
        "buy speed",
    ] {
        assert_eq!(call(text), None, "{text}");
    }
}

#[test]
fn portal_calls_keep_their_portal_in_every_bots_words() {
    let (_, v, mut b) = fixture();
    for portal in RUNS.iter().map(|r| r.0).chain([0x717, 0x890]) {
        for profile in persona::PERSONAS.iter() {
            b.profile = *profile;
            let words = b.word_call(&v, announcement(portal).unwrap()).unwrap();
            assert_eq!(announced_portal(&words), Some(portal), "{words}");
        }
    }
    assert_eq!(b.word_call(&v, "omw").as_deref(), Some("omw"));
}

#[test]
fn one_train_call_quiets_the_realm_for_a_while() {
    let (c, mut v, mut b) = fixture();
    assert!(b.word_call(&v, "train here").is_some());
    b.receive_call(&v, &c, 3, "GuestObserved", "", "gods train")
        .unwrap();
    assert_eq!(b.word_call(&v, "train here"), None);
    assert!(b.word_call(&v, "snake here").is_some());
    v.elapsed_ms += TRAIN_QUIET_MS;
    assert!(b.word_call(&v, "train here").is_some());
}

#[test]
fn potion_runs_follow_missing_stats_and_keep_life_for_trade() {
    let (c, mut v, b) = fixture();
    let mut portal = v.objects.remove(0);
    v.character.level = 20;
    v.character.items[0] = 0xb0a;
    let caps = c.classes[&v.character.class].caps;
    for &(kind, potion) in RUNS {
        portal.kind = kind;
        v.character.base_stats = caps;
        assert_eq!(b.potion_run(&v, &c, &portal).unwrap(), potion == 0xae9);
        v.character.base_stats[progression::potion_index(&c, potion).unwrap().unwrap()] -= 1;
        assert!(b.potion_run(&v, &c, &portal).unwrap(), "{kind:#x}");
        v.character.level = 1;
        assert!(!b.potion_run(&v, &c, &portal).unwrap());
        v.character.level = 20;
    }
}

#[test]
fn interested_ready_receivers_make_a_partial_choice_and_come_more_often_for_someone_they_know() {
    let answered = [false, true].map(answers_of_32);
    assert!(
        answered[0] > 0 && answered[0] < answered[1] && answered[1] < 32,
        "not a compulsory crowd: {answered:?}"
    );
}
fn answers_of_32(known: bool) -> i32 {
    let (c, mut v, _) = fixture();
    let mut dispatched = 0;
    for account in 1..=32 {
        v.session.account = account;
        let mut b = Brain::new(ARCHETYPES[0], &v);
        b.mind
            .intentions
            .as_mut()
            .unwrap()
            .observe(&v, &c, b.profile.identity)
            .unwrap();
        observe_ground(&mut b, &mut v, &c);
        if known {
            for moment in [
                social::Interaction::Adventured,
                social::Interaction::BeatBoss,
            ] {
                (b.mind.social).remember(&v, 200, "GuestObserved".into(), moment, 0);
            }
        }
        let main = serde_json::to_value(&b.mind.intentions).unwrap();
        assert_eq!(b.call_rejection(&v, &c, SNAKE, 200).unwrap(), None);
        b.receive_call(&v, &c, 3, "GuestObserved", "", "snake here")
            .unwrap();
        if (b.calls.opportunity.take_if(|o| o.reserve.is_some())).is_none() {
            assert_eq!(b.calls.opportunity.as_ref().unwrap().name, "GuestObserved");
            assert_eq!(b.call_target(&v, &c).unwrap(), Some(3));
            assert_eq!(b.calls.last.as_ref().unwrap()["motive"], "max_stat");
            assert_eq!(
                b.calls.last.as_ref().unwrap()["reason"],
                "ordinary_teleport_requested_not_joined"
            );
            dispatched += 1;
        }
        assert_eq!(serde_json::to_value(&b.mind.intentions).unwrap(), main);
        assert_eq!(v.map.name, "Realm");
        assert!(b.call_target(&v, &c).unwrap().is_none());
    }
    dispatched
}

#[test]
fn a_rusher_holds_the_door_longer_for_someone_it_knows() {
    let (_, mut v, _) = fixture();
    let mut profile = ARCHETYPES[1];
    profile.role = persona::Role::Rusher;
    for (known, waits) in [(false, false), (true, true)] {
        v.player_markers[0].position.x = 100.;
        (v.objects[0].id, v.objects[0].kind, v.objects[0].usable) = (9, 0x718, true);
        let mut b = Brain::new(profile, &v);
        if known {
            let moment = social::Interaction::Talked;
            (b.mind.social).remember(&v, 200, "GuestObserved".into(), moment, 0);
        }
        b.portal = Some((9, v.time_ms + 4000));
        let society = adventures::Society::default();
        assert!(b.hold_door(3, "wait im coming", &v, &society));
        v.time_ms += HOLD_MS / 2;
        b.meet_guest(&v);
        assert_eq!(b.holding_door(), waits, "known: {known}");
    }
}

#[test]
fn own_readiness_and_existing_commitments_decline_without_changing_goals() {
    let (c, mut v, mut b) = fixture();
    let main = serde_json::to_value(&b.mind.intentions).unwrap();
    v.lifecycle.busy = true;
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("lifecycle_or_map")
    );
    v.lifecycle.busy = false;
    v.character.hp = 100;
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("health_or_weapon")
    );
    pending(&mut b, &v);
    assert_eq!(b.call_target(&v, &c).unwrap(), None);
    assert!(b.calls.opportunity.take().is_some(), "it may heal in time");
    v.character.hp = 500;
    v.character.items[4..].fill(0xa5c);
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        None,
        "a plain robe is left for a Speed"
    );
    v.character.items[4..].fill(0xae9);
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("no_reward_space")
    );
    v.character.items[5..].fill(-1);
    b.next_teleport = v.time_ms + 1;
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("cooldown_or_recovering")
    );
    b.next_teleport = 0;
    b.companion = Some(3);
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("ordinary_commitment")
    );
    b.companion = None;
    v.map.name = "Snake Pit".into();
    v.map.template = Some("snake-pit".into());
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("ordinary_dungeon_or_world")
    );
    assert_eq!(serde_json::to_value(&b.mind.intentions).unwrap(), main);
}

#[test]
fn speed_currency_motive_requires_unfunded_missing_target_and_safe_shared_terms() {
    let (c, mut v, mut b) = fixture();
    v.character.base_stats[4] = c.classes[&v.character.class].caps[4];
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("no_potion_need")
    );
    b.mind.market.set_target(Some(2719));
    assert!(b.mind.market.needs_resource(&v, &c, None, 0xa21).unwrap());
    assert_eq!(
        b.call_motive(&v, &c, SNAKE).unwrap(),
        Some("potion_for_unfunded_item")
    );
    assert_eq!(b.call_rejection(&v, &c, SNAKE, 200).unwrap(), None);
    v.character.items[5] = 0xa21;
    assert!(!b.mind.market.needs_resource(&v, &c, None, 0xa21).unwrap());
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("funded_item_purchase")
    );
    pending(&mut b, &v);
    assert_eq!(b.call_target(&v, &c).unwrap(), None);
    assert_eq!(
        b.calls.last.as_ref().unwrap()["reason"],
        "funded_item_purchase"
    );
    v.character.items[5] = 2719;
    assert!(!b.mind.market.needs_resource(&v, &c, None, 0xa21).unwrap());
    v.character.items[5] = -1;
    for target in [1826, 2727, 65535] {
        b.mind.market.set_target(Some(target));
        assert!(!b.mind.market.needs_resource(&v, &c, None, 0xa21).unwrap());
    }
}

#[test]
fn stale_world_caller_and_expiry_cannot_dispatch_or_reroll() {
    let (c, mut v, mut b) = fixture();
    pending(&mut b, &v);
    v.player_markers.clear();
    assert_eq!(
        b.call_target(&v, &c).unwrap(),
        None,
        "a caller gone from the minimap cannot be reached"
    );
    assert_eq!(
        b.calls.last.as_ref().unwrap()["reason"],
        "identity_safety_or_distance_changed"
    );
    pending(&mut b, &v);
    v.session.world += 1;
    assert_eq!(b.call_target(&v, &c).unwrap(), None);
    assert_eq!(b.calls.last.as_ref().unwrap()["status"], "expired");
    pending(&mut b, &v);
    v.elapsed_ms += 30_000;
    assert_eq!(b.call_target(&v, &c).unwrap(), None);
    assert_eq!(b.calls.last.as_ref().unwrap()["status"], "expired");
}

#[test]
fn speaker_binding_uses_observed_guest_name_not_logical_profile_and_keeps_dedup() {
    let (c, v, mut b) = fixture();
    b.receive_call(&v, &c, 3, b.profile.name, "", "snake")
        .unwrap();
    assert_eq!(b.calls.last.as_ref().unwrap()["reason"], "unbound_speaker");
    b.receive_call(&v, &c, 3, "GuestObserved", "someone", "snake")
        .unwrap();
    assert_eq!(
        b.calls.last.as_ref().unwrap()["reason"],
        "not_public_or_current_session"
    );
    b.receive_call(&v, &c, 3, "GuestObserved", "", "snake")
        .unwrap();
    let outcome = b.calls.last.clone();
    b.receive_call(&v, &c, 3, "GuestObserved", "", "snake here")
        .unwrap();
    assert_eq!(b.calls.seen.len(), 1);
    assert_eq!(
        b.calls.last, outcome,
        "same meaning cannot reroll via another phrase"
    );
}

#[test]
fn calls_cannot_replace_ordinary_portal_intent_or_the_current_errand() {
    let (c, mut v, mut b) = fixture();
    let mut portal = v.objects.remove(0);
    portal.id = 9;
    portal.kind = 0x718;
    portal.usable = true;
    v.objects.push(portal);
    b.goal = Goal::Portal(9);
    assert_eq!(
        b.call_rejection(&v, &c, SNAKE, 200).unwrap(),
        Some("ordinary_dungeon_or_world")
    );
    b.goal = Goal::Wait;
    b.plan.start(1, plan::Owner::Bank, "Vault".into());
    pending(&mut b, &v);
    assert_eq!(
        b.call_target(&v, &c).unwrap(),
        None,
        "a call cannot replace the current errand"
    );
}

#[test]
fn a_caller_holds_the_door_for_whoever_is_coming_and_goes_in_without_them_otherwise() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    let portal = &mut v.objects[0];
    (portal.kind, portal.usable, portal.hp) = (0x718, true, 0);
    portal.position = v.position;
    v.quest = None;
    let marker = |x| PlayerMarker {
        id: 50,
        account: 50,
        name: "Rue".into(),
        position: Pos { x, y: 10.5 },
    };
    let (start, mut society) = (v.time_ms, adventures::Society::default());
    // What Rue says, where Rue is ten seconds later, and whether the caller has gone in by then.
    for (lines, x, entered) in [
        (vec![], 100., true),
        (vec!["lol nice"], 100., true),
        (vec!["wait im coming"], 100., false),
        (vec!["omw"], 12., true),
        (vec!["omw", "nvm"], 100., true),
    ] {
        (v.time_ms, v.player_markers) = (start, vec![marker(100.)]);
        let mut b = Brain::new(ARCHETYPES[1], &v);
        b.portal = Some((2, v.time_ms + 4000));
        for line in &lines {
            let mut out = wire::Writer::new();
            out.utf("Rue").i32(50).i32(0).u8(5).utf("");
            out.utf(line).utf("");
            let packet = Packet {
                id: wire::TEXT,
                body: out.0,
            };
            b.dialogue_request(&packet, &v, &c, &mut society).unwrap();
        }
        v.time_ms += 10_000;
        v.player_markers = vec![marker(x)];
        b.meet_guest(&v);
        assert!(
            !entered || !b.chatting(v.elapsed_ms),
            "{lines:?}: talk keeps the caller out"
        );
        let journey = crate::bots::quest_tests::adventure(&mut b, &v, &c).journey;
        assert_eq!(
            matches!(journey, Some(Journey::Portal(2))),
            entered,
            "{lines:?} at {x}"
        );
    }
}

/// A level 20 in good gear, short on dexterity, and a person far off in the Godlands who calls a Sprite World.
fn sprite_scene(account: i32) -> (Content, PlayerView, Brain) {
    let (c, mut v, _) = fixture();
    v.character.level = 20;
    v.character.stats[..4].copy_from_slice(&[600, 300, 50, 25]);
    (v.character.hp, v.character.mp) = (600, 300);
    v.character.items[0] = 0xb0a;
    v.session.account = account;
    v.map.godland_tiles = Arc::new(BTreeSet::from([tile(v.objects[0].position)]));
    v.map.godlands = Arc::new(vec![v.objects[0].position]);
    v.map.layout = Some("layout".into());
    // Out of sight: only the chat and the minimap show this person.
    v.objects.clear();
    let mut b = Brain::new(ARCHETYPES[0], &v);
    (b.mind.intentions.as_mut().unwrap())
        .observe(&v, &c, b.profile.identity)
        .unwrap();
    b.mind.market.people = [3].into();
    b.crowd
        .bands
        .observe(&v, &c, &mut b.mind.godlands, true, b.profile.identity);
    (c, v, b)
}
/// The status and reason of the decision on `text`, if it was heard as a call.
fn decided(b: &mut Brain, v: &PlayerView, c: &Content, text: &str) -> Option<(String, String)> {
    b.receive_call(v, c, 3, "GuestObserved", "", text).unwrap();
    let last = b.calls.last.take()?;
    let field = |name: &str| last[name].as_str().unwrap().to_owned();
    Some((field("status"), field("reason")))
}

#[test]
fn anyone_fit_for_the_dungeon_can_find_a_far_caller_and_everyone_else_says_no_for_a_reason() {
    let reasons = |change: &dyn Fn(&mut PlayerView, &mut Brain, &Content)| {
        (1..=40)
            .filter_map(|account| {
                let (c, mut v, mut b) = sprite_scene(account);
                change(&mut v, &mut b, &c);
                Some(decided(&mut b, &v, &c, "sprite")?.1)
            })
            .collect::<BTreeSet<_>>()
    };
    let only = |reason: &str| BTreeSet::from([reason.to_owned()]);
    // Live, Dec 28 2026: 13 of 56 could not tell who called, and three level 20s found the Godlands unsafe.
    let newbie_who_farms_elsewhere = |_: &mut PlayerView, b: &mut Brain, _: &Content| {
        b.crowd.knows_minimap = false;
        b.crowd.bands.limit = 3;
    };
    assert_eq!(
        reasons(&newbie_who_farms_elsewhere),
        only("ready_interested")
    );
    assert_eq!(
        reasons(&|v, _, c| v.character.base_stats = c.classes[&v.character.class].caps),
        only("no_potion_need")
    );
    assert_eq!(
        reasons(&|v, _, _| v.character.level = 12),
        only("activity_readiness")
    );
    assert_eq!(
        reasons(&|v, _, _| v.character.items[5..].fill(0xae9)),
        only("no_reward_space")
    );
    let (c, mut v, mut b) = sprite_scene(1);
    v.character.level = 16;
    b.crowd.bands.limit = 3;
    let far = v.player_markers[0].position;
    let snake = Activity::Dungeon(0x718);
    assert!(progression::ready(&v, &c, 0x718));
    assert!(
        !b.reachable(&v, &c, snake, far),
        "a snake call from the Godlands"
    );
    v.map.godland_tiles = Arc::default();
    b.crowd.bands = bands::Bands::default();
    b.crowd.bands.limit = 3;
    assert!(b.reachable(&v, &c, snake, far), "or from where snakes live");
}

/// Live, Dec 29 2026: beginners who can't read the minimap answered "train here" 14 times in three hours.
#[test]
fn only_those_fit_for_the_godlands_answer_a_call_from_there() {
    let accepted = |level, text: &str, minimap| {
        (1..=30).any(|account| {
            let (c, mut v, mut b) = sprite_scene(account);
            v.character.level = level;
            b.profile.recovery = 0.3;
            b.profile.companions = 9.;
            b.crowd.knows_minimap = minimap;
            for id in 11..=13 {
                v.player_markers.push(PlayerMarker {
                    id,
                    account: 200 + id,
                    name: format!("Farmer{id}"),
                    position: v.player_markers[0].position,
                });
            }
            decided(&mut b, &v, &c, text).unwrap().0 == "accepted"
        })
    };
    for text in ["train here", "tp"] {
        for minimap in [true, false] {
            for (level, fit) in [(5, false), (13, false), (16, true), (20, true)] {
                let went = accepted(level, text, minimap);
                assert_eq!(went, fit, "{text}, level {level}, minimap {minimap}");
            }
        }
    }
}

#[test]
fn people_call_dungeons_in_their_own_words_and_bots_do_not() {
    for (text, call) in [
        ("sprite", true),
        ("lets do sprite", true),
        ("any1 wanna do sprite?", true),
        ("sprite world open come fast", true),
        ("come sprite guys", true),
        ("sprite?", false),
        ("is sprite open?", false),
        ("i died in sprite", false),
        ("no sprite", false),
        ("sprite is so easy lol", false),
        ("buy dex", false),
    ] {
        let (c, v, mut b) = sprite_scene(1);
        assert_eq!(decided(&mut b, &v, &c, text).is_some(), call, "{text}");
        b.mind.market.people.clear();
        let (c, v, mut b) = sprite_scene(1);
        b.mind.market.people.clear();
        let by_bot = decided(&mut b, &v, &c, text).is_some();
        assert_eq!(by_bot, text == "sprite", "{text}");
    }
}

#[test]
fn a_person_is_not_turned_down_over_a_fight_that_ends_in_time() {
    let (c, mut v, mut b) = sprite_scene(1);
    b.next_teleport = v.time_ms + 5000;
    let (_, reason) = decided(&mut b, &v, &c, "sprite").unwrap();
    assert_eq!(reason, "cooldown_or_recovering");
    b.calls.opportunity.as_mut().unwrap().reserve = None;
    assert_eq!(b.call_target(&v, &c).unwrap(), None, "still busy");
    v.time_ms += 5000;
    v.elapsed_ms += 5000;
    assert_eq!(b.call_target(&v, &c).unwrap(), Some(3));

    // Shot on the way out: it heals first instead of finding the caller's ground unsafe.
    let (c, mut v, mut b) = sprite_scene(1);
    b.crowd.bands.limit = 3;
    decided(&mut b, &v, &c, "sprite").unwrap();
    b.calls.opportunity.as_mut().unwrap().reserve = None;
    v.character.hp /= 2;
    assert_eq!(b.call_target(&v, &c).unwrap(), None);
    v.character.hp *= 2;
    assert_eq!(b.call_target(&v, &c).unwrap(), Some(3));
}

#[test]
fn a_harmless_enemy_in_range_keeps_nobody_from_a_dungeon_call_but_danger_does() {
    let (hobbit, medusa) = (0x617, 0x654);
    type Change = fn(&mut PlayerView);
    let calm: Change = |_| {};
    let hit: Change = |v| v.bot_damage_3s = 40;
    for (case, kind, count, distance, change, goes) in [
        ("one weak enemy in range", hobbit, 1, 6.5, calm, true),
        ("beside it", hobbit, 1, 4., calm, false),
        ("losing health", hobbit, 1, 6.5, hit, false),
        ("in a pack", medusa, 6, 6.5, calm, false),
    ] {
        let (c, mut v, mut b) = sprite_scene(1);
        for id in 0..count {
            v.objects.push(VisibleObject {
                id: 50 + id,
                kind,
                position: Pos {
                    x: v.position.x + distance,
                    y: v.position.y,
                },
                hp: c.objects[&kind].hp,
                max_hp: c.objects[&kind].hp,
                ..quest_tests::fixture().1.objects.remove(0)
            });
        }
        change(&mut v);
        assert!(
            progression::can_fight(&v, &c, &v.objects[0]),
            "{case}: only the danger differs"
        );
        let blocked = (!goes).then_some("nearby_combat_or_danger");
        let sprite = Activity::Dungeon(0x70c);
        assert_eq!(
            b.call_rejection(&v, &c, sprite, 200).unwrap(),
            blocked,
            "{case}"
        );
        // A train is no reason to leave a fight.
        let gods = b.call_rejection(&v, &c, Activity::Gods, 200).unwrap();
        assert_eq!(gods, Some("nearby_combat_or_danger"), "{case}");
    }
}

#[test]
fn an_answer_still_owed_does_not_cancel_setting_off_for_a_call() {
    for called in [true, false] {
        let (c, v, mut b) = sprite_scene(1);
        if called {
            decided(&mut b, &v, &c, "sprite").unwrap();
            b.calls.opportunity.as_mut().unwrap().reserve = None;
            assert_eq!(b.call_target(&v, &c).unwrap(), Some(3));
        }
        let mut d = Decision {
            goal: Goal::Follow(3),
            movement: None,
            aim: None,
            item: None,
            journey: Some(Journey::Regroup(3)),
            chat: None,
        };
        runtime::hold_still(&b, &mut d, true);
        assert_eq!(d.journey.is_some(), called);
    }
}

/// Everyone in `crowd` hears "sprite" and has `seconds` to act; returns who set off and what was said.
fn called(
    crowd: &mut [(Content, PlayerView, Brain)],
    seconds: u64,
) -> (BTreeSet<i32>, Vec<String>) {
    for (c, v, b) in &mut *crowd {
        b.receive_call(v, c, 3, "GuestObserved", "", "sprite")
            .unwrap();
    }
    act(crowd, &mut adventures::Society::default(), seconds)
}
fn act(
    crowd: &mut [(Content, PlayerView, Brain)],
    society: &mut adventures::Society,
    seconds: u64,
) -> (BTreeSet<i32>, Vec<String>) {
    let (mut gone, mut said) = (BTreeSet::new(), vec![]);
    for _ in 0..seconds * 5 {
        for (c, v, b) in &mut *crowd {
            v.elapsed_ms += 200;
            v.time_ms += 200;
            if b.call_target(v, c).unwrap().is_some() {
                gone.insert(v.session.account);
            }
            b.own_up(v, c, society).unwrap();
            said.extend(b.remark.take().map(|(line, _)| line.to_lowercase()));
        }
    }
    (gone, said)
}

/// Live, Dec 29 2026: 40 hurt bots accepted and 47 stayed in reserve, and two set off in an hour.
#[test]
fn the_hurt_do_not_keep_the_ready_at_home_and_join_only_while_there_is_room() {
    for first in 1..=30 {
        for (ready, late) in [(3, 0), (1, 1), (0, 2)] {
            let mut crowd: Vec<_> = (0..ready + 4).map(|n| sprite_scene(first + n)).collect();
            let hurt = first + ready;
            for (c, v, b) in &mut crowd {
                v.character.hp /= if v.session.account < hurt { 1 } else { 2 };
                b.receive_call(v, c, 3, "GuestObserved", "", "sprite")
                    .unwrap();
            }
            let mut society = adventures::Society::default();
            let (gone, _) = act(&mut crowd, &mut society, 6);
            assert!(gone.iter().all(|account| *account < hurt), "hurt: {gone:?}");
            assert!(gone.len() >= ready.min(2) as usize, "{gone:?} of {ready}");
            for (_, v, _) in &mut crowd {
                v.character.hp = v.character.stats[0];
            }
            let (healed, _) = act(&mut crowd, &mut society, 10);
            assert_eq!(healed.len(), late, "{gone:?}, then {healed:?}");
        }
    }
}

#[test]
fn a_persons_call_draws_two_when_it_suits_two_and_the_first_says_so() {
    for first in 1..=30 {
        for suited in [1, 2, 8] {
            let mut crowd: Vec<_> = (0..suited).map(|n| sprite_scene(first + n)).collect();
            let (gone, said) = called(&mut crowd, 6);
            let enough = suited.min(2) as usize;
            assert!(gone.len() >= enough, "{} of {suited}", gone.len());
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(["omw", "coming", "k omw"].contains(&said[0].as_str()));
        }
    }
}

#[test]
fn when_nobody_wants_it_one_sometimes_says_the_true_reason() {
    let mut said = BTreeSet::new();
    for first in 1..=60 {
        let mut crowd: Vec<_> = (0..4).map(|n| sprite_scene(first + n)).collect();
        for (n, (c, v, _)) in crowd.iter_mut().enumerate() {
            match n {
                0 => v.character.level = 12,
                _ => v.character.base_stats = c.classes[&v.character.class].caps,
            }
        }
        let (gone, lines) = called(&mut crowd, 6);
        assert!(gone.is_empty() && lines.len() <= 1, "{lines:?}");
        said.insert(lines.first().cloned().unwrap_or_default());
    }
    let true_ones = ["", "maxed dex already", "alrdy maxed dex", "dont need dex"];
    assert_eq!(said, true_ones.map(str::to_owned).into(), "mostly nothing");
}
