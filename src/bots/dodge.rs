use super::cellar::close::Cover;
use super::combat::{self, Perception, cost};
use super::*;
use crate::{
    condition::{
        ARMOR_BROKEN, BLEEDING, INVISIBLE, PARALYZED, QUIET, SLOWED, STASIS, STUNNED, WEAK, bit,
    },
    content::Projectile,
    world::view::VisibleObject,
};

/// Half the side of the planned window in tiles; a planned walk never needs to leave it.
const REACH: i32 = 16;
const SIDE: usize = 2 * REACH as usize;
const TICK: f32 = 0.05;
const BEAM: usize = 40;
/// Hits are remembered per walk as bits: shots below, bombs above.
const SHOTS: usize = 112;
const CHASERS: usize = 3;

/// The first leg of the cheapest walk found and the damage no walk found avoids.
pub(super) struct Walk {
    pub step: Option<Pos>,
    pub hurt: i32,
}
/// Where to be: a waypoint (range 0), within weapon range of a target, or away from everything.
#[derive(Clone, Copy)]
pub(super) enum Aim {
    Near(Pos, f32),
    /// A place to breathe, and how many times more it matters than a waypoint.
    Vent(Pos, f32),
    Away,
    /// The way back, by `Perception::back`, and its next waypoint.
    Back(Pos),
}
#[derive(Clone, Copy)]
struct Node {
    pos: Pos,
    first: Option<Pos>,
    cost: f32,
    hurt: i32,
    hit: u128,
    near: u128,
    chasers: [Pos; CHASERS],
}
/// Hurts whoever it touches, every tick, and runs at them.
struct Chaser {
    pace: f32,
    worth: f32,
    damage: i32,
    /// How fast it closes in from more than five tiles away.
    dash: f32,
    /// How near it has to be, and how many ticks pass between its hits.
    reach: f32,
    every: usize,
    /// Seconds its shots take to get that far: whoever runs from it outruns them.
    lag: f32,
    /// Hurts once and is gone.
    bursts: bool,
}
struct Shot {
    // Where the shot is at the end of a tick and of the one before.
    from: Pos,
    to: Pos,
    index: usize,
    next: u32,
}

/// Damage a shot does, plus what its condition is worth avoiding.
fn worth(v: &PlayerView, damage: i32, shot: &Projectile) -> f32 {
    let effects: f32 = shot
        .effects
        .iter()
        .map(|(effect, ms)| {
            let per_second = match *effect {
                PARALYZED => 300.,
                STUNNED | BLEEDING => 20.,
                SLOWED if oryx::castle(v) => 60.,
                SLOWED | QUIET | ARMOR_BROKEN => 10.,
                // Oryx's lasts a minute.
                WEAK if *ms > 20_000 => 40.,
                WEAK => 5.,
                _ => 0.,
            };
            per_second * (*ms as f32 / 1000.).min(4.)
        })
        .sum();
    cost(v, damage, shot.armor_piercing) as f32 + effects
}

fn volleys(content: &Content, kind: u16) -> Vec<Vec<crate::content::game::Volley>> {
    let game = content.game.as_ref().expect("validated GameData");
    game.volleys(kind)
}

/// What to expect from shots an enemy has not fired yet.
pub(super) struct Foe {
    id: i32,
    position: Pos,
    /// Damage per second by whole tiles from it.
    rate: [f32; REACH as usize + 1],
    /// Its biggest volley, all of which lands on whoever stands on top of it.
    volley: f32,
    /// Runs up to paralyze, like a Scarab.
    grabs: bool,
}
fn threat(v: &PlayerView, content: &Content, e: &VisibleObject, lured: bool) -> Foe {
    let kind = e.kind;
    let volleys = volleys(content, kind);
    let unseen = lured || cellar::here(v) && v.character.conditions & bit(INVISIBLE) != 0;
    let volley = volleys
        .iter()
        .flatten()
        .map(|volley| {
            let shot = &content.objects[&kind].projectiles[&volley.projectile];
            volley.shots * worth(v, shot.max, shot)
        })
        .fold(0., f32::max);
    let rate = std::array::from_fn(|distance| {
        let d = (distance as f32).max(0.5);
        volleys
            .iter()
            .map(|state| {
                state
                    .iter()
                    .map(|volley| {
                        let shot = &content.objects[&kind].projectiles[&volley.projectile];
                        if shot.reach() < 1. {
                            // Bats and the like only hurt by touch, and fly at whoever is near.
                            return worth(v, shot.max, shot) / volley.cooldown
                                * (1.6 - 0.4 * d).clamp(0., 1.);
                        }
                        if unseen && volley.aimed
                            || d > shot.reach() + 0.5
                            || volley.aimed && d > volley.range + 1.
                        {
                            return 0.;
                        }
                        let spread = 1. / (d * volley.gap.max(0.01));
                        let hits = volley
                            .shots
                            // The middle of an even fan is its gap.
                            .min(if volley.aimed && volley.shots % 2. == 1. {
                                1. + spread
                            } else {
                                spread
                            });
                        // Shots from close by land before anybody can step aside.
                        let flight = d * 10. / shot.speed.max(1.);
                        hits * (1.1 - 2.5 * flight).clamp(0.08, 1.) * worth(v, shot.max, shot)
                            / volley.cooldown
                    })
                    .sum::<f32>()
            })
            .fold(0., f32::max)
    });
    Foe {
        id: e.id,
        position: e.position,
        rate,
        volley,
        grabs: matches!(kind, tomb::SCARAB | cellar::SCARAB),
    }
}

/// Shoots, but has no health to lose.
pub(super) fn turret(content: &Content, o: &VisibleObject) -> bool {
    let kind = &content.objects[&o.kind];
    o.max_hp <= 0 && kind.enemy && !kind.projectiles.is_empty()
}
/// Everything awake nearby that can shoot.
pub(super) fn foes(v: &PlayerView, content: &Content, enemies: &[&VisibleObject]) -> Vec<Foe> {
    let mut kinds = BTreeMap::new();
    let alone = cellar::close::cover(v, content).is_some();
    enemies
        .iter()
        .copied()
        .chain(
            v.objects
                .iter()
                .filter(|o| tomb::here(v) && turret(content, o)),
        )
        .filter(|e| {
            e.position.distance(v.position) < 2. * REACH as f32
                && e.condition_mask.is_none_or(|m| m & bit(STASIS) == 0)
        })
        .map(|e| {
            let lured = cellar::close::lured(v, content, e);
            let known =
                (kinds.entry((e.kind, lured))).or_insert_with(|| threat(v, content, e, lured));
            let stunned = e.condition_mask.is_some_and(|m| m & bit(STUNNED) != 0);
            Foe {
                id: e.id,
                position: e.position,
                // Its volley still counts: a Knight stood on a Djinn he had stunned when it woke, and 24 shots landed at once.
                rate: if stunned { [0.; _] } else { known.rate },
                // Unless the player is gone by then, as a Knight is from Oryx.
                volley: if stunned && alone { 0. } else { known.volley },
                ..*known
            }
        })
        // A sleeping Tomb boss shoots only when another orders it to, but then all around.
        .chain(
            v.objects
                .iter()
                .filter(|o| tomb::sleeps(v, o))
                .map(|o| Foe {
                    rate: [0.; REACH as usize + 1],
                    ..threat(v, content, o, false)
                }),
        )
        .filter(|foe| foe.volley > 0.)
        .collect()
}
/// Expected damage per second at `at`.
pub(super) fn exposure(foes: &[Foe], at: Pos) -> f32 {
    foes.iter()
        .map(|foe| {
            foe.rate
                .get(at.distance(foe.position) as usize)
                .copied()
                .unwrap_or(0.)
        })
        .sum()
}

/// Where a short press of the keys pointing nearest to `at` lines a player up with it.
fn press(from: Pos, at: Pos) -> Pos {
    let (x, y) = (at.x - from.x, at.y - from.y);
    let (wide, high) = (x.abs(), y.abs());
    // A diagonal ends level with `at` on the nearer axis, a straight press on the farther one.
    let diagonal = wide.min(high) > 0.414 * wide.max(high);
    Pos {
        x: if wide >= high && diagonal {
            from.x + high * x.signum()
        } else if wide >= high || diagonal {
            at.x
        } else {
            from.x
        },
        y: if high > wide && diagonal {
            from.y + wide * y.signum()
        } else if high > wide || diagonal {
            at.y
        } else {
            from.y
        },
    }
}

/// Searches eight-way walks a reaction at a time for the least damage while staying where `aim` wants to be.
#[allow(clippy::too_many_arguments)]
pub(super) fn walk(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemies: &[&VisibleObject],
    aim: Option<Aim>,
    perception: &Perception,
    steering: Option<combat::Steering>,
) -> Walk {
    let reaction = perception.reaction as usize;
    // Practice shows as foresight: the best plan over a second ahead, beginners two steps.
    let depth = (perception.directions / 2).min(24 / reaction).max(2);
    let ticks = depth * reaction;
    let origin = tile(v.position);
    let cell = |p: Pos| {
        let (x, y) = (
            p.x.floor() as i32 - i32::from(origin.0) + REACH,
            p.y.floor() as i32 - i32::from(origin.1) + REACH,
        );
        (x >= 0 && y >= 0 && x < SIDE as i32 && y < SIDE as i32)
            .then(|| x as usize * SIDE + y as usize)
    };
    let mut solid = [false; SIDE * SIDE];
    for o in v.objects.iter().filter(|o| o.blocks) {
        if let Some(c) = cell(o.position) {
            solid[c] = true;
        }
    }
    // Shots by tick and tile, so a step only looks at what is about to cross it.
    let mut heads = vec![u32::MAX; ticks * SIDE * SIDE];
    let mut shots = Vec::<Shot>::new();
    let mut flying: Vec<_> = v
        .projectiles
        .iter()
        .filter(|b| !b.already_hit_player && hostile(v, b.owner))
        .collect();
    flying.sort_by(|a, b| {
        a.position
            .distance(v.position)
            .total_cmp(&b.position.distance(v.position))
    });
    // Beginners follow a handful of shots at once, the best a screen full.
    flying.truncate((2 * perception.attention.pow(2)).min(SHOTS));
    let unaided = oryx::unaided(v);
    let cover = cellar::close::cover(v, content);
    let worths: Vec<_> = flying
        .iter()
        .map(|b| {
            let damage = cost(v, b.damage, b.spec.armor_piercing);
            let puddle = cellar::here(v) && b.spec.speed == 0.;
            (
                match cover {
                    // Whoever runs in for a few strokes cannot walk round every puddle.
                    None if puddle && perception.rush => damage as f32,
                    // Slowed among Oryx's guards, nobody gets away.
                    Some((kind, _)) if puddle && (perception.fleeing || kind == Cover::Decoy) => {
                        200.
                    }
                    _ if unaided && b.spec.effects.iter().any(|(e, _)| *e == SLOWED) => {
                        // Nobody slowed gets away from a Brute.
                        3. * worth(v, b.damage, &b.spec)
                    }
                    _ => worth(v, b.damage, &b.spec),
                },
                damage,
            )
        })
        .collect();
    for (index, b) in flying.iter().enumerate() {
        let mut from = b.position;
        for tick in 0..ticks {
            let Some(to) = combat::predicted(b, (tick + 1) as f32 * TICK)
                .or_else(|| combat::predicted(b, tick as f32 * TICK))
            else {
                break;
            };
            if !b.spec.passes_cover && cell(to).is_some_and(|c| solid[c]) {
                break;
            }
            const MARGIN: f32 = 0.7;
            for x in (from.x.min(to.x) - MARGIN).floor() as i32
                ..=(from.x.max(to.x) + MARGIN).floor() as i32
            {
                for y in (from.y.min(to.y) - MARGIN).floor() as i32
                    ..=(from.y.max(to.y) + MARGIN).floor() as i32
                {
                    if let Some(c) = cell(Pos {
                        x: x as f32,
                        y: y as f32,
                    }) {
                        let head = &mut heads[tick * SIDE * SIDE + c];
                        shots.push(Shot {
                            from,
                            to,
                            index,
                            next: *head,
                        });
                        *head = shots.len() as u32 - 1;
                    }
                }
            }
            from = to;
        }
    }
    let foes = foes(v, content, enemies);
    // Constructs heal each other, so a healthy farmer accepts their fire to finish one; and a corridor has to end.
    let pressing = perception.construct.is_some() || perception.rush;
    let healthy = v.character.hp * 10 > v.character.stats[0] * 7;
    let caution = if perception.held_up || pressing && healthy {
        0.25
    } else {
        1.
    };
    let mut exposed = [f32::NAN; SIDE * SIDE];
    // A position is only re-checked after crossing a half-cell edge, like Grid::segment.
    let half = |p: Pos| ((p.x * 2.).floor() as i32, (p.y * 2.).floor() as i32);
    let quarter = |(x, y): (i32, i32)| {
        ((x - 2 * (i32::from(origin.0) - REACH)) * 2 * SIDE as i32
            + (y - 2 * (i32::from(origin.1) - REACH))) as usize
    };
    let mut open = [None; 4 * SIDE * SIDE];
    let pace = if perception.stuck > 0. {
        combat::stride(v)
    } else {
        combat::speed(v)
    } * TICK;
    let stuck = (perception.stuck / TICK).round() as usize;
    let shooter = enemies.first().map(|e| e.position);
    let discount = |tick: usize| 1. - 0.5 * tick as f32 / ticks as f32;
    // How far a place is from where the plan wants to be, in tiles.
    let astray = |p: Pos| match aim {
        Some(Aim::Near(at, range)) => {
            // Without this a fighter at a corner keeps stepping back out of its own line of fire.
            let steps = p.distance(at) as i32 * 2;
            let hidden = range > 0.
                && (1..steps).any(|i| {
                    let f = i as f32 / steps as f32;
                    cell(Pos {
                        x: p.x + (at.x - p.x) * f,
                        y: p.y + (at.y - p.y) * f,
                    })
                    .is_some_and(|c| solid[c])
                });
            (p.distance(at) - range * 0.8).max(0.) + if hidden { 2. } else { 0. }
        }
        Some(Aim::Vent(at, _)) => (p.distance(at) - 0.6).max(0.),
        Some(Aim::Away) => enemies
            .iter()
            .map(|e| (combat::OUT_OF_REACH - p.distance(e.position)) / 4.)
            .fold(0., f32::max),
        Some(Aim::Back(_)) => {
            // Straight for the exit, players ran into corners it cannot be reached from.
            let steps = |p: Pos| perception.back.get(&tile(p)).copied();
            (steps(p).unwrap_or(f32::MAX) - steps(v.position).unwrap_or(0.) + 12.).clamp(0., 24.)
        }
        None => 0.,
    };
    let seconds = reaction as f32 * TICK;
    let weapon = &content.objects[&(v.character.items[0] as u16)].projectiles[&0];
    // Short weapons only work inside the enemy's reach; others have no reason to come close.
    let daring = if matches!(aim, Some(Aim::Near(_, range)) if range < 5.) {
        60.
    } else {
        150.
    };
    let haste = match aim {
        Some(Aim::Vent(_, haste)) => haste,
        Some(Aim::Back(_)) => 3.,
        Some(Aim::Near(..)) if perception.rush => 4.,
        _ => 1.,
    };
    let waypoint = match aim {
        // In the open Realm it made hitting the mark worth a wound, and Manor bots stalled.
        Some(Aim::Near(at, 0.) | Aim::Vent(at, _)) if v.character.oxygen >= 0 => Some(at),
        // A hole dug through a wall is one tile wide.
        Some(Aim::Back(at)) => Some(at),
        _ => None,
    };
    let mut chasing = Vec::new();
    let mut chasers = [v.position; CHASERS];
    for e in enemies {
        if chasing.len() == CHASERS || e.position.distance(v.position) > REACH as f32 / 2. {
            break;
        }
        let touch = volleys(content, e.kind)
            .into_iter()
            .flatten()
            .filter(|volley| volley.charge > 0.)
            .map(|volley| {
                (
                    volley.charge,
                    &content.objects[&e.kind].projectiles[&volley.projectile],
                    volley.cooldown,
                )
            })
            // Brutes break armor two tiles around them, over and over.
            .find(|(_, shot, cooldown)| shot.reach() < if *cooldown <= 0.2 { 2. } else { 1. })
            .filter(|_| e.kind != oryx::BRUTE || oryx::rushing(v, content, e))
            // A Giant Squid only charges now and then, and leaves a trail of suckers when it does.
            .filter(|(_, shot, _)| {
                shot.speed > 0.
                    || v.projectiles
                        .iter()
                        .any(|b| b.owner == e.id && b.spec.speed == 0. && b.age_ms < 400.)
            });
        if let Some((charge, shot, cooldown)) = touch {
            chasers[chasing.len()] = e.position;
            let brute = e.kind == oryx::BRUTE;
            let runs = brute && unaided;
            chasing.push(Chaser {
                pace: if runs { oryx::pace(e) } else { charge } * TICK,
                lag: if runs { shot.lifetime / 1000. } else { 0. },
                dash: if brute { oryx::DASH } else { charge } * TICK,
                worth: worth(v, shot.max, shot),
                damage: cost(v, shot.max, shot.armor_piercing),
                reach: if shot.reach() < 1. {
                    0.6
                } else {
                    shot.reach() + 0.5
                },
                // Three pets at once looked deadly enough to flee the Castle for when every tick counted.
                every: if oryx::castle(v) {
                    (cooldown / TICK).round().max(1.) as usize
                } else {
                    1
                },
                bursts: false,
            });
        } else if e.kind == cellar::SCARAB
            && (weapon.reach() > 7. || cover.is_some() && weapon.reach() < 5.)
        {
            let shot = &content.objects[&e.kind].projectiles[&0];
            let damage = 12 * cost(v, shot.max, shot.armor_piercing);
            chasers[chasing.len()] = e.position;
            chasing.push(Chaser {
                pace: 9. * TICK,
                // Swords can afford a single hit but not getting wedged behind the whole pack.
                worth: damage as f32 * if weapon.reach() < 5. { 0.35 } else { 1. },
                damage,
                dash: 9. * TICK,
                reach: 0.6,
                lag: 0.,
                every: 1,
                bursts: true,
            });
        }
    }
    let sleepers = oryx::sleepers(v, enemies);
    let others: Vec<_> = (v.objects.iter())
        .filter(|o| o.account.is_some() && o.hp > 0 && o.position.distance(v.position) < 4.)
        .map(|o| o.position)
        .collect();
    let mut beam = vec![Node {
        chasers,
        pos: v.position,
        first: None,
        cost: 0.,
        hurt: 0,
        hit: 0,
        near: 0,
    }];
    for step in 0..depth {
        // An abomination charging at a player is on top of it by the next step.
        let t = (((step + 1) * reaction) as f32 * TICK).min(0.5);
        let ahead: Vec<_> = foes
            .iter()
            .map(|foe| {
                // Not the boss: giving way to his every step kept players from holding Ruthven's room.
                let drift = (perception.drift.get(&foe.id)).filter(|_| v.quest != Some(foe.id));
                let at = drift.map_or(foe.position, |d| Pos {
                    x: foe.position.x + d.x * t,
                    y: foe.position.y + d.y * t,
                });
                (at, foe)
            })
            // Out of reach of every walk so far.
            .filter(|(at, _)| at.distance(v.position) < pace * ((step + 1) * reaction) as f32 + 3.)
            .collect();
        let mut next = Vec::with_capacity(beam.len() * 10);
        for node in &beam {
            for direction in 0..10 {
                // Whole strides never line a player up with a gap one tile wide or stop on a vent.
                let end = waypoint.filter(|_| direction == 9);
                let end = end.map(|at| press(node.pos, at));
                let length = end.map_or(0., |end| node.pos.distance(end));
                if direction == 9 && !(0.02..pace * reaction as f32).contains(&length) {
                    continue;
                }
                let (dx, dy) = if direction == 8 {
                    (0., 0.)
                } else if let Some(end) = end {
                    let f = pace / length;
                    ((end.x - node.pos.x) * f, (end.y - node.pos.y) * f)
                } else {
                    let heading = direction as f32 * std::f32::consts::FRAC_PI_4;
                    (heading.cos() * pace, heading.sin() * pace)
                };
                let mut n = *node;
                for tick in step * reaction..(step + 1) * reaction {
                    let was = n.pos;
                    let to = if tick < stuck {
                        n.pos
                    } else {
                        end.filter(|end| n.pos.distance(*end) <= pace)
                            .unwrap_or(Pos {
                                x: n.pos.x + dx,
                                y: n.pos.y + dy,
                            })
                    };
                    let (x, y) = half(to);
                    // Exactly on a tile's centre line, neighbours to either side cannot be touched.
                    let centred = to.x.fract() == 0.5 || to.y.fract() == 0.5;
                    if cell(to).is_some()
                        && (half(to) == half(v.position)
                            || centred && grid.clear(to)
                            || *open[quarter((x, y))].get_or_insert_with(|| {
                                grid.clear(Pos {
                                    x: (x as f32 + 0.5) / 2.,
                                    y: (y as f32 + 0.5) / 2.,
                                })
                            }))
                    {
                        n.pos = to;
                    }
                    for (at, chaser) in n.chasers.iter_mut().zip(&chasing) {
                        let gap = at.distance(n.pos);
                        let fled = (gap - at.distance(was)) / TICK;
                        let pace = if gap > 5. { chaser.dash } else { chaser.pace };
                        let f = (pace / gap.max(0.001)).min(1.);
                        at.x += (n.pos.x - at.x) * f;
                        at.y += (n.pos.y - at.y) * f;
                        if gap - pace <= (chaser.reach - chaser.lag * fled).max(0.6) {
                            n.cost += chaser.worth * discount(tick);
                            // It may tire before it gets here, so only contact about to happen is worth fleeing the dungeon for.
                            if tick < 2 * reaction && tick % chaser.every == 0 {
                                n.hurt += chaser.damage;
                            }
                            if chaser.bursts {
                                *at = Pos { x: 1e6, y: 1e6 };
                            }
                        }
                    }
                    let Some(c) = cell(n.pos) else { continue };
                    let mut at = heads[tick * SIDE * SIDE + c];
                    while at != u32::MAX {
                        let shot = &shots[at as usize];
                        at = shot.next;
                        if n.hit & 1 << shot.index != 0 {
                            continue;
                        }
                        // The server checks a square five times a tick, after the player has moved.
                        let gap = (1..=5)
                            .map(|i| {
                                let f = i as f32 / 5.;
                                (shot.from.x + (shot.to.x - shot.from.x) * f - n.pos.x)
                                    .abs()
                                    .max(
                                        (shot.from.y + (shot.to.y - shot.from.y) * f - n.pos.y)
                                            .abs(),
                                    )
                            })
                            .fold(f32::MAX, f32::min);
                        let (worth, damage) = worths[shot.index];
                        // The hit box is 0.5; shots planned to pass that close did hit.
                        if gap <= 0.56 {
                            n.hit |= 1 << shot.index;
                            n.cost += worth * discount(tick);
                            // The Nexus is half a second away, and so much can still change after that.
                            if tick < 10 {
                                n.hurt += damage;
                            }
                        } else if gap <= 0.7 && n.near & 1 << shot.index == 0 {
                            n.near |= 1 << shot.index;
                            n.cost += worth * 0.3 * discount(tick);
                        }
                    }
                    let now = v.time_ms + (tick as u64 + 1) * 50;
                    for (i, t) in v.throws.iter().take(16).enumerate() {
                        let mark = 1 << (SHOTS + i);
                        if now + 50 >= t.lands_ms
                            && now <= t.lands_ms + 50
                            && n.hit & mark == 0
                            && t.position.distance(n.pos) <= t.radius + 0.3
                        {
                            let damage = cost(v, t.damage, false);
                            n.hit |= mark;
                            n.cost += damage as f32;
                            n.hurt += damage;
                        }
                    }
                }
                if direction != 8 && n.pos.distance(node.pos) < 0.01 {
                    continue;
                }
                // Crossing a shooter's line of fire spoils its aim; standing still or walking along it does not.
                let across = shooter.map_or(0., |s| {
                    let (sx, sy) = (node.pos.x - s.x, node.pos.y - s.y);
                    (dx * sy - dy * sx).abs() / (pace * sx.hypot(sy)).max(0.001)
                });
                let c = cell(n.pos).expect("planned walk inside its window");
                if exposed[c].is_nan() {
                    // Levels off, so a crowd's fire never outweighs getting a weapon in range of it.
                    let expected = exposure(&foes, n.pos);
                    exposed[c] = daring * expected / (daring + expected);
                }
                // A ring of shots fired from underfoot lands whole.
                n.cost += ahead
                    .iter()
                    .map(|(at, foe)| {
                        if foe.grabs {
                            // Whoever keeps ahead of it gets the time to shoot it first.
                            let near = foe.position.distance(n.pos);
                            return foe.volley * 0.08 * (1. - near / 6.).max(0.);
                        }
                        let near = ((2.5 - at.distance(n.pos)) / 1.3).clamp(0., 1.);
                        foe.volley * 0.3 * near * near
                    })
                    .sum::<f32>();
                // Leaving a landing circle early beats finding the way blocked at the last moment.
                n.cost += v
                    .throws
                    .iter()
                    .filter(|t| t.lands_ms > v.time_ms)
                    .map(|t| (t.radius + 0.5 - t.position.distance(n.pos)).max(0.))
                    .sum::<f32>();
                n.cost += (sleepers.iter())
                    .map(|at| 60. * seconds * (7. - at.position.distance(n.pos)).max(0.))
                    .sum::<f32>();
                let away = astray(n.pos);
                // Distance is time to dodge what a boss aims, so long weapons are used at their length.
                if let Some((berth, weight)) = perception.berth {
                    n.cost += foes
                        .iter()
                        .filter(|f| {
                            f.volley > 0.6 * v.character.stats[0] as f32
                                && !f.grabs
                                && f.rate[0] > 0.
                        })
                        .map(|f| (berth - n.pos.distance(f.position)).max(0.))
                        .sum::<f32>()
                        * seconds
                        * weight;
                }
                if perception.flank
                    && let Some(boss) = foes.iter().find(|f| v.quest == Some(f.id))
                {
                    let gap = boss.position.distance(n.pos).max(0.1);
                    let (x, y) = (
                        (boss.position.x - n.pos.x) / gap,
                        (boss.position.y - n.pos.y) / gap,
                    );
                    let shut = [3., 7.].iter().filter(|tiles| {
                        let back = Pos {
                            x: n.pos.x - x * **tiles,
                            y: n.pos.y - y * **tiles,
                        };
                        !grid.walkable.contains(&tile(back))
                    });
                    n.cost += seconds * 12. * shut.count() as f32;
                    // Every other step is enough to find a line, and the crowd is large.
                    let blocked = !weapon.multi_hit
                        && step % 2 == 1
                        && enemies.iter().take(24).any(|e| {
                            let (dx, dy) = (e.position.x - n.pos.x, e.position.y - n.pos.y);
                            e.id != boss.id
                                && (0.5..gap - 0.5).contains(&(dx * x + dy * y))
                                && (dx * y - dy * x).abs() < 0.7
                        });
                    n.cost += if blocked { seconds * 50. } else { 0. };
                }
                if let Some(Aim::Near(at, _)) = aim
                    && !perception.spared.is_empty()
                    && perception.strays(n.pos, at, weapon)
                {
                    n.cost += seconds * 25.;
                }
                n.cost += seconds
                    * discount(step * reaction)
                    * (exposed[c] * caution * (1.3 - 0.6 * across)
                        + if away > 0. {
                            // A second on a vent buys six seconds of not drowning, wherever the player is off it.
                            20. + 10. * haste * away + 50. * (haste - 1.)
                        } else {
                            0.
                        });
                if step + 1 == depth {
                    n.cost += 8. * haste * away;
                    // With a charging enemy at the heels the walk only looks clean until its last step.
                    n.cost += (n.chasers.iter().zip(&chasing))
                        .map(|(at, c)| {
                            c.worth
                                * if c.bursts { 0.2 } else { 4. }
                                * (c.reach + 2.4 - at.distance(n.pos)).max(0.)
                        })
                        .sum::<f32>();
                    // Circling a god on its own side of the fight spread one train over 20 tiles.
                    n.cost += steering
                        .and_then(|s| s.cohesion)
                        .map_or(0., |c| (n.pos.distance(c) - 4.).max(0.) * 3.);
                    // Never worth a wound, but of two equally good places the free one.
                    n.cost += (others.iter())
                        .map(|p| (crowds::ROOM - p.distance(n.pos)) * 8.)
                        .fold(0., f32::max);
                }
                if step == 0 {
                    n.first = (direction != 8).then_some(n.pos);
                    n.cost += steering.map_or(0., |s| {
                        1. - (dx * s.heading.cos() + dy * s.heading.sin()) / pace.max(0.001)
                    });
                }
                next.push(n);
            }
        }
        let mut order: Vec<_> = next.iter().collect();
        order.sort_by(|a, b| a.cost.total_cmp(&b.cost));
        let mut seen = [false; 4 * SIDE * SIDE];
        beam = order
            .into_iter()
            .filter(|n| !std::mem::replace(&mut seen[quarter(half(n.pos))], true))
            .take(BEAM)
            .copied()
            .collect();
    }
    let best = beam.first().expect("standing still is always a walk");
    Walk {
        step: best.first,
        hurt: best.hurt,
    }
}

/// The nearest ground that is `safe`, by a route that does not brush past one.
pub(super) fn refuge(
    v: &PlayerView,
    grid: &Grid,
    enemies: &[&VisibleObject],
    room: f32,
    safe: impl Fn(Pos) -> bool,
) -> Option<Pos> {
    let clear = |t: TilePoint, reach: f32| {
        enemies
            .iter()
            .all(|e| center(t).distance(e.position) >= reach.min(v.position.distance(e.position)))
    };
    let start = tile(v.position);
    let mut parent = BTreeMap::from([(start, start)]);
    let mut queue = VecDeque::from([start]);
    while let Some(at) = queue.pop_front() {
        if safe(center(at)) {
            let mut path = vec![at];
            while parent[path.last()?] != *path.last()? {
                path.push(parent[path.last()?]);
            }
            path.pop();
            if path.is_empty() {
                return Some(v.position);
            }
            return grid.next(v.position, center(*path.get(path.len().saturating_sub(5))?));
        }
        let (x, y) = at;
        for next in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
            if parent.len() < 1500
                && !parent.contains_key(&next)
                && grid.walkable.contains(&next)
                && clear(next, room)
            {
                parent.insert(next, at);
                queue.push_back(next);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_press_ends_level_with_the_waypoint() {
        let from = Pos { x: 10., y: 10. };
        for (x, y, to) in [
            (10.3, 10.1, (10.3, 10.)),
            (9.9, 9.6, (10., 9.6)),
            (10.3, 9.8, (10.2, 9.8)),
            (9.8, 10.3, (9.8, 10.2)),
        ] {
            let end = press(from, Pos { x, y });
            assert!(end.distance(Pos { x: to.0, y: to.1 }) < 0.001, "{end:?}");
        }
    }

    #[test]
    fn a_stunned_djinn_does_not_shoot_but_is_no_place_to_stand() {
        let (content, mut v) = quest_tests::fixture();
        (v.objects[0].kind, v.objects[0].position) = (0x91a, v.position);
        for (mask, shoots) in [(0, true), (bit(STUNNED), false)] {
            v.objects[0].condition_mask = Some(mask);
            let foes = foes(&v, &content, &[&v.objects[0]]);
            assert_eq!(foes[0].rate[3] > 0., shoots, "{:?}", foes[0].rate);
            assert!(foes[0].volley > 500., "{}", foes[0].volley);
        }
    }
}
