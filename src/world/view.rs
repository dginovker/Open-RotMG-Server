use super::*;

#[derive(Default)]
pub(super) struct Terrain {
    pub(super) tiles: Arc<crate::navigation::Tiles>,
    pub(super) rebuilds: u64,
    pub(super) incremental_tiles: u64,
    pub(super) cloned_snapshot_tiles: u64,
}
impl Terrain {
    pub(super) fn discover(
        &mut self,
        geometry: Option<&Arc<crate::navigation::Geometry>>,
        points: &[(i16, i16, u8)],
        known: usize,
    ) {
        if points.is_empty() || !self.tiles.initialized() {
            return;
        }
        assert_eq!(
            self.tiles.len() + points.len(),
            known,
            "navigation discovery delta missing"
        );
        Arc::make_mut(&mut self.tiles).discover(
            geometry.expect("navigation producer missing geometry"),
            points.iter().map(|&(x, y, _)| (x, y)),
        );
        self.incremental_tiles += points.len() as u64;
    }
}
impl World {
    /// Reads every cell of the map, so only `paint_ground` may change ground once this exists.
    pub(super) fn navigation_geometry(&self) -> &Arc<crate::navigation::Geometry> {
        self.navigation_geometry.get_or_init(|| {
            let started = crate::performance::Measure::start();
            let geometry = crate::navigation::Geometry::new(
                (self.map.width, self.map.height),
                self.map.cells.iter().map(|c| c.ground).collect(),
                &self.content.grounds,
            );
            tracing::info!(world = %self.name, width = self.map.width, height = self.map.height,
                elapsed_us = started.finish().wall.as_micros() as u64, "navigation geometry built");
            geometry
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Session {
    pub world: i32,
    pub player: i32,
    pub account: i32,
    pub character: i32,
}

#[derive(Clone, Debug, Serialize)]
pub struct ObservedDungeonEntry {
    // A globally allocated source actor can complete only one departure; no destination identity leaks.
    pub sequence: i32,
    pub source_world: i32,
    pub portal: i32,
    pub portal_kind: u16,
    pub entrant: i32,
    pub account: i32,
    pub name: String,
    pub observed_ms: u64,
    pub expires_ms: u64,
}

#[derive(Serialize)]
pub struct PlayerView {
    pub inputs: Option<super::bot_inputs::Inputs>,
    pub session: Session,
    pub tick: u64,
    pub time_ms: u64,
    #[serde(skip)]
    pub(crate) clock_at: Instant,
    #[serde(skip)]
    pub(crate) bot_damage_3s: i64,
    #[serde(skip)]
    pub(crate) volley_margin_ms: Arc<AtomicU64>,
    #[serde(skip)]
    pub(crate) recent_market_peers: Vec<i32>,
    pub elapsed_ms: u64,
    pub position: Pos,
    pub quest: Option<i32>,
    /// Dungeon tags this player was notified of, which light the native key display.
    pub announced: BTreeSet<String>,
    pub map: MapInfo,
    pub character: OwnCharacter,
    pub lifecycle: Lifecycle,
    pub tiles: Arc<crate::navigation::Tiles>,
    pub objects: Vec<VisibleObject>,
    pub player_markers: Vec<PlayerMarker>,
    pub projectiles: Vec<VisibleProjectile>,
    pub throws: Vec<VisibleThrow>,
    pub dungeon_entries: Vec<ObservedDungeonEntry>,
}
#[derive(Default, Serialize)]
pub struct MapInfo {
    pub name: String,
    #[serde(skip)]
    pub template: Option<String>,
    pub width: i32,
    pub height: i32,
    pub allow_teleport: bool,
    /// Rooms out of sight stay black, unlike open maps where everything near is drawn.
    #[serde(skip)]
    pub dark_rooms: bool,
    /// Which Realm map this is; 2012 players recognized each one.
    pub layout: Option<String>,
    /// Where this map's Godlands are, for veterans who played it before; not drawn on the minimap.
    #[serde(skip)]
    pub godlands: Arc<Vec<Pos>>,
    #[serde(skip)]
    pub godland_route: Arc<Vec<Pos>>,
    #[serde(skip)]
    pub godland_tiles: Arc<BTreeSet<(i16, i16)>>,
}
#[derive(Default, Serialize)]
pub struct OwnCharacter {
    pub conditions: i32,
    pub class: u16,
    pub level: i32,
    pub experience: i32,
    pub fame: i32,
    pub hp: i32,
    pub mp: i32,
    /// The air bar the client draws in Ocean Trench, 0 to 100; -1 where there is none.
    pub oxygen: i32,
    pub stats: [i32; 8],
    pub base_stats: [i32; 8],
    pub items: Vec<i32>,
    pub inventory_revision: i32,
    pub pirate_caves: u64,
    pub clears: [u64; crate::dungeon::DUNGEONS.len()],
    pub snake_pits: u64,
    pub ability_ready_ms: u64,
    pub pet_kind: Option<u16>,
}
#[derive(Default, Serialize)]
pub struct Lifecycle {
    pub alive: bool,
    pub death_pending: bool,
    pub departing: bool,
    pub busy: bool,
    pub quarantined: bool,
    pub output: OutputState,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    #[default]
    Detached,
    Live,
    Lost(&'static str),
}
impl Lifecycle {
    /// Why this session can no longer be played, if it cannot.
    pub(crate) fn ended(&self) -> Option<&'static str> {
        match self.output {
            OutputState::Detached => Some("output detached"),
            OutputState::Lost(cause) => Some(cause),
            OutputState::Live if self.departing => Some("departing"),
            OutputState::Live if self.quarantined => Some("quarantined after a failed save"),
            OutputState::Live => None,
        }
    }
}
#[derive(Clone, Serialize)]
pub struct Tile {
    pub x: i16,
    pub y: i16,
    pub ground: u8,
    pub ground_speed: f32,
}
#[derive(Clone, Debug, Serialize)]
pub struct PlayerMarker {
    pub id: i32,
    pub account: i32,
    pub name: String,
    pub position: Pos,
}
#[derive(Serialize)]
pub struct VisibleObject {
    pub id: i32,
    // Entity IDs change on travel and death; acquaintances bind the public account identity.
    pub account: Option<i32>,
    pub kind: u16,
    pub name: String,
    pub position: Pos,
    pub hp: i32,
    pub max_hp: i32,
    pub level: Option<i32>,
    pub equipped: Vec<i32>,
    pub contents: Vec<i32>,
    pub blocks: bool,
    pub usable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition_mask: Option<i32>,
}
/// A lobbed bomb's landing circle, shown to 2012 players by the throw effect before it lands.
#[derive(Clone, Serialize)]
pub struct VisibleThrow {
    #[serde(skip)]
    pub(crate) source_kind: u16,
    pub position: Pos,
    pub radius: f32,
    pub damage: i32,
    pub lands_ms: u64,
}
#[derive(Serialize)]
pub struct VisibleProjectile {
    #[serde(skip)]
    pub(crate) source_kind: u16,
    #[serde(skip)]
    pub(crate) already_hit_player: bool,
    pub owner: i32,
    pub id: u8,
    pub start: Pos,
    pub position: Pos,
    pub angle: f32,
    /// Time since the client drew the shot leaving its owner.
    pub age_ms: f32,
    pub damage: i32,
    #[serde(flatten, serialize_with = "drawn")]
    pub spec: crate::content::Projectile,
}
// The moderation collector rejects audited shots unless `lifetime` keeps its name; view readers know it as `lifetime_ms`.
fn drawn<S: serde::Serializer>(
    spec: &crate::content::Projectile,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Drawn<'a> {
        #[serde(flatten)]
        spec: &'a crate::content::Projectile,
        lifetime_ms: f32,
    }
    let lifetime_ms = spec.lifetime;
    Drawn { spec, lifetime_ms }.serialize(serializer)
}

impl PlayerView {
    /// A saved character between sessions, for judging what it owns by live rules.
    pub(crate) fn offline(ch: &Character, content: &Content, clock_at: Instant) -> Result<Self> {
        Ok(Self {
            inputs: None,
            session: Session {
                world: 0,
                player: 0,
                account: ch.account,
                character: ch.id,
            },
            tick: 0,
            time_ms: 0,
            clock_at,
            bot_damage_3s: 0,
            volley_margin_ms: Arc::default(),
            recent_market_peers: vec![],
            elapsed_ms: 0,
            position: Pos { x: 0., y: 0. },
            quest: None,
            announced: BTreeSet::new(),
            map: MapInfo::default(),
            character: OwnCharacter {
                class: ch.class,
                level: ch.level,
                stats: ch.effective(content)?,
                base_stats: ch.base,
                items: ch.items.clone(),
                oxygen: -1,
                ..OwnCharacter::default()
            },
            lifecycle: Lifecycle::default(),
            tiles: Arc::default(),
            objects: vec![],
            player_markers: vec![],
            projectiles: vec![],
            throws: vec![],
            dungeon_entries: vec![],
        })
    }
}
impl Directory {
    pub fn player_view(&self, id: i32) -> Result<PlayerView> {
        let scope = self.location(id)?;
        self.worlds[&scope].player_view(scope, id, self.tick * 50)
    }
}
impl super::Handle {
    pub(crate) async fn with_player_view<T: Send + 'static>(
        &self,
        id: i32,
        prepare: impl FnOnce(&mut World, PlayerView) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let routing = self.routing.clone();
        self.call_scoped(move |world, scope| {
            let view = world.player_view(
                scope,
                id,
                routing.tick.load(std::sync::atomic::Ordering::Acquire) * 50,
            )?;
            prepare(world, view)
        })
        .await
    }
    pub async fn player_view(&self, id: i32) -> Result<PlayerView> {
        let routing = self.routing.clone();
        self.for_player(id)
            .call_scoped(move |world, scope| {
                world.player_view(
                    scope,
                    id,
                    routing.tick.load(std::sync::atomic::Ordering::Acquire) * 50,
                )
            })
            .await
    }
}
impl World {
    pub(crate) fn player_view(&self, scope: i32, id: i32, elapsed_ms: u64) -> Result<PlayerView> {
        let started = crate::performance::Measure::start();
        let w = self;
        let p = w.players.get(&id).context("view player missing")?;
        // `known` already holds this tick's visibility; recomputing it for every bot poll cost ~13% of world CPU.
        let objects = p
            .known
            .iter()
            .filter(|entity| **entity != id)
            .filter_map(|entity| {
                if let Some(q) = w.players.get(entity) {
                    return (q.pos.distance(p.pos) < 20.).then(|| {
                        Ok(VisibleObject {
                            id: *entity,
                            account: Some(q.character.account),
                            kind: q.character.class,
                            name: q.character.name.clone(),
                            position: q.pos,
                            hp: q.character.hp,
                            max_hp: q.effective(&w.content, w.now)?[0],
                            level: Some(q.character.level),
                            equipped: q.character.items[..4].to_vec(),
                            contents: vec![],
                            blocks: false,
                            usable: true,
                            condition_mask: Some(
                                q.conditions(w.now) | if q.paused { 1 << 20 } else { 0 },
                            ),
                        })
                    });
                }
                let e = w.entities.get(entity)?;
                let object = &w.content.objects[&e.kind];
                Some(Ok(VisibleObject {
                    id: *entity,
                    account: None,
                    kind: e.kind,
                    name: e.name.clone(),
                    position: e.pos,
                    hp: e.hp,
                    max_hp: object.hp,
                    level: None,
                    equipped: vec![],
                    contents: e.items.clone(),
                    blocks: object.blocks,
                    usable: !e
                        .extra_stats
                        .iter()
                        .any(|(kind, value)| *kind == 37 && *value == 0),
                    condition_mask: Some(e.conditions(w.now)),
                }))
            })
            .collect::<Result<Vec<_>>>()?;
        let tiles = {
            let mut cache = p.view_tiles.borrow_mut();
            if !cache.tiles.initialized() {
                let refreshing = crate::performance::Measure::start();
                cache.rebuilds += 1;
                cache.tiles = Arc::new(crate::navigation::Tiles::new(
                    w.navigation_geometry().clone(),
                    p.tiles.iter().copied(),
                ));
                w.performance
                    .borrow_mut()
                    .work("terrain_rebuild", refreshing);
            }
            ensure!(
                cache.tiles.len() == p.tiles.len(),
                "navigation knowledge missed discovery delta"
            );
            let here = (p.pos.x as i16, p.pos.y as i16);
            ensure!(
                cache.tiles.ground(here).is_none_or(|known| {
                    w.map
                        .cell(p.pos.x, p.pos.y)
                        .is_some_and(|c| c.ground == known)
                }),
                "navigation ground at {here:?} differs from the map"
            );
            cache.tiles.clone()
        };
        // A newly discovered shooter does not reveal its earlier, unreceived shots.
        let projectiles = w
            .bullets
            .iter()
            .filter(|b| {
                b.pos.distance(p.pos) < 20.
                    && (p.known_since.get(&b.owner)).is_some_and(|since| b.born > *since)
            })
            .map(|b| VisibleProjectile {
                source_kind: b.source_kind,
                already_hit_player: b.hit.contains(&id),
                owner: b.owner,
                id: b.id,
                start: b.start,
                position: b.pos,
                angle: b.angle,
                age_ms: (w.now - b.born) as f32,
                damage: b.damage,
                spec: b.spec.clone(),
            })
            .collect();
        let throws = w
            .xml
            .blasts
            .iter()
            .filter(|g| g.pos.distance(p.pos) < 20.)
            .map(|g| VisibleThrow {
                source_kind: g.kind,
                position: g.pos,
                radius: g.radius,
                damage: g.damage,
                lands_ms: g.at,
            })
            // A bomb lying on the ground bursts a fixed time after it was seen to land.
            .chain(objects.iter().filter_map(|o| {
                let (fuse, shots, shot) = w.content.game.as_ref()?.fuse(o.kind)?;
                let bomb = VisibleThrow {
                    source_kind: o.kind,
                    position: o.position,
                    radius: 0.4,
                    damage: shots * w.content.objects[&o.kind].projectiles[&shot].max,
                    lands_ms: p.known_since[&o.id] + fuse,
                };
                (bomb.lands_ms >= w.now).then_some(bomb)
            }))
            .collect();
        let view = PlayerView {
            inputs: p
                .inputs
                .clone()
                .filter(|_| p.active() && p.live_actions_unlocked()),
            session: Session {
                world: scope,
                player: id,
                account: p.character.account,
                character: p.character.id,
            },
            tick: w.tick,
            time_ms: w.now,
            clock_at: w.clock.now(),
            bot_damage_3s: if p.controller == Controller::Autonomous {
                p.damage_in_window(w.now, 3000)
            } else {
                0
            },
            volley_margin_ms: p.volley_margin_ms.clone(),
            recent_market_peers: w
                .recent_market_pairs
                .iter()
                .filter(|(_, until)| **until > w.now)
                .filter_map(|([a, b], _)| {
                    if *a == p.character.account {
                        Some(*b)
                    } else if *b == p.character.account {
                        Some(*a)
                    } else {
                        None
                    }
                })
                .collect(),
            elapsed_ms,
            position: p.pos,
            quest: p.quest.filter(|quest| p.known.contains(quest)),
            announced: p.announced.clone(),
            map: MapInfo {
                name: w.name.clone(),
                template: w.template_id().map(str::to_owned),
                width: w.map.width,
                height: w.map.height,
                allow_teleport: w.allow_teleport(),
                dark_rooms: w.room_sight_world(),
                layout: w.realm_layout.clone(),
                godlands: w.godlands.clone(),
                godland_route: w.godland_route.clone(),
                godland_tiles: w.godland_tiles.clone(),
            },
            character: OwnCharacter {
                conditions: p.conditions(w.now) | if p.paused { 1 << 20 } else { 0 },
                class: p.character.class,
                level: p.character.level,
                experience: p.character.exp,
                fame: p.character.fame,
                hp: p.character.hp,
                mp: p.character.mp,
                oxygen: p.oxygen,
                stats: p.effective(&w.content, w.now)?,
                base_stats: p.character.base,
                items: p.character.items.clone(),
                inventory_revision: p.character.revision,
                pirate_caves: p.character.pirate_caves,
                clears: p.character.clears(),
                snake_pits: p.character.dungeons[0],
                ability_ready_ms: w
                    .now
                    .checked_add(p.ability_ready_ms.saturating_sub(w.ability_clock_ms()?))
                    .context("ability view cooldown overflow")?,
                pet_kind: p.character.pet_kind,
            },
            lifecycle: Lifecycle {
                alive: p.character.alive,
                death_pending: p.death_pending,
                departing: p.departing,
                busy: !p.live_actions_unlocked(),
                quarantined: p.persistence_failure.is_some(),
                output: match &p.tx {
                    None => OutputState::Detached,
                    Some(tx) => match *tx.lost.borrow() {
                        Some(cause) => OutputState::Lost(cause),
                        None if tx.packets.is_closed() => OutputState::Lost("output_queue_closed"),
                        None => OutputState::Live,
                    },
                },
            },
            tiles,
            objects,
            player_markers: w
                .player_markers(id)
                .map(|(id, q)| PlayerMarker {
                    id,
                    account: q.character.account,
                    name: q.character.name.clone(),
                    position: q.pos,
                })
                .collect(),
            projectiles,
            throws,
            dungeon_entries: p
                .dungeon_entries
                .iter()
                .filter(|e| {
                    e.expires_ms > elapsed_ms
                        && e.source_world == scope
                        && dungeon_entry::observing(p)
                        && w.owner.is_none()
                        && w.guild.is_none()
                        && p.known.contains(&e.portal)
                        && w.entities.get(&e.portal).is_some_and(|portal| {
                            portal.published
                                && portal.kind == e.portal_kind
                                && portal.conditions(w.now)
                                    & crate::condition::bit(crate::condition::INVISIBLE)
                                    == 0
                        })
                })
                .cloned()
                .collect(),
        };
        w.performance.borrow_mut().work("perception", started);
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::condition::{BERSERK, SICK, bit};
    #[test]
    fn bot_view_reuses_the_ticks_visibility() {
        let (mut world, player) = super::super::movement_tests::fixture(0x18, false);
        let pos = world.players[&player].pos;
        let near = world
            .spawn_entity(
                0x602,
                Pos {
                    x: pos.x + 2.,
                    y: pos.y,
                },
                vec![],
            )
            .unwrap();
        world
            .spawn_entity(
                0x602,
                Pos {
                    x: pos.x + 22.,
                    y: pos.y,
                },
                vec![],
            )
            .unwrap();
        world.updates(player, true).unwrap();
        let seen = |w: &World| -> Vec<i32> {
            w.player_view(1, player, 0)
                .unwrap()
                .objects
                .iter()
                .map(|o| o.id)
                .collect()
        };
        assert_eq!(seen(&world), vec![near]);
        world.remove_entity(near);
        assert!(seen(&world).is_empty());
    }

    #[test]
    fn bot_view_times_a_bomb_from_when_it_was_seen_to_land() {
        let (mut world, player) = super::super::movement_tests::fixture(0x18, false);
        world
            .spawn_entity(0x978, world.players[&player].pos, vec![])
            .unwrap();
        world.updates(player, true).unwrap();
        let throws = world.player_view(1, player, 0).unwrap().throws;
        assert_eq!(throws.len(), 1);
        assert_eq!(
            (throws[0].lands_ms, throws[0].damage),
            (world.now + 1000, 1200)
        );
    }

    #[test]
    fn bot_view_keeps_the_shots_of_a_dead_shooter() {
        let (mut world, player) = super::super::movement_tests::fixture(0x18, false);
        let pos = world.players[&player].pos;
        let shooter = world.spawn_entity(0x978, pos, vec![]).unwrap();
        world.updates(player, true).unwrap();
        world.now += 50;
        world.emit_enemy_shots(shooter, vec![(0, 0.)]);
        world.remove_entity(shooter);
        world.updates(player, false).unwrap();
        let view = world.player_view(1, player, 0).unwrap();
        assert_eq!(view.projectiles.len(), 1);
        let drawn = serde_json::to_value(&view.projectiles[0]).unwrap();
        let audited = serde_json::to_value(&view.projectiles[0].spec).unwrap();
        assert_eq!(drawn["lifetime_ms"], audited["lifetime"]);
        assert!(audited["lifetime"].is_number());
        world.bullets.clear();
        let other = world.spawn_entity(0x602, pos, vec![]).unwrap();
        world.updates(player, false).unwrap();
        world.remove_entity(other);
        world.updates(player, false).unwrap();
        assert!(!world.players[&player].known_since.contains_key(&shooter));
    }

    #[test]
    fn bot_minimap_stops_offering_a_dead_peer() {
        let (mut world, observer) = super::super::movement_tests::fixture(0x18, false);
        let mut character = world.players[&observer].character.clone();
        character.id += 1;
        character.account += 1;
        let target = world.enter(character, None).unwrap();
        world.updates(observer, true).unwrap();
        let sees_target = |w: &World| {
            w.player_view(1, observer, 0)
                .unwrap()
                .player_markers
                .iter()
                .any(|p| p.id == target)
        };
        assert!(sees_target(&world));
        world.players.get_mut(&target).unwrap().character.hp = 0;
        assert!(!sees_target(&world));
    }

    #[tokio::test]
    async fn local_support_public_conditions_and_actual_ability_benefits() {
        let content = Arc::new(crate::world::test_content());
        let map =
            Arc::new(Map::load(std::path::Path::new("data/tutorial.wmap"), &content).unwrap());
        let store = crate::store::Store::open(std::path::Path::new(":memory:"), &content).unwrap();
        let mut w = World::new(content, map).unwrap();
        for id in w.entities.keys().copied().collect::<Vec<_>>() {
            w.remove_entity(id);
        }
        let map = Arc::make_mut(&mut w.map);
        map.spawns = vec![(10.5, 10.5)];
        for cell in &mut map.cells {
            cell.ground = 0x61;
            cell.object = None;
        }
        let mut ids = Vec::new();
        for (name, class) in [
            ("support-priest", crate::content::PRIEST),
            ("support-peer", crate::content::WIZARD),
            ("support-warrior", 0x031d),
        ] {
            let account = store.list(name.into()).await.unwrap();
            let character = store
                .create_prepared(account.id, w.content.get(class).unwrap(), None)
                .await
                .unwrap();
            ids.push(w.enter(character, None).unwrap());
        }
        let (caster, peer) = (ids[0], ids[1]);
        let origin = w.players[&caster].pos;
        w.players.get_mut(&peer).unwrap().pos = Pos {
            x: origin.x + 4.,
            y: origin.y,
        };
        w.apply_condition(peer, SICK, 10000).unwrap();
        w.players.get_mut(&peer).unwrap().paused = true;
        assert!(
            w.player_view(1, caster, 0)
                .unwrap()
                .objects
                .iter()
                .all(|o| o.id != peer),
            "unknown peer stays unknown"
        );
        w.players.get_mut(&caster).unwrap().known.insert(peer);
        let view = w.player_view(1, caster, 0).unwrap();
        let mask = view
            .objects
            .iter()
            .find(|o| o.id == peer)
            .unwrap()
            .condition_mask
            .unwrap();
        let stats = w.stats(peer, caster).unwrap();
        let mut r = crate::wire::Reader::new(&stats);
        r.i32().unwrap();
        r.f32().unwrap();
        r.f32().unwrap();
        let count = r.i16().unwrap();
        let mut public_mask = None;
        for _ in 0..count {
            let kind = r.u8().unwrap();
            let value = r.i32().unwrap();
            if kind == 29 {
                public_mask = Some(value);
                break;
            }
        }
        assert_eq!(Some(mask), public_mask);
        assert_eq!(mask, bit(SICK) | (1 << 20));
        w.players.get_mut(&peer).unwrap().pos.x = origin.x + 30.;
        assert!(
            w.player_view(1, caster, 0)
                .unwrap()
                .objects
                .iter()
                .all(|o| o.id != peer),
            "known but invisible peer stays absent"
        );
        let p = w.players.get_mut(&peer).unwrap();
        p.pos.x = origin.x + 4.;
        p.paused = false;
        p.statuses.clear();
        p.character.hp -= 50;
        let before = p.character.hp;
        for (caster, kind) in [(ids[0], 0xa31), (ids[2], 0xa66)] {
            let p = w.players.get_mut(&caster).unwrap();
            p.character.mp = 200;
            p.character.items[1] = kind;
            p.ability_ready_ms = 0;
            let mp = p.character.mp;
            let item = w.content.get(kind as u16).unwrap().clone();
            let slot = crate::world::Slot {
                object: caster,
                slot: 1,
                kind,
            };
            w.activate_ability(caster, slot, &item, origin).unwrap();
            assert_eq!(w.players[&caster].character.mp, mp - item.mana_cost);
            assert!(w.players[&caster].ability_ready_ms > 0);
            if kind == 0xa31 {
                assert_eq!(w.players[&peer].character.hp, before + 50);
            } else {
                assert_ne!(w.players[&peer].conditions(w.now) & bit(BERSERK), 0);
            }
        }
    }
}
