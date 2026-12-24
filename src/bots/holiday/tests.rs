use super::*;

const CUBE_GOD: u16 = 0xd59;
const ELF: u16 = 0x152d;
const SNOWMAN: u16 = 0x1541;

fn date(day: u32) -> u32 {
    let clock = crate::clock::Clock::default();
    clock.set_utc_date(day);
    clock.utc_date()
}

#[test]
fn event_bosses_appeal_more_only_while_an_unowned_pet_drops() {
    let (c, _) = super::super::quest_tests::fixture();
    let none = |_| false;
    assert_eq!(wanted(&c, date(20261220), CUBE_GOD, none), None);
    assert_eq!(wanted(&c, date(20270106), CUBE_GOD, none), None);
    // Effusions and firecrackers also drop then, but only consumables remain once the Baby is owned.
    assert_eq!(wanted(&c, date(20270103), CUBE_GOD, none), Some(0x1539));
    assert_eq!(wanted(&c, date(20270103), CUBE_GOD, |k| k == 0x1539), None);
    assert_eq!(wanted(&c, date(20261222), CUBE_GOD, none), Some(ELF));
    assert_eq!(wanted(&c, date(20261222), CUBE_GOD, |k| k == ELF), None);
    assert_eq!(wanted(&c, date(20261227), CUBE_GOD, none), Some(SNOWMAN));
    assert!(wanted(&c, date(20261225), crate::endgame::ORYX, none).is_some());
    assert_eq!(wanted(&c, date(20261228), crate::endgame::ORYX, none), None);
    let p = super::super::ARCHETYPES[1];
    let base = quests::appeal(&p, &c, CUBE_GOD, 0, None).score;
    let wants = wanted(&c, date(20261222), CUBE_GOD, none);
    assert_eq!(
        quests::appeal(&p, &c, CUBE_GOD, 0, wants).score,
        base + WANT_BONUS
    );
}

#[test]
fn a_permanent_pet_is_brought_out_once_and_never_toggled_off() {
    let (c, mut v) = super::super::quest_tests::fixture();
    let mut h = Holiday::default();
    assert!(h.pet_out(&v, &c).is_none(), "no pet item held");
    v.character.items[5] = i32::from(ELF);
    v.character.pet_kind = Some(0x162d);
    assert!(h.pet_out(&v, &c).is_none(), "a pet is already out");
    v.character.pet_kind = None;
    assert!(matches!(
        h.pet_out(&v, &c),
        Some(Action::Use { slot: 5, .. })
    ));
    assert!(h.pet_out(&v, &c).is_none(), "once per session");
}

#[test]
fn a_drop_is_announced_only_once_it_is_held() {
    let (c, mut v) = super::super::quest_tests::fixture();
    let mut h = Holiday {
        date: date(20261222),
        ..Holiday::default()
    };
    v.map.template = Some("realm".into());
    h.observe(&v, &c, 7);
    assert_eq!(h.line, None, "the first look is a baseline");
    h.observe(&v, &c, 7);
    assert_eq!(h.line, None);
    v.character.items[6] = i32::from(ELF);
    h.observe(&v, &c, 7);
    let line = h.line.take().expect("held elf announced");
    assert!(line.contains("elf"), "{line}");
    h.observe(&v, &c, 7);
    assert_eq!(h.line, None, "announced once");
    // A stored elf taken out of the Vault is not a new drop.
    let mut fresh = Holiday {
        date: h.date,
        ..Holiday::default()
    };
    v.character.items[6] = -1;
    fresh.observe(&v, &c, 7);
    v.map.template = Some("vault".into());
    v.character.items[6] = i32::from(ELF);
    fresh.observe(&v, &c, 7);
    assert_eq!(fresh.line, None);
}

#[test]
fn holiday_chatter_is_date_gated_and_rate_bounded() {
    let (c, mut v) = super::super::quest_tests::fixture();
    v.map.template = Some("nexus".into());
    let human = v.objects.first().expect("fixture has a visible object").id;
    v.objects[0].position = v.position;
    let said = |day: u32, v: &mut PlayerView| {
        let mut h = Holiday {
            date: date(day),
            humans: [human].into(),
            ..Holiday::default()
        };
        let mut lines = Vec::new();
        for minute in 0..240 {
            v.time_ms = minute * 60_000;
            h.observe(v, &c, 99);
            lines.extend(h.line.take());
        }
        lines
    };
    assert!(said(20261223, &mut v).is_empty());
    assert!(said(20270103, &mut v).is_empty());
    let xmas = said(20261225, &mut v);
    assert!((2..=8).contains(&xmas.len()), "{xmas:?}");
    assert!(xmas.iter().all(|l| XMAS.contains(&l.as_str())), "{xmas:?}");
    assert!(
        said(20270102, &mut v)
            .iter()
            .all(|l| NEW_YEAR.contains(&l.as_str()))
    );
    v.objects[0].position.x += 30.;
    assert!(said(20261225, &mut v).is_empty(), "nobody nearby");

    let mut h = Holiday {
        date: date(20261225),
        humans: [human].into(),
        ..Holiday::default()
    };
    let mut replies = 0;
    for second in 0..600 {
        v.time_ms = 1_000_000 + second * 1000;
        h.heard(&v, human, "Merry Christmas everyone", 99);
        replies += usize::from(h.line.take().is_some());
    }
    assert_eq!(replies, 1, "at most one reply per ten minutes");
    h.date = date(20261223);
    v.time_ms += REPLY_GAP_MS * 2;
    for _ in 0..8 {
        v.time_ms += 1000;
        h.heard(&v, human, "merry xmas", 99);
    }
    assert_eq!(h.line, None, "no replies outside the holidays");
}

const LIFE_EFFUSION: i32 = 0xb11;
const SMALL_FIRECRACKER: i32 = 0xc2b;

fn near(v: &mut PlayerView, id: i32, kind: u16, dx: f32) {
    v.objects.push(crate::world::view::VisibleObject {
        id,
        account: None,
        kind,
        name: String::new(),
        position: Pos {
            x: v.position.x + dx,
            y: v.position.y,
        },
        hp: 100,
        max_hp: 100,
        level: None,
        equipped: vec![],
        contents: vec![],
        blocks: false,
        usable: false,
        condition_mask: None,
    });
}

#[test]
fn an_effusion_is_shared_only_with_three_allies_at_a_boss() {
    let (c, mut v) = super::super::quest_tests::fixture();
    let mut h = Holiday::default();
    v.character.items[4] = LIFE_EFFUSION;
    for id in 10..12 {
        near(&mut v, id, crate::content::WIZARD, 2.);
    }
    near(&mut v, 12, crate::content::WIZARD, 7.);
    assert!(h.celebrate(&v, &c).is_none(), "no boss being fought");
    near(&mut v, 20, CUBE_GOD, 20.);
    assert!(h.celebrate(&v, &c).is_none(), "boss too far to be a fight");
    v.objects.last_mut().unwrap().position.x = v.position.x + 5.;
    assert!(h.celebrate(&v, &c).is_none(), "only two allies in range");
    v.objects[3].position.x = v.position.x + 6.;
    assert!(matches!(
        h.celebrate(&v, &c),
        Some(Action::Use { slot: 4, .. })
    ));
    v.time_ms += EFFUSION_GAP_MS - 1;
    assert!(h.celebrate(&v, &c).is_none(), "one effusion per gap");
    v.time_ms += 1;
    assert!(h.celebrate(&v, &c).is_some());
}

#[test]
fn firecrackers_go_off_at_midnight_or_at_a_new_year_boss() {
    let (c, mut v) = super::super::quest_tests::fixture();
    v.character.items[5] = SMALL_FIRECRACKER;
    let clock = crate::clock::Clock::default();
    let lit = |day: u32, minute: u32, v: &mut PlayerView| {
        clock.set_utc_minute(minute);
        let mut h = Holiday {
            date: date(day),
            minute: clock.utc_minute(),
            ..Holiday::default()
        };
        let first = h.celebrate(v, &c);
        v.time_ms += FIRECRACKER_GAP_MS - 1;
        assert!(h.celebrate(v, &c).is_none(), "one firecracker per gap");
        matches!(first, Some(Action::Use { slot: 5, .. }))
    };
    assert!(!lit(20261231, 23 * 60 + 58, &mut v));
    assert!(lit(20261231, 23 * 60 + 59, &mut v));
    assert!(lit(20270101, 9, &mut v));
    assert!(!lit(20270101, 10, &mut v));
    assert!(!lit(20270103, 600, &mut v), "no boss being fought");
    near(&mut v, 20, CUBE_GOD, 5.);
    assert!(lit(20270103, 600, &mut v));
    assert!(!lit(20261222, 600, &mut v), "outside the New Year window");
}

#[test]
fn a_bot_takes_a_holiday_pet_from_its_bag_and_only_one_effusion() {
    let (c, mut v) = super::super::quest_tests::fixture();
    let mut bag = v.objects.remove(0);
    bag.kind = 0x500;
    v.character.items[4..].fill(-1);
    let mut takes = |v: &PlayerView, item: u16| {
        bag.contents = vec![i32::from(item)];
        progression::pickup(v, &c, &bag, None, None)
            .unwrap()
            .is_some()
    };
    let effusion = |name: &str| c.objects.values().find(|o| o.name == name).unwrap().kind;
    let (mana, life) = (effusion("Effusion of Mana"), effusion("Effusion of Life"));
    assert!(takes(&v, ELF) && takes(&v, mana));
    assert!(takes(&v, effusion("Anatis Staff")));
    v.character.items[4] = i32::from(ELF);
    v.character.items[5] = i32::from(mana);
    assert!(!takes(&v, ELF), "already has one");
    assert!(!takes(&v, life), "one effusion in reserve is enough");
}
