use super::*;
use runtime::tests::actor;

/// Every fact each trigger can supply, with values its scenes accept.
fn sample(turn: &Turn, on: Trigger, c: &Content) -> Values {
    let class = Value::Word("knight".into());
    let mut values: Values = [
        (Blank::Name, "biceps"),
        (Blank::Other, "triceps"),
        (Blank::Need, "att"),
        (Blank::MyNeed, "wis"),
        (Blank::Item, "dhide"),
        (Blank::Victim, "kadabu"),
        (Blank::Killer, "medusa"),
        (Blank::Boss, "cube god"),
        (Blank::Drank, "def"),
        (Blank::OldClass, "rogue"),
        (Blank::Dungeon, "snake"),
    ]
    .map(|(slot, word)| (slot, Value::Word(word.into())))
    .into();
    values.extend([(Blank::Class, class.clone()), (Blank::MyClass, class)]);
    let numbers = [
        Blank::Level,
        Blank::Pots,
        Blank::Maxed,
        Blank::NeedCount,
        Blank::MyLevel,
        Blank::MyPots,
        Blank::MyMaxed,
        Blank::MyNeedCount,
        Blank::Tier,
        Blank::VictimLevel,
        Blank::Hp,
        Blank::DrankLeft,
        Blank::OldLevel,
        Blank::Minutes,
    ];
    values.extend(numbers.map(|slot| (slot, Value::Number(7))));
    for (slot, [low, high]) in &turn.when.range {
        values.insert(*slot, Value::Number((low + high) / 2));
    }
    for (slot, words) in &turn.when.is {
        for word in words {
            let real = match slot {
                Blank::Dungeon => c.objects.keys().any(|k| {
                    calls::announcement(*k).is_some_and(|call| call.split(' ').next() == Some(word))
                }),
                Blank::Class | Blank::MyClass | Blank::OldClass => c
                    .classes
                    .keys()
                    .any(|k| c.objects[k].name.to_lowercase() == *word),
                Blank::Boss => c.objects.values().any(|o| short(&o.name) == *word),
                Blank::Killer => (c.objects.values().map(|o| o.name.as_str()))
                    .chain(c.hazards.values().map(|h| h.name.as_str()))
                    .chain(["suffocation"])
                    .any(|name| short(name) == *word),
                Blank::Need | Blank::MyNeed | Blank::Drank => POTIONS.contains(&word.as_str()),
                _ => true,
            };
            assert!(real, "{on:?}: {slot:?} is never {word:?}");
        }
        values.insert(*slot, Value::Word(words[0].clone()));
    }
    values
}

/// `python3 scripts/qa.py cargo test chatter_scenes -- --nocapture` prints every wording for review.
#[test]
fn chatter_scenes_render_as_plain_talk_no_bot_mistakes_for_a_call_or_an_ad() {
    let (c, v) = quest_tests::fixture();
    let mut brain = Brain::new(ARCHETYPES[0], &v);
    let mut mistaken = Vec::new();
    for scene in SCENES.iter() {
        println!("\n{} ({:?})", scene.id, scene.on);
        let mut facts = sample(&scene.turns[0], scene.on, &c);
        for turn in &scene.turns {
            for slot in turn.when.range.keys().chain(turn.when.is.keys()) {
                facts.insert(*slot, sample(turn, scene.on, &c)[slot].clone());
            }
            let said: Vec<_> = turn
                .say
                .iter()
                .map(|line| line.say(&facts).expect("sampled every slot"))
                .collect();
            println!(
                "  {:?} {:.0}%: {}",
                turn.by,
                turn.chance * 100.,
                said.join(" | ")
            );
            for text in said {
                brain.receive_call(&v, &c, 2, "Biceps", "", &text).unwrap();
                let goods = |s: &str| pursuits::market::parse_goods(s, &c);
                if brain.calls.last.take().is_some()
                    || pursuits::market::parse_advertisement(&text, goods).is_some()
                {
                    mistaken.push(format!("{}: {text}", scene.id));
                }
            }
        }
    }
    assert!(mistaken.is_empty(), "{mistaken:#?}");
}

#[test]
fn chatter_data_naming_something_unknown_is_refused_with_its_name() {
    let scene = |on: &str, turns: &str| {
        let json = format!(r#"[{{"id":"x","on":"{on}","turns":[{turns}]}}]"#);
        format!("{:#}", parse(&json).unwrap_err())
    };
    for (on, turns, error) in [
        ("loot", r#"{"by":"opener","say":["{itme}"]}"#, "itme"),
        (
            "level_up",
            r#"{"by":"opener","say":["{item}"]}"#,
            "Item is not known on LevelUp",
        ),
        (
            "loot",
            r#"{"by":"opener","when":{"luck":1},"say":["a"]}"#,
            "luck",
        ),
        (
            "loot",
            r#"{"by":"opener","when":{"range":{"item":[1,2]}},"say":["a"]}"#,
            "Item needs a number",
        ),
        (
            "quiet",
            r#"{"by":"opener","when":{"item":["usable"]},"say":["a"]}"#,
            "Quiet has no item",
        ),
        (
            "quiet",
            r#"{"by":"opener","say":["hi {other}"]}"#,
            "Other is not known",
        ),
        (
            "quiet",
            r#"{"by":"other","say":["a"]}"#,
            "the first by the opener",
        ),
        ("sneeze", r#"{"by":"opener","say":["a"]}"#, "sneeze"),
    ] {
        let message = scene(on, turns);
        assert!(message.contains(error), "{message}");
    }
}

#[test]
fn chatter_names_potions_the_way_the_market_does() {
    let (c, _) = quest_tests::fixture();
    for kind in [0xa1f, 0xa20, 0xa21, 0xa34, 0xa35, 0xa4c, 0xae9, 0xaea] {
        let stat = progression::potion_index(&c, kind).unwrap().unwrap();
        assert_eq!(item_word(kind, &c).unwrap().to_string(), POTIONS[stat]);
    }
}

/// Bots standing one tile apart in one world, each seeing the others.
struct Crowd {
    c: Content,
    views: Vec<PlayerView>,
    stage: Stage,
    talkativeness: f32,
    died: bool,
}
impl Crowd {
    fn new(size: i32) -> Self {
        let mut c = None;
        let views = (1..=size)
            .map(|account| {
                let (content, mut v) = quest_tests::fixture();
                c = Some(content);
                (v.session.account, v.session.player, v.session.character) =
                    (account, account, account);
                v.position.x += account as f32;
                v
            })
            .collect();
        let mut crowd = Self {
            c: c.unwrap(),
            views,
            stage: Stage::default(),
            talkativeness: 1.,
            died: false,
        };
        crowd.tick();
        crowd
    }
    /// Shows everybody to everybody, then lets each bot think once; returns the lines ready to send.
    fn tick(&mut self) -> Vec<(i32, String)> {
        let bodies: Vec<_> = self
            .views
            .iter()
            .map(|v| {
                (
                    v.session.account,
                    v.position,
                    v.character.items[..4].to_vec(),
                )
            })
            .collect();
        let mut said = Vec::new();
        for v in &mut self.views {
            v.tick += 5;
            v.time_ms += 250;
            v.elapsed_ms += 250;
            v.objects.retain(|o| o.account.is_none());
            for (account, position, equipped) in &bodies {
                if *account != v.session.account {
                    let mut peer = object(*account, crate::content::WIZARD, *position);
                    (peer.account, peer.equipped) = (Some(*account), equipped.clone());
                    peer.name = format!("Bot{account}");
                    v.objects.push(peer);
                }
            }
            let me = Speaker {
                name: Value::Word(format!("bot{}", v.session.account)),
                talkativeness: self.talkativeness,
                died: self.died,
            };
            let calm = calm(v, &self.c);
            if let Some(line) = self.stage.next(v, &self.c, &me, calm).unwrap() {
                self.stage.ready(v, &self.c, &line).unwrap();
                self.stage.said(v, &line);
                said.push((v.session.account, line));
            }
        }
        said
    }
    fn run(&mut self, seconds: u64) -> Vec<(i32, String)> {
        (0..seconds * 4).flat_map(|_| self.tick()).collect()
    }
    fn play(&mut self, json: &str) {
        self.stage.scenes = Box::leak(parse(json).unwrap().into_boxed_slice());
    }
    /// The bot takes `kind` from a bag at its feet.
    fn loot(&mut self, bot: usize, kind: i32) {
        let mut bag = object(900, 0x500, self.views[bot].position);
        bag.contents = vec![kind];
        self.views[bot].objects.push(bag);
        self.tick();
        self.views[bot].objects.retain(|o| o.id != 900);
        let items = &mut self.views[bot].character.items;
        let slot = items.iter().position(|k| *k < 0).unwrap();
        items[slot] = kind;
    }
}
fn object(id: i32, kind: u16, position: Pos) -> VisibleObject {
    VisibleObject {
        id,
        account: None,
        kind,
        name: String::new(),
        position,
        hp: 100,
        max_hp: 100,
        level: None,
        equipped: vec![],
        contents: vec![],
        blocks: false,
        usable: false,
        condition_mask: None,
    }
}
const ATT: i32 = 0xa1f;
const LOOT: &str = r#"[{"id":"loot","on":"loot","turns":[
    {"by":"opener","say":["{item}"]},
    {"by":"other","say":["gimme {name}"]},
    {"by":"opener","say":["no {other}"]}]}]"#;

#[test]
fn a_looted_potion_starts_one_exchange_and_an_unlooted_one_starts_none() {
    let mut crowd = Crowd::new(3);
    crowd.play(LOOT);
    crowd.views[0].character.items[4] = ATT;
    assert_eq!(
        crowd.run(20),
        [],
        "a potion that came from no bag is not a drop"
    );
    crowd.loot(0, ATT);
    let said = crowd.run(40);
    let other = said[1].0;
    assert!(other != 1);
    assert_eq!(
        said,
        [
            (1, "att".into()),
            (other, "gimme bot1".into()),
            (1, format!("no bot{other}")),
        ]
    );
    crowd.loot(1, ATT);
    assert_eq!(crowd.run(20), [], "the world stays quiet after an exchange");
}

#[test]
fn every_kind_of_event_is_noticed_with_its_own_facts() {
    type Happen = fn(&mut Crowd);
    let cases: [(&str, &str, &str, Happen); 10] = [
        ("level_up", "{level}", "15", |crowd| {
            crowd.views[0].character.level = 15;
        }),
        (
            "death",
            "{victim} {victim_level} {killer}",
            "kadabu 9 medusa",
            |crowd| {
                let mut text = wire::Writer::new();
                text.utf("").i32(-1).i32(-1).u8(0).utf("");
                text.utf("Kadabu died at level 9, killed by Medusa").utf("");
                let packet = Packet {
                    id: wire::TEXT,
                    body: text.0,
                };
                let v = &mut crowd.views[0];
                crowd.stage.hear(&packet, v, &BTreeSet::new()).unwrap();
                let mut grave = object(902, 0x724, v.position);
                grave.name = "Kadabu".into();
                v.objects.push(grave);
            },
        ),
        ("close_call", "{hp}", "40", |crowd| {
            crowd.views[0].character.hp = 40;
            crowd.tick();
            crowd.views[0].character.hp = 500;
        }),
        ("boss_down", "{boss}", "cube god", |crowd| {
            let kinds = &crowd.c.objects;
            let cube = kinds.values().find(|o| o.name == "Cube God").unwrap().kind;
            let mut position = crowd.views[0].position;
            position.x -= 9.;
            let mut cube = object(903, cube, position);
            cube.hp = 5;
            crowd.views[0].objects.push(cube);
            crowd.tick();
            crowd.views[0].objects.retain(|o| o.id != 903);
        }),
        ("full_pack", "full {pots}", "full 8", |crowd| {
            crowd.views[0].character.items[4..].fill(0xa22);
        }),
        ("drank", "{drank} {drank_left}", "att 1", |crowd| {
            let cap = crowd.c.classes[&crate::content::WIZARD].caps[2];
            let ch = &mut crowd.views[0].character;
            (ch.level, ch.items[4], ch.base_stats[2]) = (20, ATT, cap - 2);
            crowd.tick();
            let ch = &mut crowd.views[0].character;
            (ch.items[4], ch.base_stats[2]) = (-1, cap - 1);
        }),
        (
            "reborn",
            "{old_level} {old_class} {level}",
            "14 wizard 1",
            |crowd| {
                crowd.died = true;
                crowd.views[0].session.character = 99;
                crowd.views[0].character.level = 1;
            },
        ),
        ("portal", "{dungeon}", "snake", |crowd| {
            let mut portal = object(904, 0x718, crowd.views[0].position);
            portal.usable = true;
            crowd.views[0].objects.push(portal);
        }),
        (
            "gear_seen",
            "{other} {item} {tier}",
            "bot2 master robe 9",
            |crowd| {
                crowd.views[1].character.items[2] = crowd
                    .c
                    .objects
                    .values()
                    .find(|o| o.name == "Robe of the Master")
                    .unwrap()
                    .kind
                    .into();
            },
        ),
        (
            "quiet",
            "{minutes} {need_count} {need}",
            "1 3 dex",
            |crowd| {
                crowd.views[1].position.x += 100.;
                let caps = crowd.c.classes[&crate::content::WIZARD].caps;
                let ch = &mut crowd.views[0].character;
                (ch.level, ch.base_stats) = (20, caps);
                ch.base_stats[5] -= 3;
                crowd.run(59);
                crowd.views[1].position.x -= 100.;
            },
        ),
    ];
    for (on, say, expected, happen) in cases {
        let mut crowd = Crowd::new(2);
        crowd.play(&format!(
            r#"[{{"id":"x","on":"{on}","turns":[{{"by":"opener","say":["{say}"]}}]}}]"#
        ));
        happen(&mut crowd);
        let said = crowd.run(70);
        assert_eq!(said.first(), Some(&(1, expected.into())), "{on}: {said:?}");
    }
}

#[test]
fn an_exchange_ends_when_its_fact_or_company_is_gone_or_a_person_speaks() {
    type Change = fn(&mut Crowd);
    let cases: [(&str, Change); 4] = [
        ("no_longer_true", |crowd| {
            crowd.views[0].character.items.fill(-1)
        }),
        ("out_of_range", |crowd| {
            crowd.views[1].position.x += 40.;
            crowd.views[2].position.x += 40.;
        }),
        ("opener_gone", |crowd| crowd.views[0].session.character = 77),
        ("person_spoke", |crowd| {
            let mut text = wire::Writer::new();
            text.utf("Human")
                .i32(500)
                .i32(0)
                .u8(5)
                .utf("")
                .utf("hi")
                .utf("");
            let packet = Packet {
                id: wire::TEXT,
                body: text.0,
            };
            let position = crowd.views[1].position;
            crowd.views[1]
                .objects
                .push(object(500, crate::content::WIZARD, position));
            let people = BTreeSet::from([500]);
            crowd.stage.hear(&packet, &crowd.views[1], &people).unwrap();
        }),
    ];
    for (reason, change) in cases {
        let mut crowd = Crowd::new(3);
        crowd.play(LOOT);
        crowd.loot(0, ATT);
        while crowd.tick().is_empty() {}
        change(&mut crowd);
        assert_eq!(crowd.run(20), [], "{reason}");
        assert_eq!(
            crowd.stage.counts.get(reason),
            Some(&1),
            "{:?}",
            crowd.stage.counts
        );
    }
}

#[test]
fn a_fight_delays_a_line_only_until_it_would_be_stale() {
    for (seconds, lines) in [(6, 1), (14, 0)] {
        let mut crowd = Crowd::new(2);
        crowd.play(r#"[{"id":"loot","on":"loot","turns":[{"by":"opener","say":["{item}"]}]}]"#);
        crowd.loot(0, ATT);
        let position = crowd.views[0].position;
        crowd.views[0].objects.push(object(901, 0x678, position));
        assert_eq!(crowd.run(seconds), []);
        crowd.views[0].objects.retain(|o| o.id != 901);
        assert_eq!(crowd.run(20).len(), lines, "after {seconds} s of fighting");
    }
}

#[test]
fn a_fight_delays_an_answer_only_until_it_would_be_stale() {
    for (seconds, lines) in [(6, 1), (14, 0)] {
        let mut crowd = Crowd::new(2);
        crowd.play(
            r#"[{"id":"loot","on":"loot","turns":[{"by":"opener","say":["{item}"]},{"by":"other","say":["gz"]}]}]"#,
        );
        crowd.loot(0, ATT);
        while crowd.tick().is_empty() {}
        for v in &mut crowd.views {
            v.objects.push(object(901, 0x678, v.position));
        }
        assert_eq!(crowd.run(seconds), []);
        for v in &mut crowd.views {
            v.objects.retain(|o| o.id != 901);
        }
        assert_eq!(crowd.run(20).len(), lines, "after {seconds} s of fighting");
    }
}

#[test]
fn a_busy_world_hears_an_exchange_every_minute_at_most_and_no_line_twice_an_hour() {
    let mut crowd = Crowd::new(8);
    crowd.talkativeness = 0.3;
    let (mut lines, mut hour) = (0, BTreeSet::new());
    for second in 0..2 * 3600 {
        // Something happens to somebody every 20 seconds.
        if second % 20 == 0 {
            let bot = second / 20 % 8;
            crowd.views[bot].character.items[4..].fill(-1);
            crowd.loot(bot, [ATT, 0xa80, 0xa9e, 0xa21][second / 20 % 4]);
        }
        if second % 3600 == 0 {
            hour.clear();
        }
        for (_, line) in crowd.run(1) {
            lines += 1;
            assert!(
                hour.insert(line.clone()),
                "{line:?} repeated within the hour"
            );
        }
    }
    let started = crowd.stage.counts["started"];
    println!("{lines} lines in two hours: {:?}", crowd.stage.counts);
    assert!(crowd.stage.counts["unanswered"] > 0);
    assert!(
        (30..=120).contains(&started),
        "{started} exchanges in two hours"
    );
}

#[tokio::test]
async fn two_bots_type_and_send_an_exchange_a_nearby_player_reads() {
    let (dir, app) = crate::server::test_app();
    app.world.clock.set_paused(true);
    let (_a, first, mut heard, mut one) = actor(&app, "chatter-a", "Biceps", [-1; 8]).await;
    let (_b, second, _out, mut two) = actor(&app, "chatter-b", "Triceps", [-1; 8]).await;
    app.society.lock().unwrap().chatter.scenes = Box::leak(
        parse(
            r#"[{"id":"ding","on":"level_up","turns":[
            {"by":"opener","say":["lvl {level}"]},{"by":"other","say":["gz {name}"]}]}]"#,
        )
        .unwrap()
        .into_boxed_slice(),
    );
    // The only identities certain to speak up; how often each does is tested by the numbers.
    let chatty = (0..)
        .map(|n| format!("chatty{n}"))
        .find(|name| talkativeness(name) == 1.)
        .unwrap();
    let chatty: &'static str = chatty.leak();
    let nothing = Decision {
        goal: Goal::Wait,
        movement: None,
        aim: None,
        item: None,
        journey: None,
        chat: None,
    };
    let mut lines = Vec::new();
    for tick in 0..400 {
        let views = app
            .world
            .directory(move |d| {
                d.tick += 1;
                let w = d.worlds.get_mut(&-2).unwrap();
                w.step();
                if tick == 5 {
                    let spot = w.players[&first].pos;
                    w.players.get_mut(&second).unwrap().pos = spot;
                    w.players.get_mut(&first).unwrap().character.level = 6;
                }
                Ok([d.player_view(first)?, d.player_view(second)?])
            })
            .await
            .unwrap();
        for (view, brain) in views.iter().zip([&mut one, &mut two]) {
            brain.profile.identity = chatty;
            brain.advance_composition(&app, view).await.unwrap();
            perform(&app, brain, view, &nothing, true).await.unwrap();
        }
        while let Ok(packet) = heard.try_recv() {
            if packet.id == wire::TEXT {
                let mut r = Reader::new(&packet.body);
                let name = r.utf().unwrap();
                r.i32().unwrap();
                r.i32().unwrap();
                r.u8().unwrap();
                r.utf().unwrap();
                let text = r.utf().unwrap();
                if name == "Biceps" || name == "Triceps" {
                    lines.push((tick, name, text));
                }
            }
        }
    }
    println!("{lines:?}");
    assert_eq!(lines.len(), 2);
    assert_eq!(
        (lines[0].1.as_str(), lines[0].2.as_str()),
        ("Biceps", "lvl 6")
    );
    assert_eq!(
        (lines[1].1.as_str(), lines[1].2.as_str()),
        ("Triceps", "gz biceps")
    );
    assert!(
        lines[1].0 - lines[0].0 > 25,
        "the answer was read and typed first"
    );
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
