use crate::{
    content::Content,
    wire::{self, Packet, Reader},
    world::{
        Action, Pos, Slot,
        view::{OutputState, PlayerView, VisibleObject},
    },
};
use anyhow::{Context, Result, ensure};
use rand::{Rng, SeedableRng, seq::IteratorRandom};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex},
};

pub(crate) mod adventures;
mod calls;
pub(crate) mod cctv;
mod cellar;
mod chatter;
mod combat;
mod composer;
mod conversation;
mod crowds;
pub(crate) mod dialogue;
mod director;
mod dodge;
pub(crate) use director::HUMAN_HEADROOM;
mod entries;
mod escort;
mod events;
mod intentions;
mod locker;
mod lore;
mod oryx;

mod bands;
mod bosses;
pub(crate) use bands::REMEMBERED as REMEMBERED_GODLANDS;
mod holiday;
mod persona;
mod plan;
mod progression;
pub(crate) mod pursuits;
#[cfg(test)]
mod quest_tests;
mod quests;
mod rally;
mod refusals;
#[cfg(test)]
mod boss_lab;
#[cfg(test)]
mod trial_tests;

mod realms;

mod social;
mod tomb;

/// Who a bot is: identity, temperament and skill. Built from `persona::PERSONAS`.
#[derive(Clone, Copy)]
struct Profile {
    // Keep persisted registry keys independent of the names visible to players.
    identity: &'static str,
    // Guest catalog selectors are not account-visible names.
    name: &'static str,
    recovery: f32,
    resources: f32,
    companions: f32,
    reaction: u64,
    attention: usize,
    velocity_step: f32,
    directions: usize,
    pickup_clearance: f32,
    knows_blue: bool,
    knows_minimap: bool,
    stars: i32,
    role: persona::Role,
    /// Holds a trader seat for this whole login: Nexus and own Vault only.
    seated: bool,
}
impl Profile {
    fn is_guest(&self) -> bool {
        self.identity.starts_with("guest:v1:")
    }
}

#[cfg(test)]
const ARCHETYPES: [Profile; 6] = [
    Profile {
        identity: "Bayleaf",
        name: "Triceps",
        recovery: 0.62,
        resources: 4.0,
        companions: 3.0,
        reaction: 6,
        attention: 4,
        velocity_step: 1.0,
        directions: 8,
        pickup_clearance: 1.3,
        knows_blue: true,
        knows_minimap: true,
        stars: 20,
        role: persona::Role::Grinder,
        seated: false,
    },
    Profile {
        identity: "Mossy",
        name: "Biceps",
        recovery: 0.35,
        resources: 8.0,
        companions: 3.0,
        reaction: 4,
        attention: 8,
        velocity_step: 0.25,
        directions: 16,
        pickup_clearance: 0.8,
        knows_blue: false,
        knows_minimap: true,
        stars: 20,
        role: persona::Role::Grinder,
        seated: false,
    },
    Profile {
        identity: "Trellis",
        name: "BattleCrus",
        recovery: 0.48,
        resources: 3.0,
        companions: 8.0,
        reaction: 5,
        attention: 2,
        velocity_step: 2.0,
        directions: 8,
        pickup_clearance: 1.05,
        knows_blue: false,
        knows_minimap: false,
        stars: 20,
        role: persona::Role::Grinder,
        seated: false,
    },
    Profile {
        identity: "Juniper",
        name: "Kadabu",
        recovery: 0.55,
        resources: 3.0,
        companions: 7.0,
        reaction: 5,
        attention: 6,
        velocity_step: 0.5,
        directions: 16,
        pickup_clearance: 1.5,
        knows_blue: true,
        knows_minimap: true,
        stars: 20,
        role: persona::Role::Grinder,
        seated: false,
    },
    Profile {
        identity: "Reed",
        name: "ExElite",
        recovery: 0.42,
        resources: 4.0,
        companions: 5.0,
        reaction: 6,
        attention: 3,
        velocity_step: 2.0,
        directions: 4,
        pickup_clearance: 0.65,
        knows_blue: false,
        knows_minimap: false,
        stars: 20,
        role: persona::Role::Grinder,
        seated: false,
    },
    Profile {
        identity: "Bramble",
        name: "Pixl",
        recovery: 0.38,
        resources: 6.0,
        companions: 6.0,
        reaction: 4,
        attention: 5,
        velocity_step: 1.0,
        directions: 8,
        pickup_clearance: 0.95,
        knows_blue: false,
        knows_minimap: true,
        stars: 20,
        role: persona::Role::Grinder,
        seated: false,
    },
];
#[derive(Clone, Debug, PartialEq, Eq)]
enum Goal {
    Recover,
    Remedy(i32),
    Dodge,
    Breathe(i16, i16),
    Fight(i32),
    Hunt(i32),
    Venture,
    Bank(i32),
    Break(i32),
    Loot(i32),
    Follow(i32),
    Gather(i32),
    Portal(i32),
    Revisit(i16, i16),
    Survey(i16, i16),
    Explore(i16, i16),
    Linger,
    NexusNoRoom,
    Wait,
}
#[derive(Debug)]
enum Journey {
    Portal(i32),
    Nexus,
    Regroup(i32),
}
struct Decision {
    goal: Goal,
    movement: Option<Pos>,
    aim: Option<Pos>,
    item: Option<Action>,
    journey: Option<Journey>,
    chat: Option<&'static str>,
}
/// What a bot is doing for the next while; reflexes may interrupt any of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Activity {
    Busy,
    Survive,
    Trade,
    Equip,
    Event,
    Consume,
    Social,
    Bank,
    Linger,
    Call,
    Adventure,
}
impl std::fmt::Display for Activity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "busy",
            Self::Survive => "surviving",
            Self::Trade => "trading",
            Self::Equip => "sorting gear",
            Self::Event => "at an event",
            Self::Consume => "using items",
            Self::Social => "socializing",
            Self::Bank => "banking",
            Self::Linger => "hanging out in Nexus",
            Self::Call => "answering a call",
            Self::Adventure => "adventuring",
        })
    }
}
/// One decision's shared perception, computed once and read by reflexes and activities.
struct Scene<'a> {
    enemies: Vec<&'a crate::world::view::VisibleObject>,
    nearest: Option<&'a crate::world::view::VisibleObject>,
    quarry: Option<&'a crate::world::view::VisibleObject>,
    perception: combat::Perception,
    inspecting: bool,
    range: f32,
    /// How far off to fight.
    reach: f32,
    passes_cover: bool,
    health: f32,
    threatened: bool,
    /// Hardest hit faced in the last half minute, after own defense.
    hit: i32,
    retreat: bool,
    outmatched: bool,
    grid: Arc<Grid>,
    remedy: Option<&'a crate::world::view::VisibleObject>,
    /// The vent to breathe at now and the way there.
    air: Option<(TilePoint, Vec<TilePoint>)>,
}
struct Brain {
    draft: Option<composer::Draft>,
    attention: composer::Attention,
    /// Whoever this player last asked something, and when that line appeared.
    asked: Option<(String, u64)>,
    clipboard: String,
    call_goal: Option<Goal>,
    aftermath: Option<events::Speech>,
    market_words: Option<(pursuits::market::Message, String)>,
    profile: Profile,
    activity: Activity,
    intent: serde_json::Value,
    mind: pursuits::Mind,
    group: Option<adventures::Adventure>,
    group_lost_since: Option<u64>,
    escort: escort::Escort,
    /// Something is about to hit this player, or it is drinking or healing right now.
    pressed: bool,
    /// The reply that could not be typed yet, by when it was asked for, and every reason logged so far.
    held: Option<(std::time::Instant, Vec<&'static str>)>,
    crowd: crowds::Crowd,
    offered: Option<adventures::Offer>,
    proposing: bool,
    session: (i32, i32, i32),
    last_tick: Option<u64>,
    decision_logged: bool,
    goal: Goal,
    /// Questions to everyone, by whom, and when this player's turn to answer comes.
    unanswered: VecDeque<(i32, Packet, u64)>,
    rng: rand::rngs::StdRng,
    heading: f32,
    /// The way this farmer travels the Godlands, kept between legs and taken from those it follows.
    course: f32,
    /// When this player last fought, looted or followed someone.
    engaged: u64,
    steering: Option<(i32, f32)>,
    /// The kept journey and its distance-proportional deadline (ms).
    /// The trip being followed: its goal, deadline and the destination chosen when it started.
    travel: Option<(Goal, u64, Pos)>,
    // The far target can outlive the bounded waypoint in Goal::Explore.
    nexus_explore_objective: Option<TilePoint>,
    /// Targets whose approach failed, until a time (ms); moving enemies defeat tile exclusion.
    unreachable: BTreeMap<i32, u64>,
    /// The kept cover wall, its last seen HP and when the attempt expires unless that HP drops.
    breaking: Option<(i32, i32, u64)>,
    loot_crossing: Option<i32>,
    /// From how near this player set out for each bag it had walked away from, how often since, and when last.
    loot_starts: BTreeMap<i32, (f32, u32, u64)>,
    /// The rest of the dungeon route being walked.
    trip: Vec<TilePoint>,
    /// Sprite World ground this player has looked at; the rest of its minimap might as well be black. None elsewhere.
    noticed: Option<Scratch>,
    /// The route is taking this player through damaging ground.
    wading: bool,
    hazard_movement: Option<Arc<Grid>>,
    shield: bosses::Shield,
    last_aim: u64,
    /// When a Tomb boss could last be shot.
    boss_clear: u64,
    /// The Sarcophagus being walked to, and where the quest arrow showed it.
    sarcophagus: Option<(i32, Pos)>,
    previous: Pos,
    entrance: Pos,
    paralyzed: Option<u64>,
    preparing: bool,
    /// When Oryx's last weakening ring was seen in the Wine Cellar.
    ring: Option<u64>,
    /// When the ability was last used in the Wine Cellar.
    cast: Option<u64>,
    /// Where this player stood a decision ago.
    before: Option<Pos>,
    /// Until when to walk on through fire that held this player up.
    pushing: u64,
    stationary: u64,
    destination: Option<Pos>,
    blocked: BTreeMap<(i16, i16), u64>,
    /// Stalls per destination tile and the last one, so a tile that keeps failing stays excluded longer.
    stalls: BTreeMap<(i16, i16), (u32, u64)>,
    /// Recent positions and steps, to catch travel that moves back and forth without getting anywhere.
    trail: VecDeque<(u64, Pos, Option<Pos>, Goal)>,
    /// The known edge a trip toward unseen ground is heading for, per target tile.
    edge: Option<(TilePoint, TilePoint)>,
    next_snapshot: u64,
    cover: BTreeMap<TilePoint, bool>,
    breakable: BTreeSet<TilePoint>,
    turrets: BTreeSet<TilePoint>,
    /// Middles of the green pools seen so far.
    pools: BTreeSet<TilePoint>,
    /// Until when to run through green pools, because no way leads round them.
    braving_pools: u64,
    /// Keys and coloured doors seen in Davy Jones's Locker.
    locks: BTreeMap<TilePoint, u16>,
    visits: BTreeMap<(i16, i16), u64>,
    /// Extra steps a tile is worth walking round for the fire expected on it.
    perils: HashMap<TilePoint, (u32, u64)>,
    /// Ocean Trench vents and the enemies last seen around each.
    vents: BTreeMap<TilePoint, u32>,
    /// Steps to walk past vents already used, which lie behind.
    breaths: BTreeMap<TilePoint, u32>,
    /// The vent chosen to breathe at.
    vent: Option<TilePoint>,

    companion: Option<i32>,
    calls: calls::Calls,
    entries: entries::Entries,
    agreement: Option<dialogue::Agreement>,
    conversation: Option<conversation::Conversation>,
    whispers: Option<conversation::Conversation>,
    /// What others said nearby and when.
    overheard: VecDeque<(u64, i32, String)>,
    /// A short line to say at the next chance, and until when it still makes sense.
    remark: Option<(String, u64)>,
    /// Since when each person has stayed close by.
    company: BTreeMap<i32, u64>,
    bonds: social::Bonds,
    /// The words it is looking for after a death.
    mourning: Option<dialogue::Pending>,
    invitation_until: u64,
    next_decision: u64,
    recover_until: u64,
    /// Where and when each enemy was last seen, its velocity, and how fast that turns.
    tracks: BTreeMap<i32, (Pos, u64, Pos, f32)>,
    next_teleport: u64,
    plan: plan::Plan,
    nexus_until: u64,
    nexus_spot: Option<Pos>,
    portal: Option<(i32, u64)>,
    hunting: Option<Pos>,
    /// Hardest hit seen and when; survives a brief loss of sight of the shooter.
    danger: (i32, u64),
    next_train_call: u64,
    /// When this session first wanted to end, so a fight in company can delay logging off only briefly.
    finishing_since: Option<u64>,
    /// Last logged Realm quest and whether it was worth joining.
    quest_interest: Option<(i32, bool)>,
    rally: rally::Rally,
    holiday: holiday::Holiday,
    last_encounter: u64,
    navigation: Option<Arc<Grid>>,
    navigation_version: Option<(u64, u64)>,
    ground_hazards: BTreeMap<TilePoint, i32>,
    ground_protection: BTreeSet<TilePoint>,
    crossable_hazards: Scratch,
    navigation_rebuilds: u64,
    navigation_reuses: u64,
    performance: Arc<Mutex<crate::performance::Window>>,
}
impl Brain {
    fn new(profile: Profile, view: &PlayerView) -> Self {
        let seed = view.session.account as u64;
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
        let heading = rng.gen_range(0.0..std::f32::consts::TAU);
        let mut mind = pursuits::Mind::new(view.session.account);
        mind.cognition = pursuits::Cognition {
            attention: profile.attention,
            velocity_step: profile.velocity_step,
            directions: profile.directions,
            pickup_clearance: profile.pickup_clearance,
        };
        mind.market.name = profile.name.into();
        mind.market.trader = profile.role == persona::Role::Trader;
        mind.events.knows_blue = profile.knows_blue;
        Self {
            draft: None,
            attention: composer::Attention::default(),
            asked: None,
            clipboard: String::new(),
            call_goal: None,
            aftermath: None,
            market_words: None,
            profile,
            activity: Activity::Busy,
            intent: serde_json::Value::Null,
            mind,
            group: None,
            group_lost_since: None,
            escort: escort::Escort::default(),
            pressed: false,
            held: None,
            crowd: crowds::Crowd::new(profile.knows_minimap),
            offered: None,
            proposing: false,
            session: (
                view.session.world,
                view.session.player,
                view.session.character,
            ),
            last_tick: None,
            decision_logged: false,
            goal: Goal::Wait,
            unanswered: VecDeque::new(),
            rng,
            heading,
            course: heading,
            engaged: view.time_ms,
            steering: None,
            travel: None,
            nexus_explore_objective: None,
            unreachable: BTreeMap::new(),
            breaking: None,
            loot_crossing: None,
            loot_starts: BTreeMap::new(),
            trip: Vec::new(),
            noticed: (view.map.template.as_deref() == Some("sprite-world"))
                .then(|| Scratch::new(view.tiles.dimensions())),
            wading: false,
            hazard_movement: None,
            shield: bosses::Shield::default(),
            last_aim: 0,
            boss_clear: 0,
            sarcophagus: None,
            previous: view.position,
            entrance: view.position,
            paralyzed: None,
            preparing: false,
            ring: None,
            cast: None,
            before: None,
            pushing: 0,
            stationary: view.tick,
            destination: None,
            blocked: BTreeMap::new(),
            stalls: BTreeMap::new(),
            trail: VecDeque::new(),
            edge: None,
            next_snapshot: 0,
            cover: BTreeMap::new(),
            breakable: BTreeSet::new(),
            turrets: BTreeSet::new(),
            pools: BTreeSet::new(),
            braving_pools: 0,
            locks: BTreeMap::new(),
            visits: BTreeMap::new(),
            perils: HashMap::new(),
            vents: BTreeMap::new(),
            breaths: BTreeMap::new(),
            vent: None,
            companion: None,
            calls: calls::Calls::default(),
            entries: entries::Entries::default(),
            agreement: None,
            conversation: None,
            whispers: None,
            overheard: VecDeque::new(),
            remark: None,
            company: BTreeMap::new(),
            bonds: social::Bonds::default(),
            mourning: None,
            invitation_until: 0,
            next_decision: view.tick + seed % profile.reaction,
            recover_until: 0,
            tracks: BTreeMap::new(),
            next_teleport: 0,
            plan: plan::Plan::default(),
            nexus_until: if view.map.template.as_deref() == Some("nexus") {
                view.time_ms + 10000
            } else {
                0
            },
            nexus_spot: None,
            portal: None,
            hunting: None,
            danger: (0, 0),
            next_train_call: 0,
            finishing_since: None,
            quest_interest: None,
            rally: rally::Rally::default(),
            holiday: holiday::Holiday::default(),
            last_encounter: view.time_ms,
            navigation: None,
            navigation_version: None,
            ground_hazards: BTreeMap::new(),
            ground_protection: BTreeSet::new(),
            crossable_hazards: Scratch::default(),
            navigation_rebuilds: 0,
            navigation_reuses: 0,
            performance: Arc::default(),
        }
    }
    fn receive(&mut self, packet: Packet, view: &PlayerView, content: &Content) -> Result<()> {
        if packet.id != wire::TEXT {
            return Ok(());
        }
        let mut r = Reader::new(&packet.body);
        let name = r.utf()?;
        let actor = r.i32()?;
        r.i32()?;
        r.u8()?;
        let recipient = r.utf()?;
        let text = r.utf()?;
        r.utf()?;
        r.done()?;
        if name.is_empty()
            && let Some((victim, _)) = text.split_once(" died at level ")
        {
            self.bonds.mourn(victim, view.elapsed_ms);
            if let Some(guest) = self.guest()
                && self.group.as_ref().is_some_and(|g| {
                    g.members
                        .iter()
                        .any(|m| m.account == guest && m.name == victim)
                })
            {
                self.escort.died = true;
            }
        }
        self.receive_call(view, content, actor, &name, &recipient, &text)?;
        if actor != self.session.1 && recipient.is_empty() {
            self.holiday
                .heard(view, actor, &text, persona::seed(self.profile.identity));
        }
        Ok(())
    }

    /// Beginners know a Sprite World from the screen; the more someone has played, and played here, the further ahead they
    /// read the minimap, up to all of what a step reveals.
    fn look_around(&mut self, v: &PlayerView) {
        const SCREEN: i32 = 8;
        const REVEALED: i32 = 20;
        let Some(noticed) = &mut self.noticed else {
            return;
        };
        let mut r = SCREEN;
        if self.crowd.knows_minimap {
            let here = |d: &(u16, &str, &str, u16)| d.1 == "sprite-world";
            let here = crate::dungeon::DUNGEONS.iter().position(here);
            let clears = v.character.clears[here.expect("Sprite World registered")].min(6);
            r += (REVEALED - SCREEN) * self.profile.stars / 65 + clears as i32;
        }
        let ((x, y), r) = (tile(v.position), r.min(REVEALED) as i16);
        for (dx, dy) in (-r..=r).flat_map(|dx| (-r..=r).map(move |dy| (dx, dy))) {
            let at = (x + dx, y + dy);
            if dx * dx + dy * dy <= r * r && v.tiles.contains(&at) {
                noticed.insert(at);
            }
        }
    }
    fn navigation_grid(&mut self, v: &PlayerView, content: &Content, avoid: &[Pos]) -> Arc<Grid> {
        let measuring = crate::performance::Measure::start();
        let observed: BTreeMap<_, _> = v
            .objects
            .iter()
            .filter(|o| {
                let object = &content.objects[&o.kind];
                o.blocks && (object.static_object || !object.enemy)
            })
            .fold(BTreeMap::new(), |mut observed, o| {
                *observed.entry(tile(o.position)).or_insert(false) |=
                    content.objects[&o.kind].full_occupy;
                observed
            });
        // Only nearby observed absence clears remembered cover, not an out-of-view removal.
        self.breakable
            .retain(|point| hidden(v, &self.cover, *point));
        self.locks.retain(|point, _| hidden(v, &self.cover, *point));
        let x = tile(v.position).0;
        let gone: Vec<_> = (self.cover.range((x - 20, 0)..(x + 21, 0)))
            .map(|(p, _)| *p)
            .filter(|p| !observed.contains_key(p) && !hidden(v, &self.cover, *p))
            .collect();
        for point in gone {
            self.cover.remove(&point);
        }
        self.cover.extend(observed);
        if !matches!(v.map.name.as_str(), "Realm" | "Nexus" | "Vault") {
            // Walls the bot may need to dig through; unlike `cover` this keeps enemy-flagged ones, until seen gone.
            use crate::condition;
            let seen: BTreeSet<_> = v
                .objects
                .iter()
                .filter(|o| {
                    // Stasis passes; a wall last seen frozen by a Mystic is still the way through.
                    o.blocks
                        && content.objects[&o.kind].destructible
                        && o.condition_mask.is_none_or(|m| {
                            m & (condition::bit(condition::INVINCIBLE)
                                | condition::bit(condition::INVULNERABLE))
                                == 0
                        })
                })
                .map(|o| tile(o.position))
                .collect();
            for o in v.objects.iter().filter(|_| tomb::here(v)) {
                let pack = tomb::rough(o)
                    && (self.turrets.iter()).all(|t| center(*t).distance(o.position) > 6.);
                if (pack || dodge::turret(content, o)) && self.turrets.insert(tile(o.position)) {
                    self.trip.clear();
                }
            }
            self.breakable.extend(seen);
        }
        let size = v.tiles.dimensions();
        let full_occupy = Scratch::of(
            size,
            self.cover
                .iter()
                .filter_map(|(point, full)| full.then_some(*point))
                .chain(
                    v.objects
                        .iter()
                        .filter(|o| content.objects[&o.kind].full_occupy)
                        .map(|o| tile(o.position)),
                ),
        );
        let mut blockers = Scratch::of(
            size,
            self.cover
                .keys()
                .chain(self.blocked.keys())
                .chain(&self.breakable)
                .copied()
                .filter(|point| *point != tile(v.position))
                .chain(
                    v.objects
                        .iter()
                        .filter(|o| o.blocks)
                        .map(|o| tile(o.position)),
                ),
        );
        for door in self.openable(v) {
            blockers.remove(&door);
        }
        for enemy in avoid {
            let (x, y) = tile(*enemy);
            for x in x.saturating_sub(9)..=x.saturating_add(9) {
                for y in y.saturating_sub(9)..=y.saturating_add(9) {
                    if center((x, y)).distance(*enemy) < 8. && v.tiles.contains(&(x, y)) {
                        blockers.insert((x, y));
                    }
                }
            }
        }
        if self.mind.events.knows_blue
            && v.map.template.as_deref() == Some("mad-lab")
            && v.character.conditions & crate::condition::bit(crate::condition::HEXED) == 0
        {
            let here = center(tile(v.position));
            // Forgetting pools out of sight sent bots back and forth between a door and the room behind it.
            self.pools.extend(
                (v.objects.iter())
                    .filter(|p| p.kind == crate::dungeon::lab::HEXXER)
                    .map(|p| tile(p.position)),
            );
            for &(x, y) in self
                .pools
                .iter()
                .filter(|_| v.time_ms >= self.braving_pools)
            {
                let pool = center((x, y));
                for t in (x - 2..=x + 2).flat_map(|x| (y - 2..=y + 2).map(move |y| (x, y))) {
                    // The pool hexes two tiles from its middle; from inside, only outward steps are open.
                    let reach = center(t).distance(pool);
                    if reach < 2.5 && reach <= here.distance(pool) && v.tiles.contains(&t) {
                        blockers.insert(t);
                    }
                }
            }
            blockers.remove(&tile(v.position));
        }
        let version = v.tiles.version();
        let terrain_changed = self.navigation_version != Some(version);
        if terrain_changed {
            let before = self
                .navigation
                .as_ref()
                .filter(|_| {
                    self.navigation_version
                        .is_some_and(|(id, _)| id == version.0)
                })
                .map(|grid| &*grid.known);
            if before.is_none() {
                self.ground_hazards.clear();
            }
            self.ground_hazards.extend(
                v.tiles
                    .discovered(before)
                    .filter_map(|t| Some(((t.x, t.y), content.hazards.get(&t.ground)?.max))),
            );
        }
        let bridges: BTreeSet<_> = v
            .objects
            .iter()
            .filter(|o| content.objects[&o.kind].protects_ground)
            .map(|o| tile(o.position))
            .collect();
        // Forgetting a bridge at the edge of sight turned trips back and forth across the Abyss.
        self.ground_protection
            .retain(|point| center(*point).distance(v.position) >= 19. || bridges.contains(point));
        self.ground_protection.extend(bridges);
        let here = tile(v.position);
        self.crossable_hazards = Scratch::of(
            size,
            self.ground_hazards.keys().copied().filter(|p| {
                *p != here && !self.ground_protection.contains(p) && !blockers.contains(p)
            }),
        );
        for point in self.crossable_hazards.points() {
            blockers.insert(point);
        }
        let mut grid = match self.navigation.take() {
            Some(grid) if !terrain_changed => grid,
            _ => Arc::new(Grid::terrain(v)),
        };
        self.performance
            .lock()
            .expect("bot timings poisoned")
            .work("navigation_input", measuring);
        let measuring = crate::performance::Measure::start();
        let walkable = Walkable::new(grid.known.clone(), blockers);
        if !terrain_changed && grid.full_occupy == full_occupy && grid.walkable == walkable {
            self.navigation_reuses += 1;
            self.navigation = Some(grid.clone());
            self.performance
                .lock()
                .expect("bot timings poisoned")
                .count("navigation_reuses", 1);
            return grid;
        }
        let g = Arc::make_mut(&mut grid);
        g.walkable = walkable;
        g.full_occupy = full_occupy;
        g.performance = self.performance.clone();
        g.invalidate();
        {
            let mut p = self.performance.lock().expect("bot timings poisoned");
            p.work("navigation_build", measuring);
            p.count("terrain_invalidations", u64::from(terrain_changed));
        }
        self.navigation_rebuilds += 1;
        self.navigation_version = Some(version);
        self.navigation = Some(grid.clone());
        grid
    }
    fn hazardous_grid(&self, grid: &Grid) -> Grid {
        let mut grid = grid.clone();
        for point in self.crossable_hazards.points() {
            grid.walkable.open(&point);
        }
        grid
    }
    fn leave_hazard(
        &mut self,
        v: &PlayerView,
        grid: &Grid,
        decision: &mut Decision,
    ) -> Result<bool> {
        let wading = std::mem::take(&mut self.wading) && v.character.hp >= half_hp(v);
        let (x, y) = tile(v.position);
        if wading
            || !self.ground_hazards.contains_key(&(x, y))
            || self.ground_protection.contains(&(x, y))
        {
            return Ok(false);
        }
        let shore = (x - 8..=x + 8)
            .flat_map(|x| (y - 8..=y + 8).map(move |y| (x, y)))
            .filter(|p| *p != (x, y) && grid.walkable.contains(p))
            .map(center)
            .min_by(|a, b| a.distance(v.position).total_cmp(&b.distance(v.position)))
            .context("standing in damaging ground with no known safe tile within 8")?;
        decision.goal = Goal::Dodge;
        decision.movement = Some(shore);
        self.hazard_movement = Some(Arc::new(self.hazardous_grid(grid)));
        Ok(true)
    }
    fn shoot(
        &self,
        v: &PlayerView,
        content: &Content,
        s: &Scene,
        enemy: &crate::world::view::VisibleObject,
        decision: &mut Decision,
    ) -> Result<()> {
        let enemy = cellar::urgent(v, &s.grid, &s.enemies, s.range, enemy);
        let (velocity, turn) = (self.tracks.get(&enemy.id))
            .map_or((Pos { x: 0., y: 0. }, 0.), |track| (track.2, track.3));
        combat::attack(
            v,
            content,
            &s.grid,
            enemy,
            (velocity, turn),
            &s.perception,
            decision,
        )
    }
    /// Ocean Trench: a full bar lasts 14 s and a vent refills it in 2, so leave in time, drink deep and rest only there.
    fn air(
        &mut self,
        v: &PlayerView,
        content: &Content,
        grid: &Grid,
        enemies: &[&crate::world::view::VisibleObject],
        retreat: bool,
    ) -> Option<(TilePoint, Vec<TilePoint>)> {
        const DRAIN: f32 = 7.25;
        let oxygen = v.character.oxygen as f32;
        if oxygen < 0. {
            return None;
        }
        let enemies = enemies
            .iter()
            .filter(|e| content.objects[&e.kind].xp_multiplier > 0.);
        for vent in v
            .objects
            .iter()
            .filter(|o| o.kind == crate::dungeon::trench::VENT)
        {
            let crowd = enemies.clone().filter(|e| {
                let reach = if v.quest == Some(e.id) { 22. } else { 9. };
                e.position.distance(vent.position) < reach
            });
            self.vents
                .insert(tile(vent.position), crowd.count().min(8) as u32);
        }
        if !retreat && (self.vent.is_none() && oxygen > 60. || oxygen >= 95.) {
            if let Some(vent) = self.vent.take()
                && !v
                    .objects
                    .iter()
                    .any(|o| v.quest == Some(o.id) && o.position.distance(v.position) < 25.)
            {
                // The spawn room alone has 21 vents, and taking them in turn went nowhere.
                for near in (self.vents.keys()).filter(|p| center(**p).distance(center(vent)) < 8.)
                {
                    *self.breaths.entry(*near).or_insert(0) += 10;
                }
            }
            return None;
        }
        let left = |steps: usize| oxygen - DRAIN * steps as f32 / combat::speed(v).max(1.);
        let (vent, _, path) = grid
            .walks_to(v.position, 200, &self.perils, |t| {
                self.vents.contains_key(t)
            })
            .into_iter()
            .min_by_key(|(vent, cost, path)| {
                let crowd = self.vents[vent];
                let drowning = !path.is_empty() && left(path.len()) < 5.;
                // A longer walk to a quiet vent beats standing still in a crowd; a chosen one is kept.
                let cost = if drowning {
                    path.len() as u32
                } else {
                    cost + 6 * crowd
                        + 8 * self.perils.get(vent).map_or(0, |p| p.0)
                        + if retreat {
                            0
                        } else {
                            self.breaths.get(vent).copied().unwrap_or(0)
                        }
                };
                (
                    drowning,
                    !drowning && retreat && crowd > 0,
                    cost + if self.vent == Some(*vent) { 0 } else { 25 },
                )
            })?;
        let quiet = self.vents[&vent] == 0;
        let near = path.len() <= 6 && quiet;
        if retreat && quiet
            || self.vent.is_some()
            || left(path.len()) < if near { 60. } else { 35. }
        {
            self.vent = Some(vent);
            return Some((vent, path));
        }
        None
    }
    /// Toward the vent, or staying on it.
    fn vent_step(
        &self,
        v: &PlayerView,
        content: &Content,
        s: &Scene,
        (vent, path): &(TilePoint, Vec<TilePoint>),
    ) -> Option<Pos> {
        let vent = center(*vent);
        let step = s.grid.follow(v.position, path);
        let pressed = s
            .nearest
            .is_some_and(|e| e.position.distance(v.position) < 8.);
        // In some corners no dodge leads on, and bots drowned there waiting for one.
        let stuck = step.is_some() && v.tick.saturating_sub(self.stationary) >= 10;
        if pressed && !stuck {
            // Drowning costs 66 HP a second, and a second on a vent buys six.
            let haste = 1. + (70 - v.character.oxygen).max(0) as f32 / 10.;
            let aim = Some(dodge::Aim::Vent(step.unwrap_or(vent), haste));
            return dodge::walk(v, content, &s.grid, &s.enemies, aim, &s.perception, None).step;
        }
        step.or_else(|| (v.position.distance(vent) > 0.4).then_some(vent))
    }
    /// The boss is the point of a dungeon, so a blocked route never sets it aside; Break and Explore are the fallback.
    fn dungeon_quest(v: &PlayerView, id: i32) -> bool {
        Self::in_dungeon(v)
            && (v.quest == Some(id)
                || locker::lantern(v, id)
                // No quest arrow points to Dr Terrible.
                || v.objects
                    .iter()
                    .any(|o| o.id == id && o.kind == crate::dungeon::lab::BOSS))
    }
    /// In a dungeon whose boss still lives, as far as this player knows.
    fn raiding(v: &PlayerView) -> bool {
        Self::in_dungeon(v)
            && (v.quest.is_some()
                || matches!(
                    v.map.template.as_deref(),
                    Some("mad-lab") | Some("tomb-of-the-ancients") | Some(crate::endgame::CASTLE)
                ))
    }
    fn heals_quest(v: &PlayerView, content: &Content, o: &VisibleObject) -> bool {
        v.objects.iter().any(|quest| {
            content.objects[&quest.kind].quest
                && quest.hp > 0
                && quest.id != o.id
                && quest.position.distance(o.position) < 20.
                && (content.game.as_ref())
                    .expect("validated GameData")
                    .heals(o.kind, quest.kind)
        })
    }
    fn in_dungeon(v: &PlayerView) -> bool {
        !matches!(v.map.name.as_str(), "Realm" | "Nexus" | "Vault")
    }
    fn route(
        &self,
        v: &PlayerView,
        grid: &Grid,
        done: impl Fn(&TilePoint) -> bool,
    ) -> Option<Vec<TilePoint>> {
        // Every square of lava entered costs about a twentieth of a player's health.
        let covered =
            |p: &TilePoint| (self.turrets.iter()).any(|t| center(*t).distance(center(*p)) < 6.5);
        let through = |p: &TilePoint| {
            // Only an arrow makes players hurry past their minimap; without one they search all of it for a way on.
            if v.quest.is_some() && self.noticed.as_ref().is_some_and(|map| !map.contains(p)) {
                return Some(2);
            }
            // A turret's room, like others `turrets` remembers, is worth a long way round.
            (grid.walkable.contains(p) && covered(p))
                .then_some(8)
                .or_else(|| self.breakable.contains(p).then_some(4))
                .or_else(|| self.crossable_hazards.contains(p).then_some(20))
        };
        grid.cover_search(tile(v.position), &self.perils, through, done)
    }
    /// Dungeon trip: the cheapest route through remembered breakable cover. Err digs the next wall.
    fn cover_route(
        &mut self,
        v: &PlayerView,
        content: &Content,
        grid: &Grid,
        destination: Pos,
        range: f32,
        passes_cover: bool,
    ) -> Option<Result<Pos, Decision>> {
        let (x, y) = tile(v.position);
        let passed = self.trip.iter().take(6).rposition(|p| *p == (x, y));
        self.trip.drain(..passed.map_or(0, |i| i + 1));
        let finish = tile(destination);
        let next = |p: &TilePoint| (p.0 - x).abs().max((p.1 - y).abs()) == 1;
        // Walking beside the route is progress too; going back for its next tile and out again never ended.
        let beside = (self.trip.iter().take(6))
            .rposition(|p| next(p) && grid.segment(v.position, center(*p)));
        self.trip.drain(..beside.unwrap_or(0));
        let kept = self.trip.first().is_some_and(next)
            && self.trip.last() == Some(&finish)
            && (self.trip.iter()).all(|p| {
                let seen =
                    (self.noticed.as_ref()).map_or(grid.known.contains(p), |map| map.contains(p));
                grid.walkable.contains(p) || !seen
            })
            && (self.trip.iter().take(12))
                .filter_map(|p| self.perils.get(p))
                .map(|p| p.0)
                .sum::<u32>()
                < 6;
        if !kept {
            self.trip = self.route(v, grid, |p| *p == finish).unwrap_or_default();
        }
        let path = self.trip.clone();
        let walk = path
            .iter()
            .take_while(|p| grid.walkable.contains(p))
            .count();
        // A crowd waits behind the Castle's walls, so they are shot down from afar.
        if oryx::castle(v)
            && walk > 0
            && let Some(wall) = path.get(walk).filter(|p| self.breakable.contains(p))
            && center(*wall).distance(v.position) < range * 0.9
            // Something may stand in the way; a few steps on it no longer does.
            && (self.breaking).is_none_or(|(_, _, until)| v.time_ms + 16_000 < until)
            && let Some(digging) = progression::clear_cover(
                v,
                content,
                grid,
                destination,
                range,
                passes_cover,
                &self.goal,
                &self.unreachable,
                Some(*wall),
            )
            && digging.movement.is_none()
        {
            return Some(Err(digging));
        }
        if walk > 0 {
            let step = grid.follow(v.position, &path[..walk]);
            // Dodging can leave the player where the kept route's next tile cannot be entered.
            if step.is_none() && kept {
                self.trip.clear();
                return self.cover_route(v, content, grid, destination, range, passes_cover);
            }
            return Some(Ok(step?));
        }
        let wall = *path.first()?;
        if self.crossable_hazards.contains(&wall) {
            let damage: i32 = path
                .iter()
                .map_while(|p| {
                    self.crossable_hazards
                        .contains(p)
                        .then(|| self.ground_hazards[p])
                })
                .sum();
            if v.character.hp - damage < half_hp(v) {
                return None;
            }
            let hazardous = self.hazardous_grid(grid);
            let step = hazardous.path_step(v.position, wall)?;
            self.wading = true;
            self.hazard_movement = Some(Arc::new(hazardous));
            return Some(Ok(step));
        }
        self.breakable.contains(&wall).then_some(())?;
        progression::clear_cover(
            v,
            content,
            grid,
            destination,
            range,
            passes_cover,
            &self.goal,
            &self.unreachable,
            Some(wall),
        )
        .map(Err)
    }
    /// Keeping a Break target past walls that come into view can otherwise circle one wall forever.
    fn expire_cover_attempt(&mut self, v: &PlayerView) {
        const ATTEMPT_MS: u64 = 20_000;
        let Goal::Break(id) = self.goal else {
            // Hunt steps and brief upkeep pauses can interrupt attempts at the same wall.
            // A pause longer than another attempt window starts the next attempt afresh.
            if !matches!(self.goal, Goal::Hunt(_) | Goal::Wait)
                || self
                    .breaking
                    .is_some_and(|(_, _, until)| v.time_ms >= until + ATTEMPT_MS)
            {
                self.breaking = None;
            }
            return;
        };
        let Some(hp) = v.objects.iter().find(|o| o.id == id).map(|o| o.hp) else {
            return;
        };
        match self.breaking {
            Some((kept, seen, until)) if kept == id && hp >= seen && v.time_ms >= until => {
                self.unreachable.insert(id, v.time_ms + 300_000);
                self.breaking = None;
                tracing::info!(
                    player = v.session.player,
                    wall = id,
                    hp,
                    "autonomous cover attempt expired without damage; set aside"
                );
            }
            Some((kept, seen, _)) if kept == id && hp >= seen => {}
            _ => self.breaking = Some((id, hp, v.time_ms + ATTEMPT_MS)),
        }
    }
    /// Live: one bot set out for the same bag thousands of times in 50 minutes, each time with a new deadline; a chest whose
    /// guard comes into view only on the way does that. The third time it is no nearer than before, it lets the bag be.
    fn gives_up_on(&mut self, v: &PlayerView, bag: i32, at: Pos) -> bool {
        let distance = at.distance(v.position);
        (self.loot_starts).retain(|_, (.., last)| v.time_ms.saturating_sub(*last) < 300_000);
        let (nearest, repeats, last) = self.loot_starts.entry(bag).or_insert((f32::MAX, 0, 0));
        *last = v.time_ms;
        if distance + 1. < *nearest {
            (*nearest, *repeats) = (distance, 0);
            return false;
        }
        *repeats += 1;
        if *repeats < 3 {
            return false;
        }
        self.loot_starts.remove(&bag);
        self.unreachable.insert(bag, v.time_ms + 300_000);
        tracing::info!(
            player = v.session.player,
            bag,
            distance,
            "autonomous loot never came nearer; set aside"
        );
        true
    }
    fn loot_crossing_step(
        &mut self,
        v: &PlayerView,
        grid: &Grid,
        bag: i32,
        to: Pos,
    ) -> Option<Pos> {
        let hazardous = self.hazardous_grid(grid);
        let path = hazardous.path(tile(v.position), tile(to));
        let (hazard_tiles, expected_damage) = path
            .iter()
            .flatten()
            .filter(|p| !self.ground_protection.contains(p))
            .filter_map(|p| self.ground_hazards.get(p))
            .fold((0, 0), |(tiles, damage), max| (tiles + 1, damage + max));
        let affordable = hazard_tiles > 0 && v.character.hp - expected_damage >= half_hp(v);
        let step = path
            .filter(|_| affordable)
            .and_then(|path| hazardous.path_step(v.position, *path.last()?));
        if step.is_none() || self.loot_crossing != Some(bag) {
            tracing::info!(
                player = v.session.player,
                bag,
                hazard_tiles,
                expected_damage,
                hp = v.character.hp,
                max_hp = v.character.stats[0],
                outcome = if step.is_some() {
                    "started"
                } else {
                    "declined"
                },
                "autonomous loot hazard crossing"
            );
        }
        if step.is_some() {
            self.loot_crossing = Some(bag);
            self.hazard_movement = Some(Arc::new(hazardous));
        }
        step
    }
    fn decide(&mut self, v: &PlayerView, content: &Content) -> Result<Decision> {
        ensure!(
            self.session == (v.session.world, v.session.player, v.session.character),
            "controller session changed"
        );
        ensure!(
            self.last_tick.is_none_or(|last| v.tick > last),
            "controller observation clock did not advance"
        );
        ensure!(
            v.lifecycle.alive
                && !v.lifecycle.death_pending
                && !v.lifecycle.departing
                && !v.lifecycle.quarantined
                && matches!(v.lifecycle.output, OutputState::Live),
            "controller is not live"
        );
        ensure!(
            v.tiles.contains(&tile(v.position)),
            "controller own terrain missing"
        );
        ensure!(
            v.projectiles
                .iter()
                .all(|b| b.spec.speed >= 0. && b.spec.lifetime > 0.),
            "projectile trajectory cannot be inferred from observation"
        );
        self.last_tick = Some(v.tick);
        self.hazard_movement = None;
        if v.character.hp < half_hp(v) {
            self.loot_crossing = None;
        }
        if v.time_ms >= self.nexus_until {
            self.nexus_spot = None;
        }
        self.calls.observe(v);
        self.next_decision = v.tick + self.profile.reaction;
        self.blocked.retain(|_, until| *until > v.tick);
        if v.time_ms >= self.invitation_until {
            self.companion = None;
            self.agreement = None;
        }
        let paralyzed = v.character.conditions & crate::content::PARALYZED != 0;
        if self.previous.distance(v.position) > 0.15 || paralyzed {
            self.stationary = v.tick;
        }
        if v.tick.saturating_sub(self.stationary) > 30
            && let Some(destination) = self.destination
            && !self.vents.contains_key(&tile(destination))
        {
            // Live: one bot re-chose the same unreachable tile 123 times an hour; repeats back off exponentially.
            self.stalls
                .retain(|_, (_, last)| v.tick.saturating_sub(*last) < 12_000);
            let (repeats, last) = self.stalls.entry(tile(destination)).or_insert((0, 0));
            *repeats += 1;
            *last = v.tick;
            let excluded = 100u64 << (*repeats - 1).min(6);
            self.blocked.insert(tile(destination), v.tick + excluded);
            tracing::warn!(player=v.session.player,tick=v.tick,goal=?self.goal,x=destination.x,y=destination.y,repeats=*repeats,excluded,"autonomous route made no progress; temporarily excluded");
            // Login crowds briefly wedge bots on the Nexus spawn; only a stall elsewhere is a loop.
            if v.map.template.as_deref() != Some("nexus") {
                self.plan.record(
                    plan::now(),
                    plan::Kind::Aborted,
                    self.plan.owner(),
                    "movement blocked".into(),
                );
            }
            self.heading = self.rng.gen_range(0.0..std::f32::consts::TAU);
            self.stationary = v.tick;
        }
        self.snapshot_stalled_travel(v);
        self.previous = v.position;
        let here = tile(v.position);
        self.visits.insert(here, v.tick);
        if self.nexus_explore_objective == Some(here) {
            self.nexus_explore_objective = None;
        }
        let decision = Decision {
            goal: Goal::Wait,
            movement: None,
            aim: None,
            item: None,
            journey: None,
            chat: None,
        };
        let now = plan::now();
        self.observe_goal(v, content, now)?;
        self.plan.observe(v, now);
        let (activity, decision) = if v.lifecycle.busy {
            (Activity::Busy, decision)
        } else {
            self.arbitrate(v, content, decision, now)?
        };
        if activity != Activity::Adventure {
            self.steering = None;
            self.travel = None;
        }
        if self
            .loot_crossing
            .is_some_and(|id| decision.goal != Goal::Loot(id))
        {
            self.loot_crossing = None;
        }
        if decision.aim.is_some() {
            self.last_aim = v.time_ms;
        }
        self.set_activity(v, activity);
        // An unreachable hunt is travel, not engagement, so it can still raise no_progress.
        self.plan.engaged = matches!(
            activity,
            Activity::Survive
                | Activity::Trade
                | Activity::Linger
                | Activity::Social
                | Activity::Busy
        ) || matches!(decision.goal, Goal::Fight(_) | Goal::Hunt(_))
            && v.time_ms.saturating_sub(self.last_aim) < 5000;
        self.intent = self
            .mind
            .intentions
            .as_ref()
            .expect("observed intentions")
            .payload(
                v,
                content,
                activity,
                self.reason(activity, &decision, v, content),
                self.plan.step.as_ref(),
            );
        Ok(decision)
    }
    /// Keeps one main goal, abandoning it explicitly when it stops making measurable progress.
    fn observe_goal(&mut self, v: &PlayerView, content: &Content, now: u64) -> Result<()> {
        let identity = self.profile.identity;
        let intentions = self
            .mind
            .intentions
            .as_mut()
            .context("unmigrated account intentions")?;
        let before = intentions.label(content);
        intentions.observe(v, content, identity)?;
        // A trader's Realm goal waits for its next login instead of failing in the Nexus.
        if !self.profile.seated && self.plan.stalled(intentions.progress(v), now) {
            let reason = format!(
                "{} made no measurable progress",
                before.clone().unwrap_or_default()
            );
            intentions.abandon("abandoned: no measurable progress within its patience", now);
            self.plan
                .record(now, plan::Kind::Aborted, Some(plan::Owner::Goal), reason);
            intentions.observe(v, content, identity)?;
        }
        let after = intentions.label(content);
        self.plan.goal_label.clone_from(&after);
        if after != before
            && let Some(label) = after
        {
            self.plan
                .record(now, plan::Kind::Started, Some(plan::Owner::Goal), label);
        }
        self.mind
            .market
            .observe_goal(v, content, self.mind.future_class, self.mind.item_target())
    }
    /// Trading is a trader's whole login: it answers no calls and rests from everything but trade.
    fn skips(&self, owner: plan::Owner, now: u64) -> bool {
        use plan::Owner::{Call, Event, Trade};
        self.profile.seated && matches!(owner, Event | Call)
            || !(self.profile.seated && owner == Trade) && self.plan.resting(owner, now)
    }
    /// Bold personas trust a crowd above their level, the way fame trains drew in low levels.
    fn ambitious(&self) -> bool {
        self.profile.recovery < 0.45
    }
    fn prefers_godlands(&self, v: &PlayerView) -> bool {
        v.character.level == 20
            && self.crowd.bands.limit == 4
            && !quests::hunts_quests(&self.profile)
    }
    fn farms_godlands(&self, v: &PlayerView) -> bool {
        v.map.template.as_deref() == Some("realm") && self.prefers_godlands(v)
    }
    fn quest_appeal(
        &self,
        v: &PlayerView,
        content: &Content,
        quest: &crate::world::view::VisibleObject,
    ) -> Option<quests::Appeal> {
        let rush = self.rally.joins(quest.id);
        (v.map.template.as_deref() == Some("realm")
            && (rush || v.character.level == 20 && v.quest == Some(quest.id))
            // A boss is taken on by a party or not at all.
            && (rush
                || !crate::quest::EVENT_BOSSES.contains(&quest.kind)
                || quest.position.distance(v.position) <= 40.
                    && events::equipped(v, content)
                    && self.party_met(v, quest))
            && (rush
                || !self.farms_godlands(v)
                || bands::in_godlands(v, quest.position)
                || quest.position.distance(v.position) <= 40.))
            .then(|| {
                let appeal = quests::appeal(
                    &self.profile,
                    content,
                    quest.kind,
                    self.crowd.near(v, quest.position),
                    holiday::wanted(content, self.holiday.date, quest.kind, |k| self.owns(v, k)),
                );
                quests::Appeal {
                    score: appeal.score.max(if rush { quests::RUSH } else { 0. }),
                    rush,
                    ..appeal
                }
            })
    }
    fn owns(&self, v: &PlayerView, kind: u16) -> bool {
        v.character.items.contains(&i32::from(kind)) || self.mind.market.vault_holds(kind)
    }
    fn reason(&self, activity: Activity, d: &Decision, v: &PlayerView, c: &Content) -> String {
        let doing = cctv::reason(activity, d, v, c);
        match (&d.goal, self.holiday.hunting) {
            (Goal::Hunt(_), Some(item)) => {
                format!("{doing} (holiday: wants {})", holiday::name(c, item))
            }
            _ => doing,
        }
    }
    fn set_activity(&mut self, v: &PlayerView, activity: Activity) {
        if activity != self.activity {
            tracing::info!(account=v.session.account,player=v.session.player,from=%self.activity,to=%activity,"autonomous activity changed");
            self.activity = activity;
        }
    }
    /// Reflexes first, then the first activity with something to do; adventuring is the default.
    fn arbitrate(
        &mut self,
        v: &PlayerView,
        content: &Content,
        mut decision: Decision,
        now: u64,
    ) -> Result<(Activity, Decision)> {
        self.mind.events.observe(v);
        self.pressed = false;
        // People have trades, the Vault and loading screens, so they get more patience.
        let party = social::companions(v, self.group.as_ref());
        if self.group.is_some() && self.guest().is_none() && party.is_empty() {
            self.group_lost_since.get_or_insert(v.time_ms);
        } else {
            self.group_lost_since = None;
        }
        decision.item = social::healing(v, content)?;
        if decision.item.is_none()
            && !self.mind.market.reserves_stock()
            && v.character.hp as f32 / v.character.stats[0] as f32 >= self.profile.recovery
        {
            decision.item = progression::mana(v, content)?;
        }
        let reserved = self.mind.market.reserves_stock();
        let inspecting = self.mind.inspecting(v, content);
        let equipment = if decision.item.is_none() && !reserved {
            self.mind.assess(v, content)?
        } else {
            None
        };
        let equipping = equipment.is_some();
        if equipping {
            decision.item = equipment;
        }
        let mut enemies: Vec<_> = v
            .objects
            .iter()
            .filter(|o| {
                content.objects[&o.kind].enemy
                    && o.hp > 0
                    && !crate::dungeon::lab::SCENERY.contains(&o.kind)
                    && !cellar::SCENERY.contains(&o.kind)
                    && o.kind != crate::dungeon::manor::GRAVE
                    && o.kind != crate::dungeon::davy::LIT
                    // A Kage Kami nobody has hit is still disguised as a grave; bots do not dig graveyards up, so players find him.
                    && !(o.kind == crate::dungeon::manor::KAGE && o.hp >= o.max_hp)
                    && !tomb::sleeps(v, o)
            })
            .collect();
        enemies.sort_by(|a, b| {
            a.position
                .distance(v.position)
                .total_cmp(&b.position.distance(v.position))
        });
        if decision.item.is_none() {
            decision.item = cellar::ability(v, content, &enemies)?;
        }
        self.cast = cellar::close::cast(v, content).or(self.cast);
        if decision.item.is_none() && !self.preparing && !matches!(self.goal, Goal::Recover) {
            decision.item = cellar::close::ability(v, content, self.cast);
        }
        // Only a practised player knows the rhythm of a boss.
        if self.mind.cognition.directions >= 8
            && let Some(boss) = enemies.iter().find(|e| v.quest == Some(e.id))
        {
            self.shield.observe(boss, v.time_ms);
        }
        let mut perception = combat::Perception::of(&self.mind.cognition, self.profile.reaction);
        if v.character.conditions & crate::content::PARALYZED == 0 || !Self::in_dungeon(v) {
            self.paralyzed = None;
        } else {
            // Players know a paralysis by its length, mostly a second or less and partly over when noticed.
            let since = *self.paralyzed.get_or_insert(v.time_ms);
            perception.stuck = (0.8 - (v.time_ms - since) as f32 / 1000.).max(0.2);
        }
        let nearest = enemies.first();
        let quarry = enemies.iter().find(|enemy| {
            progression::can_fight(v, content, enemy) && enemy.position.distance(v.position) <= 32.
        });
        if let Some(enemy) = quarry {
            self.hunting = Some(enemy.position);
            self.last_encounter = v.time_ms;
        }
        // Scarabs and wild Geb outrun anything in the Realm.
        let fastest = if tomb::here(v) || cellar::here(v) {
            14.
        } else {
            8.
        };
        self.tracks
            .retain(|_, (_, seen, ..)| v.time_ms.saturating_sub(*seen) < 1000);
        for enemy in enemies
            .iter()
            .copied()
            .take(self.mind.cognition.attention)
            .chain(v.objects.iter().filter(|o| tomb::sleeps(v, o)))
        {
            let mut velocity = Pos { x: 0., y: 0. };
            let mut turn = 0.;
            if let Some((previous, time, before, turned)) = self.tracks.get(&enemy.id) {
                let elapsed = v.time_ms.saturating_sub(*time) as f32 / 1000.;
                if elapsed > 0.
                    && elapsed < 1.
                    && previous.distance(enemy.position) < elapsed * fastest
                {
                    velocity = Pos {
                        x: (enemy.position.x - previous.x) / elapsed,
                        y: (enemy.position.y - previous.y) / elapsed,
                    };
                    // Bosses circle something, so a practised shot allows for the bend.
                    if perception.directions >= 8
                        && Self::in_dungeon(v)
                        && before.x.hypot(before.y) > 1.
                    {
                        let (from, to) = (before.y.atan2(before.x), velocity.y.atan2(velocity.x));
                        let half = std::f32::consts::PI;
                        let bend = (to - from + half).rem_euclid(2. * half) - half;
                        turn = (turned + (bend / elapsed).clamp(-3., 3.)) / 2.;
                    }
                }
            }
            self.tracks.insert(
                enemy.id,
                (
                    enemy.position,
                    v.time_ms,
                    perception.velocity(velocity),
                    turn,
                ),
            );
            if self.tracks.len() > 32 {
                let first = *self.tracks.keys().next().expect("bounded tracks");
                self.tracks.remove(&first);
            }
        }
        // Expected fire is no reason to stand in a corridor for good.
        if tomb::here(v)
            && !matches!(self.goal, Goal::Recover | Goal::Wait)
            && tomb::foe(v).is_none_or(|foe| foe.position.distance(v.position) > 20.)
            && self.trail.front().is_some_and(|(since, from, _, _)| {
                v.time_ms - since > 8000 && from.distance(v.position) < 3.
            })
        {
            self.pushing = v.time_ms + 2500;
        }
        perception.held_up = v.time_ms < self.pushing && v.character.hp * 2 > v.character.stats[0];
        perception.saving = tomb::on_the_brink(v) || self.preparing;
        perception.drift = self.tracks.iter().map(|(id, t)| (*id, t.2)).collect();
        let weapon = content.get(v.character.items[0] as u16)?;
        perception.spared = v
            .objects
            .iter()
            .filter(|o| tomb::boss(o.kind) && tomb::spared(v, o))
            // Two bosses can walk round together for good.
            .filter(|_| v.time_ms - self.last_aim < 6000)
            .map(|o| {
                let still = Pos { x: 0., y: 0. };
                (o.position, *perception.drift.get(&o.id).unwrap_or(&still))
            })
            .collect();
        perception.spread = (weapon.arc.to_radians() * (weapon.shots - 1) as f32 / 2.).tan();
        let projectile = weapon
            .projectiles
            .get(&0)
            .context("weapon projectile missing")?;
        let range = combat::range(v, projectile);
        let health = v.character.hp as f32 / v.character.stats[0] as f32;
        let threatened = combat::clearance(v, v.position) < self.mind.cognition.pickup_clearance
            || v.throws.iter().any(|t| combat::bombed(t, v.position));
        // Health is judged in hits of what this player faces, so more max HP buys more courage.
        let seen = combat::biggest_hit(v, content, &enemies);
        if seen > 0 {
            self.danger = (seen, v.time_ms);
        }
        let hit = if v.time_ms.saturating_sub(self.danger.1) < 30_000 {
            self.danger.0.max(seen)
        } else {
            seen
        };
        // A persona's own share of health is the floor; hard hitters raise it by hits in reserve, up to a cap.
        let (hp, max) = (v.character.hp as f32, v.character.stats[0] as f32);
        let recovery = self.profile.recovery;
        let hits = |n: f32| n * hit as f32;
        // Dungeon enemies wait where they are, so a hurt player walks back out and rests instead of spending potions.
        let dungeon = Self::raiding(v);
        let wounded = (max * recovery.max(if dungeon { 0.5 } else { 0. })).max(
            hits(1.5 + 5. * recovery).min(
                max * if tomb::here(v) {
                    // Bolts land in pairs, and a paralysis takes the choice away, so the last of the health is no reserve.
                    0.85
                } else if oryx::chamber(v) || oryx::castle(v) {
                    0.75
                } else if cellar::here(v) {
                    0.7
                } else {
                    0.4 + 0.5 * recovery
                },
            ),
        );
        // Out of Oryx's crowd it is a long way, and nobody helps.
        let alone = range < 5. && cellar::close::cover(v, content).is_some();
        let wounded = if alone { 0.7 * max } else { wounded };
        let healthy = (wounded + hits(3.))
            .max(
                max * if oryx::castle(v) {
                    0.95
                } else if dungeon {
                    0.9
                } else {
                    recovery + 0.15
                },
            )
            .min(max * 0.95);
        if hp < wounded {
            self.recover_until = v.tick + 60;
        }
        let outmatched = enemies.iter().any(|enemy| {
            progression::outmatches(v, content, enemy) && enemy.position.distance(v.position) < 8.
        });
        // A Tomb boss's wild last stretch takes full health and an ability to spare.
        let mana = v.character.mp as f32 / v.character.stats[1] as f32;
        if tomb::on_the_brink(v) && (hp < 0.85 * max || mana < 0.8)
            || tomb::wild(v) && hp < 0.7 * max
            || cellar::pointless(v, content, self.cast)
        {
            self.preparing = true;
        } else if hp >= 0.95 * max && mana >= 0.95 {
            self.preparing = false;
        }
        // Live: bots "backed off" in the Nexus with nothing near; away from enemies a hurt player keeps its plan while it heals.
        let pressed = enemies
            .iter()
            .any(|e| e.position.distance(v.position) < 15.);
        // A wounded player stays out of reach while enemies are in sight instead of walking back into them.
        let retreat = outmatched
            || self.preparing
            || v.tick < self.recover_until && !enemies.is_empty()
            || (pressed || dungeon)
                && matches!(self.goal, Goal::Recover)
                && (hp < healthy || cellar::here(v) && mana < 0.9);
        self.weigh_rally(v, content);
        let avoid: Vec<_> = enemies
            .iter()
            .filter(|enemy| {
                !retreat
                    && (progression::outmatches(v, content, enemy) || self.leaves_alone(v, enemy))
            })
            // A level 20 does not route around the Realm quest it has chosen to take on.
            .filter(|enemy| {
                !self
                    .quest_appeal(v, content, enemy)
                    .is_some_and(|a| a.joins(false))
            })
            .map(|e| e.position)
            .collect();
        let grid = self.navigation_grid(v, content, &avoid);
        let recovering = matches!(self.goal, Goal::Recover);
        let (hunted, comes) =
            oryx::hunted(v, content, &grid, &enemies, &perception.drift, recovering);
        if comes {
            // Turning back the moment it was out of sight met it at the corner.
            self.recover_until = self.recover_until.max(v.tick + 20);
        }
        let retreat = retreat
            || hunted
            || (recovering || !pressed) && oryx::winded(v, content, &enemies)
            || oryx::swamped(v, content, &grid, &enemies, recovering);
        if retreat && oryx::castle(v) && self.entrance.distance(v.position) > 3. {
            // Whatever lives in the Castle is ahead, and every room behind is empty.
            perception.back = grid.steps_to(tile(self.entrance));
        }
        let remedy = self
            .mind
            .events
            .remedy(v)
            .filter(|blue| grid.next(v.position, blue.position).is_some());
        if events::shared(v.map.template.as_deref()) {
            tracing::info!(
                account = v.session.account,
                character = v.session.character,
                tick = v.tick,
                time_ms = v.time_ms,
                hp = v.character.hp,
                max_hp = v.character.stats[0],
                conditions = v.character.conditions,
                blue = remedy.map(|p| p.id),
                blue_distance = remedy.map(|p| v.position.distance(p.position)),
                threatened,
                retreat,
                outmatched,
                "autonomous event safety observation"
            );
        }
        // Elsewhere nothing makes a player stop beside a crowd, and rushing past works.
        if v.character.oxygen >= 0 {
            let foes = dodge::foes(v, content, &enemies);
            let (x, y) = tile(v.position);
            // Forgotten the moment it was out of sight, a crowd turned trips back and forth.
            self.perils.retain(|p, (_, until)| {
                v.time_ms < *until && (p.0 - x).abs().max((p.1 - y).abs()) > 14
            });
            for (x, y) in (x - 14..=x + 14).flat_map(|x| (y - 14..=y + 14).map(move |y| (x, y))) {
                // A tile takes an eighth of a second to cross, and a detour of one tile is worth 2 health.
                let steps = dodge::exposure(&foes, center((x, y))) / 16.;
                if steps >= 1. {
                    self.perils
                        .insert((x, y), (steps.min(4.) as u32, v.time_ms + 30_000));
                }
            }
        }
        if tomb::foe(v).is_none_or(|foe| {
            foe.position.distance(v.position) < range
                && shot_clear(v, &grid, foe.position, projectile.passes_cover)
        }) {
            self.boss_clear = v.time_ms;
        }
        let idle = v.time_ms - self.boss_clear > 3000;
        perception.rush = tomb::worth_a_rush(v, idle) || cellar::dive(v, content, range);
        perception.fleeing = retreat;
        self.ring = cellar::ring(v).or(self.ring);
        perception.flank = cellar::here(v);
        perception.berth =
            tomb::berth(v, range, perception.rush).or_else(|| cellar::berth(v, range, self.ring));
        let air = self.air(v, content, &grid, &enemies, retreat);
        let mut s = Scene {
            nearest: nearest.copied(),
            quarry: quarry.copied(),
            enemies,
            perception,
            inspecting,
            range,
            // Dungeon monsters turn twice a second; only a shot that lands within a quarter hits more than it misses.
            reach: if tomb::here(v) {
                tomb::reach(v, range, idle)
            } else if cellar::here(v) {
                cellar::stand(v, range) / 0.8
            } else if dungeon {
                range.min(projectile.speed * 0.025 / 0.9)
            } else {
                range
            },
            passes_cover: projectile.passes_cover,
            health,
            threatened,
            hit,
            retreat,
            outmatched,
            grid,
            remedy,
            air,
        };
        if self.reflex(v, content, &s, &mut decision)? {
            return Ok((Activity::Survive, decision));
        }
        if self.farms_godlands(v)
            && let Some(target) = combat::construct_focus(&s.enemies)
            && bands::in_godlands(v, v.position)
            && self.crowd.near(v, v.position) >= 2
        {
            s.perception.construct = Some(target.id);
        }
        let (activity, mut decision) = if let Some(vent) = &s.air {
            decision.goal = Goal::Breathe(vent.0.0, vent.0.1);
            decision.movement = self.vent_step(v, content, &s, vent);
            if let Some(enemy) =
                combat::target(v, content, &s.grid, &s.enemies, s.range, s.passes_cover)
            {
                self.shoot(v, content, &s, enemy, &mut decision)?;
            }
            (Activity::Survive, decision)
        } else {
            self.choose(v, content, &s, decision, now, reserved, equipping)?
        };
        if self
            .loot_crossing
            .is_some_and(|id| decision.goal != Goal::Loot(id))
            && decision.journey.is_none()
            && self.leave_hazard(v, &s.grid, &mut decision)?
        {
            return Ok((Activity::Survive, decision));
        }
        let before = self.before.replace(v.position);
        cellar::close::stage(v, content, &s.grid, self.cast, before, &mut decision);
        self.tactics(v, content, &s, &mut decision)?;
        // The cursor walks along with the screen, so shots fired on the move need aiming from further along.
        if let (Some(aim), Some(to)) = (&mut decision.aim, decision.movement) {
            let (reaction, length) = (self.profile.reaction as f32, v.position.distance(to));
            let ahead = (combat::speed(v) * reaction * 0.05).min(length) * (reaction + 1.)
                / (2. * reaction * length.max(0.01));
            aim.x -= (to.x - v.position.x) * ahead;
            aim.y -= (to.y - v.position.y) * ahead;
        }
        if decision.item.is_none() && decision.journey.is_none() && !reserved {
            decision.item = self.holiday.celebrate(v, content);
        }
        // The boss fight is what the potions were carried for, and a crowd can outpace any retreat.
        if decision.item.is_none()
            && s.health < 0.65
            && dungeon
            // Oryx takes many rests to wear down, so there potions only save lives.
            && !cellar::here(v)
            && (v.bot_damage_3s > 150
                || s.enemies.iter().any(|e| {
                    Self::dungeon_quest(v, e.id)
                        && e.position.distance(v.position) < combat::OUT_OF_REACH
                }))
            && let Some((slot, heal)) = combat::health_potion(v, content)
            && v.character.stats[0] - v.character.hp >= heal
        {
            decision.item = Some(Action::Use {
                slot,
                x: v.position.x,
                y: v.position.y,
            });
        }
        self.pressed = s.threatened
            || matches!(&decision.item, Some(Action::Use { slot, .. })
                if content.get(v.character.items[*slot] as u16)?.heal > 0);
        Ok((activity, decision))
    }
    /// Whether this player is just standing there shooting right now, footwork forgotten; the less experienced, the more often.
    fn planted(&self, v: &PlayerView, s: &Scene) -> bool {
        // Anyone hurt, or facing something that kills in a few hits, minds their feet.
        !Self::in_dungeon(v)
            && s.health >= 0.7
            && v.character.hp > 4 * s.hit
            && !v.throws.iter().any(|t| combat::bombed(t, v.position))
            && rand::rngs::StdRng::seed_from_u64(
                ((v.session.account as u64) << 32) | (v.time_ms / 2000),
            )
            .gen_bool(0.7 - 0.55 * f64::from(self.profile.stars) / 65.)
    }
    /// Live: dodging replaced the plan for 35-40% of level-20 decisions, so trips stalled; tactics now run under it.
    fn tactics(
        &mut self,
        v: &PlayerView,
        content: &Content,
        s: &Scene,
        decision: &mut Decision,
    ) -> Result<()> {
        // A route can lead into shots that would miss a player standing still. In Ocean Trench those paralyze and in the
        // Tomb they kill; elsewhere some, like Arachna's web, have to be crossed.
        let walking = decision.movement.is_some()
            && (v.character.oxygen >= 0
                || cellar::looming(v, s.range)
                || tomb::here(v)
                    && (tomb::looming(v) || v.projectiles.iter().any(|b| hostile(v, b.owner))));
        if s.perception.held_up
            || !s.threatened && !walking
            || self.steering.is_some()
            || self.wading
            || s.air.is_some()
        {
            return Ok(());
        }
        // A beginner focused on shooting may miss the first shot, but getting hit breaks that focus.
        if self.profile.stars < 13
            && decision.movement.is_none()
            && decision.aim.is_some()
            && matches!(decision.goal, Goal::Fight(_) | Goal::Hunt(_))
            && v.bot_damage_3s == 0
            && self.planted(v, s)
        {
            return Ok(());
        }
        // Lining up with a one-tile corridor takes a step too small for dodging to respect; in Ocean Trench it plans them.
        if v.throws.is_empty()
            && v.character.oxygen < 0
            && s.health >= 0.5
            && decision
                .movement
                .is_some_and(|step| step.distance(v.position) < 0.5)
        {
            return Ok(());
        }
        // Standing still can be threatened even when the held route already dodges the shot.
        if v.throws.is_empty()
            && !tomb::looming(v)
            && !cellar::looming(v, s.range)
            && let Some(step) = decision.movement.and_then(|waypoint| {
                runtime::held_movement(
                    &s.grid,
                    v.position,
                    waypoint,
                    combat::held_distance(v, self.profile.reaction),
                )
            })
            && combat::clearance(v, step) >= self.mind.cognition.pickup_clearance
        {
            return Ok(());
        }
        // Near the planned fight, keep weapon range from it; otherwise keep making way toward the plan.
        let engaged = s.enemies.iter().find(|e| {
            matches!(decision.goal, Goal::Fight(id) | Goal::Hunt(id) if id == e.id)
                && e.position.distance(v.position)
                    < if cellar::here(v) { 14. } else { s.range * 1.3 }
        });
        let aim = match engaged {
            Some(enemy) => Some(locker::stand(v, enemy.id, enemy.position, s.reach)),
            None => decision.movement.map(|step| dodge::Aim::Near(step, 0.)),
        };
        self.hazard_movement = None;
        decision.movement =
            dodge::walk(v, content, &s.grid, &s.enemies, aim, &s.perception, None).step;
        if decision.aim.is_none()
            && let Some(enemy) =
                combat::target(v, content, &s.grid, &s.enemies, s.range, s.passes_cover)
        {
            self.shoot(v, content, s, enemy, decision)?;
        }
        Ok(())
    }
    /// The plan: errands, social life, consumption and adventuring, by priority.
    #[allow(clippy::too_many_arguments)]
    fn choose(
        &mut self,
        v: &PlayerView,
        content: &Content,
        s: &Scene,
        mut decision: Decision,
        now: u64,
        reserved: bool,
        equipping: bool,
    ) -> Result<(Activity, Decision)> {
        // The market took over the window of every gift, and a gift without its plan was cancelled.
        if self.plan.owner() == Some(plan::Owner::Gift)
            && self.mind.social.gift_active()
            && !self.mind.market.claimed()
        {
            decision.item = None;
            if let plan::Errand::Act(activity, d) =
                self.errand(plan::Owner::Gift, v, content, s, &decision)?
            {
                return Ok((activity, d));
            }
        }
        // Consent and receipts outrank every errand; an advertised quote does not preempt a started one.
        // Nor does it keep a person waiting who said yes.
        if self.mind.market.locked()
            || reserved
                && (self.guest().is_none() || self.mind.market.engaged())
                && self.plan.owner().is_none_or(|o| o == plan::Owner::Trade)
        {
            decision.item = None;
            if let Some(market) = self.mind.market.decide(
                v,
                content,
                self.mind.future_class,
                &s.grid,
                &mut self.rng,
            )? {
                if self.plan.owner() != Some(plan::Owner::Trade) {
                    self.plan.abort(now, "superseded by a reserved exchange");
                    self.plan
                        .start(now, plan::Owner::Trade, "reserved exchange".into());
                }
                return Ok((Activity::Trade, market));
            }
        }
        if (equipping && s.remedy.is_none())
            || (v.map.template.as_deref() == Some("vault") && s.inspecting)
        {
            return Ok((Activity::Equip, decision));
        }
        if decision.item.is_none()
            && !reserved
            && v.map.template.as_deref() == Some("nexus")
            && let Some(drop) = progression::discard(v, content, self.mind.future_class)?
        {
            tracing::info!(
                account = v.session.account,
                ?drop,
                "junk left in a Nexus bag"
            );
            decision.item = Some(drop);
            return Ok((Activity::Equip, decision));
        }
        if self.plan.overdue(now) {
            self.plan.abort(now, "deadline passed");
        }
        if let Some(d) = self.accompany(v, s, &decision) {
            return Ok((Activity::Social, d));
        }
        // The current errand runs first, so no other policy can undo it half-way.
        if let Some(owner) = self.plan.owner() {
            match self.errand(owner, v, content, s, &decision)? {
                plan::Errand::Act(activity, d) => return Ok((activity, d)),
                plan::Errand::Done(reason) => self.plan.complete(now, reason),
                plan::Errand::Abort(reason) => self.plan.abort(now, reason),
                plan::Errand::Yield => {}
            }
        }
        if self.plan.idle() {
            for owner in plan::Owner::ERRANDS {
                if self.skips(owner, now) {
                    continue;
                }
                if let plan::Errand::Act(activity, d) =
                    self.errand(owner, v, content, s, &decision)?
                {
                    self.plan
                        .start(now, owner, self.reason(activity, &d, v, content));
                    return Ok((activity, d));
                }
            }
        }
        if decision.item.is_none()
            && !reserved
            && s.nearest
                .is_none_or(|e| e.position.distance(v.position) > 5.)
        {
            decision.item = match self.holiday.pet_out(v, content) {
                Some(pet) => Some(pet),
                None => {
                    progression::consume(v, content, &self.mind.market, self.mind.future_class)?
                }
            };
            if decision.item.is_some() {
                return Ok((Activity::Consume, decision));
            }
        }
        if (self.proposing
            || self
                .offered
                .as_ref()
                .is_some_and(|o| o.until > v.elapsed_ms)
            || self.agreement.is_none()
                && self.guest().is_none()
                && (self.awaits_answer(v) || self.chatting(v.elapsed_ms)))
            && peaceful(&s.enemies, v.position)
        {
            self.destination = None;
            self.stationary = v.tick;
            return Ok((Activity::Social, decision));
        }
        if v.map.template.as_deref() == Some("vault") && self.agreement.is_none() {
            if self.mind.social.trying_loadout(v) {
                decision.aim = Some(Pos {
                    x: v.position.x + self.heading.cos() * 6.,
                    y: v.position.y + self.heading.sin() * 6.,
                });
            } else {
                decision.journey = Some(Journey::Nexus);
            }
            return Ok((Activity::Linger, decision));
        }
        if self.agreement.is_none()
            && !self.profile.seated
            && peaceful(&s.enemies, v.position)
            && let Some(social) = self.mind.social.decide(v, &self.holiday.humans)
            && (!matches!(social.goal, Goal::Follow(_)) || s.quarry.is_none())
        {
            return Ok((Activity::Social, social));
        }
        if v.map.template.as_deref() == Some("nexus")
            && (self.profile.seated
                || self.agreement.is_none()
                    && self.guest().is_none()
                    && v.time_ms < self.nexus_until)
        {
            if decision.item.is_none()
                && self.group.is_none()
                && self.companion.is_none()
                && s.enemies.is_empty()
            {
                let free = |p: Pos, room: f32| {
                    v.player_markers.iter().all(|peer| {
                        peer.id == v.session.player || peer.position.distance(p) >= room
                    })
                };
                let available = |p: Pos| {
                    p.distance(v.position) <= 7. && s.grid.segment(v.position, p) && free(p, 2.)
                };
                // Live: spots were re-picked whenever a step broke the line to them or a peer passed by, so
                // Nexus bots shuffled around each other; a chosen spot is kept until someone takes it.
                if self
                    .nexus_spot
                    .is_none_or(|p| !free(p, 0.8) || p.distance(v.position) > 10.)
                {
                    let (x, y) = tile(v.position);
                    self.nexus_spot = (x.saturating_sub(7)..=x.saturating_add(7))
                        .flat_map(|x| {
                            (y.saturating_sub(7)..=y.saturating_add(7)).map(move |y| (x, y))
                        })
                        .map(center)
                        .filter(|p| available(*p))
                        .choose(&mut self.rng);
                }
                if let Some(spot) = self.nexus_spot {
                    decision.goal = Goal::Linger;
                    if v.position.distance(spot) > 0.3 {
                        decision.movement = s.grid.next(v.position, spot);
                    }
                } else {
                    decision.goal = Goal::NexusNoRoom;
                }
            }
            return Ok((Activity::Linger, decision));
        }
        Ok((
            Activity::Adventure,
            self.adventure(v, content, s, decision)?,
        ))
    }
    /// One errand's policy: act now, yield this decision to the outing, or report completion.
    fn errand(
        &mut self,
        owner: plan::Owner,
        v: &PlayerView,
        content: &Content,
        s: &Scene,
        decision: &Decision,
    ) -> Result<plan::Errand> {
        use plan::Errand::{Abort, Act, Done, Yield};
        let peaceful = peaceful(&s.enemies, v.position);
        let idle = || Decision {
            goal: Goal::Wait,
            movement: None,
            aim: None,
            item: decision.item.clone(),
            journey: None,
            chat: None,
        };
        Ok(match owner {
            plan::Owner::Trade | plan::Owner::Bank | plan::Owner::Gift
                if peaceful && self.awaits_answer(v) =>
            {
                Yield
            }
            // Someone is waiting to set off.
            plan::Owner::Trade | plan::Owner::Bank
                if self.guest().is_some() && !self.mind.market.engaged() =>
            {
                if self.plan.owner() == Some(owner) {
                    Done("left with a partner")
                } else {
                    Yield
                }
            }
            plan::Owner::Trade => {
                // A dungeon left for a sale has to be fought again from its door.
                if !matches!(v.map.template.as_deref(), Some("nexus") | Some("vault"))
                    && (!peaceful || self.committed(v) || Self::in_dungeon(v))
                {
                    return Ok(Yield);
                }
                let started = self.plan.owner() == Some(owner);
                if v.map.template.as_deref() == Some("realm")
                    && s.health >= 0.75
                    && if started {
                        self.mind.market.sought
                    } else {
                        self.mind
                            .market
                            .trip_due(v, content, self.mind.future_class)?
                    }
                {
                    self.mind.market.sought = true;
                    let mut d = idle();
                    d.journey = Some(Journey::Nexus);
                    return Ok(Act(Activity::Trade, d));
                }
                match self.mind.market.decide(
                    v,
                    content,
                    self.mind.future_class,
                    &s.grid,
                    &mut self.rng,
                )? {
                    Some(mut market) => {
                        if market.item.is_none() {
                            market.item = decision.item.clone();
                        }
                        Act(Activity::Trade, market)
                    }
                    None => Done("market visit finished"),
                }
            }
            plan::Owner::Event => {
                let allow_idle = !self.committed(v) && decision.item.is_none();
                match self
                    .mind
                    .events
                    .decide(v, content, &s.grid, self.profile, allow_idle)?
                {
                    Some(mut event) => {
                        if decision.item.is_some() {
                            event.item = decision.item.clone();
                        }
                        Act(Activity::Event, event)
                    }
                    None => Done("event needs nothing more"),
                }
            }
            plan::Owner::Bank => {
                let started = self.plan.owner() == Some(owner);
                // Live: 59 of 70 banking trips from the Realm came back with the same full bag; the Vault was full.
                let due = started
                    || !self.mind.market.reserves_stock()
                        && !self.mind.market.vault_full()
                        && self.agreement.is_none()
                        && progression::stash(v, content, self.mind.future_class)?;
                match v.map.template.as_deref() {
                    _ if !due => Yield,
                    Some("vault") => {
                        match progression::bank(
                            v,
                            content,
                            &s.grid,
                            self.mind.future_class,
                            self.mind.market.reserved_kind(),
                        )? {
                            Some(d) if matches!(d.goal, Goal::Bank(_)) => Act(Activity::Bank, d),
                            _ => Done("own Vault organized"),
                        }
                    }
                    Some("nexus") => match v.objects.iter().find(|p| p.kind == 0x720 && p.usable) {
                        Some(portal) => {
                            let mut d = idle();
                            d.goal = Goal::Portal(portal.id);
                            if v.position.distance(portal.position) <= 2. {
                                d.journey = Some(Journey::Portal(portal.id));
                            } else {
                                d.movement = s.grid.towards(v.position, portal.position);
                            }
                            Act(Activity::Bank, d)
                        }
                        None if started => Abort("no usable Vault portal observed"),
                        None => Yield,
                    },
                    Some("realm")
                        if peaceful
                            && s.health >= 0.75
                            && (started
                                || v.character
                                    .items
                                    .iter()
                                    .skip(4)
                                    .filter(|k| **k >= 0)
                                    .count()
                                    >= 6) =>
                    {
                        let mut d = idle();
                        d.journey = Some(Journey::Nexus);
                        if self.group.is_some() {
                            d.chat = Some("nexus");
                        }
                        Act(Activity::Bank, d)
                    }
                    _ => Yield,
                }
            }
            plan::Owner::Call => {
                if self.plan.owner() == Some(owner) {
                    return Ok(Done("teleport requested"));
                }
                match self.call_target(v, content)? {
                    Some(target) => {
                        self.next_teleport = v.time_ms + 10_000;
                        let mut d = idle();
                        d.goal = Goal::Follow(target);
                        d.journey = Some(Journey::Regroup(target));
                        Act(Activity::Call, d)
                    }
                    None => Yield,
                }
            }
            plan::Owner::Gift => {
                if self.mind.social.gift_active() {
                    let mut d = idle();
                    let to = self.mind.social.bring_to(v);
                    let to = to.filter(|to| self.crowd.bands.survivable(v, *to));
                    d.movement = to.and_then(|to| s.grid.towards(v.position, to));
                    Act(Activity::Social, d)
                } else if self.plan.owner() == Some(owner) {
                    Done("gift offer resolved")
                } else if decision.item.is_none() && self.equipment_opportunity(v, content)? {
                    Act(Activity::Social, idle())
                } else {
                    Yield
                }
            }
            plan::Owner::Goal => Yield,
        })
    }

    /// Errands, exchanges and the end of the session take a player away in mid-talk.
    fn leaving(&self, v: &PlayerView) -> bool {
        v.lifecycle.busy
            || self.finishing_since.is_some()
            || self.mind.social.gift_active()
            || self.mind.market.engaged()
            || matches!(
                self.plan.owner(),
                Some(plan::Owner::Bank | plan::Owner::Call)
            )
            || !self.plan.idle() && matches!(self.goal, Goal::Portal(_))
    }

    fn committed(&self, v: &PlayerView) -> bool {
        self.group.is_some() || self.spoken_for(v)
    }
    /// Bound to one player or deal, unlike members of an outing, who may take in what they pass.
    fn spoken_for(&self, v: &PlayerView) -> bool {
        self.agreement.is_some()
            || self.companion.is_some()
            || self.guest().is_some()
            || self.proposing
            || self
                .offered
                .as_ref()
                .is_some_and(|o| o.until > v.elapsed_ms)
            || self.mind.social.gift_active()
            || self.mind.market.reserves_stock()
    }

    /// Safety always outranks any activity: retreat, dodge, or leave for the Nexus.
    // Live: a dozen bots shuffled between two tiles for minutes; the stall check saw movement and never fired.
    fn snapshot_stalled_travel(&mut self, v: &PlayerView) {
        self.trail
            .push_back((v.time_ms, v.position, self.destination, self.goal.clone()));
        while self
            .trail
            .front()
            .is_some_and(|(t, _, _, _)| v.time_ms.saturating_sub(*t) > 10_000)
        {
            self.trail.pop_front();
        }
        let Some((start, from)) = self.trail.front().map(|(t, p, _, _)| (*t, *p)) else {
            return;
        };
        let steps: BTreeSet<_> = self
            .trail
            .iter()
            .filter_map(|(_, _, s, _)| s.map(tile))
            .collect();
        if v.time_ms.saturating_sub(start) < 9_000
            || v.time_ms < self.next_snapshot
            || from.distance(v.position) >= 2.
            || steps.len() < 2
            || !matches!(
                self.goal,
                Goal::Venture | Goal::Explore(..) | Goal::Hunt(_) | Goal::Follow(_)
            )
                    // Circling a target being fought is combat, not a stalled trip.
            || matches!(self.goal, Goal::Hunt(_)) && self.travel.is_none()
        {
            return;
        }
        let Some(grid) = self.navigation.as_ref() else {
            return;
        };
        self.next_snapshot = v.time_ms + 300_000;
        let (x0, y0) = tile(v.position);
        let map: Vec<String> = (y0 - 5..=y0 + 5)
            .map(|y| {
                (x0 - 5..=x0 + 5)
                    .map(|x| {
                        let p = (x, y);
                        if p == (x0, y0) {
                            '@'
                        } else if !grid.known.contains(&p) {
                            '?'
                        } else if grid.full_occupy.contains(&p) {
                            'T'
                        } else if self.blocked.contains_key(&p) {
                            'x'
                        } else if !grid.walkable.contains(&p) {
                            '#'
                        } else {
                            '.'
                        }
                    })
                    .collect()
            })
            .collect();
        let recent: Vec<_> = self
            .trail
            .iter()
            .rev()
            .filter_map(|(_, p, s, g)| s.map(|s| (p.x, p.y, s.x, s.y, format!("{g:?}"))))
            .take(12)
            .collect();
        tracing::warn!(
            player = v.session.player,
            account = v.session.account,
            world = v.session.world,
            layout = ?v.map.layout,
            goal = ?self.goal,
            trip = ?self.travel.as_ref().map(|(_, _, to)| (to.x, to.y)),
            x = v.position.x,
            y = v.position.y,
            recent = ?recent,
            map = map.join("/"),
            "autonomous travel made no net progress"
        );
    }
    fn reflex(
        &mut self,
        v: &PlayerView,
        content: &Content,
        s: &Scene,
        decision: &mut Decision,
    ) -> Result<bool> {
        let Scene {
            enemies,
            nearest,
            range,
            threatened,
            retreat,
            outmatched,
            remedy,
            ..
        } = s;
        let (range, threatened, retreat, outmatched, nearest, remedy) = (
            *range,
            *threatened,
            *retreat,
            *outmatched,
            *nearest,
            *remedy,
        );
        let (grid, perception) = (&s.grid, &s.perception);
        if !self
            .loot_crossing
            .is_some_and(|id| v.objects.iter().any(|o| o.id == id))
            && self.leave_hazard(v, grid, decision)?
        {
            return Ok(true);
        }
        if retreat || threatened {
            let hp = v.character.hp;
            let reachable =
                (enemies.iter()).any(|e| e.position.distance(v.position) < cellar::retreat(e));
            // Live: 32 of 32 sampled Recover frames never fired. A 2012 player backing off kept shooting.
            let opponent = combat::target(v, content, grid, enemies, range, s.passes_cover);
            let pressured = threatened
                || nearest.is_some_and(|e| e.position.distance(v.position) < range * 1.3);
            let holding = enemies.iter().any(|e| self.shield.holding(v, e, enemies));
            let quiet = if oryx::chamber(v) {
                oryx::QUIET
            } else {
                combat::OUT_OF_REACH
            };
            let resting = reachable
                || oryx::chamber(v)
                    && nearest.is_some_and(|e| e.position.distance(v.position) < quiet);
            let mut away = || {
                if holding {
                    return self.shield.wait(v, grid, enemies);
                }
                if let Some(step) = grid.descend(v.position, &perception.back) {
                    return dodge::Aim::Back(step);
                }
                match dodge::refuge(v, grid, enemies, 5., |p| {
                    enemies
                        .iter()
                        .all(|e| p.distance(e.position) >= quiet.max(cellar::retreat(e)))
                }) {
                    Some(step) => dodge::Aim::Near(step, 0.),
                    None => dodge::Aim::Away,
                }
            };
            let aim = if retreat {
                resting.then(&mut away)
            } else if let Some(blue) = remedy {
                Some(dodge::Aim::Near(blue.position, 0.))
            } else {
                opponent.map(|e| dodge::Aim::Near(e.position, range))
            };
            let mut walk = dodge::walk(v, content, grid, enemies, aim, perception, None);
            // Only what the best walk cannot dodge counts, plus one shot nobody has seen yet.
            let incoming = walk.hurt;
            let reserve = if incoming > 0 || retreat && reachable {
                // A swarm's small hits add up faster than any single shot suggests, but those in sight are counted already.
                let dungeon = Self::raiding(v);
                // Live: volleys overlap in the Realm while a player is still leaving it.
                (s.hit * if dungeon { 1 } else { 2 }).max(v.bot_damage_3s as i32 / 4 - incoming)
            } else {
                0
            };
            let risk = incoming + reserve;
            let urgent = risk >= hp;
            if urgent && !retreat {
                walk = dodge::walk(v, content, grid, enemies, Some(away()), perception, None);
            }
            let retreat = retreat || urgent;
            let emergency = retreat || remedy.is_some();
            if emergency {
                decision.goal = if retreat {
                    Goal::Recover
                } else {
                    Goal::Remedy(remedy.expect("emergency remedy").id)
                };
            }
            if let Some(vent) = s.air.as_ref().filter(|_| emergency) {
                decision.movement = self.vent_step(v, content, s, vent);
            } else if retreat && (resting || threatened) || remedy.is_some() && pressured {
                decision.movement = walk.step;
            }
            let potion = combat::health_potion(v, content);
            let mut healing = combat::selected_heal(v, content, decision.item.as_ref());
            // Volleys can overlap during the time it takes to leave the Realm. An inventory action is not a heal.
            if urgent
                && hp + healing <= risk
                && let Some((slot, heal)) = potion
                && hp + heal.min(v.character.stats[0] - hp) > risk
            {
                decision.item = Some(Action::Use {
                    slot,
                    x: v.position.x,
                    y: v.position.y,
                });
                healing = heal.min(v.character.stats[0] - hp);
            }
            let escape =
                if outmatched && nearest.is_some_and(|e| e.position.distance(v.position) < 4.) {
                    Some("near_outmatched")
                } else if urgent && hp + healing <= risk {
                    Some(if incoming >= hp {
                        "lethal_volley"
                    } else if incoming > 0 {
                        "volley_margin"
                    } else {
                        "under_fire_low_health"
                    })
                } else if potion.is_none() && reachable && hp <= s.hit && !urgent {
                    Some("next_hit_lethal")
                } else {
                    None
                };
            if let Some(reason) = escape
                && (urgent || decision.item.is_none())
                && v.map.template.as_deref() != Some("nexus")
            {
                if reason == "volley_margin" {
                    v.volley_margin_ms
                        .store(v.time_ms + 1, std::sync::atomic::Ordering::Relaxed);
                }
                tracing::info!(
                    account = v.session.account,
                    character = v.session.character,
                    player = v.session.player,
                    world = %v.map.name,
                    world_ms = v.time_ms,
                    level = v.character.level,
                    hp = v.character.hp,
                    max_hp = v.character.stats[0],
                    incoming,
                    threats = ?combat::forecast_threats(v, content),
                    damage_taken_3s = v.bot_damage_3s,
                    hit = s.hit,
                    reserve,
                    healing,
                    reason,
                    "autonomous recovery escape selected"
                );
                self.plan
                    .record(plan::now(), plan::Kind::Escape, None, reason.into());
                decision.journey = Some(Journey::Nexus);
                return Ok(true);
            }
            // In a dungeon resting is free, so potions wait until two more hits would kill.
            if retreat
                && decision.item.is_none()
                && let Some((slot, heal)) = potion
                && v.character.stats[0] - hp >= (heal as f32 * 0.35) as i32
                && (hp <= risk + reserve
                    || hp <= half_hp(v) && v.bot_damage_3s > 150
                    || !Self::raiding(v))
            {
                decision.item = Some(Action::Use {
                    slot,
                    x: v.position.x,
                    y: v.position.y,
                });
            }
            if retreat && decision.item.is_none() {
                decision.item = combat::mend(v, content)?;
            }
            if retreat
                && decision.item.is_none()
                && !perception.saving
                && let Some(enemy) = nearest
            {
                combat::cast(v, content, grid, enemy, decision)?;
            }
            if emergency && let Some(enemy) = opponent {
                self.shoot(v, content, s, enemy, decision)?;
            }
            if retreat && decision.item.is_none() && cellar::here(v) {
                cellar::close::escape(v, content, grid, enemies, decision);
            }
            return Ok(emergency);
        }
        Ok(false)
    }
    /// Default activity: fight, loot, quest, take portals, keep company and explore, by score.
    fn adventure(
        &mut self,
        v: &PlayerView,
        content: &Content,
        s: &Scene,
        mut decision: Decision,
    ) -> Result<Decision> {
        self.expire_cover_attempt(v);
        self.look_around(v);
        let steering = self.steering.take();
        let (enemies, grid, perception) = (&s.enemies, &s.grid, &s.perception);
        let (nearest, quarry, range, health) = (s.nearest, s.quarry, s.range, s.health);
        let mut choices = Vec::new();
        let event_area = self.mind.events.area(v);
        let farmer = self.farms_godlands(v);
        let approaching_godlands = farmer && !bands::in_godlands(v, v.position);
        let reaction_distance = combat::held_distance(v, self.profile.reaction);
        let fighting_nearby = matches!(self.goal, Goal::Fight(id) if enemies.iter().any(|enemy| {
            enemy.id == id
                && enemy.position.distance(v.position) < range + reaction_distance
                && progression::can_fight(v, content, enemy)
                && progression::vulnerable(enemy)
        }));
        let seeking = self.seeking(v);
        // Level 20s weigh whether a Realm quest is worth it; lower levels keep following their leveling quests.
        let veteran_realm = v.map.template.as_deref() == Some("realm") && v.character.level == 20;
        self.holiday.hunting = None;
        let mut rushing_hero = false;
        let mut worn = None;
        let quest = (enemies.iter().find(|e| self.rally.joins(e.id)))
            .or_else(|| enemies.iter().find(|e| v.quest == Some(e.id)));
        let realm_quest = if let Some(quest) = quest
            && let Some(appeal) = self.quest_appeal(v, content, quest)
        {
            let joined = appeal.joins(progression::can_fight(v, content, quest));
            if self.quest_interest != Some((quest.id, joined)) {
                self.quest_interest = Some((quest.id, joined));
                tracing::info!(
                    account = v.session.account,
                    quest = quest.kind,
                    score = appeal.score,
                    value = appeal.value,
                    crowd = appeal.crowd,
                    habit = ?appeal.habit,
                    wants = ?appeal.wants,
                    rush = appeal.rush,
                    joined,
                    "autonomous realm quest appeal"
                );
            }
            // Live: bots stood at the invincible Pentaract core; while a quest cannot be hurt, its nearest guard is the fight.
            let target = if progression::vulnerable(quest) {
                quest
            } else {
                // Live: Pentaract towers grow back unless all five fall within 15 seconds, and bots killed 166 of them
                // one by one in five hours; a tile of walking is worth 60 health when wearing them down evenly.
                let worth = |e: &VisibleObject| {
                    let distance = e.position.distance(v.position);
                    if appeal.rush {
                        e.hp as f32 - 60. * distance
                    } else {
                        -distance
                    }
                };
                let guard = enemies
                    .iter()
                    .filter(|e| {
                        progression::vulnerable(e)
                            && progression::can_fight(v, content, e)
                            && e.position.distance(quest.position) < 20.
                    })
                    .max_by(|a, b| worth(a).total_cmp(&worth(b)));
                worn = guard.filter(|_| appeal.rush).map(|e| (e.id, e.kind));
                guard.unwrap_or(quest)
            };
            self.holiday.hunting = appeal.wants.filter(|_| joined);
            rushing_hero = appeal.rush;
            joined.then(|| {
                // Going round the towers must not end at the eyes of the nearest one.
                let score = if worn.is_some() { 120. } else { appeal.score };
                let (goal, position) = if appeal.rush && self.rally.holding {
                    (Goal::Gather(v.session.player), v.position)
                } else {
                    (Goal::Hunt(target.id), target.position)
                };
                choices.push((score, goal.clone(), position));
                goal
            })
        } else {
            None
        };
        // A Venture trip kept past arrival can circle a destination it has already reached.
        if self
            .travel
            .as_ref()
            .is_some_and(|(kept, _, to)| *kept == Goal::Venture && to.distance(v.position) < 4.)
        {
            self.travel = None;
        }
        if matches!(
            self.goal,
            Goal::Fight(_) | Goal::Hunt(_) | Goal::Loot(_) | Goal::Follow(_)
        ) {
            self.engaged = v.time_ms;
        }
        // An emptied spot bores the experienced first; they walk on and the rest follow, which is all a train's leader is.
        let leg = (farmer && !approaching_godlands)
            .then(|| bands::leg(v, self.course, |p| !self.blocked.contains_key(&tile(p))))
            .flatten();
        let restless =
            v.time_ms >= self.engaged + 1000 + self.profile.reaction.saturating_sub(3) * 2500;
        // A short kite off the fringe shouldn't reopen a completed Godlands trip.
        let fringe_fight =
            approaching_godlands && fighting_nearby && bands::near_godlands(v, reaction_distance);
        // A quest worth following is where this player goes; otherwise it heads for its own band, a level 20's Godlands.
        if v.map.template.as_deref() == Some("realm")
            && realm_quest.is_none()
            && !fringe_fight
            && health >= (self.profile.recovery + 0.1).max(0.75)
        {
            // Touching a fringe tile can stop offering Venture before the bot reaches its destination.
            let kept_godlands = self.travel.as_ref().and_then(|(kept, _, to)| {
                (farmer && *kept == Goal::Venture && bands::in_godlands(v, *to)).then_some(*to)
            });
            let source = (self.crowd.bands.source)
                .filter(|(portal, p)| {
                    seeking == Some(*portal) && self.crowd.bands.survivable(v, *p)
                })
                .map(|(_, p)| p);
            if let Some(ground) = kept_godlands
                .or(source)
                .or_else(|| self.crowd.bands.venture(v))
                .or(leg.filter(|_| restless))
            {
                choices.push((60. + self.profile.resources, Goal::Venture, ground));
            }
        }
        // Live: level 20s heading for the Godlands or their arrow stopped for every enemy in range until the trip timed out.
        let heading = realm_quest.is_some() || choices.iter().any(|(_, g, _)| *g == Goal::Venture);
        let tomb = tomb::here(v);
        // Grated rooms cannot stay cleared; geared players push past snakes: https://whyigame.wordpress.com/2012/05/31/rotmg-oops-1-snakes-in-a-pit/
        let dungeon = Self::raiding(v);
        // Dr Terrible hides for 20 seconds at a time; what he left behind is the fight until he returns.
        let hiding = v.map.template.as_deref() == Some("mad-lab")
            && enemies
                .iter()
                .any(|e| events::objective(e.kind) && !progression::vulnerable(e));
        if let Some(oryx) = oryx::foe(v) {
            // Between his openings, what he summons comes first.
            let score = if progression::vulnerable(oryx) {
                200.
            } else {
                97.
            };
            choices.push((score, Goal::Fight(oryx.id), oryx.position));
        } else if let Some(area) = event_area {
            let (x, y) = tile(area);
            choices.push((if hiding { 20. } else { 97. }, Goal::Survey(x, y), area));
        }
        let seasoned = v.character.level == 20
            && v.character.stats[3] >= 20
            && self.mind.cognition.directions >= 8;
        let rushing = dungeon
            && seasoned
            && !hiding
            // Whatever is passed in the Tomb follows, and the next room brings two Lords.
            && !tomb
            && !oryx::castle(v)
            // Walking on through a crowd that hits this hard ends in the middle of it.
            // Short weapons fight a crowd from its middle, so in Ocean Trench they go round it.
            && (v.character.oxygen >= 0 && range < 5.
                || dodge::exposure(&dodge::foes(v, content, enemies), v.position) < 100.)
            && health >= 0.75;
        // Nothing dies while it is being healed, so the quest's healers go first, one at a time and the weakest soonest.
        let healers: Vec<_> = enemies
            .iter()
            .filter(|e| tomb && progression::vulnerable(e) && Self::heals_quest(v, content, e))
            .collect();
        let weakest = |foes: &[&&VisibleObject]| {
            let rank = |e: &VisibleObject| {
                e.position.distance(v.position) + 10. * e.hp as f32 / e.max_hp as f32
                    - if self.goal == Goal::Fight(e.id) {
                        5.
                    } else {
                        0.
                    }
            };
            foes.iter()
                .min_by(|a, b| rank(a).total_cmp(&rank(b)))
                .map(|e| (e.id, e.position))
        };
        let foe = enemies
            .iter()
            .find(|e| tomb::boss(e.kind) && !tomb::spared(v, e));
        let urgent: Vec<_> = enemies
            .iter()
            .filter(|e| {
                tomb && progression::vulnerable(e)
                    && tomb::urgent(v, foe.is_some(), e, range)
                    && grid.walkable.contains(&tile(e.position))
                    && shot_clear(v, grid, e.position, s.passes_cover)
            })
            .collect();
        let focus = weakest(&urgent)
            .or_else(|| weakest(&healers))
            .or_else(|| foe.map(|e| (e.id, e.position)));
        // A boss set aside loses the quest arrow too, even if it only walked out of sight.
        let essential = |goal: &Goal| {
            matches!(goal, Goal::Hunt(id) | Goal::Fight(id)
            if Self::dungeon_quest(v, *id)
                || tomb
                    && v.objects.iter().find(|o| o.id == *id).is_none_or(|o| {
                        content.objects[&o.kind].quest || Self::heals_quest(v, content, o)
                    }))
        };
        // The arrow jumps to whichever Sarcophagus is nearer; following it, bots walked back and forth between two for good.
        self.sarcophagus = self.sarcophagus.filter(|(id, at)| {
            v.quest.is_some()
                && (at.distance(v.position) > 12. || v.objects.iter().any(|o| o.id == *id))
        });
        if tomb && self.sarcophagus.is_none() {
            self.sarcophagus = (v.objects.iter())
                .find(|o| v.quest == Some(o.id) && !tomb::boss(o.kind))
                .map(|o| (o.id, o.position));
        }
        let elsewhere = self.sarcophagus.filter(|(id, _)| v.quest != Some(*id));
        if let Some((id, at)) = elsewhere {
            let (x, y) = tile(at);
            let goal = if v.objects.iter().any(|o| o.id == id) {
                Goal::Hunt(id)
            } else {
                Goal::Survey(x, y)
            };
            choices.push((97., goal, at));
        }
        // Walking on into what is already charging ends in the middle of it; it comes by itself.
        if oryx::castle(v)
            && enemies.iter().any(|e| {
                let gap = e.position.distance(v.position);
                (range..9.).contains(&gap)
                    && self.tracks.get(&e.id).is_some_and(|(_, _, to, _)| {
                        let (x, y) = (v.position.x - e.position.x, v.position.y - e.position.y);
                        to.x * x + to.y * y > 2. * gap
                    })
                    && shot_clear(v, grid, e.position, false)
            })
        {
            let (x, y) = tile(v.position);
            choices.push((100., Goal::Survey(x, y), v.position));
        }
        // The way on opens where the statues stood, once somebody is near; the last one may have died far from there.
        if oryx::castle(v)
            && v.quest.is_none()
            && let Some(home) = self.shield.home()
        {
            let (x, y) = tile(home);
            choices.push((97., Goal::Survey(x, y), home));
        }
        // The statues in the entrance hall come alive once every Sarcophagus is gone and someone stands near them.
        if tomb && v.quest.is_none() {
            let (x, y) = tile(self.entrance);
            choices.push((97., Goal::Survey(x, y), self.entrance));
        }
        if let Some((id, position)) = focus {
            choices.push((200., Goal::Fight(id), position));
        }
        let mut greaters = Vec::new();
        let sleepers = oryx::sleepers(v, enemies);
        for enemy in enemies {
            if focus.is_some_and(|(id, _)| id == enemy.id)
                || tomb::spared(v, enemy)
                || cellar::spared(v, enemy)
            {
                continue;
            }
            if !progression::can_fight(v, content, enemy)
                || (events::shared(v.map.template.as_deref())
                    || content.objects[&enemy.kind].encounter)
                    && !progression::vulnerable(enemy)
            {
                continue;
            }
            if sleepers.iter().any(|s| s.id == enemy.id) {
                continue;
            }
            // Stheno remakes her pets and swarm every few seconds, so chasing them only pulls the bot off the queen.
            if v.map.template.as_deref() == Some("snake-pit")
                && matches!(
                    content.objects[&enemy.kind].name.as_str(),
                    "Stheno Pet" | "Stheno Swarm"
                )
            {
                continue;
            }
            let d = enemy.position.distance(v.position);
            // Lil' Ghost Pirates rise again where they fall; the rest only trap a runner once they give chase.
            if locker::locked(v)
                && (enemy.kind == locker::LIL_GHOST_PIRATE
                    || d > 10.
                    || !grid.segment(v.position, enemy.position))
            {
                continue;
            }
            if event_area.is_some() && !hiding && !events::objective(enemy.kind) && d > range {
                continue;
            }
            let protected = !progression::vulnerable(enemy);
            if bosses::spared(enemy.kind, enemies)
                || self.leaves_alone(v, enemy)
                || worn.is_some_and(|(id, kind)| kind == enemy.kind && id != enemy.id)
            {
                continue;
            }
            // Running past what hurts brings all of it along to the next room.
            let hard_hitting = content.objects[&enemy.kind]
                .projectiles
                .values()
                .any(|p| combat::cost(v, p.max, p.armor_piercing) * 25 > v.character.stats[0]);
            // Travellers shoot what is below their band in passing instead of stopping for it.
            let passing = heading
                && (approaching_godlands && !bands::in_godlands(v, enemy.position)
                    || content.objects[&enemy.kind].terrain != 0
                        && bands::tier(content.objects[&enemy.kind].terrain)
                            < self.crowd.bands.limit);
            let score = 45. - d * 2.
                + if d < range
                    && !passing
                    && (!dungeon
                        // Going round to an enemy behind cover undid the trip's last steps, over and over.
                        || (!rushing || hard_hitting && v.quest.is_some())
                            && content.objects[&enemy.kind].xp_multiplier > 0.
                            && shot_clear(v, grid, enemy.position, s.passes_cover)
                        || Self::dungeon_quest(v, enemy.id)
                        || bosses::stray(enemy.kind, enemies))
                {
                    60. + (enemy.max_hp as f32).sqrt().min(20.)
                } else {
                    0.
                }
                // Live: bots at a Cube God shot its Overseers for minutes; the chosen quest is the fight.
                + if d < range
                    && (realm_quest == Some(Goal::Hunt(enemy.id))
                        || Self::dungeon_quest(v, enemy.id))
                {
                    30.
                } else {
                    0.
                }
                // The insects around a commander are replaced as fast as they are shot.
                + if enemy.kind == oryx::COMMANDER
                    || enemy.kind == oryx::KNIGHT && oryx::unaided(v)
                {
                    20.
                } else {
                    0.
                }
                // His cages refill at once while he hides, but a turret gone is gone.
                + if hiding && enemy.kind == crate::dungeon::lab::TURRET {
                    70.
                } else {
                    0.
                };
            // combat::attack never aims at an invulnerable enemy, so choosing it held bots in place for hours.
            // Live: only the quest arrow shows an enemy out of sight, and a failed walk up to it set the quest aside for minutes.
            if !protected && (Self::in_dungeon(v) || d < crate::world::PLAYER_VIEW_RADIUS) {
                choices.push((score, Goal::Fight(enemy.id), enemy.position));
            }
            // Live: Greater snakes stand just past a sword's reach and deal most of a grate room's damage; they die before the push goes on.
            if dungeon
                && (v.map.template.as_deref() == Some("snake-pit")
                    && content.objects[&enemy.kind].name.starts_with("Greater Pit")
                    // It would follow to the next vent, where a player has to stand still.
                    || content.objects[&enemy.kind].name == "Giant Squid" && range >= 5.)
                && d < range * 2.
            {
                greaters.push(enemy.id);
                choices.push((130. - d * 2., Goal::Fight(enemy.id), enemy.position));
            }
            if v.map.template.as_deref() == Some("realm")
                && content.objects[&enemy.kind].god
                && content.objects[&enemy.kind].terrain == 1
                && (!farmer || bands::in_godlands(v, enemy.position))
                && self.crowd.bands.survivable(v, enemy.position)
            {
                choices.push((
                    76. + self.profile.resources,
                    Goal::Hunt(enemy.id),
                    enemy.position,
                ));
            }
            if seeking.is_some_and(|portal| bands::opens(content, enemy.kind, portal)) {
                choices.push((
                    76. + self.profile.resources,
                    Goal::Hunt(enemy.id),
                    enemy.position,
                ));
            }
            if events::shared(v.map.template.as_deref())
                && progression::vulnerable(enemy)
                && events::objective(enemy.kind)
            {
                choices.push((110., Goal::Hunt(enemy.id), enemy.position));
            }
            // Davy cannot be hurt while any of his lanterns is out.
            if enemy.kind == crate::dungeon::davy::UNLIT {
                choices.push((130. - d, Goal::Fight(enemy.id), enemy.position));
            }
            // Most dungeon bosses sleep shielded until someone comes near, and shield again between attacks.
            if v.quest == Some(enemy.id)
                && elsewhere.is_none()
                && !veteran_realm
                && !crate::quest::EVENT_BOSSES.contains(&enemy.kind)
                && (!protected || Self::in_dungeon(v) && !locker::locked(v))
                && (v.character.level >= 3 || d <= 48.)
            {
                choices.push((
                    if Self::in_dungeon(v) {
                        97.
                    } else if v.map.template.as_deref() == Some("realm") {
                        70. + self.profile.resources
                    } else {
                        55. + self.profile.resources
                    },
                    Goal::Hunt(enemy.id),
                    enemy.position,
                ));
            }
        }
        {
            let needs_mana = v.character.items[1] >= 0
                && v.character.mp / 2 < content.get(v.character.items[1] as u16)?.mana_cost;
            for bag in v
                .objects
                .iter()
                .filter(|o| content.objects[&o.kind].class == "Container")
            {
                // Kiting out of weapon range does not make the guarded chest safe to approach.
                if v.map.template.as_deref() == Some("realm")
                    && bag.kind == 0x501
                    && !peaceful(enemies, bag.position)
                {
                    continue;
                }
                if !self.handed_out(v, bag)
                    && progression::pickup(
                        v,
                        content,
                        bag,
                        self.mind.future_class,
                        Some(&self.mind.market),
                    )?
                    .is_some()
                {
                    // A distant objective must not outrank replenishing an exhausted ability.
                    let replenishing = needs_mana
                        && peaceful(enemies, v.position)
                        && bag
                            .contents
                            .iter()
                            .filter(|kind| **kind >= 0)
                            .any(|kind| content.objects[&(*kind as u16)].activate == "Magic");
                    let score = if replenishing {
                        98.
                    } else if bag
                        .contents
                        .iter()
                        .any(|k| holiday::prize(content, *k) && !v.character.items.contains(k))
                    {
                        // Nobody walks away from a pet lying across the arena.
                        96.
                    } else {
                        (40. + 16. * self.profile.resources
                            / (1. + v.position.distance(bag.position)))
                        .min(96.)
                    };
                    choices.push((score, Goal::Loot(bag.id), bag.position));
                }
            }
        }
        let peaceful = nearest.is_none_or(|e| e.position.distance(v.position) > 5.);
        let realm = if v.map.template.as_deref() == Some("nexus") && peaceful && health >= 0.75 {
            self.realm_portal(v, grid)?
        } else {
            None
        };
        if let Some((id, position)) = realm {
            choices.push((95., Goal::Portal(id), position));
        }
        for portal in v.objects.iter().filter(|portal| portal.usable) {
            let eligible = match v.map.template.as_deref() {
                Some("nexus") => matches!(portal.kind, 0x704 | 0x70e | 0x71c),
                Some("snake-pit") => matches!(portal.kind, 0x704 | 0x71d),
                Some("oryx-castle") => portal.kind == 0xd7b && events::ready(v, content),
                Some("oryx-chamber") => {
                    portal.kind == 0x71d || portal.kind == 0x700 && events::ready(v, content)
                }
                Some("wine-cellar") | Some("mad-lab") => {
                    matches!(portal.kind, 0x704 | 0x71d | 0x712)
                }
                Some("realm") if peaceful && health >= 0.75 => {
                    if let Some(g) = &self.group {
                        // Whoever came along for something else is not taken into a Mad Lab.
                        (portal.kind == 0x890 && g.guest.is_none()
                            || !g.finished && g.purpose.portal() == Some(portal.kind))
                            && if g.guest.is_some() {
                                progression::dungeon_ready(v, content, portal.kind)
                            } else {
                                progression::ready(v, content, portal.kind)
                            }
                    } else if matches!(portal.kind, 0x717 | 0x890)
                        || portal.kind == 0x718 && !farmer
                    {
                        progression::ready(v, content, portal.kind)
                    } else {
                        self.potion_run(v, content, portal)?
                    }
                }
                _ => Self::in_dungeon(v) && matches!(portal.kind, 0x704 | 0x70e),
            };
            if !eligible {
                continue;
            }
            let exiting =
                Self::in_dungeon(v) && matches!(portal.kind, 0x704 | 0x70e | 0x71d | 0x712);
            if exiting || ((peaceful || matches!(portal.kind, 0xd7b | 0x700)) && health >= 0.75) {
                let reward_waiting = choices.iter().any(|(_, goal, _)| {
                    if let Goal::Loot(id) = goal {
                        v.objects
                            .iter()
                            .find(|bag| bag.id == *id)
                            .is_some_and(|bag| {
                                bag.contents.iter().filter(|kind| **kind >= 0).any(|kind| {
                                    content.objects[&(*kind as u16)].stat_increase.is_some()
                                })
                            })
                    } else {
                        false
                    }
                });
                choices.push((
                    if exiting {
                        if reward_waiting
                            || events::shared(v.map.template.as_deref())
                                && choices
                                    .iter()
                                    .any(|(_, goal, _)| matches!(goal, Goal::Loot(_)))
                        {
                            0.
                        } else {
                            99.
                        }
                    } else if portal.kind == 0x700 {
                        101.
                    } else if portal.kind == 0xd7b
                        && holiday::wanted(content, self.holiday.date, crate::endgame::ORYX, |k| {
                            self.owns(v, k)
                        })
                        .is_some()
                    {
                        95. + holiday::WANT_BONUS / 3.
                    } else {
                        95.
                    },
                    Goal::Portal(portal.id),
                    portal.position,
                ));
            }
        }
        let committed = self.committed(v);
        let witnessed_portal = self.witnessed_portal(v, content, &choices, range);
        if let Some(portal) = witnessed_portal {
            let position = v
                .objects
                .iter()
                .find(|p| p.id == portal)
                .expect("observed portal exists")
                .position;
            choices.push((104., Goal::Portal(portal), position));
        }
        if let Some(agreement) = &self.agreement {
            let destination = match agreement.waiting {
                Some(position) => Some((Goal::Gather(v.session.player), position)),
                None => v
                    .objects
                    .iter()
                    .find(|p| p.name == agreement.partner && p.hp > 0)
                    .map(|p| (Goal::Follow(p.id), p.position)),
            };
            if let Some((goal, position)) = destination {
                choices.push((110., goal, position));
            }
        }
        for player in v
            .objects
            .iter()
            .filter(|o| content.objects[&o.kind].class == "Player")
        {
            let d = player.position.distance(v.position);
            if d > 4. && (self.companion == Some(player.id)) {
                let score = 100.;
                choices.push((score, Goal::Follow(player.id), player.position));
            }
        }
        if let Some(caller) = self.unseen_boss(v) {
            choices.push((quests::RUSH, Goal::Follow(caller.id), caller.position));
        }
        self.crowd.observe_gathering(v, &self.goal);
        if let Some(guest) = self.guest_afar(v, content, s) {
            tracing::info!(
                player = v.session.player,
                guest,
                "autonomous teleport to outing partner"
            );
            decision.journey = Some(Journey::Regroup(guest));
            decision.goal = Goal::Follow(guest);
            self.next_teleport = v.time_ms + 10_000;
            return Ok(decision);
        }
        self.keep_near(v, content, s, &mut choices, &mut decision);
        // A farmer under way is not called back by the crowd it left.
        let leading = farmer && self.travel.as_ref().is_some_and(|t| t.0 == Goal::Venture);
        let train = farmer.then(|| self.crowd.train(v));
        // Whoever goes with a walker is how a train moves on, not a straggler from the batch it left.
        let walking_on = matches!(self.goal, Goal::Follow(id) if self.crowd.walking(id).is_some());
        if let Some(train) = &train
            && !leading
            && !walking_on
            && realm_quest.is_none()
            && !committed
            && !s.threatened
            && peaceful
            && health >= 0.9
            && decision.item.is_none()
            && v.time_ms >= self.next_teleport
            && !choices.iter().any(|(score, _, _)| *score >= 95.)
            && let Some(marker) = self.crowd.godlands(v, train, |p| {
                !self.blocked.contains_key(&tile(p))
                    && enemies.iter().all(|e| e.position.distance(p) > 12.)
            })
        {
            tracing::info!(
                account = v.session.account,
                character = v.session.character,
                target = marker.id,
                distance = v.position.distance(marker.position),
                "autonomous godlands teleport"
            );
            self.next_teleport = v.time_ms + 10_000;
            self.travel = None;
            decision.goal = Goal::Venture;
            decision.journey = Some(Journey::Regroup(marker.id));
            return Ok(decision);
        }
        // Live: Godlands farmers split into two or three batches; one train within a few steps of its middle farms faster.
        if !leading
            && !walking_on
            && let Some(train) = train.as_ref().filter(|t| t.members.len() >= 2)
            && v.position.distance(train.centre) > 5.
            && let Some(&(id, position)) = train
                .members
                .iter()
                .filter(|m| m.0 != v.session.player)
                .min_by(|a, b| {
                    a.1.distance(train.centre)
                        .total_cmp(&b.1.distance(train.centre))
                })
        {
            choices.push((70., Goal::Follow(id), position));
        }
        // Players go where the people are; exploring alone is what is left when nobody suitable is on the minimap.
        if !committed
            && !rushing_hero
            // Approaching the quest's fight is the quest logic's job, landing well outside it.
            && let Some((marker, crowd)) = self.crowd.gathering(v, &self.goal, self.ambitious(), leading, |account| self.mind.social.bond(account), |position| {
                let quest = enemies.iter().find(|e| v.quest == Some(e.id));
                // Live: level 20s joined lowland crowds on unseen ground and farmed Hobbit Mages in groups of eight.
                let veteran_ground = v.character.level < 20
                    || quest.is_some_and(|q| q.position.distance(position) < 45.)
                    || self.crowd.bands.known(position).is_some_and(|band| band >= 3)
                    // A train walks onto Godlands it has not fought on yet.
                    || bands::in_godlands(v, position);
                !self.blocked.contains_key(&tile(position))
                    && quest.is_none_or(|q| q.position.distance(position) >= 20.)
                    && (!farmer || realm_quest.is_some() || bands::in_godlands(v, position))
                    && veteran_ground
            })
        {
            let score = 55. + 5. * crowd.min(6) as f32 + self.profile.companions;
            let distance = marker.position.distance(v.position);
            if let Some(u) = self.crowd.walking(marker.id) {
                self.course = u.y.atan2(u.x);
            }
            if !farmer
                && !choices.iter().any(|(s, _, _)| *s > score)
                && crowd >= 2
                && peaceful
                && health >= 0.75
                && distance > 24.
                && v.map.allow_teleport
                && v.time_ms >= self.next_teleport
            {
                tracing::info!(
                    account = v.session.account,
                    target = marker.id,
                    crowd,
                    distance,
                    world = v.session.world,
                    "autonomous gathering teleport"
                );
                self.next_teleport = v.time_ms + 10000;
                decision.goal = Goal::Follow(marker.id);
                decision.journey = Some(Journey::Regroup(marker.id));
                return Ok(decision);
            }
            choices.push((score, Goal::Follow(marker.id), marker.position));
        }
        // Revisiting an emptied room must not compete with progressing through the dungeon.
        if v.map.template.as_deref() == Some("realm")
            && let Some(place) = self.hunting
            && v.time_ms.saturating_sub(self.last_encounter)
                > ((if v.character.level < 3 {
                    60000.
                } else {
                    240000.
                }) / self.profile.resources) as u64
        {
            if v.position.distance(place) > 3. {
                let (x, y) = tile(place);
                choices.push((30., Goal::Revisit(x, y), center((x, y))));
            } else {
                self.hunting = None;
            }
        }
        let intentions = self.mind.intentions.as_ref().expect("observed intentions");
        for (score, goal, _) in &mut choices {
            *score += intentions.bonus(v, goal);
        }
        const LOOT_REACH: f32 = 1.4;
        let can_shoot =
            |p: Pos| p.distance(v.position) < range && shot_clear(v, grid, p, s.passes_cover);
        // Keep the detour filter cheap; line of fire is checked for selected or excluded targets.
        let detour = |goal: &Goal, p: Pos| match goal {
            Goal::Venture | Goal::Revisit(..) | Goal::Explore(..) => true,
            Goal::Survey(..) => p.distance(v.position) > oryx::approach(v),
            Goal::Hunt(_) | Goal::Fight(_) => p.distance(v.position) >= range,
            Goal::Loot(_) => p.distance(v.position) >= LOOT_REACH,
            _ => false,
        };
        if let Some((kept, deadline, to)) = self.travel.clone() {
            // Live: Venture's destination was re-chosen every decision from the current 8-tile region and flipped
            // at region edges, so bots walked back and forth; a trip keeps the destination it started with.
            for choice in choices
                .iter_mut()
                .filter(|c| c.1 == kept && kept == Goal::Venture)
            {
                choice.2 = to;
            }
            let offered = choices.iter().find(|(_, g, _)| *g == kept).map(|c| c.2);
            let boss = essential(&kept);
            if v.time_ms >= deadline
                && !boss
                && !(matches!(kept, Goal::Hunt(_) | Goal::Fight(_))
                    && offered.is_some_and(can_shoot))
            {
                self.travel = None;
                if let Goal::Hunt(id) | Goal::Fight(id) | Goal::Loot(id) = kept {
                    self.unreachable.insert(id, v.time_ms + 300_000);
                }
                if matches!(kept, Goal::Hunt(_) | Goal::Fight(_)) {
                    tracing::info!(player = v.session.player, goal = ?kept, "autonomous fight approach expired without a clear shot; set aside");
                }
                if let Some(p) = offered {
                    self.blocked.insert(tile(p), v.tick + 100);
                }
                self.plan.record(
                    plan::now(),
                    plan::Kind::Aborted,
                    self.plan.owner(),
                    "travel deadline passed".into(),
                );
            } else if offered.is_some() || matches!(kept, Goal::Explore(..)) {
                // A traveller can shoot a side enemy without giving up the route at a band edge.
                // Inside the Godlands a farmer's leg stops for every god; that is what it walks on to find.
                let farming = farmer && !approaching_godlands && kept == Goal::Venture;
                let approaching = v.map.template.as_deref() == Some("realm")
                    && matches!(kept, Goal::Hunt(_) | Goal::Venture)
                    && !farming
                    && offered.is_some_and(|p| detour(&kept, p));
                choices.retain(|(_, g, p)| {
                    *g == kept
                        || farming && matches!(g, Goal::Fight(_) | Goal::Hunt(_))
                        || !(detour(g, *p) || approaching && matches!(g, Goal::Fight(_)))
                        || matches!(g, Goal::Loot(_)) && !matches!(kept, Goal::Loot(_))
                        || Some(g) == realm_quest.as_ref()
                        || matches!(g, Goal::Hunt(id) if Self::dungeon_quest(v, *id))
                        || matches!(g, Goal::Fight(id) if greaters.contains(id))
                });
            }
        }
        // A melee farmer must close on the same construct even when another is already in reach.
        if let Some(id) = perception.construct
            && let Some(target) = enemies.iter().find(|e| e.id == id)
            && progression::can_fight(v, content, target)
        {
            choices.push((170., Goal::Fight(id), target.position));
        }
        self.unreachable.retain(|_, until| v.time_ms < *until);
        choices.retain(|(_, g, p)| match g {
            Goal::Hunt(id) | Goal::Fight(id) => {
                essential(g) || !self.unreachable.contains_key(id) || can_shoot(*p)
            }
            // A single kite past weapon range is not a disengagement; pick up nearby loot without a detour.
            Goal::Loot(id) => {
                !self.unreachable.contains_key(id) && (!fighting_nearby || !detour(g, *p))
            }
            _ => true,
        });
        let mut explore_objective = None;
        // Without a quest arrow the boss has to be found; a healthy player runs on past what it can dodge.
        let searching =
            dungeon && seasoned && v.quest.is_none() && event_area.is_none() && health >= 0.7;
        if event_area.is_some() && matches!(self.travel, Some((Goal::Explore(..), ..))) {
            self.travel = None;
        }
        // Exploration's maximum score is 20; a clear higher-ranked route makes its full-map search irrelevant.
        // A farmer with ground ahead waits where it stands; wandering would lead those who follow walkers nowhere.
        if leg.is_none()
            && (searching
                || !choices.iter().any(|(score, goal, position)| {
                    score + if *goal == self.goal { 8. } else { 0. } > 20.
                        && !self.blocked.contains_key(&tile(*position))
                        && grid.segment(v.position, *position)
                }))
        {
            if Self::in_dungeon(v) {
                let unseen =
                    |p: &TilePoint| !grid.known.contains(p) && !self.blocked.contains_key(p);
                // Two edges equally far off would otherwise take turns.
                let kept = match self.goal {
                    Goal::Explore(x, y) if unseen(&(x, y)) => self.route(v, grid, |p| *p == (x, y)),
                    _ => None,
                };
                let edge = self
                    .unlocked(v, grid)
                    .or_else(|| kept.or_else(|| self.route(v, grid, unseen))?.pop());
                if let Some((x, y)) = edge {
                    choices.push((
                        if searching { 60. } else { 12. },
                        Goal::Explore(x, y),
                        center((x, y)),
                    ));
                } else if !self.pools.is_empty() && v.quest.is_none() {
                    self.braving_pools = v.time_ms + 30_000;
                }
            } else if let Goal::Explore(x, y) = self.goal
                && tile(v.position) != (x, y)
                && grid.walkable.contains(&(x, y))
                && !self.blocked.contains_key(&(x, y))
            {
                // An adjacent position never records a visit to the target tile.
                choices.push((12., self.goal.clone(), center((x, y))));
            } else {
                // Nexus hedges can put the frontier outside a short leg; choosing only local tiles keeps bots inside the courtyard.
                let nexus = v.map.template.as_deref() == Some("nexus");
                let reachable = if nexus {
                    grid.reachable(v.position)
                } else {
                    grid.exploration_tiles(v.position)
                };
                self.nexus_explore_objective = self.nexus_explore_objective.filter(|t| {
                    nexus
                        && *t != tile(v.position)
                        && !self.blocked.contains_key(t)
                        && reachable.contains(t)
                });
                let next = self.nexus_explore_objective.or_else(|| {
                    let frontier = grid.frontier_tiles();
                    let worse = |a: &TilePoint, b: &TilePoint| {
                        (frontier.contains(a).cmp(&frontier.contains(b)))
                            .then_with(|| self.visits.get(b).cmp(&self.visits.get(a)))
                            .then_with(|| {
                                let value = |t| {
                                    let p = center(t);
                                    quarry.map_or_else(
                                        || {
                                            (p.x - v.position.x) * self.heading.cos()
                                                + (p.y - v.position.y) * self.heading.sin()
                                        },
                                        |enemy| -p.distance(enemy.position),
                                    )
                                };
                                value(*a).total_cmp(&value(*b))
                            })
                            .is_le()
                    };
                    reachable
                        .points()
                        .filter(|t| {
                            let distance = center(*t).distance(v.position);
                            !self.blocked.contains_key(t)
                                && distance > 3.
                                && (!nexus || distance < 24.)
                        })
                        // Asking of every tile whether it is survivable cost more than the search itself.
                        .fold(None, |best, t| {
                            let better = best.is_none_or(|best| worse(&best, &t))
                                && self.crowd.bands.survivable(v, center(t));
                            if better { Some(t) } else { best }
                        })
                });
                if let Some(objective) = next {
                    let (x, y) = if nexus {
                        grid.exploration_waypoint(v.position, objective)?
                    } else {
                        objective
                    };
                    explore_objective = nexus.then_some(objective);
                    choices.push((12., Goal::Explore(x, y), center((x, y))));
                }
            }
        }
        for (score, goal, _) in &mut choices {
            if *goal == self.goal {
                *score += 8.;
            }
        }
        choices.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, goal, destination) in choices {
            let shortcut = if matches!(goal, Goal::Hunt(_))
                && self.agreement.is_none()
                && self.companion.is_none()
                && self.guest().is_none()
                && health >= 0.75
                && peaceful
                && decision.item.is_none()
                && v.time_ms >= self.next_teleport
            {
                let clear = |p: Pos| enemies.iter().all(|e| e.position.distance(p) > 3.);
                if Some(&goal) == realm_quest.as_ref() {
                    // Whoever waits for the same arrival must not land on it in the same instant.
                    let turn = !rushing_hero || self.rng.gen_bool(0.1);
                    (self.crowd.nearest_to(v, destination, clear)).filter(|_| turn)
                } else {
                    self.crowd
                        .shortcut(v, destination)
                        .filter(|p| clear(p.position))
                }
                .map(|p| p.id)
            } else {
                None
            };
            let boss = essential(&goal);
            if shortcut.is_none() && !boss && self.blocked.contains_key(&tile(destination)) {
                if self.agreement.as_ref().is_some_and(|a| a.waiting.is_some()) {
                    return Ok(decision);
                }
                continue;
            }
            if let Goal::Loot(bag) = goal
                && matches!(self.goal, Goal::Explore(..) | Goal::Venture)
                && self.gives_up_on(v, bag, destination)
            {
                continue;
            }
            let combat = matches!(goal, Goal::Fight(_) | Goal::Hunt(_));
            // Between Ruthven's openings, keep off him instead of standing in his bats.
            let holding = enemies
                .iter()
                .any(|e| goal == Goal::Hunt(e.id) && self.shield.holding(v, e, enemies));
            let can_engage = holding || combat && can_shoot(destination);
            // Hermit and his tentacles stand in water nobody can enter; walk to where they are in reach.
            let destination = if combat && !can_engage {
                grid.beside(v.position, destination, range * 0.9)
            } else {
                destination
            };
            // An in-range enemy behind cover still needs an approach, not combat steering.
            let travelling = if combat {
                !can_engage
            } else {
                detour(&goal, destination)
            };
            let routed = match goal {
                Goal::Hunt(_) | Goal::Fight(_) if boss && shortcut.is_none() && !can_engage => {
                    self.cover_route(v, content, grid, destination, range, s.passes_cover)
                }
                Goal::Explore(..) | Goal::Survey(..) if Self::in_dungeon(v) => {
                    self.cover_route(v, content, grid, destination, range, s.passes_cover)
                }
                _ => None,
            };
            if let Some(Err(mut clearing)) = routed {
                clearing.item = decision.item;
                return Ok(clearing);
            }
            let routed = routed.and_then(Result::ok);
            let movement = match goal {
                Goal::Hunt(quest) if shortcut.is_some() => {
                    let target = shortcut.expect("selected dungeon shortcut missing");
                    self.next_teleport = v.time_ms + 10_000;
                    decision.journey = Some(Journey::Regroup(target));
                    tracing::info!(
                        account = v.session.account,
                        target,
                        quest,
                        world = v.session.world,
                        map = v.map.name,
                        "autonomous quest shortcut"
                    );
                    None
                }
                Goal::Gather(_) if v.position.distance(destination) < 0.7 => None,
                Goal::Survey(..) if v.position.distance(destination) <= oryx::approach(v) => None,
                Goal::Portal(id) if v.position.distance(destination) <= 2. => {
                    decision.journey = Some(Journey::Portal(id));
                    None
                }
                // Live: unthreatened bots strafed out of weapon range and walked back, over and over; 2012 players stood and shot.
                Goal::Fight(_) | Goal::Hunt(_)
                    if can_engage
                        && !Self::in_dungeon(v)
                        && (combat::undisturbed(v, enemies) || self.planted(v, s)) =>
                {
                    // A target strolls about a tile between decisions; leave that much reach to spare.
                    let slack = v.position.distance(destination) - (range - 1.5);
                    (slack > 0.75)
                        .then(|| grid.next(v.position, destination))
                        .flatten()
                        .map(|p| {
                            let part = (slack / v.position.distance(p)).min(1.);
                            Pos {
                                x: v.position.x + (p.x - v.position.x) * part,
                                y: v.position.y + (p.y - v.position.y) * part,
                            }
                        })
                }
                Goal::Fight(target) | Goal::Hunt(target) if can_engage => {
                    let heading = steering.filter(|(id, _)| *id == target).map_or_else(
                        || {
                            (v.position.y - destination.y).atan2(v.position.x - destination.x)
                                + std::f32::consts::FRAC_PI_2
                                    * if v.session.account % 2 == 0 { 1. } else { -1. }
                        },
                        |(_, heading)| heading,
                    );
                    let aim = if holding {
                        self.shield.wait(v, grid, enemies)
                    } else {
                        // A short weapon never reaches a target that backs away unless it is met where it is going.
                        let ahead = match self.tracks.get(&target) {
                            // Priests circle a Sarcophagus faster than anyone trailing them can catch up.
                            Some(track) if tomb => combat::meeting(v, content, destination, track),
                            Some(track) => Pos {
                                x: destination.x + track.2.x * 0.5,
                                y: destination.y + track.2.y * 0.5,
                            },
                            None => destination,
                        };
                        locker::stand(v, target, ahead, s.reach)
                    };
                    let movement = dodge::walk(
                        v,
                        content,
                        grid,
                        enemies,
                        Some(aim),
                        perception,
                        Some(combat::Steering {
                            heading,
                            cohesion: train
                                .as_ref()
                                .filter(|t| t.aboard && t.members.len() >= 2)
                                .map(|t| t.centre),
                        }),
                    )
                    .step;
                    self.steering = Some((
                        target,
                        movement
                            .map_or(heading, |p| (p.y - v.position.y).atan2(p.x - v.position.x)),
                    ));
                    movement
                }
                Goal::Follow(_) if v.position.distance(destination) < crowds::FOLLOW_REACH => None,
                Goal::Loot(id) if v.position.distance(destination) < LOOT_REACH => {
                    let bag = v
                        .objects
                        .iter()
                        .find(|o| o.id == id)
                        .context("selected bag missing")?;
                    if decision.item.is_none() {
                        decision.item = Some(
                            progression::pickup(
                                v,
                                content,
                                bag,
                                self.mind.future_class,
                                Some(&self.mind.market),
                            )?
                            .context("selected bag has no collectable item")?,
                        );
                    }
                    if let Some(action) = &decision.item {
                        self.mind.events.collecting(v, action);
                    }
                    if let Some(Action::Swap { from, to }) = &decision.item
                        && to.kind != -1
                    {
                        tracing::info!(
                            player = v.session.player,
                            held = to.kind,
                            collected = from.kind,
                            "autonomous exchanging carried spare for needed consumable"
                        );
                    }
                    None
                }
                _ if routed.is_some() => routed,
                _ => match if matches!(goal, Goal::Hunt(_) | Goal::Venture | Goal::Survey(..)) {
                    // Live: a teleport cut bots off from ground they had seen, and the hero there had "no route" for five minutes.
                    if v.map.template.as_deref() == Some("realm")
                        && v.position.distance(destination) >= crate::world::PLAYER_VIEW_RADIUS
                        && !grid.reachable(v.position).contains(&tile(destination))
                    {
                        grid.edge_towards(v.position, destination, &mut self.edge)
                    } else {
                        grid.towards_kept(v.position, destination, &mut self.edge)
                    }
                } else {
                    grid.next(v.position, destination).or_else(|| match goal {
                        Goal::Loot(id) => self.loot_crossing_step(v, grid, id, destination),
                        _ => None,
                    })
                } {
                    Some(pos) => Some(pos),
                    None => {
                        if self.agreement.as_ref().is_some_and(|a| a.waiting.is_some()) {
                            return Ok(decision);
                        }
                        if matches!(goal, Goal::Hunt(_))
                            && let Some(mut clearing) = progression::clear_cover(
                                v,
                                content,
                                grid,
                                destination,
                                range,
                                s.passes_cover,
                                &self.goal,
                                &self.unreachable,
                                None,
                            )
                        {
                            clearing.item = decision.item;
                            return Ok(clearing);
                        }
                        // An unreachable trip stays set aside long enough for the bot to do something else.
                        let aside =
                            if boss || matches!(goal, Goal::Explore(..)) && Self::in_dungeon(v) {
                                100
                            } else if travelling && !matches!(goal, Goal::Loot(_)) {
                                6000
                            } else {
                                100
                            };
                        // Cover on the route to the boss is dug through, not set aside, whatever a Fight on it found;
                        // a blocked tile would also keep the hole closed once the wall is gone.
                        let cover = self.breakable.contains(&tile(destination))
                            || v.objects.iter().any(|o| {
                                Goal::Fight(o.id) == goal
                                    && o.blocks
                                    && content.objects[&o.kind].destructible
                                    && content.objects[&o.kind].class == "Wall"
                            });
                        if !cover {
                            self.blocked.insert(tile(destination), v.tick + aside);
                        }
                        if let Goal::Loot(id) = &goal {
                            self.unreachable.insert(*id, v.time_ms + 300_000);
                            tracing::info!(
                                player = v.session.player,
                                bag = id,
                                "autonomous loot unreachable; set aside"
                            );
                        }
                        if travelling {
                            self.travel = None;
                            if let Goal::Hunt(id) | Goal::Fight(id) = &goal
                                && !boss
                                && !cover
                            {
                                self.unreachable.insert(*id, v.time_ms + 300_000);
                                tracing::info!(
                                    player = v.session.player,
                                    ?goal,
                                    "autonomous fight approach has no route; set aside"
                                );
                            }
                            self.plan.record(
                                plan::now(),
                                plan::Kind::Aborted,
                                self.plan.owner(),
                                "no route".into(),
                            );
                        }
                        continue;
                    }
                },
            };
            let outside = v.map.template.as_deref() == Some("realm");
            if let Goal::Portal(portal) = goal
                && witnessed_portal != Some(portal)
                && v.position.distance(destination) <= 2.
                && self.portal.is_none_or(|(seen, _)| seen != portal)
                && (outside || v.map.template.as_deref() == Some("nexus"))
            {
                let guest = self.guest_seen(v).map(|m| (m.id, m.position));
                let behind = guest.filter(|(_, at)| at.distance(v.position) > 4.);
                self.calls.guest = behind.map(|(id, _)| id);
                let kind = v
                    .objects
                    .iter()
                    .find(|p| p.id == portal)
                    .context("selected portal missing")?
                    .kind;
                let call = outside
                    && (guest.is_some()
                        || self.guest().is_none()
                            && !self.answering(v, kind)
                            && self.rng.gen_bool(0.5));
                self.portal = Some((portal, if call { u64::MAX } else { 0 }));
                if !outside && guest.is_some() {
                    let (wait, words) = match behind {
                        Some(_) => (escort::PATIENCE_MS, ["this one", "in here", "over here"]),
                        None => (2500, ["go", "lets go", "k go"]),
                    };
                    self.portal = Some((portal, v.time_ms + wait));
                    self.remark(v, &words);
                }
            }
            if let Goal::Portal(id) = goal
                && let Some((called, until)) = self.portal
                && called == id
            {
                if until == u64::MAX {
                    let portal = v
                        .objects
                        .iter()
                        .find(|p| p.id == id)
                        .context("selected portal missing")?;
                    decision.chat = Some(
                        calls::announcement(portal.kind)
                            .context("unsupported autonomous dungeon call")?,
                    );
                }
                if v.time_ms < until {
                    decision.journey = None;
                }
            }
            if let Goal::Follow(id) = goal
                && (!farmer || committed)
                && self.guest_seen(v).is_none_or(|m| m.id != id)
                && v.position.distance(destination) > 8.
                && v.time_ms >= self.next_teleport
                && decision.item.is_none()
                && v.objects
                    .iter()
                    .any(|p| p.id == id && p.hp * 4 >= p.max_hp * 3)
                && enemies
                    .iter()
                    .all(|e| e.position.distance(destination) > 3.)
                && self.crowd.bands.teleportable(v, destination)
            {
                decision.journey = Some(Journey::Regroup(id));
                self.next_teleport = v.time_ms + 10000;
            }
            if let Goal::Follow(id) = goal
                && self.goal != goal
            {
                tracing::info!(
                    account = v.session.account,
                    target = id,
                    world = v.session.world,
                    "autonomous follow selected"
                );
            }
            if goal == Goal::Venture
                && leg.is_some_and(|p| tile(p) == tile(destination))
                && self.travel.as_ref().is_none_or(|t| t.0 != goal)
            {
                self.course = angle(v.position, destination);
                tracing::info!(
                    account = v.session.account,
                    character = v.session.character,
                    world = v.session.world,
                    from = ?tile(v.position),
                    to = ?tile(destination),
                    idle_ms = v.time_ms - self.engaged,
                    followers = self.crowd.near(v, v.position),
                    "autonomous godlands leg started"
                );
            }
            let approaching_realm =
                realm.is_some_and(|(id, _)| goal == Goal::Portal(id) && movement.is_some());
            self.travel = (travelling || approaching_realm).then(|| match self.travel.take() {
                Some(kept) if kept.0 == goal => kept,
                _ => (
                    goal.clone(),
                    v.time_ms + 10_000 + (destination.distance(v.position) * 1000.) as u64,
                    destination,
                ),
            });
            if let (Goal::Explore(..), Some(objective)) = (&goal, explore_objective) {
                self.nexus_explore_objective = Some(objective);
            }
            decision.goal = goal;
            decision.movement = movement;
            if ((self.agreement.is_some() || self.guest().is_some())
                && matches!(decision.goal, Goal::Follow(_) | Goal::Gather(_))
                || matches!(
                    decision.goal,
                    Goal::Survey(..) | Goal::Venture | Goal::Explore(..)
                ))
                && let Some(enemy) =
                    combat::target(v, content, grid, enemies, range, s.passes_cover)
            {
                self.shoot(v, content, s, enemy, &mut decision)?;
            }
            if let Goal::Fight(id) | Goal::Hunt(id) = decision.goal {
                let enemy = enemies
                    .iter()
                    .find(|e| e.id == id)
                    .copied()
                    .context("selected enemy missing")?;
                let enemy = if matches!(decision.goal, Goal::Hunt(_))
                    && (v.position.distance(enemy.position) >= range
                        || !progression::vulnerable(enemy))
                {
                    combat::target(v, content, grid, enemies, range, s.passes_cover)
                } else {
                    Some(enemy)
                };
                if let Some(enemy) = enemy {
                    self.shoot(v, content, s, enemy, &mut decision)?;
                }
            }
            // A crowd fighting gods advertises itself, as 2012 trains did with "train here".
            if let Goal::Fight(id) | Goal::Hunt(id) = decision.goal
                && v.map.template.as_deref() == Some("realm")
                && v.character.level == 20
                && decision.chat.is_none()
                && v.time_ms >= self.next_train_call
                && enemies.iter().any(|e| {
                    e.id == id
                        && content.objects[&e.kind].god
                        && content.objects[&e.kind].terrain == 1
                })
                && self.crowd.near(v, v.position) >= 2
            {
                self.next_train_call = v.time_ms + self.rng.gen_range(120_000..300_000);
                decision.chat = Some("train here");
            }
            if self.rally.recall.is_some_and(|at| v.time_ms >= at) {
                self.rally.recall = None;
                decision.chat = Some("crystal");
            }
            return Ok(decision);
        }
        self.heading += 0.7;
        Ok(decision)
    }
}
fn angle(a: Pos, b: Pos) -> f32 {
    (b.y - a.y).atan2(b.x - a.x)
}
fn tile(p: Pos) -> (i16, i16) {
    (p.x.floor() as i16, p.y.floor() as i16)
}
fn center(t: (i16, i16)) -> Pos {
    Pos {
        x: f32::from(t.0) + 0.5,
        y: f32::from(t.1) + 0.5,
    }
}
fn peaceful(enemies: &[&crate::world::view::VisibleObject], position: Pos) -> bool {
    enemies
        .iter()
        .all(|enemy| enemy.position.distance(position) > 5.)
}
fn hostile(v: &PlayerView, owner: i32) -> bool {
    owner != v.session.player
        && !v
            .objects
            .iter()
            .any(|o| o.id == owner && !o.equipped.is_empty())
}
fn shot_clear(v: &PlayerView, grid: &Grid, target: Pos, passes_cover: bool) -> bool {
    sight(v, grid, target, passes_cover, None)
}
fn sight(
    v: &PlayerView,
    grid: &Grid,
    target: Pos,
    passes_cover: bool,
    endpoint: Option<i32>,
) -> bool {
    let steps = (v.position.distance(target) * 8.).ceil().max(1.) as u32;
    let mut last = None;
    (0..=steps).all(|step| {
        let f = step as f32 / steps as f32;
        let point = tile(Pos {
            x: v.position.x + (target.x - v.position.x) * f,
            y: v.position.y + (target.y - v.position.y) * f,
        });
        last.replace(point) == Some(point)
            || grid.known.contains(&point)
                && (passes_cover
                    // An enemy pressed against a wall is hit by what reaches the wall.
                    || Brain::in_dungeon(v) && point == tile(target)
                    || !v
                        .objects
                        .iter()
                        .any(|o| o.blocks && Some(o.id) != endpoint && tile(o.position) == point))
    })
}
fn own(v: &PlayerView, slot: usize) -> Slot {
    Slot {
        object: v.session.player,
        slot,
        kind: v.character.items[slot],
    }
}
type TilePoint = (i16, i16);
/// Whether something remembered at this tile could have gone without the player seeing it.
fn hidden(v: &PlayerView, walls: &BTreeMap<TilePoint, bool>, point: TilePoint) -> bool {
    let (from, to) = (v.position, center(point));
    let distance = from.distance(to);
    let steps = (distance * 2.) as i32;
    distance >= 19.
        || v.map.dark_rooms
            && (1..steps).any(|step| {
                let f = step as f32 / steps as f32;
                let between = tile(Pos {
                    x: from.x + (to.x - from.x) * f,
                    y: from.y + (to.y - from.y) * f,
                });
                between != point && walls.contains_key(&between)
            })
}
fn half_hp(v: &PlayerView) -> i32 {
    (v.character.stats[0] + 1) / 2
}
mod movement;
use crate::navigation::{Scratch, Walkable};
use movement::Grid;

pub(crate) mod runtime;
pub(crate) const OUTPUT_CAPACITY: usize = 512;
/// Bots see terrain, shots, blasts and damage in their view: UPDATE, SHOOT, ALLYSHOOT, SHOOT2, DAMAGE, AOE and PLAY_SOUND.
pub(crate) const UNREAD_PACKETS: [u8; 7] = [
    wire::UPDATE,
    19,
    13,
    74,
    wire::DAMAGE,
    wire::AOE,
    wire::PLAY_SOUND,
];
pub use runtime::start;
/// Personas for adventurers, guests included, and the merchants who fill trader seats.
pub fn persona_counts() -> [usize; 2] {
    let merchants = persona::PERSONAS
        .iter()
        .filter(|p| p.role == persona::Role::Merchant)
        .count();
    [
        persona::PERSONAS.len() - merchants + persona::GUESTS.len(),
        merchants,
    ]
}
pub fn profiles() -> Vec<&'static str> {
    persona::PERSONAS
        .iter()
        .chain(persona::GUESTS.iter())
        .map(|p| p.name)
        .collect()
}
fn selected_profile(name: &str) -> Result<Profile> {
    persona::PERSONAS
        .iter()
        .chain(persona::GUESTS.iter())
        .copied()
        .find(|p| p.name == name)
        .context("unknown actual gameplay profile")
}
pub fn validate_test_profile(profile: &str) -> Result<()> {
    ensure!(
        !selected_profile(profile)?.is_guest(),
        "guest profiles cannot use generic prepared Spawn; use Persona starting context"
    );
    Ok(())
}
pub async fn start_test_persona(
    app: &crate::server::App,
    profile: &str,
    world: i32,
    position: Pos,
) -> Result<crate::store::Character> {
    runtime::start_test_persona(app, selected_profile(profile)?, world, position).await
}
pub async fn start_test(
    app: &crate::server::App,
    character: crate::store::Character,
    world: i32,
    position: Pos,
    profile: &str,
    owner: crate::server::Owner,
) -> Result<()> {
    runtime::start_selected(
        app,
        selected_profile(profile)?,
        character,
        world,
        position,
        owner,
    )
    .await
}
