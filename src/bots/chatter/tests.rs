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
        (Blank::Boss, "cube god"),
        (Blank::Drank, "def"),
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
        Blank::Hp,
        Blank::DrankLeft,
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
                Blank::Class | Blank::MyClass => c
                    .classes
                    .keys()
                    .any(|k| c.objects[k].name.to_lowercase() == *word),
                Blank::Boss => c.objects.values().any(|o| short(&o.name) == *word),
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
    /// How well everybody knew whoever dies.
    bond: usize,
    /// How many times a bot had to find its own words.
    asked: usize,
    /// Whether a person is near, and the model has time for small talk.
    heard: bool,
    leisure: bool,
    /// What the first bot regrets, whom it is out with and what it remembers of the second.
    regret: Option<String>,
    company: Option<String>,
    memory: Option<String>,
    /// What the first bot wants.
    wish: Option<String>,
    /// Who was asked for words about whose news.
    news: Vec<(i32, i32, String)>,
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
            bond: 0,
            asked: 0,
            heard: true,
            leisure: true,
            regret: None,
            company: None,
            memory: None,
            wish: None,
            news: Vec::new(),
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
            let first = v.session.account == 1;
            let me = Speaker {
                regret: self.regret.take_if(|_| first),
                company: &|name| self.company.as_deref() == Some(name),
                memory: &|account| self.memory.clone().filter(|_| first && account == 2),
                name: Value::Word(format!("bot{}", v.session.account)),
                talkativeness: self.talkativeness,
                bond: &|_| self.bond,
                died: self.died,
                heard: self.heard,
                leisure: &|| self.leisure,
                wish: self.wish.clone().filter(|_| v.session.account == 1),
            };
            let free = if calm(v, &self.c) {
                Free::Yes
            } else {
                Free::Lull
            };
            let (account, now) = (v.session.account, v.elapsed_ms);
            match self.stage.next(v, &self.c, &me, free).unwrap() {
                Cue::Say(line, _) => {
                    self.stage.ready(v, &self.c, &line).unwrap();
                    self.stage.said(v, &line);
                    said.push((account, line));
                }
                Cue::Think(..) => {
                    self.asked += 1;
                    if let Some(Topic::News { teller, told }) = self.stage.topic(account) {
                        self.news.push((account, teller, told));
                    }
                    let words = format!("noo {}", self.asked);
                    self.stage.found(account, Ok((words, 0)), now);
                }
                Cue::Nothing | Cue::Later(_) => {}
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
impl Crowd {
    /// Kadabu dies, by the notice everybody in the world reads; `near` or far off.
    fn death(&mut self, level: i32, near: bool, gear: [i32; 4]) {
        if near {
            for v in &mut self.views {
                let mut victim = object(800, crate::content::WIZARD, v.position);
                (victim.account, victim.name) = (Some(800), "Kadabu".into());
                victim.equipped = gear.into();
                v.objects.push(victim);
                self.stage.watches.get_mut(&v.session.account).unwrap().near =
                    Watch::new(v, &self.c).near;
                v.objects.pop();
            }
        }
        let mut text = wire::Writer::new();
        text.utf("").i32(-1).i32(-1).u8(0).utf("");
        text.utf(&format!("Kadabu died at level {level}, killed by Medusa"))
            .utf("");
        let packet = Packet {
            id: wire::TEXT,
            body: text.0,
        };
        for v in &self.views {
            (self.stage.hear(&packet, v, &BTreeSet::new())).unwrap();
        }
    }
}
/// Only what the shipped data says about deaths.
static DEATHS: LazyLock<Vec<Scene>> = LazyLock::new(|| {
    let mut scenes = parse(include_str!("../../../data/bot-chatter.json")).unwrap();
    scenes.retain(|s| s.on == Trigger::Death);
    scenes
});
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
    let cases: [(&str, &str, &str, Happen); 8] = [
        ("level_up", "{level}", "15", |crowd| {
            crowd.views[0].character.level = 15;
        }),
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
    for (seconds, lines) in [(6, 1), (22, 0)] {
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
    for (seconds, lines) in [(6, 1), (22, 0)] {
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
    for tick in 0..900 {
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

#[test]
fn a_death_is_talked_about_by_those_who_saw_it_or_knew_them_and_not_every_time() {
    const TOP: [i32; 4] = [0xaa2, -1, 0xa95, -1];
    const NONE: [i32; 4] = [-1; 4];
    // Out of 200 deaths with three bots around: how many got any line, and how many lines in all.
    let among = |(size, deaths), level, near, gear, bond, fight: bool| {
        let (mut some, mut lines) = (0, 0);
        for n in 0..deaths {
            let mut crowd = Crowd::new(size);
            crowd.stage.scenes = &DEATHS;
            (crowd.talkativeness, crowd.bond) = (0.4, bond);
            for v in &mut crowd.views {
                v.elapsed_ms += n * 1_000_000;
                if fight {
                    v.objects.push(object(901, 0x678, v.position));
                }
            }
            crowd.tick();
            crowd.death(level, near, gear);
            let said = crowd.run(60);
            some += usize::from(!said.is_empty());
            lines += said.len();
        }
        println!(
            "level {level}, near {near}, bond {bond}, fight {fight}: {some} talked about, {lines} lines"
        );
        (some, lines)
    };
    let talked = |level, near, gear, bond, fight| among((3, 200), level, near, gear, bond, fight);
    let nobody = talked(19, false, NONE, 0, false);
    assert_eq!(nobody, (0, 0), "a stranger's death far away");
    // Everybody in a Realm reads that a level 20 died.
    let read = among((50, 60), 20, false, NONE, 0, false);
    assert!(
        (8..=30).contains(&read.0) && read.1 < read.0 * 2,
        "{read:?}"
    );
    let beginner = talked(3, true, NONE, 0, false);
    let veteran = talked(20, true, NONE, 0, false);
    let geared = talked(20, true, TOP, 0, false);
    let friend = talked(20, true, NONE, 2, false);
    let afar = talked(20, false, NONE, 2, false);
    let fight = talked(20, true, NONE, 0, true);
    assert!((20..90).contains(&beginner.0), "{beginner:?}");
    assert!(beginner.0 < veteran.0 && veteran.0 < geared.0 && veteran.0 < friend.0);
    assert!(friend.0 < 200, "even a friend's death can pass in silence");
    assert!(afar.0 > 100 && fight.0 > 60, "{afar:?} {fight:?}");
    assert!(geared.1 > geared.0 * 5 / 4, "some are answered");
    assert!(friend.1 < friend.0 * 3, "no chorus");
}

#[test]
fn a_realm_talks_about_one_death_every_two_minutes_at_most() {
    let mut crowd = Crowd::new(6);
    crowd.stage.scenes = &DEATHS;
    crowd.bond = 3;
    let mut talks = Vec::new();
    for second in 0..3600 {
        if second % 15 == 0 {
            crowd.death(20, true, [-1; 4]);
        }
        let said = crowd.run(1);
        if !said.is_empty() && talks.last().is_none_or(|last| second > last + 30) {
            talks.push(second);
        }
    }
    println!(
        "{} talks in an hour of a death every 15 s, {} model requests",
        talks.len(),
        crowd.asked
    );
    assert!((10..=30).contains(&talks.len()), "{talks:?}");
    assert!(talks.windows(2).all(|t| t[1] - t[0] >= 120), "{talks:?}");
    assert!(crowd.asked < 100, "{}", crowd.asked);
}

#[tokio::test]
async fn bots_beside_a_death_find_their_own_words_in_what_they_saw_and_heard() {
    use axum::{Json, Router, routing::post};
    use serde_json::json;
    let (dir, mut app) = crate::server::test_app();
    app.world.clock.set_paused(true);
    let (_a, first, mut heard, one) = actor(&app, "mourner-a", "Biceps", [-1; 8]).await;
    let (_b, second, _out, two) = actor(&app, "mourner-b", "Triceps", [-1; 8]).await;
    let (_c, third, _other, victim) = actor(&app, "mourner-c", "Kadabu", [-1; 8]).await;
    let mut brains = [one, two];
    let prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let provider = Router::new().route(
        "/",
        post({
            let prompts = prompts.clone();
            move |Json(body): Json<serde_json::Value>| {
                let mut prompts = prompts.lock().unwrap();
                prompts.push(body["messages"].to_string());
                let reply = format!("noo {}", prompts.len());
                let call = json!({"intent":"talk","reply":reply}).to_string();
                async move {
                    Json(json!({"model":dialogue::MODEL,"choices":[{"finish_reason":"tool_calls","message":{
                        "provider_metadata":{"gateway":{"cost":"0","routing":{"canonicalSlug":dialogue::MODEL,"finalProvider":"nvidia"}}},
                        "tool_calls":[{"type":"function","function":{"name":"reply_to_player","arguments":call}}]}}]}))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    app.dialogue = Some(Arc::new(
        dialogue::Service::new("unused", &endpoint, std::time::Duration::from_secs(5)).unwrap(),
    ));
    app.society.lock().unwrap().chatter.scenes = Box::leak(
        parse(r#"[{"id":"mourning","on":"death","turns":[{"by":"opener"},{"by":"other"}]}]"#)
            .unwrap()
            .into_boxed_slice(),
    );
    let chatty = (0..)
        .map(|n| format!("chatty{n}"))
        .find(|name| talkativeness(name) == 1.)
        .unwrap();
    let chatty: &'static str = chatty.leak();
    let peer = victim.mind.account;
    for brain in &mut brains {
        brain.profile.identity = chatty;
        let view = app.world.player_view(brain.session.1).await.unwrap();
        for moment in [
            social::Interaction::Talked,
            social::Interaction::BeatBoss,
            social::Interaction::Adventured,
        ] {
            (brain.mind.social).remember(&view, peer, "Kadabu".into(), moment, 0);
        }
    }
    let nothing = Decision {
        goal: Goal::Wait,
        movement: None,
        aim: None,
        item: None,
        journey: None,
        chat: None,
    };
    let mut lines = Vec::new();
    for tick in 0..1500 {
        let views = app
            .world
            .directory(move |d| {
                d.tick += 1;
                let w = d.worlds.get_mut(&-2).unwrap();
                w.step();
                let spot = w.players[&first].pos;
                for id in [second, third] {
                    let away = if id == third && tick > 5 { 18. } else { 0. };
                    w.players.get_mut(&id).unwrap().pos.x = spot.x + away;
                    w.players.get_mut(&id).unwrap().pos.y = spot.y;
                }
                Ok([d.player_view(first)?, d.player_view(second)?])
            })
            .await
            .unwrap();
        if tick == 6 {
            let mut text = wire::Writer::new();
            text.utf("").i32(-1).i32(-1).u8(0).utf("");
            text.utf("Kadabu died at level 20, killed by Medusa")
                .utf("");
            let packet = Packet {
                id: wire::TEXT,
                body: text.0,
            };
            for view in &views {
                let mut society = app.society.lock().unwrap();
                (society.chatter.hear(&packet, view, &BTreeSet::new())).unwrap();
            }
        }
        for (view, brain) in views.iter().zip(&mut brains) {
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
                    lines.push((tick as f32 / 20., name, text.to_lowercase()));
                }
            }
        }
        // The provider answers in real time.
        if !prompts.lock().unwrap().is_empty() && lines.len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    }
    println!(
        "{lines:?}\n{:?}",
        app.society.lock().unwrap().chatter.counts
    );
    let prompts = prompts.lock().unwrap();
    assert_eq!((lines.len(), prompts.len()), (2, 2), "{prompts:#?}");
    assert_eq!(
        (lines[0].2.as_str(), lines[1].2.as_str()),
        ("noo 1", "noo 2")
    );
    assert_ne!(lines[0].1, lines[1].1);
    assert!(
        lines[0].0 > 1.5 && lines[1].0 > lines[0].0 + 1.5,
        "{lines:?}"
    );
    let prompts: Vec<_> = prompts.iter().map(|p| p.replace("NOO", "noo")).collect();
    for prompt in &prompts {
        for fact in [
            "Kadabu died at level 20, killed by Medusa",
            "You were close by. Kadabu was a Wizard wearing",
            "we went on a run together",
        ] {
            assert!(prompt.contains(fact), "{fact}: {prompt}");
        }
        assert!(!prompt.contains("Medusa is still right here"));
    }
    let answer = format!("{}: noo 1", lines[0].1);
    assert!(prompts[1].contains(&answer) && !prompts[0].contains("noo 1"));
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn words_for_a_death_are_short_and_new() {
    let mut crowd = Crowd::new(1);
    crowd.stage.scenes = &DEATHS;
    crowd.bond = 3;
    let long = "omg that is so sad he was the best player i ever saw";
    for (words, reason) in [
        ("rip", None),
        ("rip", Some("said_before")),
        (long, Some("too_long")),
    ] {
        crowd.stage.mourned.clear();
        while crowd.stage.playing.is_empty() {
            crowd.death(20, true, [-1; 4]);
            crowd.tick();
        }
        let now = crowd.views[0].elapsed_ms;
        crowd.stage.found(1, Ok((words.into(), 0)), now);
        if let Some(reason) = reason {
            assert_eq!(crowd.stage.counts.get(reason), Some(&1), "{words}");
            assert!(crowd.stage.playing.is_empty());
        } else {
            while !crowd.stage.playing.is_empty() {
                crowd.tick();
            }
        }
    }
}

#[test]
fn overlapping_notices_never_lend_a_stranger_someone_elses_gear_or_reply() {
    let mut crowd = Crowd::new(1);
    crowd.stage.scenes = &DEATHS;
    crowd.bond = 3;
    crowd.death(20, true, [0xaa2, -1, 0xa95, -1]);
    let notice = crate::world::chat::chat_info("Rue died at level 3, killed by Snake");
    crowd
        .stage
        .hear(&notice, &crowd.views[0], &BTreeSet::new())
        .unwrap();
    crowd.tick();
    let who = crowd.stage.watches[&1].death.as_ref().unwrap();
    assert_eq!(who.victim, "Kadabu");
    assert!(who.seen.is_some());
    crowd.bond = 0;
    crowd
        .stage
        .hear(&notice, &crowd.views[0], &BTreeSet::new())
        .unwrap();
    assert!(crowd.run(20).is_empty());
    assert_eq!(crowd.asked, 0);
}

impl Crowd {
    fn travel(&mut self, template: &str, world: i32) {
        for v in &mut self.views {
            (v.map.template, v.session.world) = (Some(template.into()), world);
        }
        self.tick();
    }
}
const NEWS: &str = r#"[{"id":"news","on":"news","turns":[{"by":"opener"},{"by":"other"}]}]"#;

#[test]
fn a_find_is_told_in_the_nexus_once_while_it_is_true_a_person_hears_it_and_the_model_has_time() {
    let trips = |heard: bool, leisure: bool, keeps: bool| {
        let mut crowd = Crowd::new(2);
        crowd.play(NEWS);
        (crowd.heard, crowd.leisure) = (heard, leisure);
        let blade = crowd.c.objects.values().find(|o| o.name == "Demon Blade");
        let blade = i32::from(blade.unwrap().kind);
        for _ in 0..8 {
            crowd.travel("realm", 1);
            crowd.loot(0, blade);
            crowd.tick();
            let lose = |crowd: &mut Crowd| {
                let items = crowd.views[0].character.items.iter_mut();
                items.filter(|k| **k == blade).for_each(|k| *k = -1);
            };
            if !keeps {
                lose(&mut crowd);
            }
            crowd.travel("nexus", -2);
            crowd.run(200);
            lose(&mut crowd);
        }
        crowd.news
    };
    let told = trips(true, true, true);
    let own = told.iter().filter(|(account, teller, _)| account == teller);
    assert!((4..=8).contains(&own.count()), "{told:?}");
    for (_, teller, told) in &told {
        assert_eq!(*teller, 1);
        assert_eq!(told, "You found a Demon Blade and still carry it.");
    }
    for (heard, leisure, keeps) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        assert_eq!(
            trips(heard, leisure, keeps),
            [],
            "{heard} {leisure} {keeps}"
        );
    }
}

#[test]
fn a_death_an_escape_and_a_cleared_dungeon_are_news_and_old_news_is_forgotten() {
    type Happen = fn(&mut Crowd);
    let cases: [(&str, Happen); 3] = [
        (
            "Your level 14 wizard just died for good, with all it carried. You start over with a new level 1 Wizard.",
            |crowd| {
                crowd.died = true;
                crowd.views[0].session.character = 99;
                crowd.views[0].character.level = 1;
            },
        ),
        ("You nearly died out there: 40 of ", |crowd| {
            crowd.views[0].character.hp = 40;
            crowd.tick();
            crowd.views[0].character.hp = 500;
        }),
        ("You just finished a Snake Pit.", |crowd| {
            crowd.views[0].character.clears[1] += 1;
        }),
    ];
    for (expected, happen) in cases {
        for late in [false, true] {
            let mut crowd = Crowd::new(2);
            crowd.travel("realm", 1);
            happen(&mut crowd);
            crowd.tick();
            let at = crowd.views[0].elapsed_ms;
            for v in &mut crowd.views {
                v.elapsed_ms += if late { NEWS_MS } else { 0 };
            }
            crowd.travel("nexus", -2);
            let watch = &crowd.stage.watches[&1];
            let news = watch.news.as_ref().map(|(when, f)| (*when, f.told.clone()));
            if late {
                assert_eq!(news, None);
            } else {
                let (when, told) = news.unwrap();
                assert!(when <= at && told.starts_with(expected), "{told}");
            }
        }
    }
}

#[test]
fn only_the_teller_knows_more_than_what_was_said() {
    let (c, mut v) = quest_tests::fixture();
    let mut brain = Brain::new(ARCHETYPES[0], &v);
    v.player_markers = vec![crate::world::view::PlayerMarker {
        id: 9,
        account: 2,
        name: "Biceps".into(),
        position: v.position,
    }];
    let told = "You just finished a Snake Pit.".to_owned();
    let mut asked = |teller, said: &[(i32, String)]| {
        let topic = Topic::News {
            teller,
            told: told.clone(),
        };
        let request = brain.topic_request(&v, &c, &topic, said, 0).unwrap();
        request.payload["scene"]["messages"].to_string()
    };
    let own = asked(v.session.account, &[]);
    assert!(own.contains(&told) && own.contains("You stand in the Nexus"));
    let other = asked(2, &[(2, "pit ez".into())]);
    assert!(other.contains("Biceps: pit ez") && other.contains("You don't know Biceps"));
    assert!(!other.contains(&told), "{other}");
}

#[test]
fn a_bad_deal_a_lost_partner_a_known_face_and_a_nearly_full_stat_are_news() {
    type Happen = fn(&mut Crowd);
    let cases: [(&str, Happen); 4] = [
        ("You traded too cheap.", |crowd| {
            crowd.travel("nexus", -2);
            crowd.regret = Some("You traded too cheap.".into());
            crowd.tick();
        }),
        (
            "Kadabu died while you two were out together, killed by Medusa.",
            |crowd| {
                crowd.travel("realm", 1);
                crowd.company = Some("Kadabu".into());
                crowd.death(20, false, [-1; 4]);
                crowd.tick();
            },
        ),
        (
            "Bot2 is standing here, whom you met before. You remember, with \"u\" for Bot2: u healed me.",
            |crowd| {
                crowd.memory = Some("u healed me".into());
                crowd.travel("nexus", -2);
            },
        ),
        ("You just drank a potion of def. 2 more", |crowd| {
            crowd.travel("realm", 1);
            let cap = crowd.c.classes[&crowd.views[0].character.class].caps[3];
            let ch = &mut crowd.views[0].character;
            (ch.level, ch.items[4], ch.base_stats[3]) = (20, 0xa22, cap - 3);
            crowd.tick();
            let ch = &mut crowd.views[0].character;
            (ch.items[4], ch.base_stats[3]) = (-1, cap - 2);
            crowd.tick();
        }),
    ];
    for (expected, happen) in cases {
        let mut crowd = Crowd::new(2);
        happen(&mut crowd);
        let news = crowd.stage.watches[&1].news.as_ref();
        let told = news.map(|(_, fact)| fact.told.as_str());
        assert!(
            told.is_some_and(|t| t.starts_with(expected)),
            "{told:?}, not {expected}"
        );
        assert!(crowd.stage.watches[&2].news.is_none());
    }
}

#[test]
fn a_bot_says_what_it_needs_now_and_then_while_a_person_can_hear() {
    let asks = |heard: bool, leisure: bool, place: &str| {
        let mut crowd = Crowd::new(2);
        crowd.play(r#"[{"id":"wish","on":"wish","turns":[{"by":"opener"}]}]"#);
        (crowd.heard, crowd.leisure) = (heard, leisure);
        crowd.wish = Some("Doom Bow".into());
        crowd.travel(place, -2);
        let said = crowd.run(40 * 60);
        assert!(said.iter().all(|(account, _)| *account == 1), "{said:?}");
        let now = crowd.views[0].elapsed_ms;
        let known = crowd.stage.wishes.get(&1).map(|(item, _)| item.as_str());
        assert_eq!(known, (!said.is_empty()).then_some("Doom Bow"));
        assert!(crowd.stage.wish(1, now + WISH_MS).is_none());
        said.len()
    };
    assert!((2..=4).contains(&asks(true, true, "nexus")));
    assert_eq!(asks(false, true, "nexus"), 0);
    assert_eq!(asks(true, false, "nexus"), 0);
    assert_eq!(asks(true, true, "vault"), 0);
}
