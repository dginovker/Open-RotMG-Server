// GPL-3.0 reference; data/REALM-SRC-LICENSE: realm-src@1855c017eab870d13f0b61b1cf0b9e66a01922ff
// wServer/logic/db/BehaviorDb.{SkullShrine,CubeGod,Pentaract,Sphinx}.cs; NR-Core and Skilly. Ownership replaces nearest-object damage transfer.
use super::*;
use crate::content::game::SiteRole;

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct Orbit {
    pub(super) speed: f32,
    pub(super) radius: f32,
    pub(super) direction: f32,
}

pub(super) enum EventAdmission {
    Miss,
    Waiting,
    Spawned(i32),
}

#[derive(Clone)]
pub(super) struct ReservedEvent {
    pub(super) game: Arc<crate::content::game::GameData>,
    pub(super) root: Entity,
    pub(super) children: Vec<Entity>,
    pub(super) site: realm_setpieces::EventSite,
}

impl World {
    pub(super) fn reserve_realm_events(&mut self) -> Result<()> {
        ensure!(
            self.now == 0 && self.players.is_empty(),
            "event reserves require an unentered Realm"
        );
        let landmarks: Vec<_> = self
            .entities
            .values()
            .filter(|e| matches!(e.kind, 0x678..=0x67c | 0xd50..=0xd55))
            .map(|e| e.id)
            .collect();
        for id in landmarks {
            self.landmark_bind(id)?;
        }
        let roots: Vec<_> = self
            .entities
            .values()
            .filter(|e| self.xml_game().site_role(e.kind) == Some(SiteRole::Event))
            .map(|e| e.id)
            .collect();
        for id in roots {
            let children: Vec<_> = self
                .entities
                .values()
                .filter(|e| e.quest == Some(id) && e.id != id)
                .map(|e| e.id)
                .collect();
            for entity in std::iter::once(&id).chain(&children) {
                let kind = self.entities[entity].kind;
                self.xml_declared_admission(kind, "Realm event roster")?;
            }
            let children = children
                .into_iter()
                .map(|id| self.remove_entity(id))
                .collect();
            let root = self.remove_entity(id);
            let index = self
                .event_sites
                .iter()
                .position(|site| site.area.distance(root.pos) == 0.)
                .context("reserved event has no original site snapshot")?;
            let original = self.event_sites.remove(index);
            let site = self.swap_event_site(&original)?;
            ensure!(
                root.quest == Some(id) && root.hp > 0,
                "event reserve lacks a living owned root"
            );
            tracing::info!(
                entity = id,
                kind = root.kind,
                "Realm event reserved outside active indexes"
            );
            self.event_reserves.push(ReservedEvent {
                game: self
                    .content
                    .game
                    .as_ref()
                    .expect("validated GameData")
                    .clone(),
                root,
                children,
                site,
            });
        }
        ensure!(
            self.event_sites.is_empty(),
            "unbound original event site snapshot"
        );
        Ok(())
    }
    pub(super) fn earn_realm_event(&mut self, source: i32) -> Result<EventAdmission> {
        let mut identities = BTreeSet::new();
        for event in &self.event_reserves {
            ensure!(
                Arc::ptr_eq(
                    &event.game,
                    self.content
                        .game
                        .as_ref()
                        .context("reserved event GameData absent")?
                ),
                "reserved event owning catalog changed: root={} kind={:#x}",
                event.root.id,
                event.root.kind
            );
            ensure!(
                event.root.quest == Some(event.root.id),
                "reserved event root lost actual encounter ownership"
            );
            for entity in std::iter::once(&event.root).chain(&event.children) {
                ensure!(
                    identities.insert(entity.id) && !self.entities.contains_key(&entity.id),
                    "reserved event identity reused before selection/site mutation"
                );
                ensure!(
                    entity.quest == Some(event.root.id),
                    "reserved event child lost actual encounter ownership"
                );
                self.xml_preflight_admission(entity.kind, entity.pos)?;
            }
            self.preflight_event_scenery(&event.site)?;
        }
        // Reserve space, not visible arenas: SpawnEvent paints the site with its boss: https://github.com/moistosaurus/realm-src/blob/1855c017eab870d13f0b61b1cf0b9e66a01922ff/wServer/realm/Oryx.cs#L797-L813
        if let Some(waiting) = self.event_waiting {
            // Holding other defeats behind a blocked site froze closure credit for hours in production.
            if waiting != source {
                return Ok(EventAdmission::Miss);
            }
        } else {
            if self.event_reserves.is_empty() || !self.event_rng.gen_bool(0.25) {
                return Ok(EventAdmission::Miss);
            }
            self.event_waiting = Some(source);
            tracing::info!(source, "quest defeat earned a pending Realm event");
        }
        if self.event_choice.is_none() {
            let kinds: BTreeSet<_> = self.event_reserves.iter().map(|e| e.root.kind).collect();
            let kinds: Vec<_> = kinds.into_iter().collect();
            self.event_choice = Some(
                *kinds
                    .choose(&mut self.event_rng)
                    .context("pending event has no eligible type")?,
            );
        }
        let entry_children: BTreeMap<u16, usize> = self
            .event_reserves
            .iter()
            .map(|e| (e.root.kind, self.xml_entry_children(e.root.kind)))
            .collect();
        let clear: Vec<_> = self
            .event_reserves
            .iter()
            .enumerate()
            .filter(|(_, event)| {
                let root_index =
                    event.root.pos.y as usize * self.map.width as usize + event.root.pos.x as usize;
                let native_root = matches!(event.root.kind, 0xd59 | 0xd50 | 0xd5f)
                    || event.root.kind == 0xd56
                        && !event
                            .site
                            .cells
                            .iter()
                            .any(|(index, _)| *index == root_index);
                // Use the same budget as XML births; the old summon-only cap counted ordinary fauna too.
                Some(event.root.kind) == self.event_choice
                    && self.xml_live_count() + 1 + event.children.len() + entry_children[&event.root.kind]
                        <= xml::ACTOR_LIMIT
                    && self.players.values().all(|p| {
                        p.pos.distance(event.root.pos) >= 32.
                            && event.site.area.distance(p.pos) >= 4.
                    })
                    && self.event_site_clear(&event.site)
                    // An eroded birth cell is outside the painted-site swap.
                    && (!native_root
                        || self.walkable(event.root.pos)
                            && self.setpiece_scenery_clear(root_index))
            })
            .map(|(index, _)| index)
            .collect();
        let Some(index) = clear.first().copied() else {
            return Ok(EventAdmission::Waiting);
        };
        let event = self.event_reserves.remove(index);
        if let Err(error) = self.swap_event_site(&event.site) {
            self.event_reserves.insert(index, event);
            return Err(error.context("event site refused; original reserve retained"));
        }
        let (id, kind, pos) = (event.root.id, event.root.kind, event.root.pos);
        for entity in std::iter::once(event.root).chain(event.children) {
            let id = entity.id;
            assert!(
                self.entities.insert(id, entity).is_none(),
                "reserved event identity reused"
            );
            self.index_actor(id);
            self.xml_admit(id)
                .expect("preflighted reserved event admission");
        }
        self.event_waiting = None;
        self.event_choice = None;
        tracing::info!(
            target: crate::lag_log::OUTCOME,
            source,
            entity = id,
            kind,
            x = pos.x,
            y = pos.y,
            remaining = self.event_reserves.len(),
            "quest defeat summoned a Realm event"
        );
        Ok(EventAdmission::Spawned(id))
    }
    /// Summons this kind of event at once.
    #[cfg(test)]
    pub(crate) fn summon_event(&mut self, kind: u16) -> Result<Pos> {
        (self.event_waiting, self.event_choice) = (Some(1), Some(kind));
        match self.earn_realm_event(1)? {
            EventAdmission::Spawned(id) => Ok(self.entities[&id].pos),
            _ => bail!("event {kind:#x} not summoned"),
        }
    }
    #[cfg(test)]
    pub(crate) fn leave_lab(&mut self, id: i32) {
        self.players.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "optimized loaded-Realm CPU comparison"]
    fn hermit_god_npc_phase() -> Result<()> {
        use crate::performance::Measure;
        const PLAYERS: usize = 47;
        const TICKS: usize = 200;

        let mut directory =
            Directory::prepared(Arc::new(crate::world::test_content()), 85, 1370, 1)?;
        let world = &mut directory.worlds[&-3];
        let center = world
            .event_reserves
            .iter()
            .find(|e| e.root.kind == 0xd61)
            .context("Hermit event absent")?
            .root
            .pos;
        let candidates: Vec<_> = world.actor_ids.iter().copied().collect();
        let mut players = Vec::new();
        for i in 0..PLAYERS {
            let position = candidates
                .iter()
                .cycle()
                .skip(i * candidates.len() / PLAYERS)
                .find_map(|id| {
                    let e = &world.entities[id];
                    (e.pos.distance(center) > 60. && world.walkable(e.pos)).then_some(e.pos)
                })
                .context("no inhabitable spot away from the event")?;
            let mut ch = Character::fresh(world.content.get(crate::content::WIZARD)?)?;
            ch.id = i as i32 + 1;
            ch.account = ch.id;
            let id = world.enter(ch, None)?;
            world.players.get_mut(&id).unwrap().pos = position;
            players.push(id);
        }
        println!(
            "layout={:?} {}x{} actors={} entities={} players={PLAYERS} event={center:?}",
            world.realm_layout,
            world.map.width,
            world.map.height,
            world.actor_ids.len(),
            world.entities.len()
        );
        let run = |world: &mut World, label| -> Result<()> {
            let mut times = [0.; TICKS];
            for ms in &mut times {
                world.now += 50;
                let start = Measure::start();
                world.xml_step()?;
                world.native_expiry();
                *ms = start
                    .finish()
                    .cpu
                    .context("thread CPU clock unavailable")?
                    .as_secs_f64()
                    * 1000.;
                // Keep projectile storage bounded without adding combat or networking to the NPC sample.
                world
                    .bullets
                    .retain(|b| ((world.now - b.born) as f32) < b.spec.lifetime);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "{label}: mean={:.3} p50={:.3} p95={:.3} max={:.3} ms",
                times.iter().sum::<f64>() / TICKS as f64,
                times[TICKS / 2],
                times[TICKS * 95 / 100 - 1],
                times[TICKS - 1]
            );
            Ok(())
        };
        // Choose a pending event deterministically; the production site checks and publication still run.
        world.event_waiting = Some(1);
        world.event_choice = Some(0xd61);
        run(world, "baseline")?;
        let EventAdmission::Spawned(root) = world.earn_realm_event(1)? else {
            bail!("available Hermit event did not summon");
        };
        for (&id, dx) in players.iter().take(2).zip([-8., 8.]) {
            world.players.get_mut(&id).unwrap().pos = Pos {
                x: center.x + dx,
                y: center.y + 7.,
            };
        }
        run(world, "Hermit")?;
        assert_eq!(world.entities[&root].kind, 0xd61);
        for kind in [0xd62, 0xd64, 0xd65, 0xd66] {
            assert!(
                world.entities.values().any(|e| {
                    e.kind == kind
                        && std::iter::successors(*e.parent, |id| *world.entities[id].parent)
                            .any(|id| id == root)
                }),
                "Hermit child {kind:#x} absent after PlaceMap and encounter startup"
            );
        }
        Ok(())
    }

    fn inland_realm_test_map() -> Arc<Map> {
        Arc::new(Map {
            elevation: Some(vec![200; 192 * 192].into()),
            width: 192,
            height: 192,
            cells: vec![
                crate::content::Cell {
                    ground: 0x18,
                    object: None,
                    config: String::new(),
                    terrain: 4,
                    region: 0,
                };
                192 * 192
            ],
            spawns: vec![(8.5, 8.5)],
        })
    }

    #[test]
    fn hermit_tentacles_circle_and_ink_keeps_the_2012_cadence() -> Result<()> {
        let content = Arc::new(crate::world::test_content());
        let mut world =
            World::in_domain(content.clone(), inland_realm_test_map(), WorldDomain::Realm)?;
        world.prepared_seed = Some(71);
        world.rng = rand::rngs::StdRng::seed_from_u64(71);
        world.allocate_site(content.game.as_ref().unwrap().named_site(0xd61).unwrap())?;
        world.reserve_realm_events()?;
        world.event_waiting = Some(1);
        world.event_choice = Some(0xd61);
        let EventAdmission::Spawned(root) = world.earn_realm_event(1)? else {
            bail!("reserved Hermit did not summon");
        };
        let mut character = Character::fresh(content.get(crate::content::WIZARD)?)?;
        character.id = 1;
        character.account = 1;
        let player = world.enter(character, None)?;
        let center = world.entities[&root].pos;
        world.players.get_mut(&player).unwrap().pos = Pos {
            x: center.x,
            y: center.y + 11.,
        };
        let step = |world: &mut World| {
            world.now += 50;
            world.xml_step()
        };
        for _ in 0..600 {
            step(&mut world)?;
        }
        let tentacles = |world: &World| -> Vec<_> {
            let all = world.entities.values().filter(|e| e.kind == 0xd64);
            all.map(|e| (e.id, e.pos)).collect()
        };
        let before = tentacles(&world);
        assert_eq!(before.len(), 8, "one tentacle per authored spawner");
        // Two tiles a second for four seconds on a five-tile circle.
        for _ in 0..80 {
            step(&mut world)?;
        }
        for (id, from) in before {
            let moved = world.entities[&id].pos.distance(from);
            assert!(moved > 6., "tentacle {id} moved only {moved} tiles");
            world.remove_entity(id);
        }
        let mut volleys = BTreeSet::new();
        for _ in 0..100 {
            step(&mut world)?;
            volleys.extend(
                world
                    .bullets
                    .iter()
                    .filter(|b| b.owner == root && b.damage == 45)
                    .map(|b| b.born),
            );
        }
        let volleys: Vec<_> = volleys.into_iter().collect();
        assert!(volleys.len() > 5, "the Hermit never inked: {volleys:?}");
        // https://www.youtube.com/watch?v=Ql3EaNxIpSU&t=40 (January 2012): blobs about 1.1 tiles apart at 5.5 tiles a second.
        assert!(
            volleys.windows(2).all(|w| w[1] - w[0] >= 200),
            "{volleys:?}"
        );
        Ok(())
    }

    #[test]
    fn pentaract_admission_preserves_scorch_pads_and_spreads_eyes() -> Result<()> {
        let content = Arc::new(crate::world::test_content());
        let map = inland_realm_test_map();
        let mut world = World::in_domain(content.clone(), map.clone(), WorldDomain::Realm)?;
        world.prepared_seed = Some(71);
        world.rng = rand::rngs::StdRng::seed_from_u64(71);
        world.allocate_site(content.game.as_ref().unwrap().named_site(0xd5f).unwrap())?;
        world.reserve_realm_events()?;
        let grounds = |map: &Map| map.cells.iter().map(|cell| cell.ground).collect::<Vec<_>>();
        let mut expected = grounds(&map);
        assert_eq!(
            grounds(&world.map),
            expected,
            "arena painted before admission"
        );
        let pads = &world.event_reserves[0].site.cells;
        assert_eq!(pads.len(), 5 * 37);
        for (index, cell) in pads {
            assert_eq!(cell.ground, 0xf2);
            expected[*index] = cell.ground;
        }
        world.event_waiting = Some(1);
        world.event_choice = Some(0xd5f);
        let EventAdmission::Spawned(root) = world.earn_realm_event(1)? else {
            bail!("reserved Pentaract did not summon");
        };
        let center = world.entities[&root].pos;
        let mut character = Character::fresh(content.get(crate::content::WIZARD)?)?;
        character.id = 1;
        character.account = 1;
        let player = world.enter(character, None)?;
        world.players.get_mut(&player).unwrap().pos = center;
        for _ in 0..2 {
            world.now += 50;
            world.xml_step()?;
        }
        let focused_tower = world
            .child_entities(root)
            .find(|e| e.kind == 0xd5e)
            .context("Pentaract did not admit a tower")?
            .id;
        let player = world.players.get_mut(&player).unwrap();
        player.pos = world.entities[&focused_tower].pos;
        player.newbie_until = 0;
        for _ in 2..10 {
            world.now += 50;
            world.xml_step()?;
        }

        let towers: Vec<_> = world
            .child_entities(root)
            .filter(|e| e.kind == 0xd5e)
            .collect();
        let ground = |x, y| world.map.cell(x, y).unwrap().ground;
        println!("Pentaract controller at {center:?}; arena (# = Scorch Blend):");
        for y in -23..=23 {
            let row: String = (-23..=23)
                .map(|x| match ground(center.x + x as f32, center.y + y as f32) {
                    0xf2 => '#',
                    0x18 => ' ',
                    _ => '.',
                })
                .collect();
            println!("{row}");
        }
        assert_eq!(towers.len(), 5);
        for (slot, tower) in towers.iter().enumerate() {
            let eyes: Vec<_> = world
                .child_entities(tower.id)
                .filter(|eye| eye.kind == 0xd5d)
                .map(|eye| eye.home)
                .collect();
            println!("tower {:?}; Eye birth positions {eyes:?}", tower.pos);
            assert!((tower.pos.distance(center) - 15.).abs() < 0.001);
            assert!(
                towers[..slot]
                    .iter()
                    .all(|other| tower.pos.distance(other.pos) > 1.)
            );
            assert_eq!(ground(tower.pos.x, tower.pos.y), 0xf2);
            assert_eq!(eyes.len(), 5);
            for (i, eye) in eyes.iter().enumerate() {
                assert!(
                    (eye.distance(tower.pos) - 1.).abs() < 0.001,
                    "Eye spawned on its tower instead of one tile away: {eye:?}"
                );
                assert!(eyes[..i].iter().all(|other| eye.distance(*other) > 0.));
            }
        }
        assert!(
            grounds(&world.map) == expected,
            "tower updates changed the event's Scorch Blend setpiece"
        );
        let towers: Vec<_> = towers.iter().map(|tower| tower.id).collect();
        let mut narrowest = (f32::INFINITY, 0);
        for tick in 11..=250 {
            world.now += 50;
            world.xml_step()?;
            for &tower in &towers {
                let eyes: Vec<_> = world
                    .child_entities(tower)
                    .filter(|eye| eye.kind == 0xd5d)
                    .map(|eye| (eye.id, eye.pos))
                    .collect();
                assert_eq!(eyes.len(), 5);
                let diameter = eyes
                    .iter()
                    .flat_map(|(_, a)| eyes.iter().map(|(_, b)| a.distance(*b)))
                    .fold(0., f32::max);
                println!("tick={tick}, tower={tower}, diameter={diameter:.3}, eyes={eyes:?}");
                if tower == focused_tower && diameter < narrowest.0 {
                    narrowest = (diameter, tick);
                }
            }
        }
        assert!(
            narrowest.0 > 0.5,
            "Eyes at tower {focused_tower} collapsed (diameter, tick): {narrowest:?}"
        );
        assert!(
            world
                .child_entities(focused_tower)
                .any(|eye| eye.kind == 0xd5d && eye.pos.distance(eye.home) > 2.),
            "Eyes stayed apart by not moving"
        );
        Ok(())
    }

    #[test]
    fn grand_sphinx_admission_keeps_the_realm_setpiece() -> Result<()> {
        let content = Arc::new(crate::world::test_content());
        let map = inland_realm_test_map();
        let mut world = World::in_domain(content.clone(), map, WorldDomain::Realm)?;
        world.rng = rand::rngs::StdRng::seed_from_u64(1579);
        world.allocate_site(content.game.as_ref().unwrap().named_site(0xd54).unwrap())?;
        world.reserve_realm_events()?;
        let area = world.event_reserves[0].site.area;
        world.event_waiting = Some(1);
        world.event_choice = Some(0xd54);
        let EventAdmission::Spawned(root) = world.earn_realm_event(1)? else {
            bail!("reserved Grand Sphinx did not summon");
        };
        let center = world.entities[&root].pos;
        let mut character = Character::fresh(content.get(crate::content::WIZARD)?)?;
        character.id = 1;
        character.account = 1;
        let (packets, mut inbox) = mpsc::channel(64);
        let (lost, _) = watch::channel(None);
        let player = world.enter(character, Some(Output { packets, lost }))?;
        world.players.get_mut(&player).unwrap().pos = center;
        let mut read_terrain = || -> Result<BTreeMap<(i16, i16), u8>> {
            let mut tiles = BTreeMap::new();
            while let Ok(packet) = inbox.try_recv() {
                if packet.id == wire::UPDATE {
                    let mut reader = wire::Reader::new(&packet.body);
                    for _ in 0..reader.i16()? {
                        tiles.insert((reader.i16()?, reader.i16()?), reader.u8()?);
                    }
                }
            }
            Ok(tiles)
        };
        world.updates(player, true)?;
        let center_tile = (center.x as i16, center.y as i16);
        let mut received = read_terrain()?;
        assert_eq!(received.get(&center_tile), Some(&0xf7));
        for _ in 0..25 {
            world.now += 50;
            world.xml_step()?;
        }
        world.updates(player, false)?;
        let changed = read_terrain()?;
        let changed_count = changed.len();
        received.extend(changed);
        let mut tiles = BTreeMap::new();
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                let cell = world.map.cell(x as f32 + 0.5, y as f32 + 0.5).unwrap();
                *tiles.entry((cell.ground, cell.object)).or_insert(0) += 1;
            }
        }
        println!(
            "Sphinx {}x{} (ground, object): {tiles:#x?}; UPDATE: {changed_count} changed tiles, center wire ground {:#x}",
            area.width, area.height, received[&center_tile],
        );
        for ((x, y), ground) in received {
            assert_eq!(
                world.map.cell(f32::from(x), f32::from(y)).unwrap().ground,
                ground
            );
        }
        assert_eq!((area.width, area.height), (81, 81));
        assert_eq!(tiles.get(&(0xf7, Some(0x01dd))), Some(&4));
        assert_eq!(tiles.get(&(0xf5, Some(0x01dd))), Some(&20));
        assert!(
            !tiles
                .keys()
                .any(|(ground, object)| *ground == 0xbd || *object == Some(0x0d1c))
        );
        assert_eq!(
            changed_count, 0,
            "Sphinx shouldn't repaint the setpiece on entry"
        );
        assert!(world.walkable(center));
        Ok(())
    }

    #[test]
    fn realm_place_map_encounters_are_reachable_on_foot() -> Result<()> {
        use crate::content::game::BehaviorKind;
        use std::collections::VecDeque;

        let content = Arc::new(crate::world::test_content());
        let game = content.game.as_ref().unwrap();
        let map = inland_realm_test_map();
        for rule in game.realm.as_ref().unwrap().sites.iter().filter(|rule| {
            rule.role == SiteRole::Event
                || game.definitions[&rule.kind]
                    .states
                    .iter()
                    .flat_map(|s| &s.behaviors)
                    .any(|b| b.kind == BehaviorKind::PlaceMap)
        }) {
            let mut world = World::in_domain(content.clone(), map.clone(), WorldDomain::Realm)?;
            world.allocate_site(rule)?;
            let root = if rule.role == SiteRole::Event {
                world.reserve_realm_events()?;
                world.event_waiting = Some(1);
                world.event_choice = Some(rule.kind);
                let EventAdmission::Spawned(root) = world.earn_realm_event(1)? else {
                    bail!("Realm event {:#x} did not summon", rule.kind)
                };
                root
            } else {
                world
                    .entities
                    .values()
                    .find(|e| e.kind == rule.kind)
                    .context("missing finite site root")?
                    .id
            };
            let pos = world.entities[&root].pos;
            let center = (pos.x.floor() as i32, pos.y.floor() as i32);
            let tile = |(x, y): (i32, i32)| Pos {
                x: x as f32 + 0.5,
                y: y as f32 + 0.5,
            };
            let shore = (center.0, center.1 + 19);
            let mut ch = Character::fresh(content.get(crate::content::WIZARD)?)?;
            ch.account = 1;
            ch.id = 1;
            let player = world.enter(ch, None)?;
            world.players.get_mut(&player).unwrap().pos = tile(shore);
            for _ in 0..25 {
                world.now += 50;
                world.xml_step()?;
            }
            let mut reachable = BTreeSet::new();
            let mut queue = VecDeque::from([shore]);
            while let Some((x, y)) = queue.pop_front() {
                let step = tile((x, y));
                if step.distance(pos) > 24. || !world.walkable(step) || !reachable.insert((x, y)) {
                    continue;
                }
                queue.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
            }
            // The Hermit deliberately stays in a small nonwalkable core, but is fought from the shallows.
            let boss = world.entities[&root].pos;
            let nearest = reachable
                .iter()
                .map(|&cell| tile(cell).distance(boss))
                .fold(f32::INFINITY, f32::min);
            let name = &content.objects[&rule.kind].name;
            println!("{name}: nearest walking distance {nearest:.2}");
            assert!(
                nearest <= 5.,
                "{name} inaccessible within attack range: {nearest:.2}"
            );
            let stamp_actor = match rule.kind {
                0xd61 => 0xd66,
                0xe37 => 0xe3c,
                _ => continue,
            };
            let stamped = world
                .entities
                .values()
                .find(|e| e.kind == stamp_actor)
                .with_context(|| format!("{name} PlaceMap actor {stamp_actor:#x} missing"))?;
            let cell = (stamped.pos.x.floor() as i32, stamped.pos.y.floor() as i32);
            assert!(
                reachable.contains(&cell),
                "{name} PlaceMap actor {stamp_actor:#x} stranded"
            );
        }
        Ok(())
    }

    #[test]
    fn event_ground_updates_navigation_like_a_full_rebuild() -> Result<()> {
        use crate::navigation::{Geometry, Scratch, Tiles, Walkable};
        let content = Arc::new(crate::world::test_content());
        let map = inland_realm_test_map();
        let log = std::env::temp_dir().join(format!("events-{}", rand::random::<u64>()));
        let _logs = crate::lag_log::capture(&log);
        let known = |tiles: &Arc<Tiles>| -> Vec<_> {
            let open = Walkable::new(tiles.clone(), Scratch::new(tiles.dimensions()));
            tiles
                .iter()
                .map(|t| (t.x, t.y, t.ground, open.contains(&(t.x, t.y))))
                .collect()
        };
        for rule in &content.game.as_ref().unwrap().realm.as_ref().unwrap().sites {
            if rule.role != SiteRole::Event {
                continue;
            }
            let name = &content.objects[&rule.kind].name;
            let mut world = World::in_domain(content.clone(), map.clone(), WorldDomain::Realm)?;
            world.allocate_site(rule)?;
            world.reserve_realm_events()?;
            let center = world.event_reserves[0].root.pos;
            let away = Pos { x: 8.5, y: 8.5 };
            let mut ids = vec![];
            // Only the first explored the site before its event.
            for seen in [center, away] {
                let mut ch = Character::fresh(content.get(crate::content::WIZARD)?)?;
                ch.id = ids.len() as i32 + 1;
                ch.account = ch.id;
                let id = world.enter(ch, None)?;
                world.players.get_mut(&id).unwrap().pos = seen;
                world.updates(id, true)?;
                world.players.get_mut(&id).unwrap().pos = away;
                world.updates(id, false)?;
                ids.push(id);
            }
            let check = |world: &World, id: i32| -> Result<Arc<Tiles>> {
                let tiles = world.player_view(1, id, 0)?.tiles;
                let rebuilt = Tiles::new(
                    Geometry::new(
                        (world.map.width, world.map.height),
                        world.map.cells.iter().map(|c| c.ground).collect(),
                        &content.grounds,
                    ),
                    world.players[&id].tiles.iter().copied(),
                );
                assert!(
                    known(&tiles) == known(&Arc::new(rebuilt)),
                    "{name}: player {id} navigates by stale ground"
                );
                Ok(tiles)
            };
            let before = check(&world, ids[0])?;
            let old = known(&before);
            check(&world, ids[1])?;
            world.event_waiting = Some(1);
            world.event_choice = Some(rule.kind);
            let EventAdmission::Spawned(_) = world.earn_realm_event(1)? else {
                bail!("{name} did not summon");
            };
            let after = check(&world, ids[0])?;
            assert!(known(&before) == old, "{name} repainted a held snapshot");
            // A new identity is what makes a bot reread hazards on ground it had already explored.
            assert_eq!(before.version() == after.version(), old == known(&after));
            check(&world, ids[1])?;
            for id in &ids {
                world.players.get_mut(id).unwrap().pos = center;
            }
            // Long enough for the PlaceMap arenas that bosses lay after they appear.
            for _ in 0..60 {
                world.now += 50;
                world.xml_step()?;
                for &id in &ids {
                    world.updates(id, false)?;
                    check(&world, id)?;
                }
            }
            for id in ids {
                assert_eq!(world.players[&id].view_tiles.borrow().rebuilds, 1, "{name}");
            }
        }
        let logged = std::fs::read_to_string(&log)?;
        std::fs::remove_file(log)?;
        assert!(logged.contains("summoned a Realm event"));
        Ok(())
    }

    #[test]
    fn pending_event_does_not_withhold_other_quest_credit() {
        let content = Arc::new(crate::world::test_content());
        let map = Map {
            elevation: None,
            width: 8,
            height: 8,
            cells: vec![
                crate::content::Cell {
                    ground: 0x18,
                    object: None,
                    config: String::new(),
                    terrain: 0,
                    region: 0,
                };
                64
            ],
            spawns: vec![(4.5, 4.5)],
        };
        let mut world = World::new(content, Arc::new(map)).unwrap();
        world.event_waiting = Some(1);
        assert!(matches!(
            world.earn_realm_event(2).unwrap(),
            EventAdmission::Miss
        ));
        assert_eq!(world.event_waiting, Some(1));
    }

    #[test]
    fn event_footprints_stay_inland_on_every_layout() -> Result<()> {
        let content = Arc::new(crate::world::test_content());
        for source in crate::terrain::realms::linked_sources(&content)? {
            let name = source.name().to_owned();
            let directory =
                Directory::configured(content.clone(), 16, 1793, Some(1793), vec![source], 1)?;
            let world = &directory.worlds[&-3];
            for event in &world.event_reserves {
                let rule = world.xml_game().named_site(event.root.kind).unwrap();
                // The Hermit's island is authored water, placed by its own rule.
                if rule.island.is_some() {
                    continue;
                }
                let a = event.site.area;
                for (x, y) in
                    (a.x..a.x + a.width).flat_map(|x| (a.y..a.y + a.height).map(move |y| (x, y)))
                {
                    let terrain = world.map.cell(x as f32, y as f32).unwrap().terrain;
                    assert!(
                        terrain == 0 || rule.terrains.contains(&terrain),
                        "{name}: {:#x} covers terrain {terrain} at {x},{y}",
                        event.root.kind
                    );
                }
            }
        }
        Ok(())
    }
    #[test]
    fn event_sites_accept_inland_biomes_and_reject_lowlands_and_shore() {
        let content = Arc::new(crate::world::test_content());
        let mut map = Map {
            elevation: Some(vec![200; 256 * 256].into()),
            width: 256,
            height: 256,
            cells: vec![
                crate::content::Cell {
                    ground: 0x18,
                    object: None,
                    config: String::new(),
                    terrain: 0,
                    region: 0,
                };
                256 * 256
            ],
            spawns: vec![(8.5, 8.5)],
        };
        for terrain in 0..=12 {
            for cell in &mut map.cells {
                cell.terrain = terrain;
            }
            for (kinds, copies) in [
                (&[0xd56, 0xd59, 0xd5f][..], 2),
                (&[0xd54][..], 1),
                (&[0xd50][..], 1),
            ] {
                let mut world =
                    World::in_domain(content.clone(), Arc::new(map.clone()), WorldDomain::Realm)
                        .unwrap();
                world.rng = rand::rngs::StdRng::seed_from_u64(1370);
                let result = (|| -> Result<()> {
                    for _ in 0..copies {
                        for &kind in kinds {
                            let rule = content.game.as_ref().unwrap().named_site(kind).unwrap();
                            world.allocate_site(rule)?;
                        }
                    }
                    Ok(())
                })();
                if !(1..=7).contains(&terrain) {
                    let error = result.unwrap_err();
                    assert!(
                        format!("{error:#}").contains("selected habitat"),
                        "{error:#}"
                    );
                    assert!(world.event_sites.is_empty());
                    continue;
                }
                result.unwrap_or_else(|error| {
                    panic!("event kinds {kinds:x?} refused inland terrain {terrain}: {error:#}")
                });
                for kind in kinds {
                    let roots: Vec<_> = world
                        .entities
                        .values()
                        .filter(|e| e.kind == *kind)
                        .collect();
                    assert_eq!(roots.len(), copies);
                    for root in roots {
                        assert_eq!(
                            world.map.cell(root.pos.x, root.pos.y).unwrap().terrain,
                            terrain
                        );
                        assert!(root.hp > 0);
                    }
                }
                world.reserve_realm_events().unwrap();
                assert_eq!(world.event_reserves.len(), kinds.len() * copies);
                assert!(world.event_sites.is_empty());
                assert!(!world.entities.values().any(|e| kinds.contains(&e.kind)));
                for event in &world.event_reserves {
                    assert_eq!(event.root.quest, Some(event.root.id));
                    assert!(event.root.hp > 0);
                }
                println!(
                    "terrain={terrain} kinds={kinds:x?}: prepared and reserved {} living events",
                    kinds.len() * copies
                );
            }
        }
    }
}
