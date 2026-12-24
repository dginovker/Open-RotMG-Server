use super::*;
use sha2::{Digest, Sha256};

#[test]
#[ignore = "thread-CPU profile of a synthetic Realm fight"]
fn realm_combat_surge() -> Result<()> {
    const WIDTH: usize = 768;
    const HEIGHT: usize = 512;
    const WARMUP: usize = 36;
    const TICKS: usize = 160;
    let map = Map {
        width: WIDTH as i32,
        height: HEIGHT as i32,
        cells: vec![
            crate::content::Cell {
                ground: 0x18,
                object: None,
                config: String::new(),
                terrain: 0,
                region: 0,
            };
            WIDTH * HEIGHT
        ],
        elevation: Some(vec![200; WIDTH * HEIGHT].into()),
        spawns: vec![(8.5, 8.5)],
    };
    let mut w = World::in_domain(Arc::new(test_content()), Arc::new(map), WorldDomain::Realm)?;
    w.max_players = 64;
    w.prepared_seed = Some(0x5eed);
    // Entitlements are published in event-ID order; keep that order fixed across processes.
    w.xml.instance = format!("{:032x}", 0x5eed);
    w.clock.set_paused(true);
    for i in 0..12_000 {
        w.spawn_entity(
            0x20e,
            Pos {
                x: 2.5 + (i % 180) as f32 * 4.,
                y: 170.5 + (i / 180) as f32 * 5.,
            },
            vec![],
        )?;
    }
    let mut shooters = Vec::new();
    let mut arrivals: BTreeMap<usize, Vec<_>> = BTreeMap::new();
    for group in 0..6 {
        let x = 48.5 + 112. * group as f32;
        for i in 0..8 {
            let mut ch = Character::fresh(w.content.get(0x300)?)?;
            ch.id = group * 8 + i + 1;
            ch.account = ch.id;
            ch.name = format!("Surge{}", ch.id);
            ch.created_at = 1;
            let start = Pos {
                x,
                y: 48.5 + (i as f32 - 4.) * 0.55,
            };
            let id = w.enter_admitted(
                ch,
                None,
                Some(start),
                AccountPresentation {
                    guild: None,
                    credits: 0,
                    fame: 0,
                    best_fame: BTreeMap::new(),
                },
                false,
                None,
                if i == 0 {
                    Controller::Human
                } else {
                    Controller::Autonomous
                },
            )?;
            let p = w.players.get_mut(&id).unwrap();
            p.newbie_until = 0;
            p.lab_conditions = crate::condition::bit(crate::condition::INVULNERABLE);
            shooters.push((
                id,
                Pos {
                    x: start.x + 0.3,
                    ..start
                },
            ));
        }
        for i in 0..54 {
            // Stagger the groups to model overlapping fights, not one synchronized volley.
            arrivals
                .entry(i % 11 + 2 * group as usize)
                .or_default()
                .push((
                    if i % 5 < 2 { 0x20e } else { 0xdc0 },
                    Pos {
                        x: x + 2.6 + (i % 6) as f32 * 0.55,
                        y: 46.5 + (i / 6) as f32 * 0.55,
                    },
                ));
        }
    }

    let mut phases: BTreeMap<_, Vec<f64>> = BTreeMap::new();
    let mut bullets = Vec::new();
    let mut friendly_bullets = Vec::new();
    let mut digest = Sha256::new();
    let mut split_peak = 0;
    for tick in 0..WARMUP + TICKS {
        for (kind, pos) in arrivals.remove(&tick).into_iter().flatten() {
            w.spawn_entity(kind, pos, vec![])?;
        }
        for (i, &(id, start)) in shooters.iter().enumerate() {
            if (tick + i).is_multiple_of(16) {
                let p = &w.players[&id];
                w.shoot(
                    id,
                    w.now as i32,
                    p.next_bullet,
                    p.character.items[0] as u16,
                    start,
                    0.,
                )?;
            }
        }
        w.performance.get_mut().begin_capture();
        w.step();
        let timings = w.performance.get_mut().end_capture();
        if tick >= WARMUP {
            for (name, measurement) in timings {
                let cpu = measurement.cpu.expect("run the profile on Linux");
                phases
                    .entry(name)
                    .or_default()
                    .push(cpu.as_secs_f64() * 1000.);
            }
            bullets.push(w.bullets.len());
            friendly_bullets.push(w.bullets.iter().filter(|b| b.friendly).count());
            digest.update(serde_json::to_vec(
                &w.bullets
                    .iter()
                    .map(|b| (b.owner, b.id, b.pos, b.damage, &b.hit))
                    .collect::<Vec<_>>(),
            )?);
            for e in w.entities.values().filter(|e| e.pos.y < 100.) {
                digest.update(serde_json::to_vec(&(e.id, e.kind, e.pos, e.hp, e.parent))?);
            }
            for (id, p) in &w.players {
                digest.update(serde_json::to_vec(&(
                    id,
                    p.character.hp,
                    p.character.kills,
                    p.character.hits,
                    p.character.exp,
                    &p.known,
                ))?);
            }
            split_peak = split_peak.max(w.entities.of_kind(0x20f).count());
        }
        for &(id, _) in shooters.iter().step_by(8) {
            while !w.players[&id].shoot_acks.is_empty() {
                w.acknowledge_shoot(id, w.now as i32)?;
            }
        }
        xml::tests::drain_events(&mut w)?;
    }
    let summary: BTreeMap<_, _> = phases
        .into_iter()
        .map(|(name, mut values)| {
            values.sort_by(f64::total_cmp);
            let count = values.len();
            (
                name,
                serde_json::json!({"mean_ms": values.iter().sum::<f64>() / count as f64,
            "p95_ms": values[(count * 95).div_ceil(100) - 1], "ticks": count}),
            )
        })
        .collect();
    println!(
        "{}",
        serde_json::json!({
            "phases_thread_cpu": summary, "ticks": TICKS, "players": w.players.len(),
            "actors_at_end": w.actor_ids.len(), "bullets_mean": bullets.iter().sum::<usize>() as f64 / TICKS as f64,
            "bullets_peak": bullets.iter().max(), "ticks_400_to_650_bullets": bullets.iter().filter(|n| (400..=650).contains(*n)).count(),
            "friendly_bullets_peak": friendly_bullets.iter().max(), "little_green_slimes_peak": split_peak,
            "outcomes_sha256": format!("{:x}", digest.finalize()),
        })
    );
    Ok(())
}
