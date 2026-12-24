use super::*;
use crate::content::{Content, game};
use std::{collections::VecDeque, path::Path, sync::LazyLock};

static CONTENT: LazyLock<Content> = LazyLock::new(|| Content::load(Path::new("data")).unwrap());
const ACTOR: u16 = 0xfffe;
fn limits(n: usize) -> PlanningLimits {
    PlanningLimits {
        max_allocations: NonZeroUsize::new(n).unwrap(),
        max_contributions: NonZeroUsize::new(128).unwrap(),
    }
}
fn context(kind: u16) -> DefeatContext {
    DefeatContext {
        world: 7,
        encounter: Some(19),
        actor: 23,
        event: 5,
        kind,
        utc_date: None,
    }
}
fn credit(character: i32, effective_damage: u64) -> Contribution {
    Contribution {
        character,
        effective_damage,
        world: 7,
        encounter: Some(19),
        alive: true,
        departing: false,
    }
}
fn fixture_content() -> Content {
    let mut content = CONTENT.clone();
    let mut actor = content.objects[&0x600].clone();
    actor.kind = ACTOR;
    actor.name = "Loot Fixture".into();
    actor.hp = 1000;
    actor.projectiles.clear();
    content.objects.insert(ACTOR, actor);
    content
}
fn fixture_inputs(body: &str) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("game/123.5.1/game.xml".into(), br#"<Game schema="1"><Include file="rules.xml"/><Root object="Loot Fixture"/></Game>"#.to_vec()),
        ("game/123.5.1/rules.xml".into(), format!(r#"<Objects>
            <Object type="65534" id="Loot Fixture" disposition="active" provenance="authored" origin="isolated loot test" reason="explicit fixture properties, not historical actor"><Behavior>Wander</Behavior>{body}</Object>
            <Object type="0xa22" id="Health Potion" disposition="native" nativeService="inventory" provenance="authored" origin="isolated loot test" reason="explicit test item"/>
            </Objects>"#).into_bytes()),
        ("objects.xml".into(), std::fs::read("data/objects.xml").unwrap()),
        ("grounds.xml".into(), std::fs::read("data/grounds.xml").unwrap()),
    ])
}
fn fixture(body: &str) -> GameData {
    game::compile_fixture(&fixture_content(), fixture_inputs(body)).unwrap()
}
#[derive(Clone, Debug)]
enum Draw {
    Unit(f64),
    Index(usize, usize),
}
struct Script(VecDeque<Draw>);
impl Script {
    fn new(draws: Vec<Draw>) -> Self {
        Self(draws.into())
    }
    fn done(&self) {
        assert!(self.0.is_empty(), "unconsumed draws {:?}", self.0);
    }
}
impl Draws for Script {
    fn unit(&mut self) -> Result<f64> {
        match self.0.pop_front().expect("unexpected unit draw") {
            Draw::Unit(n) => Ok(n),
            other => panic!("unit instead of {other:?}"),
        }
    }
    fn index(&mut self, upper: usize) -> Result<usize> {
        match self.0.pop_front().expect("unexpected index draw") {
            Draw::Index(expected, n) => {
                assert_eq!(upper, expected);
                Ok(n)
            }
            other => panic!("index({upper}) instead of {other:?}"),
        }
    }
}
fn sample(game: &GameData, ledger: &[Contribution], draws: Vec<Draw>) -> AllocationPlan {
    let mut script = Script::new(draws);
    let plan = evaluate_draws(game, context(ACTOR), ledger, 71, limits(4096), &mut script).unwrap();
    script.done();
    plan
}
#[test]
fn xml_loot_allocates_to_eligible_owners_with_row_minimum_and_cap() {
    let game = fixture(
        r#"
        <SoulboundLoot prob=".3" threshold=".15" min="2">Health Potion</SoulboundLoot>
        <SoulboundLoot threshold=".15" max="1">Health Potion</SoulboundLoot>
        <Loot threshold=".15">Health Potion</Loot>"#,
    );
    let ledger = [credit(11, 149), credit(12, 150), credit(13, 151)];
    let draws = vec![
        Draw::Index(2, 1),
        Draw::Unit(0.3),
        Draw::Unit(0.299),
        Draw::Index(2, 1),
    ];
    let plan = sample(&game, &ledger, draws);
    let owners: Vec<_> = plan.allocations().iter().map(Allocation::owner).collect();
    assert_eq!(
        owners,
        [
            Owner::Character(13),
            Owner::Character(12),
            Owner::Character(12),
            Owner::Public
        ]
    );
}

fn holiday_items(
    game: &GameData,
    kind: u16,
    utc_date: Option<u32>,
) -> std::collections::BTreeSet<String> {
    let ledger = [credit(1, game.properties[&kind].hp as u64)];
    let defeat = DefeatContext {
        utc_date,
        ..context(kind)
    };
    (0..400)
        .flat_map(|seed| {
            evaluate(game, defeat, &ledger, seed, limits(512))
                .unwrap()
                .allocations
        })
        .filter(|a| a.row() >= game.definitions[&kind].loot.len())
        .map(|a| game.properties[&a.item()].name.clone())
        .collect()
}
fn names<const N: usize>(items: [&str; N]) -> std::collections::BTreeSet<String> {
    items.map(String::from).into()
}

#[test]
fn holiday_windows_open_on_start_date_and_close_on_end_date_across_new_year() {
    let content = crate::world::test_content();
    let game = content.game.as_ref().unwrap();
    let window = |id: &str| game.holidays.iter().find(|w| w.id == id).unwrap();
    let effusions = window("effusions");
    assert!(!effusions.open(20261220) && effusions.open(20261221));
    assert!(effusions.open(20261231) && effusions.open(20270101) && effusions.open(20270105));
    assert!(!effusions.open(20270106));
    let new_year = window("new-year");
    assert!(!new_year.open(20261230) && new_year.open(20261231) && new_year.open(20270101));
}

#[test]
fn event_boss_holiday_drops_follow_the_dated_windows() {
    let content = crate::world::test_content();
    let game = content.game.as_ref().unwrap();
    let effusions = [
        "Effusion of Mana",
        "Effusion of Life",
        "Effusion of Defense",
        "Effusion of Dexterity",
    ];
    for boss in [
        "Cube God",
        "Ghost Ship",
        "Grand Sphinx",
        "Lord of the Lost Lands",
        "Skull Shrine",
    ] {
        let kind = game
            .properties
            .values()
            .find(|o| o.name == boss)
            .unwrap()
            .kind;
        for closed in [None, Some(20261220), Some(20270106), Some(20260704)] {
            assert!(
                holiday_items(game, kind, closed).is_empty(),
                "{boss} {closed:?}"
            );
        }
        let [mana, life, defense, dexterity] = effusions;
        assert_eq!(
            holiday_items(game, kind, Some(20261221)),
            names([mana, life, defense, dexterity, "Elf Generator"]),
            "{boss}"
        );
        let new_year = names([
            mana,
            life,
            defense,
            dexterity,
            "Baby Generator",
            "Small Firecracker",
            "Large Firecracker",
        ]);
        assert_eq!(
            holiday_items(game, kind, Some(20270101)),
            new_year,
            "{boss}"
        );
    }
}

#[test]
fn elves_drop_from_what_every_level_of_player_fights() {
    let content = crate::world::test_content();
    let game = content.game.as_ref().unwrap();
    for (source, least) in [
        ("Bandit Leader", 0.05),
        ("Red Demon", 0.05),
        ("Stheno the Snake Queen", 0.15),
        ("Sprite God", 0.015),
        ("Cube God", 0.25),
    ] {
        let kind = game.properties.values().find(|o| o.name == source).unwrap();
        let elf = game
            .holiday_loot(kind.kind, 20261223)
            .find(|(window, _)| *window == "elves");
        assert_eq!(elf.unwrap().1.probability, least, "{source}");
        assert_eq!(
            game.holiday_loot(kind.kind, 20270106).count(),
            0,
            "{source}"
        );
    }
}

#[test]
fn oryx_holiday_collectible_table_is_soulbound_and_dated() {
    let content = crate::world::test_content();
    let game = content.game.as_ref().unwrap();
    let oryx = game
        .properties
        .values()
        .find(|o| o.name == "Oryx the Mad God 1")
        .unwrap()
        .kind;
    let table = names([
        "Chicken Leg of Doom",
        "Anatis Staff",
        "Gold Medal",
        "Silver Medal",
        "Bronze Medal",
        "America Ring",
    ]);
    assert_eq!(holiday_items(game, oryx, Some(20261224)), table);
    assert_eq!(holiday_items(game, oryx, Some(20261226)), table);
    assert!(holiday_items(game, oryx, Some(20261223)).is_empty());
    assert!(holiday_items(game, oryx, Some(20261227)).is_empty());
    let rows: Vec<_> = game.holiday_loot(oryx, 20261224).collect();
    assert!(
        matches!(rows[..], [("oryx-collectibles", row)] if row.probability == 0.5 && matches!(row.ownership, game::LootOwnership::Private))
    );
}

#[test]
fn holiday_schedule_rejects_unknown_items_and_malformed_dates() {
    let compile = |window: &str| {
        let mut inputs = fixture_inputs("");
        inputs.insert("game/123.5.1/game.xml".into(), format!(r#"<Game schema="1"><Include file="rules.xml"/><Root object="Loot Fixture"/><Holiday id="test" provenance="authored" origin="holiday test" reason="holiday test">{window}</Holiday></Game>"#).into_bytes());
        game::compile_fixture(&fixture_content(), inputs).map_err(|e| format!("{e:#}"))
    };
    let window = |start: &str, end: &str, item: &str| {
        format!(
            r#"<Window id="w" start="{start}" end="{end}"><SoulboundLoot sources="Loot Fixture" prob="0.1">{item}</SoulboundLoot></Window>"#
        )
    };
    let game = compile(&window("2026-12-31", "2027-01-01", "Health Potion")).unwrap();
    assert_eq!(game.holiday_loot(ACTOR, 20261231).count(), 1);
    let err = compile(&window("2026-12-21", "2027-01-06", "Health Potoin")).unwrap_err();
    assert!(
        err.contains("unresolved selected object \"Health Potoin\""),
        "{err}"
    );
    for (start, end) in [
        ("2026-13-01", "2027-01-06"),
        ("2026-02-29", "2027-01-06"),
        ("2026-12-1", "2027-01-06"),
        ("2026-12-21", "2026-12-21"),
    ] {
        let err = compile(&window(start, end, "Health Potion")).unwrap_err();
        assert!(
            err.contains("UTC date") || err.contains("window must end after it starts"),
            "{start}..{end}: {err}"
        );
    }
}
