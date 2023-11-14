use super::*;
use crate::world::view::{PlayerMarker, VisibleObject};
use dialogue::Intent;

const RUE: i32 = 50;

/// A level 20 bot at (10, 10) with nothing left to want, and Rue two tiles away.
fn scene() -> (Content, PlayerView, Brain, Society) {
    let (c, mut v) = quest_tests::fixture();
    let own = &mut v.character;
    own.level = 20;
    let weapon = c.objects.values().find(|o| {
        o.slot_type == c.objects[&own.class].slots[0]
            && o.tier == Some(8)
            && !o.projectiles.is_empty()
    });
    own.items[0] = weapon.unwrap().kind.into();
    own.items[2] = 2656;
    own.items[4] = 0xa22;
    own.base_stats = c.classes[&own.class].caps;
    let rue = &mut v.objects[0];
    (rue.account, rue.name) = (Some(RUE), "Rue".into());
    (rue.kind, rue.level) = (own.class, Some(20));
    (rue.hp, rue.max_hp) = (600, 600);
    rue.equipped.clone_from(&own.items);
    v.quest = None;
    stand(&mut v, Pos { x: 12.5, y: 10.5 });
    // Someone who hunts quests rather than gods.
    let profile = (persona::PERSONAS.iter())
        .find(|p| quests::hunts_quests(p) && bands::suitable(20, p.identity) == 4)
        .unwrap();
    let mut brain = Brain::new(*profile, &v);
    brain.holiday.humans = [2].into();
    let mut society = Society::default();
    society.actors.insert(1);
    v.elapsed_ms += INVITE_AGAIN_MS;
    v.time_ms += 10_000;
    brain.company.insert(2, 0);
    observe(&mut brain, &v, &c);
    (c, v, brain, society)
}
/// Puts Rue somewhere.
fn stand(v: &mut PlayerView, position: Pos) {
    v.objects[0].position = position;
    v.player_markers = vec![PlayerMarker {
        id: 2,
        account: RUE,
        name: "Rue".into(),
        position,
    }];
}
fn observe(brain: &mut Brain, v: &PlayerView, c: &Content) {
    let identity = brain.profile.identity;
    (brain.crowd.bands).observe(v, c, &mut brain.mind.godlands, true, identity);
}
fn invitation(brain: &Brain, v: &PlayerView, c: &Content, society: &mut Society) -> Option<Plan> {
    society.next(brain, v, c, true).unwrap()
}
fn asked(brain: &Brain, v: &PlayerView, c: &Content, plan: Option<Plan>) -> String {
    let request = brain
        .adventure_request(plan.unwrap(), v, c, false, None)
        .unwrap();
    let scene = facts(&request);
    let wish = scene
        .lines()
        .find(|l| l.starts_with("You want to"))
        .unwrap();
    wish.split(" and Rue is").next().unwrap().to_owned()
}
/// What the model is told before the chat itself.
fn facts(request: &dialogue::Request) -> &str {
    let messages = &request.payload["scene"]["messages"];
    messages[0]["content"].as_str().unwrap()
}
fn rue_says(text: &str) -> Packet {
    let mut out = wire::Writer::new();
    out.utf("Rue").i32(2).i32(0).u8(5).utf("");
    out.utf(text).utf("");
    Packet {
        id: wire::TEXT,
        body: out.0,
    }
}
fn hear(
    brain: &mut Brain,
    v: &PlayerView,
    c: &Content,
    society: &mut Society,
    text: &str,
) -> dialogue::Request {
    let packet = rue_says(text);
    let request = brain.dialogue_request(&packet, v, c, society).unwrap();
    request.unwrap_or_else(|| panic!("{text:?} was not for the bot"))
}
/// What the controller does with a line it understood by itself.
fn settle(
    brain: &mut Brain,
    v: &PlayerView,
    society: &mut Society,
    mut request: dialogue::Request,
) -> Intent {
    let mut reply = request.answer.take().expect("settled without the provider");
    let intent = reply.intent;
    dialogue::act(society, brain, &mut request, &mut reply, v).unwrap();
    brain.group = society.group(1, v.elapsed_ms);
    brain.offered = society.outgoing(1, v.elapsed_ms);
    intent
}
fn portal(v: &mut PlayerView, id: i32, kind: u16, x: f32) {
    v.objects.push(VisibleObject {
        id,
        account: None,
        kind,
        name: String::new(),
        position: Pos { x, y: 14.5 },
        hp: 0,
        max_hp: 0,
        level: None,
        equipped: vec![],
        contents: vec![],
        blocks: false,
        usable: true,
        condition_mask: None,
    });
}

#[test]
fn a_bot_asks_for_help_with_what_it_needs_now() {
    let (c, v, brain, mut society) = scene();
    assert!(
        invitation(&brain, &v, &c, &mut society).is_none(),
        "nothing to ask for"
    );

    let need = |change: &dyn Fn(&mut PlayerView, &mut Brain)| {
        let (c, mut v, mut brain, mut society) = scene();
        change(&mut v, &mut brain);
        observe(&mut brain, &v, &c);
        let plan = invitation(&brain, &v, &c, &mut society);
        asked(&brain, &v, &c, plan)
    };
    let missing =
        |stat: usize| move |v: &mut PlayerView, _: &mut Brain| v.character.base_stats[stat] = 10;
    let speed = need(&missing(4));
    assert!(
        speed.contains("do Snake Pit") && speed.contains("Potion of Speed"),
        "{speed}"
    );
    let dexterity = need(&missing(5));
    assert!(dexterity.contains("do Sprite World"), "{dexterity}");
    let gear = need(&|v, _| v.character.items[2] = -1);
    assert!(gear.contains("better gear"), "{gear}");
    let level = need(&|v, _| {
        v.character.level = 12;
        v.objects[0].level = Some(9);
    });
    assert!(level.contains("level up"), "{level}");
    let gods = need(&|_, brain| {
        let farmer = (persona::PERSONAS.iter())
            .find(|p| !quests::hunts_quests(p) && bands::suitable(20, p.identity) == 4);
        brain.profile = *farmer.unwrap();
    });
    assert!(gods.contains("farm gods"), "{gods}");

    let (c, mut v, brain, mut society) = scene();
    v.character.base_stats[4] = 10;
    v.objects[0].level = Some(3);
    assert!(
        invitation(&brain, &v, &c, &mut society).is_none(),
        "a level 3 would only die there"
    );
}

#[test]
fn a_potion_that_pays_for_the_wanted_item_is_the_reason_to_go() {
    let (c, mut v, mut brain, mut society) = scene();
    v.character.base_stats[4] = 10;
    let target = (c.item_values.kinds()).find(|kind| {
        c.item_values.quote_range(*kind).is_ok()
            && pursuits::market::acquisition::helps_target(&c, *kind, 0xa4c)
            && !pursuits::market::acquisition::helps_target(&c, *kind, 0xa21)
    });
    let Some(target) = target else {
        panic!("no item is paid for with Dexterity but not Speed");
    };
    brain.mind.intentions = Some(
        serde_json::from_value(
            serde_json::json!({"next_id":2,"transition":"","main":{"id":1,"character":1,
            "objective":{"item":{"reason":"upgrade","revision":0}},"target":target}}),
        )
        .unwrap(),
    );
    brain.mind.market.set_target(Some(target));
    let plan = invitation(&brain, &v, &c, &mut society);
    let wish = asked(&brain, &v, &c, plan);
    let item = &c.objects[&(target as u16)].name;
    assert!(
        wish.contains("Sprite World") && wish.contains(&format!("pay for the {item}")),
        "{wish}"
    );
}

#[test]
fn a_yes_changes_where_the_bot_goes_and_a_no_does_not() {
    // What Rue answers, and which portal the bot then walks to.
    let go = |line: Option<&str>| {
        let (c, mut v, mut brain, mut society) = scene();
        for stat in [5, 6, 7] {
            v.character.base_stats[stat] = 10;
        }
        let plan = invitation(&brain, &v, &c, &mut society).unwrap();
        society.apply(member(1), plan, false, v.elapsed_ms);
        brain.offered = society.outgoing(1, v.elapsed_ms);
        let intent = line.map(|line| {
            let request = hear(&mut brain, &v, &c, &mut society, line);
            settle(&mut brain, &v, &mut society, request)
        });
        // The outing was for an Abyss, and the Undead Lair is closer.
        portal(&mut v, 7, 0x71a, 10.5);
        portal(&mut v, 8, 0x71b, 14.5);
        portal(&mut v, 9, 0x70c, 18.5);
        if line.is_none() {
            brain.offered = None;
        }
        (
            intent,
            quest_tests::adventure(&mut brain, &v, &c).goal,
            society,
        )
    };
    let (_, unasked, _) = go(None);
    assert_eq!(go(Some("ok go")).0, Some(Intent::Join));
    assert_eq!(unasked, Goal::Portal(7));
    let (intent, goal, _) = go(Some("k"));
    assert_eq!((intent, goal), (Some(Intent::Join), Goal::Portal(8)));
    let (intent, goal, _) = go(Some("nah lets do sprite"));
    assert_eq!((intent, goal), (Some(Intent::Join), Goal::Portal(9)));
    let (intent, goal, society) = go(Some("nah"));
    assert_eq!((intent, goal), (Some(Intent::Decline), unasked));
    assert!(society.trips.is_empty() && society.offers.is_empty());
    assert!(
        society.cooldown[&RUE] > INVITE_AGAIN_MS + 60_000,
        "the next bot leaves Rue alone"
    );
}

#[test]
fn whoever_asks_why_is_told_the_reason_and_can_still_say_yes_later() {
    let (c, mut v, mut brain, mut society) = scene();
    v.character.base_stats[4] = 10;
    let plan = invitation(&brain, &v, &c, &mut society).unwrap();
    society.apply(member(1), plan, false, v.elapsed_ms);
    brain.offered = society.outgoing(1, v.elapsed_ms);
    v.elapsed_ms += 50_000;
    let why = hear(&mut brain, &v, &c, &mut society, "why");
    assert!(why.answer.is_none(), "the provider words it");
    let scene = facts(&why);
    assert!(
        scene.contains("You asked Rue to do Snake Pit together, because its Potion of Speed"),
        "{scene}"
    );
    v.elapsed_ms += 50_000;
    brain.offered = society.outgoing(1, v.elapsed_ms);
    let yes = hear(&mut brain, &v, &c, &mut society, "ok lets go");
    assert_eq!(settle(&mut brain, &v, &mut society, yes), Intent::Join);
    let how = hear(&mut brain, &v, &c, &mut society, "how come u need it");
    let scene = facts(&how);
    assert!(
        scene.contains("Agreed: you and Rue do Snake Pit"),
        "{scene}"
    );
    let go = hear(&mut brain, &v, &c, &mut society, "ok go");
    assert_eq!(settle(&mut brain, &v, &mut society, go), Intent::Talk);
    v.elapsed_ms += 60_000;
    assert_eq!(
        (society.partner(RUE, v.elapsed_ms), society.host(RUE)),
        (None, Some(1))
    );
    let moved = hear(&mut brain, &v, &c, &mut society, "wanna do gods instead");
    settle(&mut brain, &v, &mut society, moved);
    assert_eq!(brain.group.unwrap().purpose, Purpose::Godlands);
}

#[test]
fn a_yes_on_an_old_outing_gets_the_full_wait_and_a_bye_at_the_door_ends_it() {
    let (c, mut v, mut brain, mut society) = scene();
    society.actors.insert(9);
    let offer = |account| {
        Plan::Answer(Offer {
            from: member(1),
            to: member(account),
            purpose: Purpose::Equipment,
            until: u64::MAX,
            answer_started: false,
            wish: None,
        })
    };
    society.apply(member(1), offer(9), true, v.elapsed_ms);
    v.elapsed_ms += 599_000;
    society.apply(member(1), offer(RUE), true, v.elapsed_ms);
    v.elapsed_ms += 110_000;
    brain.group = society.group(1, v.elapsed_ms);
    assert_eq!(brain.guest(), Some(RUE));
    brain.portal = Some((7, v.time_ms + 5000));
    brain.calls.guest = Some(2);
    let bye = hear(&mut brain, &v, &c, &mut society, "bye");
    assert_eq!(settle(&mut brain, &v, &mut society, bye), Intent::Leave);
    assert!(!brain.holding_door() && society.group(RUE, v.elapsed_ms).is_none());
}

#[test]
fn whoever_asks_to_come_along_is_taken_along() {
    for line in [
        "can i come",
        "can i follow u?",
        "wanna play together",
        "yo can i come with u pls",
        "can u help me lvl up",
    ] {
        let (c, mut v, mut brain, mut society) = scene();
        v.character.base_stats[4] = 10;
        let line = &format!("{} {line}", brain.profile.name);
        let request = hear(&mut brain, &v, &c, &mut society, line);
        assert_eq!(
            settle(&mut brain, &v, &mut society, request),
            Intent::Talk,
            "{line}"
        );
        assert_eq!(brain.guest(), Some(RUE), "{line}");
        assert_eq!(brain.seeking(&v), Some(0x718), "its own plan stands");
        stand(&mut v, Pos { x: 40.5, y: 10.5 });
        v.map.allow_teleport = false;
        let goal = quest_tests::adventure(&mut brain, &v, &c).goal;
        assert_eq!(goal, Goal::Follow(2), "a yes is meant: {line}");
        v.objects[0].position.x = 12.5;
        let again = hear(&mut brain, &v, &c, &mut society, line);
        assert_eq!(settle(&mut brain, &v, &mut society, again), Intent::Talk);
    }

    // A person comes before a party of bots.
    let (c, v, mut brain, mut society) = scene();
    society.actors.insert(9);
    let party = Offer {
        from: member(1),
        to: member(9),
        purpose: Purpose::Equipment,
        until: u64::MAX,
        answer_started: false,
        wish: None,
    };
    society.apply(member(1), Plan::Answer(party), true, v.elapsed_ms);
    brain.group = society.group(1, v.elapsed_ms);
    let line = format!("{} can i come", brain.profile.name);
    let request = hear(&mut brain, &v, &c, &mut society, &line);
    assert_eq!(settle(&mut brain, &v, &mut society, request), Intent::Talk);
    assert_eq!(brain.group.unwrap().members.len(), 2);
}

#[test]
fn whoever_may_not_come_along_is_told_the_true_reason() {
    type Change = fn(&mut PlayerView, &mut Brain, &mut Society);
    let cases: [(Change, &str); 4] = [
        (
            |v, _, _| v.objects[0].level = Some(3),
            "because Rue is not strong enough for that: you want to farm gods",
        ),
        (
            |v, _, _| v.objects[0].hp = 100,
            "because Rue is hurt: you want to farm gods",
        ),
        (
            |_, brain, _| brain.profile.seated = true,
            "because you are trading here",
        ),
        (
            |v, brain, society| {
                let offer = Offer {
                    from: member(1),
                    to: Member {
                        account: 60,
                        name: "Jo".into(),
                    },
                    purpose: Purpose::Godlands,
                    until: u64::MAX,
                    answer_started: false,
                    wish: None,
                };
                society.apply(member(1), Plan::Answer(offer), true, v.elapsed_ms);
                brain.group = society.group(1, v.elapsed_ms);
            },
            "because you are playing with Jo",
        ),
    ];
    for (change, why) in cases {
        let (c, mut v, mut brain, mut society) = scene();
        change(&mut v, &mut brain, &mut society);
        let line = format!("{} can i come", brain.profile.name);
        let request = hear(&mut brain, &v, &c, &mut society, &line);
        assert!(request.answer.is_none(), "the provider words it: {why}");
        assert_eq!(
            request.payload["allowed_intents"],
            serde_json::json!(["talk", "decline"]),
            "{why}"
        );
        let told = facts(&request);
        assert!(told.contains("You won't, because"), "{told}");
        assert!(told.contains(why), "{told}");
        assert!(society.host(RUE).is_none() && society.offers.is_empty());
    }
}

/// Rue asks everyone; what each bot then does by itself, looking every tenth of a second. Jo stands beside her.
fn everyone_hears(
    text: &str,
    jo: Option<&str>,
    bots: &mut [(Content, PlayerView, Brain)],
) -> Vec<Option<(u64, dialogue::Request)>> {
    let mut society = Society::default();
    society.actors.extend([1, 9]);
    let mut lines = vec![(0, 2, "Rue", text)];
    lines.extend(jo.map(|line| (2000, 3, "Jo", line)));
    let mut taken: Vec<_> = bots.iter().map(|_| None).collect();
    for ms in (0..12_000).step_by(100) {
        for (n, (c, v, brain)) in bots.iter_mut().enumerate() {
            for (_, id, name, line) in lines.iter().filter(|(at, ..)| *at == ms) {
                let mut out = wire::Writer::new();
                out.utf(name).i32(*id).i32(0).u8(5).utf("");
                out.utf(line).utf("");
                let packet = Packet {
                    id: wire::TEXT,
                    body: out.0,
                };
                let at_once = brain.dialogue_request(&packet, v, c, &mut society);
                assert!(at_once.unwrap().is_none(), "{line}");
            }
            v.elapsed_ms += 100;
            if let Some(request) = brain.answer_everyone(v, c, &mut society).unwrap() {
                taken[n] = Some((ms, request));
            }
        }
    }
    taken
}
/// A bot `away` tiles east of Rue, who has Jo beside her or not.
fn onlooker(account: i32, away: f32, jo: bool) -> (Content, PlayerView, Brain) {
    let (c, mut v, mut brain, _) = scene();
    (v.session.account, v.session.player) = (account, 100 + account);
    brain.mind.account = account;
    brain.mind.market.name = format!("Bot{account}");
    let rue = v.objects[0].position;
    v.position = Pos {
        x: rue.x + away,
        y: rue.y,
    };
    if jo {
        let mut o = quest_tests::fixture().1.objects.remove(0);
        (o.id, o.account, o.name) = (3, Some(60), "Jo".into());
        o.position = Pos {
            x: rue.x - 1.,
            y: rue.y,
        };
        v.objects.push(o);
        brain.holiday.humans.insert(3);
    }
    (c, v, brain)
}

#[test]
fn a_question_to_everyone_gets_one_answer_from_the_nearest_unless_a_person_gives_it() {
    let bots = |jo| [onlooker(1, 7., jo), onlooker(9, 3., jo)];
    for question in ["im new, what do i do", "anyone know how to get def?"] {
        let taken = everyone_hears(question, None, &mut bots(false));
        assert!(taken[0].is_none(), "{question}");
        let (at, request) = taken[1].as_ref().expect(question);
        assert!(*at < 1000 && request.answer.is_none(), "{question}");

        let taken = everyone_hears(question, None, &mut bots(true));
        assert!(taken[0].is_none(), "{question}");
        let (at, _) = taken[1].as_ref().expect("Jo says nothing");
        assert!(*at >= 5000, "Jo gets time to answer: {at}");

        let taken = everyone_hears(question, Some("click a portal"), &mut bots(true));
        assert!(taken.iter().all(Option::is_none), "Jo answered");
    }
    let taken = everyone_hears(
        "im new, what do i do",
        Some("how do i shoot"),
        &mut bots(true),
    );
    let names = taken
        .iter()
        .flatten()
        .map(|(_, r)| r.name.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(names, ["Jo", "Rue"].into(), "two questions, not an answer");
    for talk in ["did u do the homework", "wanna play together", "u coming?"] {
        let taken = everyone_hears(talk, None, &mut bots(true));
        assert!(taken.iter().all(Option::is_none), "Rue meant Jo: {talk}");
    }
}

#[test]
fn a_request_to_everyone_goes_to_someone_who_can_say_yes() {
    let trader = |account, away| {
        let mut bot = onlooker(account, away, false);
        bot.2.profile.seated = true;
        bot
    };
    let line = "any1 wanna play together";
    let mut bots = [trader(1, 1.), onlooker(9, 6., false)];
    let mut taken = everyone_hears(line, None, &mut bots);
    assert!(taken[0].is_none(), "the trader leaves it to others");
    let (_, request) = taken[1].take().expect("someone comes along");
    assert_eq!(request.answer.unwrap().intent, Intent::Talk);
    assert!(
        request.payload["allowed_intents"]
            .to_string()
            .contains("follow")
    );

    let mut taken = everyone_hears(line, None, &mut [trader(1, 1.)]);
    let (_, request) = taken[0].take().expect("nobody can, so one says so");
    assert!(facts(&request).contains("because you are trading here"));
}

#[test]
fn another_plan_is_refused_for_the_reason_it_fails() {
    for (hurt, level, why) in [
        (true, 20, "because Rue is hurt"),
        (false, 5, "because Rue is not strong enough for that"),
    ] {
        let (c, mut v, mut brain, mut society) = scene();
        v.character.level = 12;
        v.objects[0].level = Some(5);
        let plan = invitation(&brain, &v, &c, &mut society).unwrap();
        society.apply(member(1), plan, false, v.elapsed_ms);
        brain.offered = society.outgoing(1, v.elapsed_ms);
        v.character.level = 20;
        v.objects[0].level = Some(level);
        if hurt {
            v.objects[0].hp = 100;
        }
        let request = hear(&mut brain, &v, &c, &mut society, "nah lets do gods");
        assert!(request.answer.is_none());
        assert!(facts(&request).contains(why), "{}", facts(&request));
    }
}

#[test]
fn partners_walk_to_the_portal_together() {
    let (c, mut v, mut brain) = out_with_rue();
    enter(&mut v, &mut brain, NEXUS, "nexus");
    portal(&mut v, 7, 0x712, 11.5);
    v.objects.last_mut().unwrap().name = "NexusPortal.Djinn (60/85)".into();
    brain.nexus_until = u64::MAX;
    assert!(brain.escort(&v).is_none());
    v.position = Pos { x: 25.5, y: 14.5 };
    for (behind, goal) in [
        (3., Goal::Portal(7)),
        (10., Goal::Gather(1)),
        (7., Goal::Gather(1)),
        (5., Goal::Portal(7)),
        // Whoever is ahead is not waited for.
        (-13., Goal::Follow(2)),
    ] {
        let x = v.position.x + behind;
        stand(&mut v, Pos { x, y: 14.5 });
        let d = decide(&mut brain, &mut v, &c);
        assert_eq!((behind, &d.goal), (behind, &goal));
        brain.goal = d.goal;
    }
    v.position = Pos { x: 11.5, y: 14.5 };
    stand(&mut v, Pos { x: 25.5, y: 14.5 });
    assert!(
        decide(&mut brain, &mut v, &c).journey.is_none(),
        "holds the door"
    );
    stand(&mut v, Pos { x: 13.5, y: 14.5 });
    brain.meet_guest(&v);
    let entering = decide(&mut brain, &mut v, &c);
    assert!(matches!(entering.journey, Some(Journey::Portal(7))));
}

#[test]
fn partners_stay_together_and_the_outing_ends() {
    let (c, mut v, mut brain, mut society) = scene();
    let offer = Offer {
        from: member(1),
        to: member(RUE),
        purpose: Purpose::Run {
            portal: 0x718,
            item: None,
        },
        until: v.elapsed_ms + 60_000,
        answer_started: false,
        wish: None,
    };
    society.apply(member(1), Plan::Answer(offer), true, v.elapsed_ms);
    brain.group = society.group(1, v.elapsed_ms);
    assert_eq!(brain.seeking(&v), Some(0x718));

    // Rue is fifteen tiles behind when the portal is reached, then catches up.
    v.map.allow_teleport = false;
    v.position = Pos { x: 40.5, y: 14.5 };
    stand(&mut v, Pos { x: 30.5, y: 14.5 });
    portal(&mut v, 7, 0x718, 40.5);
    let waiting = quest_tests::adventure(&mut brain, &v, &c);
    assert_eq!(waiting.goal, Goal::Portal(7));
    assert!(waiting.journey.is_none() && waiting.chat.is_some());
    stand(&mut v, Pos { x: 39.5, y: 14.5 });
    brain.meet_guest(&v);
    let entering = quest_tests::adventure(&mut brain, &v, &c);
    assert!(matches!(entering.journey, Some(Journey::Portal(7))));

    v.objects.pop();
    stand(&mut v, Pos { x: 20.5, y: 14.5 });
    assert_eq!(
        quest_tests::adventure(&mut brain, &v, &c).goal,
        Goal::Follow(2)
    );
    v.player_markers.clear();
    assert!(
        matches!(
            quest_tests::adventure(&mut brain, &v, &c).goal,
            Goal::Gather(_)
        ),
        "waits for a partner still on the way in"
    );

    assert_eq!(brain.parting(&v, 2), RUE, "a bye ends it for every bot");

    let before = (20, v.character.clears);
    assert!(!brain.group.as_ref().unwrap().met(&v, &before));
    v.character.clears[1] += 1;
    assert!(brain.group.as_ref().unwrap().met(&v, &before));
    society.completed(1, &v, &before);
    brain.group = society.group(1, v.elapsed_ms);
    assert!(brain.guest().is_none(), "the goal is met");
    society.leave(1);
    assert!(society.trips.is_empty(), "Rue alone is not an outing");
}

fn out_with_rue() -> (Content, PlayerView, Brain) {
    let (c, v, mut brain, mut society) = scene();
    let offer = Offer {
        from: member(1),
        to: member(RUE),
        purpose: Purpose::Equipment,
        until: v.elapsed_ms + 60_000,
        answer_started: false,
        wish: None,
    };
    society.apply(member(1), Plan::Answer(offer), true, v.elapsed_ms);
    brain.group = society.group(1, v.elapsed_ms);
    brain.nexus_until = 0;
    (c, v, brain)
}
const NEXUS: i32 = -2;
fn decide(brain: &mut Brain, v: &mut PlayerView, c: &Content) -> Decision {
    v.tick += 5;
    v.time_ms += 250;
    brain.decide(v, c).unwrap()
}
fn enter(v: &mut PlayerView, brain: &mut Brain, world: i32, template: &str) {
    v.session.world = world;
    brain.session.0 = world;
    v.map.template = Some(template.into());
}

#[test]
fn a_trade_or_a_vault_visit_is_waited_for_two_minutes_with_one_word() {
    for gone in [false, true] {
        let (c, mut v, mut brain) = out_with_rue();
        enter(&mut v, &mut brain, NEXUS, "nexus");
        portal(&mut v, 7, 0x712, 11.5);
        v.objects[1].name = "Medusa (3/85)".into();
        v.position = Pos { x: 11.5, y: 18.5 };
        stand(&mut v, Pos { x: 12.5, y: 25.5 });
        if gone {
            v.objects.remove(0);
            v.player_markers.clear();
        }
        assert!(brain.escort(&v).is_none());
        for n in 1..=11 {
            v.elapsed_ms += 10_000;
            let word = brain.escort(&v);
            if n == 1 {
                assert!(word.unwrap().lines.contains(&"k ill wait"));
            } else {
                assert!(word.is_none(), "said it once");
            }
            let d = decide(&mut brain, &mut v, &c);
            assert!(d.journey.is_none() && d.movement.is_none(), "{:?}", d.goal);
        }
        v.elapsed_ms += 11_000;
        brain.group.as_mut().unwrap().host = 9;
        assert!(brain.escort(&v).is_none(), "one bot speaks");
        brain.group.as_mut().unwrap().host = 1;
        assert_eq!(brain.escort(&v).unwrap().over, Some("person_elsewhere"));
    }
}

#[test]
fn private_trading_and_unseen_world_changes_make_no_difference_to_the_escort() {
    let (c, _, brain) = out_with_rue();
    let c = Arc::new(c);
    let mut d =
        crate::world::Directory::test_with_seed(std::path::Path::new("data"), c.clone(), 8, 7)
            .unwrap();
    let (packets, _receiver) = tokio::sync::mpsc::channel(1024);
    let (lost, _) = tokio::sync::watch::channel(None);
    let mut join = |account, name: &str| {
        let mut ch =
            crate::store::Character::fresh(c.get(crate::content::WIZARD).unwrap()).unwrap();
        (ch.account, ch.id, ch.name) = (account, account, name.into());
        let output = (account == 1).then(|| crate::world::Output {
            packets: packets.clone(),
            lost: lost.clone(),
        });
        d.worlds.get_mut(&NEXUS).unwrap().enter(ch, output).unwrap()
    };
    let (me, rue, jo) = (join(1, "Moss"), join(RUE, "Rue"), join(60, "Jo"));
    d.worlds.get_mut(&NEXUS).unwrap().updates(me, true).unwrap();
    let observe = |d: &crate::world::Directory| {
        let mut v = d.player_view(me).unwrap();
        let mut b = Brain::new(ARCHETYPES[0], &v);
        b.group = brain.group.clone();
        assert!(b.escort(&v).is_none());
        v.elapsed_ms += 4000;
        let words = b.escort(&v).map(|w| w.lines);
        let action = decide(&mut b, &mut v, &c);
        (
            words,
            action.goal,
            action.movement.map(tile),
            action.journey.is_some(),
        )
    };
    let beside = observe(&d);
    let w = d.worlds.get_mut(&NEXUS).unwrap();
    w.request_trade(rue, "Jo".into()).unwrap();
    w.request_trade(jo, "Rue".into()).unwrap();
    assert!(w.has_active_trade(rue));
    assert_eq!(observe(&d), beside);
    let ch = d.worlds.get_mut(&NEXUS).unwrap().leave(rue).unwrap();
    let away = observe(&d);
    let vault = d.instance("vault", Some(RUE), None).unwrap();
    for world in [vault, -3, 1] {
        let player = d
            .worlds
            .get_mut(&world)
            .unwrap()
            .enter(ch.clone(), None)
            .unwrap();
        assert_eq!(observe(&d), away);
        d.worlds.get_mut(&world).unwrap().leave(player).unwrap();
    }
}

#[test]
fn only_a_witnessed_entry_picks_a_door_for_a_missing_partner() {
    use crate::world::view::ObservedDungeonEntry;
    for (world, template, kind) in [(NEXUS, "nexus", 0x712), (1, "realm", 0x71b)] {
        let (c, mut v, mut brain) = out_with_rue();
        enter(&mut v, &mut brain, world, template);
        assert!(brain.escort(&v).is_none());
        for id in [7, 8] {
            portal(&mut v, id, kind, 11.5 + (id - 7) as f32 * 3.);
            v.objects.last_mut().unwrap().name = "Medusa (3/85)".into();
        }
        v.objects.remove(0);
        v.player_markers.clear();
        v.dungeon_entries.push(ObservedDungeonEntry {
            source_world: world,
            sequence: 2,
            entrant: 2,
            account: 99,
            name: "Other".into(),
            portal: 8,
            portal_kind: kind,
            observed_ms: v.elapsed_ms,
            expires_ms: v.elapsed_ms + 10_000,
        });
        assert!(brain.escort(&v).is_none());
        let unknown = decide(&mut brain, &mut v, &c);
        assert!(matches!(unknown.goal, Goal::Gather(_)) && unknown.journey.is_none());
        let e = &mut v.dungeon_entries[0];
        (e.account, e.name) = (RUE, "Rue".into());
        assert_eq!(decide(&mut brain, &mut v, &c).goal, Goal::Portal(8));
        v.position = Pos { x: 14.5, y: 14.5 };
        let near = decide(&mut brain, &mut v, &c);
        assert!(
            matches!(near.journey, Some(Journey::Portal(8))),
            "{:?}",
            near.journey
        );
        let (hp, max) = (v.character.hp, v.character.stats[0]);
        v.character.hp = max * 7 / 10;
        let hurt = decide(&mut brain, &mut v, &c);
        assert!(
            hurt.journey.is_none(),
            "heals before it follows: {:?}",
            hurt.goal
        );
        v.character.hp = hp;
        v.elapsed_ms += 11_000;
        let expired = decide(&mut brain, &mut v, &c);
        assert!(matches!(expired.goal, Goal::Gather(_)) && expired.journey.is_none());
    }
}

#[test]
fn a_yes_counts_from_someone_already_through_the_door() {
    use crate::world::view::ObservedDungeonEntry;
    let (c, mut v, mut brain, mut society) = scene();
    v.character.base_stats[5] = 10;
    let plan = invitation(&brain, &v, &c, &mut society).unwrap();
    society.apply(member(1), plan, false, v.elapsed_ms);
    brain.offered = society.outgoing(1, v.elapsed_ms);
    enter(&mut v, &mut brain, NEXUS, "nexus");
    let mut request = hear(&mut brain, &v, &c, &mut society, "aight bet");
    portal(&mut v, 8, 0x712, 12.5);
    v.objects.last_mut().unwrap().name = "Medusa (3/85)".into();
    v.dungeon_entries.push(ObservedDungeonEntry {
        source_world: NEXUS,
        sequence: 2,
        entrant: 2,
        account: RUE,
        name: "Rue".into(),
        portal: 8,
        portal_kind: 0x712,
        observed_ms: v.elapsed_ms,
        expires_ms: v.elapsed_ms + 10_000,
    });
    v.objects.remove(0);
    v.player_markers.clear();
    v.elapsed_ms += 2000;
    // The bot's own bags were being saved just then.
    v.lifecycle.busy = true;
    let mut yes = dialogue::Reply {
        intent: Intent::Join,
        reply: "k".into(),
    };
    dialogue::act(&mut society, &mut brain, &mut request, &mut yes, &v).unwrap();
    v.lifecycle.busy = false;
    brain.group = society.group(1, v.elapsed_ms);
    brain.nexus_until = 0;
    brain.escort(&v);
    assert_eq!(decide(&mut brain, &mut v, &c).goal, Goal::Portal(8));
}

#[test]
fn an_outing_keeps_to_ground_the_weaker_partner_survives_and_ends_with_their_death() {
    let (c, mut v, mut brain) = out_with_rue();
    v.session.world = 1;
    let mut god = quest_tests::fixture().1.objects.remove(0);
    let kind = |tier| {
        c.objects
            .values()
            .find(|o| o.enemy && bands::tier(o.terrain) == tier)
    };
    (god.id, god.kind) = (30, kind(4).unwrap().kind);
    god.position = Pos { x: 60.5, y: 10.5 };
    v.objects.push(god);
    for (level, limit) in [(20, 4), (12, 2), (3, 0)] {
        v.objects[0].level = Some(level);
        assert!(brain.escort(&v).is_none());
        observe(&mut brain, &v, &c);
        assert_eq!(brain.crowd.bands.limit, limit);
        let goal = quest_tests::adventure(&mut brain, &v, &c).goal;
        let climbs = matches!(goal, Goal::Venture | Goal::Hunt(30));
        assert_eq!(climbs, level == 20, "{goal:?}");
    }
    v.objects[0].hp = 0;
    let word = brain.escort(&v).unwrap();
    assert_eq!((word.over, word.lines.len()), (Some("person_died"), 0));
}

#[test]
fn a_hurt_partner_gets_a_potion_and_the_enemy_at_their_heels_shot() {
    let (c, mut v, mut brain) = out_with_rue();
    v.session.world = 1;
    assert!(brain.escort(&v).is_none());
    v.character.items[5] = 0xa22;
    v.character.items[6] = 0xa22;
    let mut foes = [3., -5.].map(|dx| {
        let mut foe = quest_tests::fixture().1.objects.remove(0);
        foe.position = Pos {
            x: 10.5 + dx,
            y: 10.5,
        };
        foe
    });
    (foes[0].id, foes[1].id) = (31, 32);
    v.objects.extend(foes);
    stand(&mut v, Pos { x: 7.5, y: 10.5 });
    for hurt in [false, true] {
        v.objects[0].hp = if hurt { 200 } else { 600 };
        let d = quest_tests::adventure(&mut brain, &v, &c);
        assert_eq!(d.goal, Goal::Fight(if hurt { 32 } else { 31 }));
        let gives = matches!(d.item, Some(Action::Drop { slot }) if slot.kind == 0xa22);
        assert_eq!(gives, hurt);
    }
    let mut bag = v.objects.pop().unwrap();
    (bag.kind, bag.contents) = (0x500, vec![0xa22]);
    assert!(brain.remark.is_none() && !brain.handed_out(&v, &bag));
    brain.dropped_health(&v);
    assert!(brain.remark.is_some());
    assert!(
        brain.handed_out(&v, &bag),
        "it does not take the potion back"
    );
}

#[test]
fn a_visit_to_the_vault_does_not_end_a_talk() {
    let (c, v, mut brain, mut society) = scene();
    hear(&mut brain, &v, &c, &mut society, "hi");
    brain.stop_chatting(v.elapsed_ms);
    let carried = brain.pack();
    society.release(1);
    let mut back = Brain::new(ARCHETYPES[0], &v);
    back.holiday.humans = brain.holiday.humans;
    back.unpack(carried, true, &mut society);
    assert_eq!(society.partner(RUE, v.elapsed_ms), None);
    let carried = back.pack();
    back.unpack(carried, false, &mut society);
    assert!(back.conversing(RUE, v.elapsed_ms) && !back.chatting(v.elapsed_ms));
    assert_eq!(society.partner(RUE, v.elapsed_ms), Some(1));
    let request = hear(&mut back, &v, &c, &mut society, "whats up");
    let messages = request.payload["scene"]["messages"].to_string();
    assert!(messages.contains("Rue: hi"), "{messages}");
    society.talk(RUE, 9, v.elapsed_ms + 90_000);
    let carried = back.pack();
    back.unpack(carried, false, &mut society);
    assert_eq!(
        society.partner(RUE, v.elapsed_ms),
        Some(9),
        "Rue found someone else"
    );
}

fn member(account: i32) -> Member {
    let name = if account == RUE { "Rue" } else { "Moss" };
    Member {
        account,
        name: name.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Named,
    Near,
    Private,
}
/// Rue says this to the bot; returns what it answers by itself.
fn ask(
    way: Way,
    text: &str,
    (c, v): (&Content, &PlayerView),
    brain: &mut Brain,
    society: &mut Society,
) -> String {
    let request = match way {
        Way::Named => {
            let text = format!("{} {text}", brain.mind.market.name);
            hear(brain, v, c, society, &text)
        }
        Way::Near => hear(brain, v, c, society, text),
        Way::Private => {
            let peer = conversation::Peer::seen(&v.objects[0]).unwrap();
            brain
                .whisper_request(text, &peer, v, c, false, society)
                .unwrap()
        }
    };
    let reply = request.answer.map(|a| a.reply.to_lowercase());
    brain.group = society.group(1, v.elapsed_ms);
    reply.unwrap_or_else(|| panic!("{way:?} {text:?} is left to the model"))
}
/// The scene, with Dexterity still to gain.
fn wanting_dexterity() -> (Content, PlayerView, Brain, Society) {
    let (c, mut v, mut brain, society) = scene();
    v.character.base_stats[5] = 10;
    v.session.world = 1;
    brain.session.0 = 1;
    brain.nexus_until = 0;
    observe(&mut brain, &v, &c);
    (c, v, brain, society)
}

#[test]
fn calls_invitations_and_outings_reach_the_small_log_without_names_or_words() {
    let log = std::env::temp_dir().join(format!("outcomes-{}", rand::random::<u64>()));
    let _logs = crate::lag_log::capture(&log);
    let (c, mut v, mut brain, mut society) = wanting_dexterity();
    brain.mind.market.people = [2].into();
    for call in ["sprite here", "gods train"] {
        brain.receive_call(&v, &c, 2, "Rue", "", call).unwrap();
    }
    let mut rng = rand::rngs::StdRng::seed_from_u64(7);
    let said = (0..100).find_map(|n| {
        let no = refusals::Answer::no(0, &["maxed dex already"]);
        (society.refusals).weigh(RUE, "sprite", (1, no), v.elapsed_ms + n * 5000);
        (society.refusals).speak(1, v.elapsed_ms + n * 5000 + 4500, &mut rng)
    });
    assert!(said.is_some());
    let to_rue = Plan::Invite {
        peer: member(RUE),
        purpose: Purpose::Equipment,
    };
    for (n, joined) in [None, Some(false), Some(true)].into_iter().enumerate() {
        let now = v.elapsed_ms + n as u64;
        society.apply(member(1), to_rue.clone(), false, now);
        let Some(joined) = joined else {
            society.expire(now + 60_000);
            continue;
        };
        let offer = society.outgoing(1, now).unwrap();
        society.apply(member(1), Plan::Answer(offer), joined, now);
        society.leave(1);
    }
    brain.profile.seated = true;
    ask(
        Way::Named,
        "come sprite with me",
        (&c, &v),
        &mut brain,
        &mut society,
    );
    brain.profile.seated = false;
    ask(
        Way::Near,
        "come sprite with me",
        (&c, &v),
        &mut brain,
        &mut society,
    );
    for n in 0..5 {
        brain.escort(&v);
        v.elapsed_ms += 10_000;
        if n == 2 {
            v.player_markers.clear();
        }
    }
    society.leave(1);
    brain.group = None;
    brain.escort(&v);
    // Bots out among themselves are nobody's outing.
    bots_out(&mut brain, &v, &mut society, 1, RUE);
    brain.group = None;
    brain.escort(&v);

    let logged = std::fs::read_to_string(&log).unwrap();
    std::fs::remove_file(log).unwrap();
    for word in ["Rue", "come sprite", "maxed", "trading", "Gods"] {
        assert!(!logged.contains(word), "{word}: {logged}");
    }
    let rows: Vec<serde_json::Value> = (logged.lines())
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["fields"].take())
        .collect();
    let of = |message: &str, fact: &str| -> Vec<_> {
        let rows = rows.iter().filter(|f| f["message"] == message);
        rows.map(|f| f[fact].clone()).collect()
    };
    let calls = of("public activity call decision", "person");
    assert!(!calls.is_empty() && calls.iter().all(|p| p == true));
    assert_eq!(of("bot said why nobody came", "length"), [17]);
    assert_eq!(
        of("invitation to a person ended", "answer"),
        ["unanswered", "declined", "accepted"]
    );
    assert_eq!(
        of("bot asked along to a dungeon", "reason"),
        [serde_json::json!("occupied"), serde_json::Value::Null]
    );
    let joined = "autonomous adventure joined for a person who asked";
    assert_eq!(of(joined, "peer"), [RUE]);
    let ended = "outing with a person ended";
    assert_eq!(of(ended, "reason"), ["left"]);
    assert_eq!(of(ended, "seconds"), [50]);
    assert_eq!(of(ended, "together_seconds"), [20]);
}

/// Daniel, Dec 29 2026: "I told this bot to come sprite with me and it didn't".
#[test]
fn whoever_is_asked_along_to_a_dungeon_says_yes_and_goes_in() {
    let lines = [
        "come sprite with me",
        "sprite?",
        "wanna do sprite",
        "can u help me do sprite",
        "lets go sprite world",
    ];
    for text in lines {
        for way in [Way::Named, Way::Near, Way::Private] {
            for (nexus, open, hurt) in [
                (false, true, false),
                (false, true, true),
                (false, false, false),
                (true, false, false),
            ] {
                let case = format!("{way:?} {text:?} nexus {nexus} open {open} hurt {hurt}");
                let (c, mut v, mut brain, mut society) = wanting_dexterity();
                if nexus {
                    enter(&mut v, &mut brain, NEXUS, "nexus");
                    portal(&mut v, 7, 0x712, 11.5);
                    v.objects.last_mut().unwrap().name = "Medusa (3/85)".into();
                }
                if open {
                    portal(&mut v, 8, 0x70c, 11.5);
                }
                let max = v.character.stats[0];
                v.character.hp = if hurt { max / 2 } else { max };
                let reply = ask(way, text, (&c, &v), &mut brain, &mut society);
                assert_eq!(
                    reply.contains("hp") || reply.contains("heal"),
                    hurt,
                    "{reply}"
                );
                assert_eq!(brain.guest(), Some(RUE), "{case}: {reply}");
                let goes = |v: &mut PlayerView, brain: &mut Brain, id: i32| {
                    (0..60).any(|_| {
                        brain.escort(v);
                        brain.meet_guest(v);
                        let d = decide(brain, v, &c);
                        v.elapsed_ms += 250;
                        // The call at the door has been typed.
                        if d.chat.is_some() {
                            brain.portal = Some((id, v.time_ms));
                        }
                        v.position = d.movement.unwrap_or(v.position);
                        stand(v, v.position);
                        brain.goal = d.goal;
                        matches!(d.journey, Some(Journey::Portal(to)) if to == id)
                    })
                };
                if nexus {
                    assert!(goes(&mut v, &mut brain, 7), "{case}: to the Realm");
                    enter(&mut v, &mut brain, 1, "realm");
                    v.objects.pop();
                }
                if !open {
                    assert!(!goes(&mut v, &mut brain, 8), "{case}: no door yet");
                    let x = v.position.x + 3.;
                    portal(&mut v, 8, 0x70c, x);
                    v.objects.last_mut().unwrap().position.y = v.position.y;
                }
                if hurt {
                    assert!(!goes(&mut v, &mut brain, 8), "{case}: heals first");
                    v.character.hp = max;
                }
                assert!(goes(&mut v, &mut brain, 8), "{case}: into the Sprite World");
            }
        }
    }
}

#[test]
fn whoever_does_not_go_says_the_true_reason() {
    type Change = fn(&mut PlayerView, &mut Brain, &mut Society);
    let cases: [(&str, Change); 8] = [
        ("dex", |v, _, _| v.character.base_stats[5] = 75),
        ("lvl 12", |v, _, _| v.character.level = 12),
        ("hp is 2 low", |v, _, _| v.character.stats[0] = 300),
        ("full", |v, _, _| v.character.items[4..].fill(0xae9)),
        ("trading", |_, b, s| {
            b.profile.seated = true;
            s.cooldown.insert(1, u64::MAX);
        }),
        ("lvl 8", |v, _, _| v.character.level = 8),
        ("some1", |v, b, s| {
            s.come_along(
                member(1),
                Member {
                    account: 60,
                    name: "Jo".into(),
                },
                Purpose::Godlands,
                v.elapsed_ms,
            );
            b.group = s.group(1, v.elapsed_ms);
        }),
        ("dungeon", |v, _, _| {
            v.map.template = Some("undead-lair".into())
        }),
    ];
    for (reason, change) in cases {
        for nexus in [false, true] {
            if nexus && reason == "dungeon" {
                continue;
            }
            let (c, mut v, mut brain, mut society) = wanting_dexterity();
            if nexus {
                enter(&mut v, &mut brain, NEXUS, "nexus");
            }
            change(&mut v, &mut brain, &mut society);
            let reply = ask(
                Way::Named,
                "come sprite with me",
                (&c, &v),
                &mut brain,
                &mut society,
            );
            assert!(reply.contains(reason), "{reason}, nexus {nexus}: {reply}");
            assert_ne!(brain.guest(), Some(RUE));
        }
    }
    let (c, mut v, mut brain, mut society) = wanting_dexterity();
    v.player_markers.clear();
    let reply = ask(Way::Private, "sprite?", (&c, &v), &mut brain, &mut society);
    assert!(
        reply.contains("realm") && brain.guest().is_none(),
        "{reply}"
    );
}

#[test]
fn a_yes_reaches_someone_far_off_in_the_godlands_and_a_trader_leaves_it_to_the_next_bot() {
    let (c, mut v, mut brain, mut society) = wanting_dexterity();
    let at = Pos { x: 90.5, y: 90.5 };
    v.map.godland_tiles = Arc::new([tile(at)].into());
    v.map.godlands = Arc::new(vec![at]);
    v.map.allow_teleport = true;
    let mut god = quest_tests::fixture().1.objects.remove(0);
    god.kind = c
        .objects
        .values()
        .find(|o| o.enemy && bands::tier(o.terrain) == 4)
        .unwrap()
        .kind;
    god.position = at;
    v.objects.push(god);
    observe(&mut brain, &v, &c);
    v.objects.pop();
    let peer = conversation::Peer::seen(&v.objects[0]).unwrap();
    v.objects.clear();
    stand_far(&mut v, at);
    let request = brain.whisper_request("come sprite with me", &peer, &v, &c, false, &mut society);
    assert!(
        request
            .unwrap()
            .answer
            .unwrap()
            .reply
            .to_lowercase()
            .contains("omw")
    );
    brain.group = society.group(1, v.elapsed_ms);
    brain.crowd.bands.limit = 3;
    let went = (0..60).any(|_| {
        v.elapsed_ms += 250;
        let mut d = decide(&mut brain, &mut v, &c);
        // The "omw" is still being typed.
        runtime::hold_still(&brain, &mut d, true);
        brain.crowd.bands.limit = 3;
        matches!(d.journey, Some(Journey::Regroup(2)))
    });
    assert!(went);

    let (c, mut v, mut brain, mut society) = wanting_dexterity();
    let trader = quest_tests::fixture().1.objects.remove(0);
    v.objects.push(VisibleObject {
        id: 5,
        account: Some(9),
        kind: v.character.class,
        name: "Shop".into(),
        position: Pos { x: 12.5, y: 11.5 },
        equipped: vec![-1; 4],
        ..trader
    });
    society.actors.insert(9);
    society.cooldown.insert(9, u64::MAX);
    ask(
        Way::Near,
        "any1 wanna do sprite",
        (&c, &v),
        &mut brain,
        &mut society,
    );
    assert_eq!(brain.guest(), Some(RUE));
}
fn stand_far(v: &mut PlayerView, position: Pos) {
    v.player_markers = vec![PlayerMarker {
        id: 2,
        account: RUE,
        name: "Rue".into(),
        position,
    }];
}

/// Daniel, Dec 29 2026: his level 16 partner answered "omw" to a Sprite World call and stayed outside, twice, without a word.
#[test]
fn a_partner_comes_into_any_dungeon_it_is_up_to_and_says_beforehand_when_it_is_not() {
    use crate::world::view::ObservedDungeonEntry;
    let (c, v, ..) = scene();
    let weapon = |tier| {
        (c.objects.values())
            .find(|o| {
                o.slot_type == c.objects[&v.character.class].slots[0]
                    && o.tier == Some(tier)
                    && !o.projectiles.is_empty()
            })
            .unwrap()
            .kind
    };
    for kind in [0x70c, 0x71a] {
        for (level, tier, why) in [
            (8, 5, Some("lvl 8")),
            (16, 1, Some("is t1, ill wait")),
            (16, 2, (kind == 0x71a).then_some("is t2, ill wait")),
            (16, 4, None),
            (20, 8, None),
        ] {
            for asked in [false, true] {
                let case = format!("{kind:#x}, level {level}, tier {tier}, asked {asked}");
                let (c, mut v, mut brain) = out_with_rue();
                let mut society = Society::default();
                society.actors.insert(1);
                society.trips.push(brain.group.clone().unwrap());
                enter(&mut v, &mut brain, 1, "realm");
                v.character.level = level;
                v.character.items[0] = weapon(tier).into();
                assert!(brain.escort(&v).is_none());
                portal(&mut v, 8, kind, 14.5);
                if asked {
                    let name = if kind == 0x70c { "sprite" } else { "udl" };
                    let reply = ask(Way::Private, name, (&c, &v), &mut brain, &mut society);
                    let said = why.map_or(
                        ["k", "sure", "lets go"].iter().any(|w| reply.contains(w)),
                        |w| reply.contains(w),
                    );
                    assert!(said, "{case}: {reply}");
                }
                let walks = quest_tests::adventure(&mut brain, &v, &c).goal == Goal::Portal(8);
                assert_eq!(walks, asked && why.is_none(), "{case}: goes in first");
                stand(&mut v, Pos { x: 13.5, y: 14.5 });
                let word = brain.at_their_door(&v, &c);
                assert_eq!(word.is_some(), why.is_some() && !asked, "{case}: {word:?}");
                assert!(
                    word.is_none_or(|word| word.contains(why.unwrap())),
                    "{case}"
                );
                assert_eq!(brain.at_their_door(&v, &c), None, "once");

                v.objects.remove(0);
                v.player_markers.clear();
                v.dungeon_entries.push(ObservedDungeonEntry {
                    source_world: 1,
                    sequence: 2,
                    entrant: 2,
                    account: RUE,
                    name: "Rue".into(),
                    portal: 8,
                    portal_kind: kind,
                    observed_ms: v.elapsed_ms,
                    expires_ms: v.elapsed_ms + 10_000,
                });
                let goal = quest_tests::adventure(&mut brain, &v, &c).goal;
                assert_eq!(goal == Goal::Portal(8), why.is_none(), "{case}: {goal:?}");
                if why.is_none() {
                    // Hurt, it heals first and still knows the door it was asked through.
                    v.dungeon_entries.clear();
                    let goal = quest_tests::adventure(&mut brain, &v, &c).goal;
                    assert_eq!(goal == Goal::Portal(8), asked, "{case}: {goal:?}");
                }
            }
        }
    }
}

#[test]
fn someone_heard_only_after_going_in_is_followed_through_the_door() {
    use crate::world::view::ObservedDungeonEntry;
    let (c, mut v, mut brain, mut society) = wanting_dexterity();
    portal(&mut v, 8, 0x70c, 11.5);
    let peer = conversation::Peer::seen(&v.objects[0]).unwrap();
    v.objects.remove(0);
    v.player_markers.clear();
    v.dungeon_entries.push(ObservedDungeonEntry {
        source_world: 1,
        sequence: 2,
        entrant: 2,
        account: RUE,
        name: "Rue".into(),
        portal: 8,
        portal_kind: 0x70c,
        observed_ms: v.elapsed_ms - 1000,
        expires_ms: v.elapsed_ms + 9000,
    });
    let request = brain.whisper_request("come sprite", &peer, &v, &c, false, &mut society);
    request.unwrap().answer.expect("a yes");
    brain.group = society.group(1, v.elapsed_ms);
    assert!(brain.escort(&v).is_none());
    assert_eq!(
        quest_tests::adventure(&mut brain, &v, &c).goal,
        Goal::Portal(8)
    );
}

#[test]
fn a_bot_named_from_across_the_realm_hears_that_it_is_asked_along() {
    let (c, mut v, mut brain, mut society) = wanting_dexterity();
    stand(&mut v, Pos { x: 30.5, y: 10.5 });
    brain.mind.market.people = [2].into();
    let reply = ask(
        Way::Named,
        "come sprite with me",
        (&c, &v),
        &mut brain,
        &mut society,
    );
    assert!(reply.contains("omw"), "{reply}");
    assert_eq!(brain.guest(), Some(RUE));
    v.character.level = 8;
    let partner = ask(Way::Near, "udl", (&c, &v), &mut brain, &mut society);
    assert!(partner.contains("lvl 8, ill wait"), "{partner}");
}

/// The boss of the Abyss, as an ordinary enemy unless it is the quest.
fn enemy(v: &mut PlayerView, id: i32, position: Pos) {
    let mut boss = quest_tests::fixture().1.objects.remove(0);
    (boss.id, boss.kind, boss.position) = (id, 0x927, position);
    v.objects.push(boss);
}
/// Puts the bot on an outing with Rue, who is a bot too; whoever is first leads.
fn bots_out(brain: &mut Brain, v: &PlayerView, society: &mut Society, first: i32, second: i32) {
    society.actors.insert(RUE);
    brain.holiday.humans.clear();
    let offer = Offer {
        from: member(first),
        to: member(second),
        purpose: Purpose::Equipment,
        until: v.elapsed_ms + 60_000,
        answer_started: false,
        wish: None,
    };
    society.apply(member(second), Plan::Answer(offer), true, v.elapsed_ms);
    brain.group = society.group(1, v.elapsed_ms);
    assert!(brain.escort(v).is_none(), "only people are spoken to");
}

#[test]
fn a_bot_follows_the_first_member_who_follows_nobody() {
    // A Pirate Cave is right there while Rue walks on.
    let go = |outing: Option<(i32, i32)>, change: &dyn Fn(&mut PlayerView)| {
        let (c, mut v, mut brain, mut society) = scene();
        stand(&mut v, Pos { x: 25.5, y: 10.5 });
        portal(&mut v, 7, 0x717, 10.5);
        change(&mut v);
        if let Some((first, second)) = outing {
            bots_out(&mut brain, &v, &mut society, first, second);
        }
        quest_tests::adventure(&mut brain, &v, &c).goal
    };
    let calm = |_: &mut PlayerView| {};
    let trip = Some((RUE, 1));
    assert_eq!(go(None, &calm), Goal::Portal(7));
    assert_eq!(go(Some((1, RUE)), &calm), Goal::Portal(7));
    assert_eq!(go(trip, &calm), Goal::Follow(2));
    let friend_hurt = |v: &mut PlayerView| v.objects[0].hp = 200;
    let hurt = |v: &mut PlayerView| v.character.hp = v.character.stats[0] * 7 / 10;
    let attacked = |v: &mut PlayerView| enemy(v, 6, Pos { x: 13.5, y: 10.5 });
    for danger in [&friend_hurt as &dyn Fn(&mut PlayerView), &hurt, &attacked] {
        assert_ne!(go(trip, danger), Goal::Follow(2));
    }
}

fn rue_goes_in(v: &mut PlayerView, portal: i32, portal_kind: u16) {
    v.dungeon_entries
        .push(crate::world::view::ObservedDungeonEntry {
            source_world: v.session.world,
            sequence: 2,
            entrant: 2,
            account: RUE,
            name: "Rue".into(),
            portal,
            portal_kind,
            observed_ms: v.elapsed_ms,
            expires_ms: v.elapsed_ms + 10_000,
        });
}
#[test]
fn a_bot_goes_in_where_its_leader_was_seen_to_go_if_it_is_fit_for_it() {
    for (world, template, kind, level) in [
        (NEXUS, "nexus", 0x712, 5),
        (1, "realm", 0x717, 5),
        (1, "realm", 0x71b, 5),
        (1, "realm", 0x71b, 20),
    ] {
        let (c, mut v, mut brain, mut society) = scene();
        enter(&mut v, &mut brain, world, template);
        v.character.level = level;
        v.map.godland_tiles = Arc::default();
        for (id, x) in [(7, 14.5), (8, 30.5)] {
            portal(&mut v, id, kind, x);
            v.objects.last_mut().unwrap().name = "NexusPortal.Lich (2/85)".into();
        }
        bots_out(&mut brain, &v, &mut society, RUE, 1);
        stand(&mut v, Pos { x: 30.5, y: 13.5 });
        let goal = quest_tests::adventure(&mut brain, &v, &c).goal;
        assert_eq!(goal, Goal::Follow(2));
        v.player_markers.clear();
        rue_goes_in(&mut v, 8, kind);
        let goal = quest_tests::adventure(&mut brain, &v, &c).goal;
        let fit = kind != 0x71b || level == 20;
        assert_eq!(
            goal == Goal::Portal(8),
            fit,
            "{kind:x} at {level}: {goal:?}"
        );
    }
}

#[test]
fn members_keep_up_inside_a_dungeon_unless_something_is_at_hand() {
    // Rue is fifteen or thirty tiles behind; the boss is the other way.
    let go = |outing: Option<(i32, i32)>, x, change: &dyn Fn(&mut PlayerView)| {
        let (c, mut v, mut brain, mut society) = scene();
        v.map.name = "Abyss of Demons".into();
        v.map.template = Some("abyss-of-demons".into());
        v.position = Pos { x: 45.5, y: 10.5 };
        stand(&mut v, Pos { x, y: 10.5 });
        enemy(&mut v, 5, Pos { x: 90.5, y: 10.5 });
        v.quest = Some(5);
        change(&mut v);
        if let Some((first, second)) = outing {
            bots_out(&mut brain, &v, &mut society, first, second);
        }
        brain.goal = Goal::Hunt(5);
        quest_tests::adventure(&mut brain, &v, &c)
    };
    let calm = |_: &mut PlayerView| {};
    let trip = Some((RUE, 1));
    assert_eq!(go(None, 30.5, &calm).goal, Goal::Hunt(5));
    assert_eq!(go(Some((1, RUE)), 30.5, &calm).goal, Goal::Hunt(5));
    assert_eq!(go(trip, 30.5, &calm).goal, Goal::Follow(2));
    assert_eq!(go(trip, 37.5, &calm).goal, Goal::Hunt(5), "close enough");
    let far = go(trip, 15.5, &calm);
    assert!(matches!(far.journey, Some(Journey::Regroup(2))));
    let cellar = |v: &mut PlayerView| v.map.template = Some("wine-cellar".into());
    for x in [30.5, 15.5] {
        assert_ne!(go(trip, x, &cellar).goal, Goal::Follow(2));
    }
}

#[test]
fn nobody_below_twenty_teleports_after_a_friend_onto_unseen_ground_and_the_weakest_sets_the_limit()
{
    // A beginner jumps only to a beach its friend was just seen to leave for.
    for (level, seen_ago, godlands, jumps) in [
        (12, None, false, false),
        (12, Some(15_000), false, true),
        (12, Some(15_000), true, false),
        (12, Some(40_000), false, false),
        (20, None, true, true),
    ] {
        let (c, mut v, mut brain, mut society) = scene();
        v.map.allow_teleport = true;
        v.character.level = level;
        let there = Pos { x: 60.5, y: 10.5 };
        v.map.godland_tiles = Arc::new(godlands.then(|| tile(there)).into_iter().collect());
        stand(&mut v, there);
        bots_out(&mut brain, &v, &mut society, RUE, 1);
        if let Some(ago) = seen_ago {
            rue_goes_in(&mut v, 8, 0x712);
            assert!(brain.escort(&v).is_none());
            v.dungeon_entries.clear();
            v.elapsed_ms += ago;
            assert!(brain.escort(&v).is_none());
        }
        let d = quest_tests::adventure(&mut brain, &v, &c);
        let teleports = matches!(d.journey, Some(Journey::Regroup(2)));
        assert_eq!(teleports, jumps);
        assert_eq!(d.goal == Goal::Follow(2), !godlands || level == 20);
    }
    let (c, mut v, mut brain, mut society) = scene();
    v.objects[0].level = Some(6);
    bots_out(&mut brain, &v, &mut society, 1, RUE);
    observe(&mut brain, &v, &c);
    assert_eq!(brain.crowd.bands.limit, 1, "the leader spares Rue");
    let (c, mut v, mut brain, mut society) = scene();
    v.objects[0].level = Some(6);
    bots_out(&mut brain, &v, &mut society, RUE, 1);
    observe(&mut brain, &v, &c);
    assert_eq!(
        brain.crowd.bands.limit, 4,
        "who follows Rue can defend itself"
    );
}

#[test]
fn a_level_sixteen_does_not_regroup_in_known_godlands_for_another_bot() {
    for (level, person) in [(16, false), (16, true), (20, false)] {
        let (c, mut v, mut brain, mut society) = scene();
        v.character.level = level;
        let there = Pos { x: 37.5, y: 10.5 };
        let from = v.position;
        v.position = there;
        enemy(&mut v, 5, there);
        v.objects[1].kind = c
            .objects
            .values()
            .find(|o| o.enemy && o.terrain == 1)
            .unwrap()
            .kind;
        observe(&mut brain, &v, &c);
        v.objects.pop();
        v.position = from;
        brain.crowd.bands.limit = 4;
        assert!(brain.crowd.bands.teleportable(&v, there));
        stand(&mut v, there);
        bots_out(&mut brain, &v, &mut society, RUE, 1);
        if person {
            brain.group.as_mut().unwrap().guest = Some(RUE);
        }
        for (elapsed, teleport) in [(598_000, true), (599_000, false), (609_000, true)] {
            v.time_ms = elapsed;
            v.map.allow_teleport = teleport;
            let d = quest_tests::adventure(&mut brain, &v, &c);
            let follows = person || level == 20;
            assert_eq!(d.goal == Goal::Follow(2), follows);
            assert_eq!(
                matches!(d.journey, Some(Journey::Regroup(2))),
                follows && teleport
            );
            brain.goal = d.goal;
        }
    }
}

#[test]
fn the_leader_holds_the_door_for_whoever_is_behind() {
    let (c, mut v, mut brain, mut society) = scene();
    bots_out(&mut brain, &v, &mut society, 1, RUE);
    portal(&mut v, 7, 0x717, 11.5);
    v.position = Pos { x: 11.5, y: 13.5 };
    stand(&mut v, Pos { x: 25.5, y: 14.5 });
    let waiting = quest_tests::adventure(&mut brain, &v, &c);
    assert!(waiting.journey.is_none() && waiting.chat.is_some());
    stand(&mut v, Pos { x: 15.5, y: 14.5 });
    brain.meet_guest(&v);
    let entering = quest_tests::adventure(&mut brain, &v, &c);
    assert!(matches!(entering.journey, Some(Journey::Portal(7))));
}

#[test]
fn an_outing_passes_to_the_next_member_and_ends_with_the_last_two() {
    let (_, mut v, mut brain, mut society) = scene();
    bots_out(&mut brain, &v, &mut society, RUE, 1);
    society.trips[0].members.push(member(60));
    assert_eq!(brain.leader(), Some(RUE));
    society.watch(&v);
    assert_eq!(society.trips[0].looks, (1, 0), "the third is elsewhere");
    society.leave(RUE);
    brain.group = society.group(1, v.elapsed_ms);
    assert_eq!(brain.leader(), None, "now it leads");
    v.objects[0].account = Some(60);
    society.watch(&v);
    v.map.template = Some("nexus".into());
    society.watch(&v);
    assert_eq!(society.trips[0].looks, (2, 1), "the Nexus does not count");
    society.leave(60);
    assert!(society.trips.is_empty());
}

#[test]
fn traders_stay_out_of_bot_outings_and_farmers_only_farm_together() {
    let (c, mut v, mut brain, mut society) = scene();
    v.character.items[2] = -1;
    society.actors.insert(RUE);
    brain.holiday.humans.clear();
    let invites = |brain: &Brain, society: &mut Society| {
        society.next_call = 0;
        society.cooldown.remove(&1);
        let plan = society.next(brain, &v, &c, false).unwrap()?;
        let Plan::Invite { purpose, .. } = plan else {
            panic!("{plan:?}")
        };
        Some(purpose)
    };
    assert_eq!(invites(&brain, &mut society), Some(Purpose::Equipment));
    let role = |role| *persona::PERSONAS.iter().find(|p| p.role == role).unwrap();
    society.register(RUE, Default::default(), &role(persona::Role::Trader));
    assert_eq!(invites(&brain, &mut society), None);
    society.unregister(RUE);
    society.register(RUE, Default::default(), &role(persona::Role::Grinder));
    assert!(invites(&brain, &mut society).is_some());

    let own = brain.profile;
    let farmer = (persona::PERSONAS.iter())
        .find(|p| !quests::hunts_quests(p) && bands::suitable(20, p.identity) == 4)
        .unwrap();
    brain.profile = *farmer;
    assert_eq!(invites(&brain, &mut society), Some(Purpose::Godlands));
    brain.profile = own;
    (brain.plan).start(plan::now(), plan::Owner::Trade, "potions".into());
    assert_eq!(invites(&brain, &mut society), None, "it is at the market");
    brain.plan.complete(plan::now(), "sold");
    for (profile, purpose, answers) in [
        (*farmer, Purpose::Equipment, false),
        (*farmer, Purpose::Godlands, true),
        (own, Purpose::Equipment, true),
    ] {
        brain.profile = profile;
        let peer = member(1);
        let plan = Plan::Invite { peer, purpose };
        society.apply(member(RUE), plan, false, v.elapsed_ms);
        assert_eq!(
            society.next(&brain, &v, &c, false).unwrap().is_some(),
            answers
        );
        society.offers.clear();
    }
}

#[test]
fn a_bot_makes_at_most_three_friends_and_some_make_none() {
    let mut made = BTreeSet::new();
    for profile in persona::PERSONAS.iter().take(60) {
        let mut society = Society::default();
        society.register(1, [[90, 91, 92, 93].into(), BTreeSet::new()], profile);
        assert!(!society.remember(1, 50, profile));
        assert!(society.friend(1, 93), "old friends stay");
        society.register(1, Default::default(), profile);
        made.insert(
            (50..60)
                .filter(|p| society.remember(1, *p, profile))
                .count(),
        );
    }
    assert_eq!(made, [0, 1, 2, 3].into());
}

#[test]
fn a_bot_that_cannot_come_knows_why() {
    let (c, mut v, ..) = scene();
    let sprite = Purpose::Run {
        portal: 0x70c,
        item: None,
    };
    assert_eq!(sprite.unready(&v, &c), None);
    v.character.level = 5;
    assert_eq!(sprite.unready(&v, &c), Some("too_weak"));
    v.character.mp = 0;
    assert_eq!(sprite.unready(&v, &c), Some("too_weak"), "mana comes back");
    v.character.hp = 1;
    assert_eq!(sprite.unready(&v, &c), Some("low_health"));
}

#[test]
fn a_bot_beside_its_person_does_not_keep_running_off_and_back() {
    // Rue stands, walks up and down or comes along; the boss lies to the right. A minute, by quarter seconds.
    let mut wrong = vec![];
    for (template, name) in [("realm", "Realm"), ("abyss-of-demons", "Abyss of Demons")] {
        for (mut pace, comes_along) in [(0., false), (1.2, false), (0., true)] {
            let (c, mut v, mut brain) = out_with_rue();
            v.session.world = 1;
            v.map.name = name.into();
            v.map.template = Some(template.into());
            v.map.allow_teleport = false;
            v.character.level = 12;
            enemy(&mut v, 5, Pos { x: 120.5, y: 10.5 });
            v.quest = Some(5);
            v.position = Pos { x: 62.5, y: 10.5 };
            let mut rue = Pos { x: 60.5, y: 10.5 };
            let (mut switches, mut near, mut furthest) = (0, 0, v.position.x);
            for _ in 0..240 {
                v.tick += 5;
                v.time_ms += 250;
                v.elapsed_ms += 250;
                if comes_along && v.position.distance(rue) > 4. {
                    rue.x += 0.7 * (v.position.x - rue.x).signum();
                }
                if !(6.5..=60.5).contains(&(rue.x - pace)) {
                    pace = -pace;
                }
                rue.x -= pace;
                stand(&mut v, rue);
                assert!(brain.escort(&v).is_none());
                let d = quest_tests::adventure(&mut brain, &v, &c);
                let follows = |goal: &Goal| matches!(goal, Goal::Follow(_));
                switches += usize::from(follows(&d.goal) != follows(&brain.goal));
                near += usize::from(v.position.distance(rue) <= 13.);
                brain.goal = d.goal;
                if let Some(to) = d.movement {
                    let part = (1.4 / v.position.distance(to)).min(1.);
                    v.position.x += (to.x - v.position.x) * part;
                    v.position.y += (to.y - v.position.y) * part;
                }
                furthest = furthest.max(v.position.x);
            }
            let told = format!("{name}, pace {pace}, along {comes_along}: {switches} switches");
            // Rue turns round five times a minute, and each time it has to see which way she goes.
            let allowed = if pace == 0. { 6 } else { 15 };
            let good = switches <= allowed && near >= 220 && (furthest > 100.) == comes_along;
            wrong.extend((!good).then(|| format!("{told}, near {near}, got to {furthest}")));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A farmer on an outing with Rue, both among the gods with an enemy close; whoever is first leads.
fn farming(first: i32, second: i32) -> (Content, PlayerView, Brain, Society) {
    let (c, mut v, mut brain, mut society) = scene();
    v.session.world = 1;
    brain.session.0 = 1;
    let farmer = (persona::PERSONAS.iter())
        .find(|p| !quests::hunts_quests(p) && bands::suitable(20, p.identity) == 4);
    brain.profile = *farmer.unwrap();
    observe(&mut brain, &v, &c);
    enemy(&mut v, 5, Pos { x: 14.5, y: 10.5 });
    society.actors.insert(RUE);
    brain.holiday.humans.clear();
    v.character.mp = 0;
    let offer = Plan::Invite {
        peer: member(second),
        purpose: Purpose::Godlands,
    };
    society.apply(member(first), offer, false, v.elapsed_ms);
    let answer = Plan::Answer(society.offers[0].clone());
    if second == 1 {
        society.settle_silently(member(1), answer, &v, &c);
    } else {
        society.apply(member(second), answer, true, v.elapsed_ms);
    }
    brain.group = society.group(1, v.elapsed_ms);
    assert!(brain.farming_together(), "a fight is no reason to say no");
    assert!(brain.escort(&v).is_none());
    v.character.mp = v.character.stats[1];
    (c, v, brain, society)
}

#[test]
fn farmers_on_an_outing_stay_with_the_train_and_are_free_for_everything_else() {
    let (c, mut v, mut brain, _) = farming(RUE, 1);
    v.objects.pop();
    v.map.allow_teleport = true;
    // Rue wanders off; the train is right here.
    stand(&mut v, Pos { x: 60.5, y: 10.5 });
    for id in 20..24 {
        v.player_markers.push(PlayerMarker {
            id,
            account: id,
            name: format!("P{id}"),
            position: Pos { x: 12.5, y: 12.5 },
        });
    }
    let d = quest_tests::adventure(&mut brain, &v, &c);
    assert!(
        d.goal != Goal::Follow(2) && d.journey.is_none(),
        "{:?}",
        d.goal
    );
    assert!(
        !brain.committed(&v),
        "it may answer calls and sell or bank its loot"
    );
    assert_eq!(
        brain.tied(&v, "Jo"),
        None,
        "a person may still ask it along"
    );
    // From a beach it does jump to a leader who is already there.
    v.map.godland_tiles = Arc::new(
        (58..64)
            .flat_map(|x| (8..13).map(move |y| (x, y)))
            .collect(),
    );
    let d = quest_tests::adventure(&mut brain, &v, &c);
    assert!(
        matches!(d.journey, Some(Journey::Regroup(2))),
        "{:?}",
        d.goal
    );
}

#[test]
fn one_farmer_goes_with_a_person_and_the_others_stay() {
    let (_, v, _, mut society) = farming(1, RUE);
    society.trips[0].members.push(member(60));
    society.actors.insert(60);
    let answer = Plan::Answer(Offer {
        from: member(1),
        to: member(70),
        purpose: Purpose::Godlands,
        until: u64::MAX,
        answer_started: false,
        wish: None,
    });
    society.apply(member(70), answer, true, v.elapsed_ms);
    let trips: Vec<Vec<_>> = (society.trips.iter())
        .map(|t| t.members.iter().map(|m| m.account).collect())
        .collect();
    assert_eq!(trips, [vec![RUE, 60], vec![1, 70]]);
    assert_eq!(
        (society.trips[0].guest, society.trips[1].guest),
        (None, Some(70))
    );
}

#[test]
fn farmers_follow_each_other_into_a_dungeon_only_while_the_train_keeps_five() {
    for (others, entrant, goes) in [(5, RUE, true), (4, RUE, false), (9, 99, false)] {
        // It is a choice each time, so ask often.
        let went = (0..40).any(|seed| {
            let (c, mut v, mut brain, _) = farming(1, RUE);
            v.objects.pop();
            v.player_markers = (20..20 + others)
                .map(|id| PlayerMarker {
                    id,
                    account: id,
                    name: format!("P{id}"),
                    position: Pos { x: 12.5, y: 12.5 },
                })
                .collect();
            portal(&mut v, 8, 0x71b, 12.5);
            rue_goes_in(&mut v, 8, 0x71b);
            v.dungeon_entries[0].account = entrant;
            brain.rng = rand::SeedableRng::seed_from_u64(seed);
            let choices = [];
            brain.witnessed_portal(&v, &c, &choices, 6.) == Some(8)
        });
        assert_eq!(went, goes, "{others} others, {entrant} went in");
    }
}

#[test]
fn a_beginner_asks_beginners_and_not_whoever_farms_gods() {
    for (level, asks) in [(12, true), (20, false)] {
        let (c, mut v, mut brain, mut society) = scene();
        v.character.level = 10;
        v.objects[0].level = Some(level);
        society.actors.insert(RUE);
        brain.holiday.humans.clear();
        observe(&mut brain, &v, &c);
        let plan = society.next(&brain, &v, &c, false).unwrap();
        assert_eq!(plan.is_some(), asks, "level {level}");
    }
}

#[test]
fn a_hurt_partner_walks_behind_its_person_while_it_heals_but_not_up_to_an_enemy() {
    for (gap, foe, walks) in [(30., None, true), (30., Some(9.), false), (6., None, false)] {
        let (c, mut v, mut brain) = out_with_rue();
        enter(&mut v, &mut brain, 1, "abyss-of-demons");
        v.map.name = "Abyss of Demons".into();
        v.position = Pos { x: 45.5, y: 10.5 };
        stand(
            &mut v,
            Pos {
                x: 45.5 + gap,
                y: 10.5,
            },
        );
        enemy(&mut v, 5, Pos { x: 120.5, y: 10.5 });
        v.quest = Some(5);
        if let Some(away) = foe {
            enemy(
                &mut v,
                5,
                Pos {
                    x: 45.5 + away,
                    y: 10.5,
                },
            );
        }
        v.character.hp = v.character.stats[0] * 2 / 5;
        assert!(brain.escort(&v).is_none());
        brain.goal = Goal::Recover;
        let d = decide(&mut brain, &mut v, &c);
        let told = format!("gap {gap}, foe {foe:?}: {:?}", d.movement);
        assert_eq!(d.goal, Goal::Recover, "{told}");
        assert_eq!(
            d.movement.is_some_and(|p| p.x > v.position.x),
            walks,
            "{told}"
        );
    }
}

#[test]
fn a_person_walking_round_a_boss_is_not_walking_off() {
    let (c, mut v, mut brain) = out_with_rue();
    v.session.world = 1;
    v.map.name = "Abyss of Demons".into();
    v.map.template = Some("abyss-of-demons".into());
    enemy(&mut v, 5, Pos { x: 60.5, y: 10.5 });
    v.quest = Some(5);
    v.position = Pos { x: 52.5, y: 10.5 };
    for step in 0..60 {
        v.tick += 5;
        v.time_ms += 250;
        v.elapsed_ms += 250;
        // Down past the boss at a walk, over and over.
        let y = 10.5 + (step % 12 - 6) as f32;
        stand(&mut v, Pos { x: 57.5, y });
        assert!(brain.escort(&v).is_none());
        let d = quest_tests::adventure(&mut brain, &v, &c);
        assert_ne!(d.goal, Goal::Follow(2), "step {step}, Rue at {y}");
        brain.goal = d.goal;
    }
}

/// Seen in the real client: a person stuck between trees, and the bot swung between them and the way on for 45 seconds.
#[test]
fn a_bot_waits_beside_a_person_stuck_behind_something_instead_of_swinging_to_and_fro() {
    let (c, mut v, mut brain) = out_with_rue();
    v.session.world = 1;
    v.map.name = "Abyss of Demons".into();
    v.map.template = Some("abyss-of-demons".into());
    v.map.allow_teleport = false;
    let rue = Pos { x: 60.5, y: 20.5 };
    stand(&mut v, rue);
    let tree = c
        .objects
        .values()
        .find(|o| o.full_occupy && !o.enemy)
        .unwrap();
    for (dx, dy) in (-2..=2).flat_map(|dx| (-2..=2).map(move |dy| (dx, dy))) {
        if dx * dx == 4 || dy * dy == 4 {
            portal(&mut v, 100 + dx * 10 + dy, tree.kind, rue.x + dx as f32);
            let o = v.objects.last_mut().unwrap();
            (o.position.y, o.blocks, o.usable) = (rue.y + dy as f32, true, false);
        }
    }
    enemy(&mut v, 5, Pos { x: 120.5, y: 20.5 });
    v.quest = Some(5);
    v.position = Pos { x: 64.5, y: 20.5 };
    let (mut walked, mut furthest) = (0., 0_f32);
    for _ in 0..240 {
        v.tick += 5;
        v.time_ms += 250;
        v.elapsed_ms += 250;
        assert!(brain.escort(&v).is_none());
        let d = quest_tests::adventure(&mut brain, &v, &c);
        brain.goal = d.goal;
        if let Some(to) = d.movement {
            let part = (1.4 / v.position.distance(to)).min(1.);
            let from = v.position;
            v.position.x += (to.x - from.x) * part;
            v.position.y += (to.y - from.y) * part;
            walked += from.distance(v.position);
        }
        furthest = furthest.max(v.position.distance(rue));
    }
    assert!(
        walked <= 25. && furthest <= 13.,
        "walked {walked}, up to {furthest} away"
    );
}

#[test]
fn whoever_said_what_they_need_is_asked_to_the_gods_that_pay_for_it() {
    // This bot would rather do Snake Pits, and Rue is another bot.
    let (c, mut v, mut brain, mut society) = scene();
    v.character.base_stats[4] = 10;
    society.actors.insert(RUE);
    let plan = invitation(&brain, &v, &c, &mut society).unwrap();
    assert!(society.wish(&plan, v.elapsed_ms).is_none(), "{plan:?}");
    assert!(!matches!(
        plan,
        Plan::Invite {
            purpose: Purpose::Godlands,
            ..
        }
    ));

    let mut society = Society::default();
    society.actors.extend([1, RUE]);
    society.cooldown.insert(RUE, u64::MAX);
    society.chatter.wished(RUE, "Doom Bow".into(), v.elapsed_ms);
    let plan = invitation(&brain, &v, &c, &mut society).expect("somebody helps");
    assert!(
        matches!(
            plan,
            Plan::Invite {
                purpose: Purpose::Godlands,
                ..
            }
        ),
        "{plan:?}"
    );
    assert_eq!(
        society.wish(&plan, v.elapsed_ms).as_deref(),
        Some("Doom Bow")
    );
    let request = brain
        .adventure_request(plan.clone(), &v, &c, false, Some("Doom Bow"))
        .unwrap();
    let told = facts(&request);
    assert!(
        told.contains("Rue just said they need a Doom Bow. You have none, but the potions"),
        "{told}"
    );

    society.apply(member(1), plan, false, v.elapsed_ms);
    let offer = society.offers[0].clone();
    society.apply(member(RUE), Plan::Answer(offer), true, v.elapsed_ms);
    let trip = society
        .group(1, v.elapsed_ms + 29 * 60_000)
        .expect("still out");
    assert_eq!(trip.wish, Some((RUE, "Doom Bow".into())));

    // A minute later nobody comes back to it.
    let mut society = Society::default();
    society.actors.extend([1, RUE]);
    society.chatter.wished(RUE, "Doom Bow".into(), v.elapsed_ms);
    v.elapsed_ms += 61_000;
    let plan = invitation(&brain, &v, &c, &mut society).unwrap();
    assert!(society.wish(&plan, v.elapsed_ms).is_none(), "{plan:?}");
    brain.profile.seated = true;
    assert!(!brain.earns_with(&v, &c, &v.objects[0], &society));
}

#[test]
fn a_person_who_begs_for_gear_nobody_has_is_asked_along_to_earn_it() {
    for (line, level, item) in [
        ("NEED CLOAK!!!!", 20, Some("cloak")),
        ("need a good quiver plz", 20, Some("quiver")),
        ("NEED CLOAK!!!!", 12, None),
        ("any free gear?", 20, None),
    ] {
        let (c, mut v, mut brain, mut society) = scene();
        v.objects[0].level = Some(level);
        // Right after a restart, when nobody may be invited out of the blue.
        v.elapsed_ms -= INVITE_AGAIN_MS;
        let packet = rue_says(line);
        let mut request = brain
            .dialogue_request(&packet, &v, &c, &mut society)
            .unwrap();
        for _ in 0..40 {
            v.elapsed_ms += 250;
            let turn = brain.answer_everyone(&v, &c, &mut society).unwrap();
            request = request.or(turn);
        }
        let request = request.unwrap_or_else(|| panic!("no answer to {line}"));
        let invited = matches!(
            request.plan,
            Some(Plan::Invite {
                purpose: Purpose::Godlands,
                ..
            })
        );
        assert_eq!(invited, item.is_some(), "{line} at level {level}");
        if let Some(item) = item {
            let told = facts(&request);
            assert!(
                told.contains(&format!("Rue just said they need a {item}.")),
                "{told}"
            );
            assert_eq!(request.payload["automatic"], false, "a person waits for it");
            let plan = request.plan.unwrap();
            society.validate(1, &plan, v.elapsed_ms).unwrap();
        }
    }
}
