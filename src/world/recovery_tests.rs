use super::*;
use crate::condition::{BLEEDING, HEALING, QUIET, SICK};

fn fixture() -> (World, i32) {
    let content = Arc::new(crate::world::test_content());
    let map = Map {
        elevation: None,
        width: 16,
        height: 16,
        cells: vec![
            crate::content::Cell {
                ground: 0x18,
                object: None,
                config: String::new(),
                terrain: 0,
                region: 0,
            };
            256
        ],
        spawns: vec![(8.5, 8.5)],
    };
    let mut w = World::new(content, Arc::new(map)).unwrap();
    w.clock.set_paused(true);
    let mut ch = Character::fresh(w.content.get(0x30e).unwrap()).unwrap();
    ch.account = 1;
    ch.id = 1;
    ch.items.fill(-1);
    ch.base = [670, 385, 50, 0, 50, 50, 40, 60];
    ch.hp = 100;
    ch.mp = 100;
    let id = w.enter(ch, None).unwrap();
    (w, id)
}

#[test]
fn live_actions_unlock_only_for_idle_and_healthy_progress_reservations() {
    let (mut w, id) = fixture();
    assert!(w.players[&id].live_actions_unlocked());
    w.players
        .get_mut(&id)
        .unwrap()
        .queue_experience(10, None, false)
        .unwrap();
    let (_, snapshot) = w.pending_progress_where(|_, _| true).pop().unwrap();
    assert!(w.players[&id].save_in_flight());
    assert!(w.players[&id].live_actions_unlocked());
    w.finish_progress(id, snapshot).unwrap();

    let slot = Slot {
        object: id,
        slot: 4,
        kind: 0xa22,
    };
    w.players.get_mut(&id).unwrap().character.items[4] = slot.kind;
    let plan = w.drop_item(id, slot).unwrap();
    assert!(!w.players[&id].live_actions_unlocked());
    let revision = plan.revision;
    w.finish_inventory(plan, Ok(revision + 1)).unwrap();

    w.players
        .get_mut(&id)
        .unwrap()
        .queue_experience(10, None, false)
        .unwrap();
    assert_eq!(w.pending_progress_where(|_, _| true).len(), 1);
    w.poison(id, "injected progress failure".into()).unwrap();
    assert!(!w.players[&id].live_actions_unlocked());
}

fn steps(w: &mut World, count: usize) {
    for _ in 0..count {
        w.step();
    }
}

#[test]
fn potion_publication_is_silent_atomic_and_reports_only_actual_restoration() {
    for (index, kind) in [
        0xae9, 0xaea, 0xa1f, 0xa20, 0xa21, 0xa4c, 0xa34, 0xa35, 0xa22, 0xa23,
    ]
    .into_iter()
    .enumerate()
    {
        for succeeds in [false, true] {
            let (mut w, id) = fixture();
            let caps = w.content.classes[&0x30e].caps;
            let p = w.players.get_mut(&id).unwrap();
            p.character.base = caps;
            if index < 8 {
                p.character.base[index] -= if index < 2 { 2 } else { 1 };
            }
            p.character.hp = caps[0] - 7;
            p.character.mp = caps[1] - 9;
            p.character.items[4] = kind;
            p.known.insert(id);
            let before = p.character.clone();
            let (packets, mut inbox) = mpsc::channel(64);
            let (lost, _) = watch::channel(None);
            p.tx = Some(Output { packets, lost });
            let slot = Slot {
                object: id,
                slot: 4,
                kind,
            };
            let plan = w.use_item(id, slot, Pos { x: 0., y: 0. }).unwrap().unwrap();
            assert!(inbox.try_recv().is_err());
            assert_eq!(w.players[&id].character, before);
            assert!(w.use_item(id, slot, Pos { x: 0., y: 0. }).is_err());
            let result = if succeeds {
                Ok(before.revision + 1)
            } else {
                Err(anyhow::anyhow!("injected potion commit failure"))
            };
            assert_eq!(w.finish_inventory(plan, result).is_ok(), succeeds);
            let after = &w.players[&id].character;
            let packets: Vec<_> = std::iter::from_fn(|| inbox.try_recv().ok()).collect();
            assert!(!packets.iter().any(|p| p.id == wire::TEXT));
            if !succeeds {
                assert_eq!(after, &before);
                assert!(
                    !packets
                        .iter()
                        .any(|p| matches!(p.id, wire::NOTIFICATION | wire::SHOW_EFFECT | 4))
                );
                continue;
            }
            assert_eq!((after.items[4], after.revision), (-1, before.revision + 1));
            assert_eq!(after.base, caps);
            let notifications: Vec<_> = packets
                .iter()
                .filter(|p| p.id == wire::NOTIFICATION)
                .collect();
            if index < 8 {
                assert!(notifications.is_empty());
                w.players.get_mut(&id).unwrap().character.items[4] = kind;
                assert!(
                    w.use_item(id, slot, Pos { x: 0., y: 0. })
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("class cap")
                );
                assert!(inbox.try_recv().is_err());
                assert_eq!(w.players[&id].character.revision, before.revision + 1);
                assert_eq!(w.players[&id].character.items[4], kind);
            } else {
                // Kithio clips notifications to actual gain: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/player/Player.UseItem.cs#L105-L151
                let mut r = wire::Reader::new(&notifications[0].body);
                assert_eq!(notifications.len(), 1);
                assert_eq!(r.i32().unwrap(), id);
                assert_eq!(r.utf().unwrap(), if index == 8 { "+7" } else { "+9" });
                assert_eq!(
                    if index == 8 { after.hp } else { after.mp },
                    caps[index - 8]
                );
            }
        }
    }
}

#[test]
fn fountain_cadence_recipients_range_sickness_and_caps() {
    let (mut w, near) = fixture();
    w.players.get_mut(&near).unwrap().pos = Pos { x: 8.5, y: 8.5 };
    w.spawn_entity(0x1c7, Pos { x: 8.5, y: 8.5 }, vec![])
        .unwrap();
    let mut ids = vec![near];
    for account in 2..=5 {
        let mut ch = w.players[&near].character.clone();
        ch.account = account;
        ch.id = account;
        let id = w.enter(ch, None).unwrap();
        w.players.get_mut(&id).unwrap().pos = Pos { x: 8.5, y: 8.5 };
        ids.push(id);
    }
    let [_, ally, boundary, sick, pending] = ids[..] else {
        unreachable!()
    };
    w.players.get_mut(&near).unwrap().character.hp = 670;
    w.players.get_mut(&ally).unwrap().character.hp = 669;
    w.players.get_mut(&boundary).unwrap().pos.x += 5.;
    w.apply_condition(sick, SICK, 10000).unwrap();
    w.players.get_mut(&pending).unwrap().pending = true;
    w.xml_step().unwrap();
    let hp = |w: &World| {
        ids.iter()
            .map(|id| w.players[id].character.hp)
            .collect::<Vec<_>>()
    };
    // Recovered HealZap (behavior.cc:1995-2027) zaps only the closest damaged player, capped at its maximum.
    assert_eq!(hp(&w), [670, 670, 100, 100, 100]);
    assert!(ids.iter().all(|id| w.players[id].character.mp == 100));
    w.now = 999;
    w.xml_step().unwrap();
    assert_eq!(hp(&w), [670, 670, 100, 100, 100]);
    // The closest damaged player is now sick, so this zap heals nobody.
    w.now = 1000;
    w.xml_step().unwrap();
    assert_eq!(hp(&w), [670, 670, 100, 100, 100]);
    // Then the range-boundary player; the pending one is never a recipient.
    w.players.get_mut(&sick).unwrap().pos.x += 6.;
    w.now = 2000;
    w.xml_step().unwrap();
    assert_eq!(hp(&w), [670, 670, 200, 100, 100]);
}

#[test]
fn recovery_rates_and_condition_matrix() {
    // This guards reconstruction, not fidelity: https://github.com/trapped/rotmg_svr/blob/593e490803fe0ad168ead408cacd5287d778acfe/wServer/realm/StatsManager.cs#L87-L141 conflicts with Kithio's MP divisor.
    for (conditions, hp, mp) in [
        (vec![], 106, 104),
        (vec![SICK], 100, 104),
        (vec![QUIET], 106, 0),
        (vec![BLEEDING], 79, 104),
        (vec![HEALING], 135, 104),
        (vec![SICK, HEALING], 100, 104),
        (vec![BLEEDING, HEALING], 108, 104),
        (vec![SICK, BLEEDING, QUIET, HEALING], 79, 0),
    ] {
        let (mut w, id) = fixture();
        for condition in &conditions {
            w.apply_condition(id, *condition, 10000).unwrap();
        }
        steps(&mut w, 21);
        let p = &w.players[&id];
        assert_eq!((p.character.hp, p.character.mp), (hp, mp), "{conditions:?}");
    }
    let (mut w, id) = fixture();
    w.players.get_mut(&id).unwrap().character.base[6..].fill(0);
    steps(&mut w, 40);
    let p = &w.players[&id];
    assert_eq!((p.character.hp, p.character.mp), (102, 101));
    w.apply_condition(id, BLEEDING, 10000).unwrap();
    w.players.get_mut(&id).unwrap().character.hp = 2;
    steps(&mut w, 40);
    assert_eq!(w.players[&id].character.hp, 1);
    assert!(w.players[&id].character.alive);
}

#[test]
fn quiet_reapplication_preserves_longer_deadline_and_is_target_local() {
    let (mut w, id) = fixture();
    let mut ch = w.players[&id].character.clone();
    ch.id = 2;
    ch.account = 2;
    let peer = w.enter(ch, None).unwrap();
    w.players.get_mut(&id).unwrap().mp_fraction = 0.9;
    w.apply_condition(id, QUIET, 1000).unwrap();
    assert_eq!(w.players[&id].character.mp, 0);
    assert_eq!(w.players[&id].mp_fraction, 0.);
    assert_eq!(w.players[&peer].character.mp, 100);
    steps(&mut w, 4);
    w.apply_condition(id, QUIET, 100).unwrap();
    assert_eq!(w.players[&id].statuses[&QUIET], (200, 1000));
    w.apply_condition(id, QUIET, 2000).unwrap();
    assert_eq!(w.players[&id].statuses[&QUIET], (200, 2200));
    steps(&mut w, 39);
    assert_eq!(w.now, 2150);
    assert_ne!(
        w.players[&id].conditions(w.now) & crate::condition::bit(QUIET),
        0
    );
    assert_eq!(w.players[&id].character.mp, 0);
    steps(&mut w, 1);
    assert_eq!(
        w.players[&id].conditions(w.now) & crate::condition::bit(QUIET),
        0
    );
    assert!(w.players[&id].mp_fraction > 0.);
    steps(&mut w, 20);
    assert!(w.players[&id].character.mp > 0);
    assert!(w.players[&id].statuses.is_empty());
    assert!(w.players[&peer].statuses.is_empty());
}

#[test]
fn recovery_fraction_pause_block_and_cap_boundaries() {
    let (mut w, id) = fixture();
    let p = w.players.get_mut(&id).unwrap();
    p.hp_fraction = 0.75;
    p.mp_fraction = 0.75;
    p.paused = true;
    steps(&mut w, 20);
    let p = w.players.get_mut(&id).unwrap();
    assert_eq!((p.character.hp, p.character.mp), (100, 100));
    assert_eq!((p.hp_fraction, p.mp_fraction), (0.75, 0.75));
    p.paused = false;
    w.apply_condition(id, SICK, 100).unwrap();
    w.apply_condition(id, QUIET, 100).unwrap();
    steps(&mut w, 1);
    let p = &w.players[&id];
    assert_eq!((p.hp_fraction, p.mp_fraction), (0., 0.));
    steps(&mut w, 1);
    let p = &w.players[&id];
    assert_eq!((p.character.hp, p.character.mp), (100, 0));
    assert!(p.hp_fraction > 0. && p.mp_fraction > 0.);
    let p = w.players.get_mut(&id).unwrap();
    p.character.hp = 669;
    p.character.mp = 384;
    steps(&mut w, 40);
    let p = &w.players[&id];
    assert_eq!((p.character.hp, p.character.mp), (670, 385));
    assert_eq!((p.hp_fraction, p.mp_fraction), (0., 0.));
    let p = w.players.get_mut(&id).unwrap();
    p.character.hp = 100;
    p.character.mp = 100;
    w.prepare_stat_modifier(id, 6, 40, 1050).unwrap();
    steps(&mut w, 20);
    assert_eq!(w.players[&id].character.hp, 111);
    steps(&mut w, 20);
    assert_eq!(w.players[&id].character.hp, 117);
    assert_eq!(w.players[&id].character.base[6], 40);
}

#[tokio::test]
async fn recovery_persists_vitals_not_fractions_or_temporary_effects() {
    let (mut w, id) = fixture();
    let store = crate::store::Store::open(std::path::Path::new(":memory:"), &w.content).unwrap();
    let account = store.list("recovery-test".into()).await.unwrap();
    let mut ch = store
        .create(account.id, w.content.get(0x30e).unwrap())
        .await
        .unwrap();
    let p = w.players.get_mut(&id).unwrap();
    ch.base = p.character.base;
    ch.hp = 100;
    ch.mp = 100;
    p.character = ch;
    w.prepare_stat_modifier(id, 7, 40, 10000).unwrap();
    steps(&mut w, 19);
    let p = &w.players[&id];
    assert!(p.hp_fraction > 0. && p.mp_fraction > 0.);
    let saved = p.character.clone();
    store.progress(saved.clone()).await.unwrap();
    let loaded = store.load(account.id, saved.id).await.unwrap();
    assert_eq!((loaded.hp, loaded.mp), (saved.hp, saved.mp));
    assert_eq!(loaded.base, saved.base);
    w.players.remove(&id);
    let id = w.enter(loaded, None).unwrap();
    let p = &w.players[&id];
    assert_eq!((p.hp_fraction, p.mp_fraction), (0., 0.));
    assert_eq!(
        p.effective(&w.content, w.now).unwrap(),
        saved.effective(&w.content).unwrap()
    );
    assert_eq!(p.conditions(w.now), 0);
}

#[test]
fn dungeon_drinks_commit_once_and_gate_each_resource_independently() {
    for (item, heal, mana) in [
        (0x707, 150, 0),
        (0xc12, 100, 100),
        (0xa3f, 100, 0),
        (0xc1a, 0, 100),
    ]
    .into_iter()
    .chain((0xb34..=0xb3d).map(|item| {
        let amount = if item == 0xb34 { 230 } else { 150 };
        if item % 2 == 0 {
            (item, amount, 0)
        } else {
            (item, 0, amount)
        }
    })) {
        for (sick, quiet, full) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, false),
            (false, false, true),
        ] {
            let (mut w, id) = fixture();
            let p = w.players.get_mut(&id).unwrap();
            p.character.items[4] = item;
            if full {
                p.character.hp = 670;
                p.character.mp = 385;
            }
            if sick {
                w.apply_condition(id, SICK, 1000).unwrap();
            }
            if quiet {
                w.apply_condition(id, QUIET, 1000).unwrap();
            }
            let before = w.players[&id].character.clone();
            let slot = Slot {
                object: id,
                slot: 4,
                kind: item,
            };
            let plan = w.use_item(id, slot, w.players[&id].pos).unwrap().unwrap();
            let p = &w.players[&id];
            assert_eq!((p.character.hp, p.character.mp), (before.hp, before.mp));
            assert_eq!(p.character.items, before.items);
            assert!(w.use_item(id, slot, w.players[&id].pos).is_err());
            let replay = plan.clone();
            w.finish_inventory(plan, Ok(before.revision + 1)).unwrap();
            let p = &w.players[&id];
            let expected = (
                (before.hp + if sick { 0 } else { heal }).min(670),
                (before.mp + if quiet { 0 } else { mana }).min(385),
            );
            assert_eq!(
                (p.character.hp, p.character.mp),
                expected,
                "{item:#x} {sick}/{quiet}/{full}"
            );
            assert_eq!(p.character.items[4], -1);
            assert_eq!(p.character.revision, before.revision + 1);
            assert!(w.finish_inventory(replay, Ok(before.revision + 1)).is_err());
            assert_eq!(
                (w.players[&id].character.hp, w.players[&id].character.mp),
                expected
            );
        }
    }
}

#[test]
fn native_item_uses_queue_inventory_and_reserved_bag_potions_in_arrival_order() {
    let (mut w, id) = fixture();
    let pos = w.players[&id].pos;
    let revision = w.players[&id].character.revision;
    let bag = w.loot_bag(pos, Some(1), vec![0xa22, 0xa22]).unwrap();
    let ground = Slot {
        object: bag,
        slot: 0,
        kind: 0xa22,
    };
    let inventory = Slot {
        object: id,
        slot: 4,
        kind: 0xa23,
    };
    w.players.get_mut(&id).unwrap().character.items[4] = inventory.kind;

    let first = w.native_use_item(id, 1, ground, pos).unwrap().unwrap();
    assert!(w.entities[&bag].reserved);
    assert!(w.native_use_item(id, 2, inventory, pos).unwrap().is_none());
    assert!(
        w.native_use_item(id, 3, Slot { slot: 1, ..ground }, pos)
            .unwrap()
            .is_none()
    );
    assert!(w.next_queued_inventory_command(id).unwrap().is_none());
    assert_eq!(
        (w.players[&id].character.hp, w.players[&id].character.mp),
        (100, 100)
    );

    w.finish_inventory(first, Ok(revision + 1)).unwrap();
    assert_eq!(w.ready_inventory_players().collect::<Vec<_>>(), [(id, 1)]);
    let second = w.next_queued_inventory_command(id).unwrap().unwrap();
    assert_eq!(second.potion.unwrap().slot, inventory.slot);
    assert_eq!(second.revision, revision + 1);
    assert!(w.next_queued_inventory_command(id).unwrap().is_none());
    assert_eq!(w.entities[&bag].items[..2], [-1, 0xa22]);
    w.finish_inventory(second, Ok(revision + 2)).unwrap();
    assert_eq!(
        (w.players[&id].character.hp, w.players[&id].character.mp),
        (200, 200)
    );

    let third = w.next_queued_inventory_command(id).unwrap().unwrap();
    assert_eq!(third.loot_slot, Some((bag, 1)));
    assert_eq!(third.revision, revision + 2);
    w.finish_inventory(third, Ok(revision + 3)).unwrap();
    let p = &w.players[&id];
    assert_eq!(
        (p.character.hp, p.character.mp, p.character.revision),
        (300, 200, revision + 3)
    );
    assert_eq!(p.character.items[4], -1);
    assert_eq!(w.entities[&bag].items[..2], [-1, -1]);
    assert!(w.next_queued_inventory_command(id).unwrap().is_none());
}

#[test]
fn native_swap_waits_for_progress_and_picks_up_bag_item_once() {
    let (mut w, id) = fixture();
    let pos = w.players[&id].pos;
    let ring = 0xa2b;
    let bag = w.loot_bag(pos, Some(1), vec![ring]).unwrap();
    let swap = InventoryCommand::Swap {
        from: Slot {
            object: bag,
            slot: 0,
            kind: ring,
        },
        to: Slot {
            object: id,
            slot: 4,
            kind: -1,
        },
    };
    w.players.get_mut(&id).unwrap().character.lifetime.tiles += 1;
    let (_, snapshot) = w.pending_progress_where(|_, _| true).pop().unwrap();
    let revision = snapshot.revision;

    assert!(w.native_inventory_command(id, swap).unwrap().is_none());
    assert!(!w.entities[&bag].reserved);
    assert_eq!(w.entities[&bag].items[0], ring);
    assert_eq!(w.players[&id].character.items[4], -1);
    assert!(w.next_queued_inventory_command(id).unwrap().is_none());
    w.finish_progress(id, snapshot).unwrap();
    let pickup = w.next_queued_inventory_command(id).unwrap().unwrap();
    assert_eq!(pickup.revision, revision);
    w.finish_inventory(pickup, Ok(revision + 1)).unwrap();
    assert_eq!(w.players[&id].character.items[4], ring);
    assert_eq!(w.entities[&bag].items[0], -1);
    assert!(w.next_queued_inventory_command(id).unwrap().is_none());
}

#[test]
fn native_queued_swap_rejects_missing_or_emptied_bag_without_creating_items() {
    for vanished in [true, false] {
        let (mut w, id) = fixture();
        let pos = w.players[&id].pos;
        let ring = 0xa2b;
        let bag = w.loot_bag(pos, None, vec![ring]).unwrap();
        let from = Slot {
            object: bag,
            slot: 0,
            kind: ring,
        };
        let (packets, mut inbox) = mpsc::channel(64);
        let (lost, _) = watch::channel(None);
        let p = w.players.get_mut(&id).unwrap();
        p.tx = Some(Output { packets, lost });
        p.character.lifetime.tiles += 1;
        let (_, snapshot) = w.pending_progress_where(|_, _| true).pop().unwrap();
        let revision = snapshot.revision;
        assert!(
            w.native_inventory_command(
                id,
                InventoryCommand::Swap {
                    from,
                    to: Slot {
                        object: id,
                        slot: 4,
                        kind: -1
                    },
                }
            )
            .unwrap()
            .is_none()
        );
        assert!(inbox.try_recv().is_err());
        if vanished {
            w.remove_entity(bag);
        } else {
            let mut other = w.players[&id].character.clone();
            other.account = 2;
            other.id = 2;
            let taker = w.enter(other, None).unwrap();
            let pickup = w
                .swap(
                    taker,
                    from,
                    Slot {
                        object: taker,
                        slot: 4,
                        kind: -1,
                    },
                )
                .unwrap();
            w.finish_inventory(pickup, Ok(revision + 1)).unwrap();
            assert_eq!(w.players[&taker].character.items[4], ring);
            assert_eq!(w.entities[&bag].items[0], -1);
        }
        w.finish_progress(id, snapshot).unwrap();
        assert!(w.next_queued_inventory_command(id).unwrap().is_none());
        let reply = inbox.try_recv().unwrap();
        assert_eq!((reply.id, reply.body), (4, 1i32.to_be_bytes().to_vec()));
        assert!(inbox.try_recv().is_err());
        assert_eq!(w.players[&id].character.items[4], -1);
        assert_eq!(w.players[&id].character.revision, revision);
    }
}

#[test]
fn native_inventory_queue_discards_uses_swaps_and_drops_on_death_departure_or_quarantine() {
    for state in ["death", "departure", "quarantine"] {
        let (mut w, id) = fixture();
        let pos = w.players[&id].pos;
        let first = Slot {
            object: id,
            slot: 4,
            kind: 0xa22,
        };
        let second = Slot {
            object: id,
            slot: 5,
            kind: 0xa23,
        };
        w.players.get_mut(&id).unwrap().character.items[4..6]
            .copy_from_slice(&[first.kind, second.kind]);
        let plan = w.native_use_item(id, 1, first, pos).unwrap().unwrap();
        assert!(w.native_use_item(id, 2, second, pos).unwrap().is_none());
        let swap = InventoryCommand::Swap {
            from: second,
            to: Slot {
                slot: 6,
                kind: -1,
                ..second
            },
        };
        assert!(w.native_inventory_command(id, swap).unwrap().is_none());
        assert!(
            w.native_inventory_command(id, InventoryCommand::Drop(second))
                .unwrap()
                .is_none()
        );
        let revision = plan.revision;
        match state {
            "death" => {
                w.area_damage(0x936, pos, 1., 1000).unwrap();
                assert!(w.players[&id].death_pending);
                w.finish_inventory(plan, Ok(revision + 1)).unwrap();
            }
            "departure" => {
                assert!(w.begin_departure(id).unwrap().is_none());
                w.finish_inventory(plan, Ok(revision + 1)).unwrap();
            }
            _ => assert!(
                w.finish_inventory(plan, Err(anyhow::anyhow!("injected commit failure")))
                    .is_err()
            ),
        }
        assert!(w.ready_inventory_players().next().is_none());
        assert!(w.next_queued_inventory_command(id).unwrap().is_none());
        assert!(w.players[&id].queued_inventory_commands.is_empty());
        assert_eq!(w.players[&id].character.items[5], second.kind, "{state}");
        assert_eq!(w.players[&id].character.mp, 100, "{state}");
        assert!(w.native_use_item(id, 3, second, pos).is_err(), "{state}");
    }
}

#[test]
fn native_item_use_queue_revalidates_bag_ownership_and_continues_after_rejection() {
    let (mut w, id) = fixture();
    let pos = w.players[&id].pos;
    let bag = w.loot_bag(pos, Some(1), vec![0xa23]).unwrap();
    let (packets, mut inbox) = mpsc::channel(64);
    let (lost, _) = watch::channel(None);
    let p = w.players.get_mut(&id).unwrap();
    p.tx = Some(Output { packets, lost });
    p.character.items[4..6].copy_from_slice(&[0xa22, 0xa22]);
    let use_item = |w: &mut World, object, slot, kind| {
        w.native_use_item(id, 1, Slot { object, slot, kind }, pos)
            .unwrap()
    };
    let plan = use_item(&mut w, id, 4, 0xa22).unwrap();
    assert!(use_item(&mut w, bag, 0, 0xa23).is_none());
    assert!(use_item(&mut w, id, 5, 0xa22).is_none());
    w.entities.get_mut(&bag).unwrap().bag_owners = vec![2];
    let revision = plan.revision;
    w.finish_inventory(plan, Ok(revision + 1)).unwrap();
    while inbox.try_recv().is_ok() {}

    let next = w.next_queued_inventory_command(id).unwrap().unwrap();
    let chat = inbox.try_recv().unwrap();
    assert_eq!(chat.id, wire::TEXT);
    assert!(String::from_utf8_lossy(&chat.body).contains("item container inaccessible"));
    let acknowledgement = inbox.try_recv().unwrap();
    assert_eq!(
        (acknowledgement.id, acknowledgement.body.as_slice()),
        (4, &1i32.to_be_bytes()[..])
    );
    assert_eq!(next.potion.unwrap().slot, 5);
    w.finish_inventory(next, Ok(revision + 2)).unwrap();
    assert_eq!(w.players[&id].character.mp, 100);
    assert_eq!(w.entities[&bag].items[0], 0xa23);
    assert!(!w.entities[&bag].reserved);
    assert!(w.next_queued_inventory_command(id).unwrap().is_none());
}

#[test]
fn native_item_use_queue_is_bounded_without_delaying_equipped_abilities() {
    let (mut w, id) = fixture();
    let pos = w.players[&id].pos;
    let ability = Slot {
        object: id,
        slot: 1,
        kind: 0xa2e,
    };
    let potion = Slot {
        object: id,
        slot: 4,
        kind: 0xa23,
    };
    let p = w.players.get_mut(&id).unwrap();
    p.character.items[1] = ability.kind;
    p.character.items[4] = potion.kind;
    p.character.lifetime.tiles += 1;
    let (_, snapshot) = w.pending_progress_where(|_, _| true).pop().unwrap();
    for _ in 0..MAX_QUEUED_INVENTORY_COMMANDS - 1 {
        assert!(w.native_use_item(id, 1, potion, pos).unwrap().is_none());
    }
    assert!(
        w.native_inventory_command(id, InventoryCommand::Drop(potion))
            .unwrap()
            .is_none()
    );
    let error = w.native_use_item(id, 1, potion, pos).err().unwrap();
    assert!(rule_rejection(&error));
    assert!(error.to_string().contains("Too many inventory commands"));
    let target = Pos {
        x: pos.x + 1.,
        ..pos
    };
    assert!(w.native_use_item(id, 2, ability, target).unwrap().is_none());
    let remaining_mp = 100 - w.content.objects[&(ability.kind as u16)].mana_cost;
    assert!(remaining_mp < 100);
    assert_eq!(w.players[&id].character.mp, remaining_mp);
    assert_eq!(w.players[&id].character.items[1], ability.kind);
    assert_eq!(
        w.players[&id].queued_inventory_commands.len(),
        MAX_QUEUED_INVENTORY_COMMANDS
    );

    w.finish_progress(id, snapshot).unwrap();
    let plan = w.next_queued_inventory_command(id).unwrap().unwrap();
    let revision = plan.revision + 1;
    w.finish_inventory(plan, Ok(revision)).unwrap();
    assert_eq!(w.players[&id].character.mp, remaining_mp + 100);
    assert!(
        w.next_queued_inventory_command(id).unwrap().is_none(),
        "same slot cannot be consumed twice"
    );
}

#[test]
fn dungeon_drink_refusals_and_failed_commit_publish_no_effects() {
    for state in 0..5 {
        let (mut w, id) = fixture();
        let p = w.players.get_mut(&id).unwrap();
        p.character.items[4] = 0xc3a;
        match state {
            0 => p.paused = true,
            1 => p.pending = true,
            2 => p.character.hp = 0,
            _ => {}
        }
        let before = p.character.clone();
        let slot = Slot {
            object: id,
            slot: 4,
            kind: if state == 3 { 0xc12 } else { 0xc3a },
        };
        let result = w.use_item(id, slot, w.players[&id].pos);
        if state < 4 {
            assert!(result.is_err());
        } else {
            let plan = result.unwrap().unwrap();
            assert_eq!(
                w.players[&id].effective(&w.content, w.now).unwrap(),
                before.base
            );
            assert!(
                w.finish_inventory(plan, Err(anyhow::anyhow!("injected commit failure")))
                    .is_err()
            );
            assert!(w.players[&id].persistence_failure.is_some());
        }
        let p = &w.players[&id];
        assert_eq!(
            (p.character.hp, p.character.mp, p.character.revision),
            (before.hp, before.mp, before.revision)
        );
        assert_eq!(p.character.items, before.items);
        assert_eq!(p.effective(&w.content, w.now).unwrap(), before.base);
        assert_eq!(p.conditions(w.now), 0);
    }
}

#[test]
fn group_drinks_keep_strict_range_and_current_recipient_eligibility() {
    for item in [0xa3f, 0xc1a] {
        for (distance, state, healed, restored) in [
            (9.99, "ready", true, true),
            (10., "ready", false, false),
            (10.01, "ready", false, false),
            (1., "paused", true, false),
            (1., "pending", false, false),
            (1., "dead", false, false),
            (1., "departing", false, false),
            (1., "sick", false, true),
            (1., "quiet", true, false),
        ] {
            let (mut w, owner) = super::movement_tests::fixture(0x18, false);
            let mut ch = w.players[&owner].character.clone();
            ch.id = 2;
            ch.account = 2;
            ch.hp = 10;
            ch.mp = 10;
            ch.items.fill(-1);
            let peer = w.enter(ch, None).unwrap();
            let origin = w.players[&owner].pos;
            let p = w.players.get_mut(&peer).unwrap();
            p.pos = Pos {
                x: origin.x + distance,
                y: origin.y,
            };
            match state {
                "paused" => p.paused = true,
                "pending" => p.pending = true,
                "dead" => p.character.hp = 0,
                "departing" => p.departing = true,
                "sick" => w.apply_condition(peer, SICK, 1000).unwrap(),
                "quiet" => w.apply_condition(peer, QUIET, 1000).unwrap(),
                "ready" => {}
                _ => unreachable!(),
            }
            let before = w.players[&peer].character.clone();
            w.players.get_mut(&owner).unwrap().character.items[4] = item;
            let plan = w
                .use_item(
                    owner,
                    Slot {
                        object: owner,
                        slot: 4,
                        kind: item,
                    },
                    origin,
                )
                .unwrap()
                .unwrap();
            let revision = plan.revision + 1;
            w.finish_inventory(plan, Ok(revision)).unwrap();
            let p = &w.players[&peer];
            assert_eq!(
                p.character.hp,
                if item == 0xa3f && healed {
                    (before.hp + 100).min(before.base[0])
                } else {
                    before.hp
                },
                "{item:#x} {distance} {state}"
            );
            assert_eq!(
                p.character.mp,
                if item == 0xc1a && restored {
                    (before.mp + 100).min(before.base[1])
                } else {
                    before.mp
                },
                "{item:#x} {distance} {state}"
            );
            assert_eq!(p.character.items, before.items);
            assert_eq!(p.character.revision, before.revision);
        }
    }
}
