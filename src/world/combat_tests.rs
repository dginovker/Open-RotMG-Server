use super::movement_tests::fixture;
use super::*;
use crate::condition::{self, bit};

pub(super) fn shot(w: &World, owner: i32, kind: u16, index: u8) -> Bullet {
    let spec = w.content.get(kind).unwrap().projectiles[&index].clone();
    Bullet {
        damage_origin: enemy_damage::DamageOrigin::nonplayer(),
        owner,
        source_kind: kind,
        id: 255,
        friendly: false,
        client_shot_ms: None,
        start: Pos { x: 8.5, y: 8.5 },
        pos: Pos { x: 8.5, y: 8.5 },
        angle: 0.,
        born: w.now,
        damage: spec.min,
        spec,
        hit: BTreeSet::new(),
    }
}

#[test]
fn autonomous_view_reports_committed_damage_for_three_seconds_despite_healing() {
    let (mut w, id) = fixture(0x18, false);
    w.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
    let mut b = shot(&w, 999, 0x654, 0);
    b.damage = 50;
    w.now = 50;
    for _ in 0..2 {
        w.damage_player(id, &b, false).unwrap();
    }
    let p = w.players.get_mut(&id).unwrap();
    p.character.hp = 200;
    w.now = 3000;
    w.area_damage(0x654, b.pos, 4., 25).unwrap();
    assert_eq!(w.player_view(1, id, 3000).unwrap().bot_damage_3s, 125);
    w.now = 3050;
    assert_eq!(w.player_view(1, id, 3050).unwrap().bot_damage_3s, 25);
    w.now = 6000;
    assert_eq!(w.player_view(1, id, 6000).unwrap().bot_damage_3s, 0);
}

#[test]
fn native_hits_keep_effects_separate_from_hp_protection_and_consume_once() {
    for (flags, paused, affected, damaged) in [
        (0, false, true, true),
        (bit(condition::INVULNERABLE), false, true, false),
        (bit(condition::INVINCIBLE), false, false, false),
        (bit(condition::STASIS), false, false, false),
        (0, true, false, false),
    ] {
        let (mut w, id) = fixture(0x18, false);
        w.now = 1000;
        let p = w.players.get_mut(&id).unwrap();
        p.lab_conditions = flags;
        p.paused = paused;
        let b = shot(&w, 999, 0xdf0, 0);
        w.native_player_hit(id, b.owner, b.id).unwrap();
        assert_eq!(w.players[&id].character.hp, 200);
        assert!(w.players[&id].statuses.is_empty());
        assert!(native_hits::expect_shoot_ack(
            w.players.get_mut(&id).unwrap(),
            vec![b.clone()],
            &w.clock
        ));
        w.acknowledge_shoot(id, 1000).unwrap();
        w.native_player_hit(id, b.owner, b.id).unwrap();
        let p = &w.players[&id];
        assert_eq!(p.character.hp < 200, damaged, "flags={flags}");
        assert_eq!(b.spec.effects.len(), 2);
        for (index, duration) in &b.spec.effects {
            assert_eq!(
                p.statuses.get(index).copied(),
                affected.then_some((1000, 1000 + duration)),
                "flags={flags}, effect={index}"
            );
        }
        let (hp, timers) = (p.character.hp, p.statuses.clone());
        w.now += 50;
        w.native_player_hit(id, b.owner, b.id).unwrap();
        assert_eq!(
            (w.players[&id].character.hp, &w.players[&id].statuses),
            (hp, &timers)
        );
        for ack in [-1, 1050] {
            assert!(native_hits::expect_shoot_ack(
                w.players.get_mut(&id).unwrap(),
                vec![b.clone()],
                &w.clock
            ));
            w.acknowledge_shoot(id, ack).unwrap();
            w.now += b.spec.lifetime as u64 + 5001;
            w.native_player_hit(id, b.owner, b.id).unwrap();
            assert_eq!(w.players[&id].character.hp, hp);
            assert_eq!(
                w.players[&id].conditions(w.now) & (bit(condition::SICK) | bit(condition::SLOWED)),
                0
            );
        }
    }
}

#[test]
fn mad_lab_green_vat_hex_lasts_until_blue_vat() {
    use crate::dungeon::lab::{DEHEXXER, HEXXER};

    let (mut w, id) = fixture(0x18, false);
    let hexed = bit(condition::HEXED);
    let pos = w.players[&id].pos;
    w.spawn_entity(HEXXER, pos, vec![]).unwrap();
    for _ in 0..4 {
        w.step();
    }
    assert_eq!(w.players[&id].conditions(w.now) & hexed, hexed);
    let away = Pos { x: 24.5, y: 24.5 };
    w.players.get_mut(&id).unwrap().pos = away;
    for _ in 0..40 {
        w.step();
    }
    assert_eq!(
        w.players[&id].conditions(w.now) & hexed,
        hexed,
        "hex wore off outside the blue vat"
    );
    w.spawn_entity(DEHEXXER, away, vec![]).unwrap();
    for _ in 0..4 {
        w.step();
    }
    assert_eq!(w.players[&id].conditions(w.now) & hexed, 0);
}

#[test]
fn mad_lab_blue_vat_clears_client_predicted_enforcer_stun() {
    use crate::dungeon::lab::{DEHEXXER, GOOD_VAT};

    let (mut w, id) = fixture(GOOD_VAT, false);
    w.name = "Mad Lab".into();
    let p = w.players.get_mut(&id).unwrap();
    let (packets, mut output) = mpsc::channel(64);
    p.tx = Some(Output {
        packets,
        lost: watch::channel(None).0,
    });
    let pos = p.pos;
    w.spawn_entity(DEHEXXER, pos, vec![]).unwrap();
    let mut client_conditions = -1;
    let mut receive = |client_conditions: &mut i32| {
        while let Ok(packet) = output.try_recv() {
            if packet.id != wire::NEW_TICK {
                continue;
            }
            let mut r = wire::Reader::new(&packet.body);
            r.take(8).unwrap();
            for _ in 0..r.i16().unwrap() {
                let entity = r.i32().unwrap();
                r.take(8).unwrap();
                for _ in 0..r.i16().unwrap() {
                    let stat = r.u8().unwrap();
                    if matches!(stat, 31 | 62) {
                        r.utf().unwrap();
                    } else {
                        let value = r.i32().unwrap();
                        if entity == id && stat == 29 {
                            *client_conditions = value;
                        }
                    }
                }
            }
            r.done().unwrap();
        }
    };
    for _ in 0..4 {
        w.step();
    }
    receive(&mut client_conditions);
    assert_eq!(client_conditions, 0);
    let b = shot(&w, 999, 0x0982, 0);
    assert_eq!(b.spec.effects, [(condition::STUNNED, 1000)]);
    assert!(native_hits::expect_shoot_ack(
        w.players.get_mut(&id).unwrap(),
        vec![b.clone()],
        &w.clock
    ));
    w.acknowledge_shoot(id, 1000).unwrap();
    w.native_player_hit(id, b.owner, b.id).unwrap();
    let stunned = bit(condition::STUNNED);
    assert_eq!(w.players[&id].conditions(w.now) & stunned, stunned);
    // The 123.5.1 client ORs projectile effects on contact, independently of NEW_TICK.
    client_conditions |= stunned;
    for _ in 0..2 {
        w.step();
    }
    assert!(!w.players[&id].statuses.contains_key(&condition::STUNNED));
    receive(&mut client_conditions);
    let first_tick_conditions = client_conditions;
    for _ in 0..20 {
        w.step();
        receive(&mut client_conditions);
    }
    assert_eq!(client_conditions & stunned, 0, "native stun never cleared");
    assert_eq!(
        first_tick_conditions & stunned,
        0,
        "blue vat clear was delayed"
    );
}

#[test]
fn ruthven_leech_requires_actual_damage_an_ack_and_a_living_owner() {
    for (flags, living, ack) in [
        (0, true, 1000),
        (bit(condition::INVULNERABLE), true, 1000),
        (0, false, 1000),
        (0, true, -1),
    ] {
        let (mut w, player) = fixture(0x18, false);
        w.now = 1000;
        let kind = crate::dungeon::manor::BOSS;
        let boss = w
            .spawn_entity(kind, w.players[&player].pos, vec![])
            .unwrap();
        w.entities.get_mut(&boss).unwrap().hp = 14000;
        let p = w.players.get_mut(&player).unwrap();
        p.character.base[3] = 25;
        p.lab_conditions = flags;
        let b = shot(&w, boss, kind, 0);
        assert!(native_hits::expect_shoot_ack(
            w.players.get_mut(&player).unwrap(),
            vec![b.clone()],
            &w.clock
        ));
        w.native_player_hit(player, boss, b.id).unwrap();
        assert_eq!(w.players[&player].character.hp, 200);
        assert_eq!(w.entities[&boss].hp, 14000);
        w.acknowledge_shoot(player, ack).unwrap();
        if !living {
            w.remove_entity(boss);
        }
        w.native_player_hit(player, boss, b.id).unwrap();
        let hp = w.players[&player].character.hp;
        assert_eq!(hp, if flags == 0 && ack >= 0 { 125 } else { 200 });
        // The period guide specifies damage received, not announced projectile damage: https://web.archive.org/web/20120509113243id_/http://forums.wildshadow.com/wiki/realm-mad-god/lord-ruthven
        if living {
            assert_eq!(w.entities[&boss].hp, 14000 + 200 - hp);
        }
        w.native_player_hit(player, boss, b.id).unwrap();
        assert_eq!(w.players[&player].character.hp, hp);
        if living {
            assert_eq!(w.entities[&boss].hp, 14000 + 200 - hp);
        }
    }
}

#[test]
fn sprite_quiet_hit_drains_mp_without_damage_and_cannot_replay() {
    let (mut w, id) = fixture(0x18, false);
    w.now = 1000;
    let b = shot(&w, 999, 0x652, 1);
    assert_eq!(b.damage, 0);
    assert_eq!(b.spec.effects, [(condition::QUIET, 10000)]);
    assert!(native_hits::expect_shoot_ack(
        w.players.get_mut(&id).unwrap(),
        vec![b.clone()],
        &w.clock
    ));
    w.acknowledge_shoot(id, 1000).unwrap();
    w.native_player_hit(id, b.owner, b.id).unwrap();
    let p = &w.players[&id];
    assert_eq!((p.character.hp, p.character.mp), (200, 0));
    assert_eq!(p.statuses[&condition::QUIET], (1000, 11000));
    w.now = 1050;
    w.native_player_hit(id, b.owner, b.id).unwrap();
    assert_eq!(w.players[&id].statuses[&condition::QUIET], (1000, 11000));
    w.now = 11000;
    assert_eq!(w.players[&id].conditions(w.now) & bit(condition::QUIET), 0);
}

#[test]
fn beholder_zero_damage_star_blinds_once_for_five_seconds() {
    let (mut w, id) = fixture(0x18, false);
    w.now = 1000;
    let b = shot(&w, 999, 0x656, 1);
    assert_eq!((b.damage, &b.spec.effects), (0, &vec![(8, 5000)]));
    assert!(native_hits::expect_shoot_ack(
        w.players.get_mut(&id).unwrap(),
        vec![b.clone()],
        &w.clock
    ));
    w.native_player_hit(id, b.owner, b.id).unwrap();
    assert!(w.players[&id].statuses.is_empty());
    w.acknowledge_shoot(id, 1000).unwrap();
    w.native_player_hit(id, b.owner, b.id).unwrap();
    assert_eq!(w.players[&id].character.hp, 200);
    assert_eq!(w.players[&id].statuses[&8], (1000, 6000));
    w.now = 2000;
    w.native_player_hit(id, b.owner, b.id).unwrap();
    assert_eq!(w.players[&id].statuses[&8], (1000, 6000));
    assert_ne!(w.players[&id].conditions(5999) & bit(8), 0);
    assert_eq!(w.players[&id].conditions(6000) & bit(8), 0);
}

#[test]
fn area_damage_has_strict_radius_defense_floor_and_protection() {
    for (flags, amount, expected) in [
        (0, 101, 76),
        (0, 7, 1),
        (bit(condition::ARMORED), 101, 51),
        (bit(condition::ARMOR_BROKEN), 101, 101),
        (bit(condition::INVULNERABLE), 101, 0),
        (bit(condition::INVINCIBLE), 101, 0),
        (bit(condition::STASIS), 101, 0),
    ] {
        let (mut w, id) = fixture(0x18, false);
        let center = Pos { x: 5.5, y: 8.5 };
        for (distance, paused, inside) in [
            (2.999, false, true),
            (3., false, false),
            (3.001, false, false),
            (2.999, true, false),
        ] {
            let p = w.players.get_mut(&id).unwrap();
            p.pos = Pos {
                x: center.x + distance,
                y: center.y,
            };
            p.character.hp = 200;
            p.character.base[3] = 25;
            p.lab_conditions = flags;
            p.paused = paused;
            w.area_damage(0x936, center, 3., amount).unwrap();
            assert_eq!(
                w.players[&id].character.hp,
                200 - if inside { expected } else { 0 }
            );
        }
    }
    for (raw, expected) in [(1, 0), (6, 0), (7, 1), (99, 14), (101, 15)] {
        assert_eq!(condition::damage(raw, 1000, 0, false), expected);
        assert_eq!(condition::damage(raw, 1000, 0, true), raw);
    }
}

#[test]
fn selected_trajectory_modes_preserve_parity_rotation_and_return() {
    let (w, _) = fixture(0x18, false);
    let near = |actual: (f32, f32), expected: (f32, f32)| {
        assert!(
            (actual.0 - expected.0).abs() < 0.0001 && (actual.1 - expected.1).abs() < 0.0001,
            "{actual:?} != {expected:?}"
        );
    };
    let wave = &w.content.get(0xd5b).unwrap().projectiles[&0];
    for id in [0, 1] {
        let angle = std::f32::consts::PI / 64. * if id == 0 { -1. } else { 1. };
        near(
            wave.offset(id, 0., 250.),
            (2.5 * angle.cos(), 2.5 * angle.sin()),
        );
    }
    let parametric = &w.content.get(0x1740).unwrap().projectiles[&15];
    for id in 0..4 {
        near(
            parametric.offset(id, 0., 250.),
            (
                if id % 2 == 0 {
                    -0.5_f32.sqrt()
                } else {
                    0.5_f32.sqrt()
                },
                if id < 2 { 1. } else { -1. },
            ),
        );
    }
    let returning = &w.content.get(0x944).unwrap().projectiles[&0];
    for (time, distance) in [
        (0., 0.),
        (1000., 7.),
        (2000., 14.),
        (3000., 7.),
        (4000., 0.),
    ] {
        near(
            returning.offset(0, std::f32::consts::FRAC_PI_2, time),
            (0., distance),
        );
    }
    let staff = &w.content.get(0xa97).unwrap().projectiles[&0];
    for id in [0, 1] {
        near(
            staff.offset(id, 0., staff.lifetime / 8.),
            (
                staff.lifetime / 8. * staff.speed / 10000.,
                if id == 0 { 0.5 } else { -0.5 },
            ),
        );
    }
}

#[test]
fn selected_bows_keep_individual_projectiles_and_enemy_only_piercing() {
    for (kind, min, max, speed, lifetime, count, rate) in [
        (0xa1a, 10, 40, 160., 440., 1, 1.),
        (0xa75, 15, 45, 160., 440., 1, 1.),
        (0xa1b, 20, 50, 200., 375., 1, 1.),
        (0xa76, 25, 55, 160., 440., 1, 1.),
        (0xa77, 35, 65, 160., 440., 1, 1.),
        (0xa1c, 45, 65, 160., 440., 1, 1.),
        (0xa1d, 30, 50, 160., 440., 2, 1.),
        (0xa3a, 50, 70, 150., 500., 1, 1.),
        (0xa1e, 40, 60, 160., 440., 3, 1.),
        (0xa8b, 40, 65, 160., 440., 3, 1.),
        (0xa8c, 45, 65, 160., 440., 3, 1.),
        (0xa8d, 45, 70, 160., 440., 3, 1.),
        (0xb02, 50, 70, 160., 440., 3, 1.),
        (0xb03, 50, 75, 160., 440., 3, 1.),
        (0xb04, 55, 75, 160., 440., 3, 1.),
        (0xc02, 400, 500, 140., 503., 1, 0.33),
        (0xc10, 60, 80, 185., 420., 2, 1.25),
        (0xc1b, 50, 70, 180., 400., 1, 2.5),
    ] {
        for cover in [false, true] {
            let (mut w, id) = fixture(0x18, false);
            let item = w.content.get(kind).unwrap();
            let spec = &item.projectiles[&0];
            assert_eq!(
                (spec.min, spec.max, spec.speed, spec.lifetime),
                (min, max, speed, lifetime)
            );
            assert_eq!((item.shots, item.rate, item.arc), (count, rate, 11.25));
            assert!(item.bonuses.is_empty());
            assert!(spec.multi_hit && !spec.armor_piercing && !spec.passes_cover);
            let targets =
                [10.5, 13.5].map(|x| w.spawn_entity(0x206, Pos { x, y: 8.5 }, vec![]).unwrap());
            for target in targets {
                w.entities.get_mut(&target).unwrap().hp = 2000;
            }
            if cover {
                w.spawn_entity(0x100, Pos { x: 9.5, y: 8.5 }, vec![])
                    .unwrap();
            }
            let p = w.players.get_mut(&id).unwrap();
            p.character.shots = 1;
            p.character.lifetime.shots = 1;
            let mut b = shot(&w, id, kind, 0);
            b.friendly = true;
            b.damage = min;
            w.bullets.push(b);
            for _ in 0..12 {
                w.step();
            }
            for target in targets {
                assert_eq!(
                    w.entities[&target].hp,
                    2000 - if cover { 0 } else { min },
                    "{kind:#x}"
                );
            }
            assert!(w.bullets.iter().all(|b| !b.friendly));
        }
    }
}

#[test]
fn selected_swords_keep_damage_spread_cadence_and_first_target_collision() {
    for kind in [0xa00, 0xb0b, 0xa03, 0xc01, 0xc05, 0xaf4, 0xaf5, 0xb40] {
        let (mut w, id) = fixture(0x18, false);
        w.now = 1000;
        let targets = [9.5, 10.5].map(|x| {
            let target = w.spawn_entity(0x206, Pos { x, y: 8.5 }, vec![]).unwrap();
            w.entities.get_mut(&target).unwrap().hp = 10000;
            target
        });
        let p = w.players.get_mut(&id).unwrap();
        p.character.class = 0x31e;
        p.character.items[0] = kind as i32;
        p.character.base = [770, 252, 50, 40, 50, 50, 75, 50];
        let item = w.content.get(kind).unwrap().clone();
        let count = if kind == 0xc01 { 2 } else { 1 };
        assert_eq!(item.shots, count);
        assert_eq!(item.arc, if count == 2 { 40. } else { 11.25 });
        assert_eq!(item.rate, if kind == 0xc05 { 0.6 } else { 1. });
        let start = Pos { x: 8.8, y: 8.5 };
        for bullet in 0..count as u8 {
            let angle = if count == 2 {
                (f32::from(bullet) * 40. - 20.).to_radians()
            } else {
                0.
            };
            w.shoot(id, 1000, bullet + 1, kind, start, angle).unwrap();
        }
        let damage: i32 = w.bullets.iter().map(|b| b.damage).sum();
        for b in &w.bullets {
            assert!(
                (item.projectiles[&0].min * 3 / 2..=item.projectiles[&0].max * 3 / 2)
                    .contains(&b.damage)
            );
            assert!(!b.spec.multi_hit && !b.spec.passes_cover && !b.spec.armor_piercing);
            assert!(!b.spec.wavy && !b.spec.parametric && !b.spec.boomerang);
        }
        let admitted = w.players[&id].character.shots;
        let period = if kind == 0xc05 { 285 } else { 171 };
        let angle = -item.arc.to_radians() * (count - 1) as f32 / 2.;
        assert!(
            w.shoot(id, 1000 + period - 3, count as u8 + 1, kind, start, angle)
                .is_err()
        );
        assert_eq!(w.players[&id].character.shots, admitted);
        for _ in 0..16 {
            w.step();
        }
        assert_eq!(w.entities[&targets[0]].hp, 10000 - damage);
        assert_eq!(w.entities[&targets[1]].hp, 10000);
        assert_eq!(
            w.players[&id].character.lifetime.projectile_hits,
            count as u64
        );
        assert!(w.bullets.iter().all(|b| b.owner != id));
        w.shoot(id, 1000 + period, count as u8 + 1, kind, start, angle)
            .unwrap();
        assert_eq!(w.players[&id].character.shots, admitted + 1);
    }
}

#[test]
fn selected_staves_keep_individual_damage_cadence_waves_and_collision() {
    // The selected client derives every pellet from XML, not a generic staff profile: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Rotmg123.5.1/src/com/company/assembleegameclient/objects/Player.as#L909-L944
    for (kind, low, high) in [
        (0xa97, 10, 25),
        (0xa98, 10, 30),
        (0xa99, 15, 35),
        (0xa9a, 20, 40),
        (0xa9b, 25, 45),
        (0xa9c, 35, 55),
        (0xa9d, 40, 70),
        (0xa9e, 45, 85),
        (0xa9f, 50, 90),
        (0xaa0, 50, 95),
        (0xaa1, 55, 95),
        (0xaa2, 55, 100),
        (0xb08, 60, 100),
        (0xb09, 60, 105),
        (0xb0a, 65, 105),
        (0xc03, 80, 95),
        (0xc15, 60, 70),
        (0xc24, 80, 100),
    ] {
        let (mut w, id) = fixture(0x18, false);
        w.now = 1000;
        let p = w.players.get_mut(&id).unwrap();
        p.character.class = crate::content::WIZARD;
        p.character.items[0] = kind as i32;
        p.character.base = [600, 200, 50, 25, 30, 50, 40, 30];
        let item = w.content.get(kind).unwrap().clone();
        let (count, arc, rate, period, speed, life, amplitude, frequency) = match kind {
            0xc03 => (10, 36., 0.4, 428, 110., 364., 0.15, 2.),
            0xc15 => (2, 0., 1.1, 155, 180., 500., 0.5, 2.),
            0xc24 => (1, 0., 0.25, 685, 25., 3000., 1., 1.),
            _ => (2, 0., 1., 171, 180., 475., 0.5, 2.),
        };
        assert_eq!(
            (item.slot_type, item.shots, item.arc, item.rate),
            (17, count, arc, rate)
        );
        let spec = &item.projectiles[&0];
        assert_eq!((spec.min, spec.max), (low, high));
        assert_eq!(
            (spec.speed, spec.lifetime, spec.amplitude, spec.frequency),
            (speed, life, amplitude, frequency)
        );
        assert!(!spec.multi_hit && !spec.passes_cover && !spec.armor_piercing);
        assert!(!spec.wavy && !spec.parametric && !spec.boomerang && spec.effects.is_empty());
        for parity in [0, 1] {
            let offset = spec.offset(parity, 0., life / (4. * frequency));
            assert!((offset.0 - life / (4. * frequency) * speed / 10000.).abs() < 0.0001);
            assert!((offset.1 - if parity == 0 { amplitude } else { -amplitude }).abs() < 0.0001);
        }
        let start = Pos { x: 8.8, y: 8.5 };
        for bullet in 0..count as u8 {
            let angle = (f32::from(bullet) * arc - arc * (count - 1) as f32 / 2.).to_radians();
            w.shoot(id, 1000, bullet + 1, kind, start, angle).unwrap();
        }
        assert_eq!(w.bullets.len(), count as usize);
        assert!(
            w.bullets
                .iter()
                .all(|b| (low * 3 / 2..=high * 3 / 2).contains(&b.damage))
        );
        assert!(
            w.shoot(id, 1000 + period - 3, count as u8 + 1, kind, start, 0.)
                .is_err()
        );
        assert_eq!(w.players[&id].character.shots, count as u64);
        w.shoot(id, 1000 + period, count as u8 + 1, kind, start, 0.)
            .unwrap();
        assert_eq!(w.players[&id].character.shots, count as u64 + 1);
        for cover in [false, true] {
            let (mut w, id) = fixture(0x18, false);
            let targets =
                [9.3, 10.5].map(|x| w.spawn_entity(0x206, Pos { x, y: 8.5 }, vec![]).unwrap());
            if cover {
                w.spawn_entity(0x100, Pos { x: 8.5, y: 8.5 }, vec![])
                    .unwrap();
            }
            for target in targets {
                w.entities.get_mut(&target).unwrap().hp = 10000;
            }
            let hp = targets.map(|target| w.entities[&target].hp);
            let p = w.players.get_mut(&id).unwrap();
            p.character.shots = 1;
            p.character.lifetime.shots = 1;
            let mut b = shot(&w, id, kind, 0);
            b.id = 0;
            b.friendly = true;
            b.start = start;
            b.pos = start;
            w.bullets.push(b);
            for _ in 0..65 {
                w.step();
            }
            assert_eq!(
                w.entities[&targets[0]].hp,
                hp[0] - if cover { 0 } else { low }
            );
            assert_eq!(w.entities[&targets[1]].hp, hp[1]);
            assert!(w.bullets.is_empty());
        }
    }
}

#[test]
fn multihit_and_cover_flags_preserve_distinct_targets_and_once_only_hits() {
    for (multi_hit, cover, passes_cover, expected) in [
        (false, None, false, [true, false]),
        (true, None, false, [true, true]),
        (true, Some(0x100), false, [false, false]),
        (true, Some(0x100), true, [true, true]),
        (true, Some(0x170), true, [false, false]),
    ] {
        let (mut w, id) = fixture(0x18, false);
        let targets =
            [10.5, 13.5].map(|x| w.spawn_entity(0x206, Pos { x, y: 8.5 }, vec![]).unwrap());
        if let Some(kind) = cover {
            w.spawn_entity(kind, Pos { x: 9.5, y: 8.5 }, vec![])
                .unwrap();
        }
        for target in targets {
            w.entities.get_mut(&target).unwrap().hp = 2000;
        }
        let p = w.players.get_mut(&id).unwrap();
        p.character.shots = 1;
        p.character.lifetime.shots = 1;
        let hp = targets.map(|id| w.entities[&id].hp);
        let mut b = shot(&w, id, 0xb3f, 0);
        b.friendly = true;
        b.damage = 5;
        b.spec.multi_hit = multi_hit;
        b.spec.passes_cover = passes_cover;
        w.bullets.push(b);
        for _ in 0..12 {
            w.step();
        }
        for (i, target) in targets.into_iter().enumerate() {
            assert_eq!(
                w.entities[&target].hp,
                hp[i] - if expected[i] { 5 } else { 0 }
            );
        }
        assert_eq!(
            w.players[&id].character.lifetime.projectile_hits,
            expected.iter().filter(|hit| **hit).count() as u64
        );
    }
}

#[test]
fn daggers_keep_selected_piercing_cover_range_and_spirit_parity() {
    for kind in [0xa14, 0xa17, 0xc0a, 0xb21, 0xc22, 0xc29] {
        for cover in [false, true] {
            let (mut w, id) = fixture(0x18, false);
            let targets =
                [10.5, 11.5].map(|x| w.spawn_entity(0x206, Pos { x, y: 8.5 }, vec![]).unwrap());
            for target in targets {
                w.entities.get_mut(&target).unwrap().hp = 2000;
            }
            if cover {
                w.spawn_entity(0x100, Pos { x: 9.5, y: 8.5 }, vec![])
                    .unwrap();
            }
            let p = w.players.get_mut(&id).unwrap();
            p.character.shots = 1;
            p.character.lifetime.shots = 1;
            let mut b = shot(&w, id, kind, 0);
            b.friendly = true;
            assert_eq!(b.spec.multi_hit, kind == 0xc22);
            assert!(!b.spec.passes_cover && !b.spec.armor_piercing);
            if kind == 0xc29 {
                for bullet in [0, 1] {
                    let (x, y) = b.spec.offset(bullet, 0., 200.);
                    assert!((x - 2.6).abs() < 0.0001);
                    let expected = 0.2 * (std::f32::consts::PI * 0.2).sin();
                    assert!((y - if bullet == 0 { expected } else { -expected }).abs() < 0.0001);
                }
            }
            let damage = b.damage;
            w.bullets.push(b);
            for _ in 0..16 {
                w.step();
            }
            for (index, target) in targets.into_iter().enumerate() {
                let hit = !cover && (index == 0 || kind == 0xc22);
                assert_eq!(
                    w.entities[&target].hp,
                    2000 - if hit { damage } else { 0 },
                    "{kind:#x}, cover={cover}, target={index}"
                );
            }
            assert!(w.bullets.iter().all(|b| b.owner != id));
            assert_eq!(
                w.players[&id].character.lifetime.projectile_hits,
                if cover {
                    0
                } else if kind == 0xc22 {
                    targets.len() as u64
                } else {
                    1
                }
            );
        }
    }
}

#[test]
fn near_entities_preserves_padded_row_and_stack_order() {
    let (mut world, _) = fixture(0x18, false);
    for (x, y) in [(8.5, 9.5), (0.5, 0.5), (8.4, 8.4), (8.5, 8.5), (31.5, 31.5)] {
        world.spawn_entity(0x20e, Pos { x, y }, vec![]).unwrap();
    }
    for ((ax, ay), (bx, by)) in [
        ((8.5_f32, 8.5_f32), (8.5_f32, 8.5_f32)),
        ((32., 32.), (-1., -1.)),
        ((32., 32.), (33., 33.)),
        ((33., 33.), (33., 33.)),
        ((-3., -2.), (-2., -2.)),
    ] {
        let mut expected = Vec::new();
        for y in (ay.min(by) as i32 - 1).max(0)..=(ay.max(by) as i32 + 1).min(world.map.height - 1)
        {
            for x in
                (ax.min(bx) as i32 - 1).max(0)..=(ax.max(bx) as i32 + 1).min(world.map.width - 1)
            {
                expected.extend_from_slice(world.cells.ids((y * world.map.width + x) as usize));
            }
        }
        let observed: Vec<_> = world
            .near_entities(Pos { x: ax, y: ay }, Pos { x: bx, y: by })
            .map(|e| e.id)
            .collect();
        assert_eq!(observed, expected);
    }
}

#[test]
fn visibility_timestamp_changes_only_when_a_shooter_reenters_view() {
    let (mut world, observer) = fixture(0x18, false);
    let shooter = world
        .spawn_entity(0x64a, Pos { x: 12.5, y: 8.5 }, vec![])
        .unwrap();
    world.now = 50;
    world.updates(observer, false).unwrap();
    assert_eq!(world.players[&observer].known_since[&shooter], 50);

    world.now = 100;
    world.updates(observer, false).unwrap();
    assert_eq!(world.players[&observer].known_since[&shooter], 50);

    world
        .position_entity(shooter, Pos { x: 29.5, y: 8.5 })
        .unwrap();
    world.updates(observer, false).unwrap();
    assert!(!world.players[&observer].known_since.contains_key(&shooter));

    world.now = 150;
    world
        .position_entity(shooter, Pos { x: 12.5, y: 8.5 })
        .unwrap();
    world.updates(observer, false).unwrap();
    assert_eq!(world.players[&observer].known_since[&shooter], 150);
}

#[test]
fn hostile_projectiles_keep_player_order_across_buckets_and_skip_new_deaths() {
    let (mut world, human) = fixture(0x18, false);
    let mut character = world.players[&human].character.clone();
    let mut add_bot = |character_id, x| {
        character.account = character_id;
        character.id = character_id;
        let id = world.enter(character.clone(), None).unwrap();
        let player = world.players.get_mut(&id).unwrap();
        player.pos = Pos { x, y: 8.5 };
        player.controller = Controller::Qa;
        id
    };
    let first = add_bot(2, 8.5);
    let second = add_bot(3, 7.5);
    assert!(human < first && first < second);
    world.players.get_mut(&human).unwrap().pos = Pos { x: 8., y: 8.5 };

    let mut lethal = shot(&world, 999, 0x64a, 0);
    lethal.start = Pos { x: 8., y: 8.5 };
    lethal.pos = lethal.start;
    lethal.spec.speed = 0.;
    lethal.damage = 250;
    let mut following = lethal.clone();
    following.id = 0;
    following.damage = 40;
    world.bullets = vec![lethal, following];
    world.step();

    assert_eq!(world.players[&human].character.hp, 200);
    assert_eq!(world.players[&human].overlaps.len(), 2);
    assert!(world.players[&first].death_pending);
    assert_eq!(world.players[&second].character.hp, 160);
    assert!(world.bullets.is_empty());
}

#[test]
fn night_elf_selected_multihit_crosses_players_and_native_reports_commit_once() {
    for (kind, damage, multi) in [
        (0x64a, 36, false),
        (0x64b, 40, false),
        (0x64c, 40, true),
        (0x64d, 52, true),
        (0x64f, 60, false),
        (0x650, 30, false),
    ] {
        let (mut w, first) = fixture(0x18, false);
        let mut character = w.players[&first].character.clone();
        character.account = 2;
        character.id = 2;
        let second = w.enter(character, None).unwrap();
        for (id, x) in [(first, 10.), (second, 12.)] {
            let p = w.players.get_mut(&id).unwrap();
            p.pos = Pos { x, y: 8.5 };
            p.controller = Controller::Qa;
            p.lab_conditions = bit(condition::SICK);
        }
        let b = shot(&w, 999, kind, 0);
        assert_eq!(
            (b.damage, b.spec.multi_hit, b.spec.effects.is_empty()),
            (damage, multi, true)
        );
        w.bullets.push(b.clone());
        for _ in 0..30 {
            w.step();
        }
        assert_eq!(w.players[&first].character.hp, 200 - damage);
        assert_eq!(
            w.players[&second].character.hp,
            200 - if multi { damage } else { 0 }
        );
        for id in [first, second] {
            let p = w.players.get_mut(&id).unwrap();
            p.controller = Controller::Human;
            p.character.hp = 200;
            assert!(native_hits::expect_shoot_ack(p, vec![b.clone()], &w.clock));
            w.acknowledge_shoot(id, 1500).unwrap();
            w.native_player_hit(id, b.owner, b.id).unwrap();
            w.native_player_hit(id, b.owner, b.id).unwrap();
            assert_eq!(w.players[&id].character.hp, 200 - damage);
        }
    }
}

#[test]
fn weak_weapon_rounding_overrides_attack_and_damaging_but_not_ability_shoot() {
    for attack in [0, 15, 75] {
        for weak in [false, true] {
            for damaging in [false, true] {
                let (mut w, id) = fixture(0x18, false);
                w.now = 1000;
                let p = w.players.get_mut(&id).unwrap();
                p.character.class = 0x307;
                p.character.base = [700, 100, attack, 25, 50, 50, 40, 50];
                p.character.items[0] = 0xa1a;
                p.character.items[1] = 0xa61;
                p.seed = 1;
                p.lab_conditions = if weak { bit(condition::WEAK) } else { 0 }
                    | if damaging {
                        bit(condition::DAMAGING)
                    } else {
                        0
                    };
                // Selected client _6D_/_G_Y_ short-circuit Weak and truncate the multiplied draw; ability Shoot passes false: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Rotmg123.5.1/src/com/company/assembleegameclient/objects/Player.as
                let multiplier = if weak {
                    0.5
                } else {
                    (0.5 + f64::from(attack) * 0.02) * if damaging { 1.5 } else { 1. }
                };
                let start = Pos { x: 8.8, y: 8.5 };
                w.shoot(id, 1000, 1, 0xa1a, start, 0.).unwrap();
                assert_eq!(w.bullets.last().unwrap().damage, (17. * multiplier) as i32);
                w.native_use_item(
                    id,
                    1000,
                    Slot {
                        object: id,
                        slot: 1,
                        kind: 0xa61,
                    },
                    Pos { x: 10.5, y: 8.5 },
                )
                .unwrap();
                w.shoot(id, 1000, 2, 0xa61, start, 0.).unwrap();
                assert_eq!(w.bullets.last().unwrap().damage, 109);
                assert_eq!(w.players[&id].character.mp, 50);
            }
        }
    }
}

#[test]
fn weak_ack_reapplication_expiry_and_departure_remain_target_scoped() {
    let (mut w, id) = fixture(0x18, false);
    w.now = 1000;
    w.players.get_mut(&id).unwrap().lab_conditions = bit(condition::INVULNERABLE);
    let b = shot(&w, 999, 0x936, 1);
    assert_eq!(b.spec.effects, [(condition::WEAK, 5000)]);
    assert!(native_hits::expect_shoot_ack(
        w.players.get_mut(&id).unwrap(),
        vec![b.clone()],
        &w.clock
    ));
    w.native_player_hit(id, b.owner, b.id).unwrap();
    assert!(w.players[&id].statuses.is_empty());
    w.acknowledge_shoot(id, 1000).unwrap();
    w.native_player_hit(id, b.owner, b.id).unwrap();
    assert_eq!(w.players[&id].statuses[&condition::WEAK], (1000, 6000));
    assert_eq!(w.players[&id].character.hp, 200);
    w.now = 2000;
    w.native_player_hit(id, b.owner, b.id).unwrap();
    assert_eq!(w.players[&id].statuses[&condition::WEAK], (1000, 6000));
    w.apply_condition(id, condition::WEAK, 5000).unwrap();
    w.apply_condition(id, condition::WEAK, 100).unwrap();
    assert_eq!(w.players[&id].statuses[&condition::WEAK], (2000, 7000));
    w.now = 6999;
    assert_ne!(w.players[&id].conditions(w.now) & bit(condition::WEAK), 0);
    w.now = 7000;
    assert_eq!(w.players[&id].conditions(w.now) & bit(condition::WEAK), 0);
    w.apply_condition(id, condition::WEAK, 5000).unwrap();
    let character = w.leave(id).unwrap();
    let replacement = w.enter(character, None).unwrap();
    assert_eq!(
        w.players[&replacement].conditions(w.now) & bit(condition::WEAK),
        0
    );
}

#[test]
fn selected_rng_keeps_equal_bounds_and_half_open_damage_draws() {
    let (mut w, id) = fixture(0x18, false);
    let p = w.players.get_mut(&id).unwrap();
    p.seed = 1;
    assert_eq!(p.roll_between(10, 10), 10);
    assert_eq!(p.seed, 1);
    for (seed, damage) in [
        (16807, 17),
        (282475249, 19),
        (1622650073, 13),
        (984943658, 18),
    ] {
        assert_eq!(p.roll_between(10, 20), damage);
        assert_eq!(p.seed, seed);
    }
}

#[test]
fn reported_native_enemy_hits_land_once_within_projectile_reach() {
    let (mut w, id) = fixture(0x18, false);
    w.now = 1000;
    let [near, far, weak] = [(12.5, 8.5), (25.5, 8.5), (11.5, 6.5)]
        .map(|(x, y)| w.spawn_entity(0x206, Pos { x, y }, vec![]).unwrap());
    for (target, hp) in [(near, 2000), (far, 2000), (weak, 20)] {
        w.entities.get_mut(&target).unwrap().hp = hp;
    }
    w.updates(id, false).unwrap();
    let p = w.players.get_mut(&id).unwrap();
    p.character.shots = 2;
    p.character.lifetime.shots = 2;
    // Aimed away from every target: the server's own collision can never land these shots.
    let fire = |w: &mut World, bullet| {
        let mut b = shot(w, id, 0xa14, 0);
        b.friendly = true;
        b.id = bullet;
        b.angle = -std::f32::consts::FRAC_PI_2;
        b.damage = 30;
        b.client_shot_ms = Some(1000);
        w.client_bullets.push(b);
    };
    fire(&mut w, 1);
    w.native_enemy_hit(id, 1000, 1, far, false).unwrap();
    assert_eq!(
        w.entities[&far].hp, 2000,
        "hit beyond the projectile's reach"
    );
    w.native_enemy_hit(id, 1000, 1, near, false).unwrap();
    assert_eq!(w.entities[&near].hp, 1970, "reported hit was not applied");
    w.native_enemy_hit(id, 1000, 1, near, false).unwrap();
    assert_eq!(w.entities[&near].hp, 1970, "one bullet hit twice");
    fire(&mut w, 2);
    w.native_enemy_hit(id, 1000, 2, weak, true).unwrap();
    for _ in 0..12 {
        w.step();
    }
    crate::world::xml::tests::drain_events(&mut w).unwrap();
    assert!(
        !w.entities.contains_key(&weak),
        "predicted kill did not land"
    );
    assert!(w.players[&id].predicted_deaths.is_empty());
    assert_eq!(w.entities[&near].hp, 1970);
    assert_eq!(w.players[&id].character.lifetime.projectile_hits, 2);
}

#[test]
fn hp_less_tutorial_guns_take_counted_hits_and_never_die() {
    let (mut w, id) = fixture(0x18, false);
    w.now = 1000;
    let gun = w
        .spawn_entity(0x0802, Pos { x: 11.5, y: 6.5 }, vec![])
        .unwrap();
    w.updates(id, false).unwrap();
    // No HP stats: the client keeps its 200 HP default instead of predicting a kill at 0 HP.
    let stats = w.stats(gun, id).unwrap();
    assert_eq!(i16::from_be_bytes([stats[12], stats[13]]), 2);
    let p = w.players.get_mut(&id).unwrap();
    p.character.shots = 1;
    p.character.lifetime.shots = 1;
    let mut b = shot(&w, id, 0xa14, 0);
    b.friendly = true;
    b.id = 1;
    b.client_shot_ms = Some(1000);
    w.client_bullets.push(b);
    w.native_enemy_hit(id, 1000, 1, gun, false).unwrap();
    w.step();
    assert!(w.entities.contains_key(&gun), "Tutorial Gun was destroyed");
    // June 2012 footage: piercing shots into the guns gave a new Archer 400% accuracy.
    assert_eq!(w.players[&id].character.lifetime.projectile_hits, 1);
}

#[test]
fn native_sword_hit_survives_a_competing_overlap_and_late_delivery() {
    let (mut w, id) = fixture(0x18, false);
    w.now = 1000;
    let origin = Pos { x: 8.8, y: 8.5 };
    let overlap = w
        .spawn_entity(0x206, Pos { x: 9.2, y: 8.5 }, vec![])
        .unwrap();
    let target = w
        .spawn_entity(0x206, Pos { x: 9.2, y: 9.2 }, vec![])
        .unwrap();
    w.entities.get_mut(&overlap).unwrap().hp = 1000;
    let p = w.players.get_mut(&id).unwrap();
    p.character.class = 0x31f;
    p.character.items[0] = 0xa02;
    p.character.base = [200, 100, 41, 5, 38, 37, 21, 42];
    w.updates(id, false).unwrap();
    let bullet = w.players[&id].next_bullet;
    w.native_shoot_received(
        id,
        (1000, w.attack_epoch + Duration::from_millis(1000)),
        bullet,
        0xa02,
        origin,
        0.,
    )
    .unwrap();
    for _ in 0..8 {
        w.step();
    }
    w.native_enemy_hit(id, 1351, bullet, overlap, false)
        .unwrap();
    w.native_enemy_hit(id, 1300, bullet, target, true).unwrap();
    w.native_enemy_hit(id, 1300, bullet, overlap, false)
        .unwrap();
    w.step();
    crate::world::xml::tests::drain_events(&mut w).unwrap();
    assert!(
        !w.entities.contains_key(&target),
        "client-selected target reappeared"
    );
    assert_eq!(
        w.entities[&overlap].hp, 1000,
        "server overlap or invalid report spent the native shot"
    );
    assert_eq!(w.players[&id].character.lifetime.projectile_hits, 1);
}

#[test]
fn selected_boss_projectiles_preserve_return_reach_and_parametric_motion() {
    let content = crate::world::test_content();
    let near = |actual: (f32, f32), expected: (f32, f32)| {
        assert!(
            (actual.0 - expected.0).abs() < 0.0001 && (actual.1 - expected.1).abs() < 0.0001,
            "{actual:?} != {expected:?}"
        );
    };
    // Firing trigger ranges are not the client-defined outward reach of returning shots.
    for (kind, index, reach, turn_ms) in [
        (crate::dungeon::tomb::NUT, 1, 8., 2000.),
        (crate::dungeon::tomb::NUT, 2, 8., 2000.),
        (crate::dungeon::tomb::NUT, 3, 4., 2000.),
        (crate::dungeon::tomb::NUT, 4, 8., 2000.),
        (crate::dungeon::tomb::GEB, 1, 7.2, 1800.),
        (crate::dungeon::tomb::BES, 1, 15., 2500.),
    ] {
        let shot = &content.get(kind).unwrap().projectiles[&index];
        assert!(shot.boomerang && shot.multi_hit && !shot.passes_cover);
        assert_eq!(shot.lifetime, 2. * turn_ms);
        for (time, distance) in [
            (0., 0.),
            (turn_ms / 2., reach / 2.),
            (turn_ms, reach),
            (turn_ms * 1.5, reach / 2.),
            (turn_ms * 2., 0.),
        ] {
            near(shot.offset(0, 0., time), (distance, 0.));
            near(
                shot.offset(1, std::f32::consts::FRAC_PI_2, time),
                (0., distance),
            );
        }
    }
    let fireball = &content.get(crate::dungeon::tomb::GEB).unwrap().projectiles[&4];
    assert!(fireball.parametric && !fireball.multi_hit);
    for id in 0..4 {
        let x = 3. * 0.5_f32.sqrt() * if id % 2 == 0 { -1. } else { 1. };
        let y = if id < 2 { 3. } else { -3. };
        near(fireball.offset(id, 0., 250.), (x, y));
        near(
            fireball.offset(id, std::f32::consts::FRAC_PI_2, 250.),
            (-y, x),
        );
        near(fireball.offset(id, 0., 2000.), (0., 0.));
    }
}

#[test]
fn quest_boss_volleys_reach_only_players_within_their_reach() {
    let size = 128;
    let map = Map {
        elevation: Some(vec![200; size * size].into()),
        width: size as i32,
        height: size as i32,
        cells: vec![
            crate::content::Cell {
                ground: 0x18,
                object: None,
                config: String::new(),
                terrain: 0,
                region: 0,
            };
            size * size
        ],
        spawns: vec![(8.5, 8.5)],
    };
    let mut w =
        World::in_domain(Arc::new(test_content()), Arc::new(map), WorldDomain::Realm).unwrap();
    w.clock.set_paused(true);
    let shrine = w
        .spawn_entity(0xd56, Pos { x: 20.5, y: 64.5 }, vec![])
        .unwrap();
    let reach = w.content.get(0xd56).unwrap().projectiles[&0].reach();
    let mut inboxes = Vec::new();
    for (account, distance) in [(11, 10.), (12, PLAYER_VIEW_RADIUS + reach - 0.5), (13, 60.)] {
        let id = movement_tests::test_player(&mut w);
        let (packets, rx) = tokio::sync::mpsc::channel(4096);
        let (lost, _) = tokio::sync::watch::channel(None);
        let p = w.players.get_mut(&id).unwrap();
        p.character.account = account;
        p.tx = Some(Output { packets, lost });
        p.pos = Pos {
            x: 20.5 + distance,
            y: 64.5,
        };
        p.lab_conditions = bit(condition::INVULNERABLE);
        inboxes.push((id, rx));
    }
    for _ in 0..20 {
        w.step();
        for &(id, _) in &inboxes {
            assert!(w.players[&id].known.contains(&shrine));
            while !w.players[&id].shoot_acks.is_empty() {
                w.acknowledge_shoot(id, w.now as i32).unwrap();
            }
        }
    }
    let volleys: Vec<usize> = inboxes
        .iter_mut()
        .map(|(_, rx)| {
            std::iter::from_fn(|| rx.try_recv().ok())
                .filter(|p| p.id == 19 && p.body[1..5] == shrine.to_be_bytes())
                .count()
        })
        .collect();
    assert!(volleys[0] > 0);
    assert_eq!(volleys[1], volleys[0]);
    assert_eq!(volleys[2], 0);
}

#[test]
fn a_volley_storm_never_ends_a_bots_session() {
    let (mut w, id) = movement_tests::fixture(0x18, false);
    let shrine = w
        .spawn_entity(0xd56, Pos { x: 12.5, y: 8.5 }, vec![])
        .unwrap();
    w.updates(id, true).unwrap();
    for (controller, survives) in [(Controller::Human, false), (Controller::Autonomous, true)] {
        let (packets, mut output) = mpsc::channel(crate::bots::OUTPUT_CAPACITY);
        let (lost, _) = tokio::sync::watch::channel(None);
        let p = w.players.get_mut(&id).unwrap();
        p.controller = controller;
        p.tx = Some(Output { packets, lost });
        for _ in 0..=crate::bots::OUTPUT_CAPACITY {
            w.bullets.clear();
            let shots = (0..3).map(|i| (0, i as f32 / 10.)).collect();
            for packet in w.emit_enemy_shots(shrine, shots) {
                w.send_enemy_shot(shrine, packet);
            }
            w.players.get_mut(&id).unwrap().shoot_acks.clear();
        }
        let ended = w.player_view(-3, id, 0).unwrap().lifecycle.ended();
        assert_eq!(ended.is_none(), survives, "{ended:?}");
        send(&w.players[&id], wire::TEXT, vec![]);
        assert_eq!(
            output.try_recv().unwrap().id == wire::TEXT,
            survives,
            "a bot still hears chat"
        );
    }
}
