//! Big Realm bosses need a party: a few of the fit run there and wait outside the fight, the others teleport to whoever
//! arrived, and they go in together. Who waits in vain leaves it, unless a few can wear it down.
use super::*;

/// More than this at one boss only empties the Godlands.
const CROWD: usize = 10;
/// Whoever is this close has arrived; teleports to them land outside most of the boss's fire.
const ARRIVED: f32 = 30.;
/// Whoever is this close is fighting it.
const FIGHTING: f32 = 14.;
/// Where the first to arrive wait for the others.
const RING: f32 = 27.;
/// Those who teleport follow the first arrival one after another within this time.
const TRICKLE_MS: f32 = 45_000.;
/// How long a party that is too small waits or fights on, and how long its boss is left alone then.
const PATIENCE_MS: u64 = 90_000;
const ASIDE_MS: u64 = 300_000;
const LOST_LANDS: u16 = 0xd50;
const SPHINX: u16 = 0xd54;
const SKULL_SHRINE: u16 = 0xd56;
const CUBE_GOD: u16 = 0xd59;
const PENTARACT_TOWER: u16 = 0xd5e;
const PENTARACT: u16 = 0xd5f;
const HERMIT: u16 = 0xd61;
const GHOST_SHIP: u16 = 0xe37;

/// How many it takes, from fights of geared bots in a simulated Realm. Live: lone bots circled Pentaracts for an hour,
/// whose towers grow back unless all five fall within 15 seconds.
fn party(v: &PlayerView, kind: u16) -> usize {
    match kind {
        // Five geared bots took ten minutes; elsewhere its health keeps them from shooting at it.
        GHOST_SHIP if progression::dying(v) => 3,
        SKULL_SHRINE | SPHINX | PENTARACT | PENTARACT_TOWER => 4,
        CUBE_GOD => 5,
        HERMIT | LOST_LANDS => 6,
        // Not even nine bots took a tenth of its health.
        GHOST_SHIP => usize::MAX,
        _ => 1,
    }
}

/// Wounds stay, so in those fights even one or two got somewhere, and hardly any died.
fn wears_down(v: &PlayerView, kind: u16) -> bool {
    matches!(kind, SKULL_SHRINE | CUBE_GOD | SPHINX) || kind == GHOST_SHIP && progression::dying(v)
}

#[derive(Default)]
pub(super) struct Rally {
    boss: i32,
    seen: u64,
    reached: Option<u64>,
    going: bool,
    /// Since when this player has stood at the boss with too few others.
    short: Option<u64>,
    waited: bool,
    pub holding: bool,
}
impl Rally {
    pub fn joins(&self, boss: i32) -> bool {
        self.going && self.boss == boss
    }
}

impl Brain {
    fn arrived(&self, v: &PlayerView, boss: Pos) -> usize {
        (self.crowd.markers(v))
            .filter(|p| p.position.distance(boss) < ARRIVED)
            .count()
    }
    /// Enough players stand here for this boss, or somebody is fighting it whom one more helps.
    pub(super) fn party_met(&self, v: &PlayerView, boss: &VisibleObject) -> bool {
        self.arrived(v, boss.position) + 1 >= party(v, boss.kind)
            || self.crowd.markers(v).any(|p| {
                (wears_down(v, boss.kind) || self.mind.market.people.contains(&p.id))
                    && p.position.distance(boss.position) < FIGHTING
            })
    }
    /// Whoever passes such a boss, or waits for the others, does not start on it alone.
    pub(super) fn leaves_alone(&self, v: &PlayerView, enemy: &VisibleObject) -> bool {
        party(v, enemy.kind) > 1
            && (self.rally.holding || !self.rally.going)
            && !self.party_met(v, enemy)
    }
    /// Makes up this player's mind about the event its arrow points at.
    pub(super) fn weigh_rally(&mut self, v: &PlayerView, c: &Content) {
        let Some(boss) = v.objects.iter().find(|o| {
            v.quest == Some(o.id)
                && (crate::quest::EVENT_BOSSES.contains(&o.kind) || progression::last_hero(v, c, o))
                && o.hp > 0
        }) else {
            self.rally = Rally::default();
            return;
        };
        if self.rally.boss != boss.id {
            self.rally = Rally {
                boss: boss.id,
                seen: v.time_ms,
                ..Rally::default()
            };
        }
        let distance = boss.position.distance(v.position);
        let there = self.arrived(v, boss.position);
        if self.rally.going {
            self.rally.going = events::equipped(v, c) && !self.promised(v);
            if self.rally.waited || self.party_met(v, boss) {
                self.rally.short = None;
            } else if distance <= RING {
                self.rally.short.get_or_insert(v.time_ms);
            }
            self.rally.holding = self.rally.short.is_some() && distance >= 20.;
            if (self.rally.short).is_some_and(|since| v.time_ms >= since + PATIENCE_MS) {
                tracing::info!(
                    account = v.session.account,
                    boss = boss.kind,
                    there,
                    starts = wears_down(v, boss.kind),
                    "autonomous boss rush waited in vain"
                );
                if wears_down(v, boss.kind) {
                    (self.rally.waited, self.rally.holding) = (true, false);
                } else {
                    self.unreachable.insert(boss.id, v.time_ms + ASIDE_MS);
                    self.rally = Rally::default();
                }
            }
            return;
        }
        if there > 0 {
            self.rally.reached.get_or_insert(v.time_ms);
        }
        // Everyone rolls once per boss, for how soon they feel like going and for who stays with the train.
        let roll = |id: i32| {
            let seed = (boss.id as u64) << 32 | id as u64;
            rand::rngs::StdRng::seed_from_u64(seed).gen_range(0.0..1.0_f32)
        };
        let own = roll(v.session.player);
        let quick = self.profile.role == persona::Role::Rusher
            || quests::hunts_quests(&self.profile)
            || v.character.base_stats[4] >= 50;
        let due = match self.rally.reached {
            // Who came to this Realm for its last heroes has already made up its mind.
            _ if progression::last_hero(v, c, boss) => self.rally.seen,
            Some(at) => at + (own * TRICKLE_MS) as u64,
            // The near and the quick are first on the road.
            None => self.rally.seen + (own * distance * if quick { 200. } else { 800. }) as u64,
        };
        let kept = |train: crowds::Train| {
            !train.aboard
                || train.members.len() == 1
                || train.members.iter().filter(|m| roll(m.0) > own).count() >= crate::world::TRAIN
        };
        self.rally.going = v.time_ms >= due
            && there < CROWD
            && (party(v, boss.kind) <= CROWD || self.party_met(v, boss))
            && events::ready(v, c)
            && !self.promised(v)
            && !self.unreachable.contains_key(&boss.id)
            && kept(self.crowd.train(v));
        if self.rally.going {
            let how = match self.rally.reached {
                Some(_) => "follows",
                None => "runs",
            };
            tracing::info!(
                account = v.session.account,
                boss = boss.kind,
                distance,
                there,
                how,
                waited_ms = v.time_ms - self.rally.seen,
                "autonomous boss rush"
            );
        }
    }
}
