use super::*;
use sha2::{Digest, Sha256};

#[test]
#[ignore = "full FSoD Realm load and timing fixture"]
fn fsod_godlands_cull() -> Result<()> {
    fsod_load(true)
}

#[test]
#[ignore = "full FSoD Realm NPC benchmark and replay"]
fn fsod_npc_phase() -> Result<()> {
    fsod_load(false)
}

fn fsod_load(cull: bool) -> Result<()> {
    let content = Arc::new(test_content());
    let sources = crate::terrain::realms::linked_sources(&content)?
        .into_iter()
        .filter(|source| source.name() == "realm-fsod-3")
        .collect();
    let mut directory = Directory::configured(content, 72, 0x5eed, Some(0x5eed), sources, 1)?;
    let world = directory.worlds.get_mut(&-3).unwrap();
    let target = world.population_regions[1].target;
    assert_eq!(target, 2117);
    let desired = if cull { 3182 } else { target * 140 / 100 };
    let mut counted = world.oryx_counted(1).len();
    let breedable: Vec<_> = world.population_regions[1]
        .kinds
        .iter()
        .copied()
        .filter(|kind| world.realm_rules().unwrap().reproduction.contains_key(kind))
        .collect();
    while counted < desired {
        let kind = *breedable.choose(&mut world.rng).unwrap();
        if counted < desired - 12 {
            counted += world.spawn_population_group(1, kind)?;
        } else {
            let pos = *world.population_regions[1]
                .sites
                .choose(&mut world.rng)
                .unwrap();
            world.place_population_solo(kind, pos)?;
            counted += 1;
        }
    }
    assert_eq!(world.oryx_counted(1).len(), desired);

    let player = movement_tests::test_player(world);
    let template = world.players[&player].character.clone();
    let mut receivers = Vec::new();
    let sites = world.godland_route.clone();
    let human = if cull { 5 } else { 3 };
    let participants = human + 40;
    let godlands = if cull {
        participants
    } else {
        participants - 10
    };
    for i in 0..participants {
        let pos = if i < godlands {
            sites[i * sites.len() / godlands]
        } else {
            let shore = &world.population_regions[12].sites;
            shore[(i - godlands) * shore.len() / (participants - godlands)]
        };
        let mut ch = template.clone();
        ch.id = i as i32 + 2;
        ch.account = ch.id;
        ch.name = format!("Culler{i}");
        if !cull {
            let caps = world.content.classes[&ch.class].caps;
            ch.base[0] = caps[0];
            ch.base[3] = caps[3];
            ch.hp = caps[0];
        }
        let controller = if i < human {
            Controller::Human
        } else {
            Controller::Autonomous
        };
        let output = if controller == Controller::Human {
            let (packets, rx) = mpsc::channel(512);
            let (lost, loss) = watch::channel(None);
            receivers.push((rx, loss));
            Some(Output { packets, lost })
        } else {
            None
        };
        let id = world.enter_admitted(
            ch,
            output,
            Some(pos),
            AccountPresentation {
                guild: None,
                credits: 100,
                fame: 0,
                best_fame: BTreeMap::new(),
            },
            false,
            None,
            controller,
        )?;
        if !cull {
            // Model inhabitants already farming rather than the post-entry targeting grace period.
            world.players.get_mut(&id).unwrap().newbie_until = 0;
        }
    }
    eprintln!(
        "FSoD fixture: {} actors, {} entities, {} players; {} Godlands roots",
        world.actor_ids.len(),
        world.entities.len(),
        world.players.len(),
        counted
    );
    world.clock.set_paused(true);
    world.new_tick_at = world.clock.now();
    world.population_next = 1050;
    let mut packets = Sha256::new();
    let mut npc = Vec::new();
    let mut steps = Vec::new();
    for tick in 1..=if cull { 40 } else { 80 } {
        if !cull {
            // Keep the player footprint under test instead of benchmarking an emptying Realm.
            for p in world.players.values_mut().filter(|p| xml::eligible(p)) {
                p.character.hp = p.character.base[0];
            }
        }
        world.performance.borrow_mut().begin_capture();
        world.step();
        let phases = world.performance.borrow_mut().end_capture();
        let cpu_ms = |name| {
            let m = phases.iter().find(|(phase, _)| *phase == name).unwrap().1;
            m.cpu
                .expect("benchmark requires a thread CPU clock")
                .as_secs_f64()
                * 1000.
        };
        if (cull && (6..21).contains(&tick)) || (!cull && tick > 10) {
            npc.push(cpu_ms("npc"));
            steps.push(cpu_ms("step"));
        } else if cull && tick == 21 {
            let survivors = world.oryx_counted(1).len();
            assert_eq!(
                survivors, target,
                "Godlands cull did not restore its target"
            );
            eprintln!(
                "cull tick: {:.3} ms step, {:.3} ms population, {:.3} ms NPC, {survivors} Godlands roots left",
                cpu_ms("step"),
                cpu_ms("population"),
                cpu_ms("npc")
            );
        }
        for (i, (receiver, loss)) in receivers.iter_mut().enumerate() {
            assert_eq!(*loss.borrow(), None, "fixture output disconnected");
            while let Ok(packet) = receiver.try_recv() {
                packets.update((i as u64).to_le_bytes());
                packets.update([packet.id]);
                packets.update((packet.body.len() as u64).to_le_bytes());
                packets.update(&packet.body);
            }
        }
    }
    if !cull {
        let active = world.players.values().filter(|p| xml::eligible(p)).count();
        eprintln!(
            "End of 80 ticks: {active} active players; {} Godlands roots",
            world.oryx_counted(1).len()
        );
    }
    let npc_label = if cull {
        "NPC CPU before cull"
    } else {
        "NPC CPU"
    };
    for (phase, mut samples) in [(npc_label, npc), ("Step CPU", steps)] {
        samples.sort_by(f64::total_cmp);
        eprintln!(
            "{phase} ({} ticks): {:.3} ms median, {:.3} ms mean",
            samples.len(),
            (samples[samples.len() / 2] + samples[(samples.len() - 1) / 2]) / 2.,
            samples.iter().sum::<f64>() / samples.len() as f64
        );
    }
    let mut state = Sha256::new();
    for e in world.entities.values() {
        state.update(serde_json::to_vec(&(
            e.id,
            e.kind,
            e.pos,
            e.home,
            e.hp,
            e.condition,
            e.activated,
            *e.parent,
            e.population_slot,
            e.camp,
            e.published,
            e.bullet,
        ))?);
    }
    for (id, p) in &world.players {
        state.update(serde_json::to_vec(&(
            id,
            &p.character,
            p.pos,
            &p.known,
            p.xml_conditions,
        ))?);
    }
    for bullet in &world.bullets {
        state.update(serde_json::to_vec(&(
            bullet.owner,
            bullet.id,
            bullet.pos,
            bullet.angle,
            bullet.damage,
            bullet.born,
            &bullet.hit,
        ))?);
    }
    state.update(serde_json::to_vec(&(
        world.oryx_counts(),
        world.reproduction.iter().collect::<Vec<_>>(),
        &world.population_children,
    ))?);
    let mut rng = world.rng.clone();
    for _ in 0..16 {
        state.update(rng.r#gen::<u64>().to_le_bytes());
    }
    let state = format!("{:x}", state.finalize());
    let packets = format!("{:x}", packets.finalize());
    eprintln!("world SHA256 {state}; packet SHA256 {packets}");
    let (expected_state, expected_packets) = if cull {
        // Fixed-seed c1288952 oracle: one cull tick followed by 19 normal ticks.
        (
            "70960834fdbacb49204957a5ddd831a52ec767be7b260c5958ed9813bc7b09a7",
            "d73eaf2007890679c9eaf9ea33752f298c523ebe51d8d24eac010d06f05f54f6",
        )
    } else {
        // Fixed-seed f1248119 oracle: 80 ticks at about 140% Godlands density.
        (
            "2213f30072b0e069f270d00ea8a3e41d9c767620331b4e8999fc5dcada0151c6",
            "e6e77af168ac1e4e14e8df9cba7d9ab58c53c3bc667d5202fa7efa9e83166d75",
        )
    };
    assert_eq!(state, expected_state);
    assert_eq!(packets, expected_packets);
    Ok(())
}
