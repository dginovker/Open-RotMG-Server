use super::*;
use crate::world::view::{VisibleObject, VisibleProjectile};

/// How finely a player reads motion; every visible hostile bullet is weighed.
pub(super) struct Perception {
    step: f32,
    pub directions: usize,
    pub attention: usize,
    /// Ticks between decisions.
    pub reaction: u64,
    pub construct: Option<i32>,
    /// Seconds a paralysis is still expected to last.
    pub stuck: f32,
    /// How the enemies being watched move, in tiles a second.
    pub drift: BTreeMap<i32, Pos>,
    /// Has got nowhere for a while.
    pub held_up: bool,
    /// How far to keep from bosses while fighting, and how much each tile closer matters.
    pub berth: Option<(f32, f32)>,
    /// Look for a place with the way back open and nobody else in the line of fire at the boss.
    pub flank: bool,
    /// Whatever it costs, get to the target.
    pub rush: bool,
    /// On the way out of a fight.
    pub fleeing: bool,
    /// The ability is wanted for what comes next.
    pub saving: bool,
    /// Where enemies are that must not be hit, and how they move.
    pub spared: Vec<(Pos, Pos)>,
    /// How far a volley fans out per tile.
    pub spread: f32,
    /// Steps left to safe ground from the tiles around.
    pub back: HashMap<TilePoint, f32>,
}
impl Perception {
    pub(super) fn of(cognition: &pursuits::Cognition, reaction: u64) -> Self {
        Self {
            attention: cognition.attention,
            reaction,
            step: cognition.velocity_step,
            directions: cognition.directions,
            construct: None,
            stuck: 0.,
            drift: BTreeMap::new(),
            held_up: false,
            berth: None,
            flank: false,
            rush: false,
            fleeing: false,
            saving: false,
            spared: vec![],
            spread: 0.,
            back: HashMap::new(),
        }
    }
    /// A volley from `from` through `at` would strike someone to be spared; misses fly on past the target.
    pub(super) fn strays(&self, from: Pos, at: Pos, shot: &crate::content::Projectile) -> bool {
        let length = from.distance(at).max(0.1);
        let (x, y) = ((at.x - from.x) / length, (at.y - from.y) / length);
        self.spared.iter().any(|(p, velocity)| {
            let flight = from.distance(*p) * 10. / shot.speed;
            let (dx, dy) = (
                p.x + velocity.x * flight - from.x,
                p.y + velocity.y * flight - from.y,
            );
            let along = dx * x + dy * y;
            (0. ..shot.reach() + 0.5).contains(&along)
                && (dx * y - dy * x).abs() < 1. + self.spread * along
        })
    }
    pub(super) fn velocity(&self, v: Pos) -> Pos {
        Pos {
            x: (v.x / self.step).round() * self.step,
            y: (v.y / self.step).round() * self.step,
        }
    }
}
pub(super) fn predicted(b: &VisibleProjectile, seconds: f32) -> Option<Pos> {
    let age = b.age_ms + seconds * 1000.;
    let (x, y) = b.spec.offset(b.id, b.angle, age);
    (age < b.spec.lifetime).then_some(Pos {
        x: b.start.x + x,
        y: b.start.y + y,
    })
}

pub(super) fn speed(v: &PlayerView) -> f32 {
    if v.character.conditions & crate::content::PARALYZED != 0 {
        0.
    } else {
        stride(v)
    }
}
/// Walking speed, or what it will be again once a paralysis ends.
pub(super) fn stride(v: &PlayerView) -> f32 {
    // Scanning every known tile here cost ~13% of bot CPU; clearance asks once per candidate move.
    let ground = v
        .tiles
        .tile(tile(v.position))
        .expect("own tile missing from discovered terrain")
        .ground_speed;
    let flags = v.character.conditions;
    let speed = if flags & crate::content::SLOWED != 0 {
        4.
    } else {
        (4. + 5.6 * v.character.stats[4] as f32 / 75.)
            * if flags & crate::content::SPEEDY != 0 {
                1.5
            } else {
                1.
            }
    };
    speed * ground
}

pub(super) fn held_distance(v: &PlayerView, reaction: u64) -> f32 {
    (speed(v) * reaction as f32 * 0.05).max(0.5)
}

pub(super) fn clearance(v: &PlayerView, destination: Pos) -> f32 {
    let speed = speed(v);
    let distance = v.position.distance(destination);
    let mut minimum = 20_f32;
    for bullet in v.projectiles.iter().filter(|b| hostile(v, b.owner)) {
        for step in 0..=24 {
            let seconds = step as f32 * 0.025;
            let fraction = if distance > 0. {
                (seconds * speed / distance).min(1.)
            } else {
                0.
            };
            let player = Pos {
                x: v.position.x + (destination.x - v.position.x) * fraction,
                y: v.position.y + (destination.y - v.position.y) * fraction,
            };
            if let Some(pos) = predicted(bullet, seconds) {
                minimum = minimum.min(player.distance(pos));
            }
        }
    }
    minimum
}

/// What a hit costs after own defense; shot damage is public in 2012's enemy-shot packet.
pub(super) fn cost(v: &PlayerView, raw: i32, piercing: bool) -> i32 {
    crate::condition::damage(raw, v.character.stats[3], v.character.conditions, piercing)
}
fn forecast_projectiles(v: &PlayerView) -> impl Iterator<Item = (u16, i32)> {
    v.projectiles
        .iter()
        // MultiHit shots stay visible for other targets after damaging this one.
        .filter(|b| !b.already_hit_player && hostile(v, b.owner))
        .filter(|b| {
            (0..=20).any(|step| {
                // The server checks a square, including its corners, not a centered radius.
                predicted(b, step as f32 * 0.025).is_some_and(|p| {
                    (p.x - v.position.x).abs() <= 0.55 && (p.y - v.position.y).abs() <= 0.55
                })
            })
        })
        .map(|b| (b.source_kind, cost(v, b.damage, b.spec.armor_piercing)))
}

fn forecast_bombs(v: &PlayerView) -> impl Iterator<Item = (u16, i32)> {
    v.throws
        .iter()
        .filter(|t| t.lands_ms <= v.time_ms + 500 && bombed(t, v.position))
        .map(|t| (t.source_kind, cost(v, t.damage, false)))
}

pub(super) fn forecast_threats<'a>(
    v: &PlayerView,
    content: &'a Content,
) -> Vec<(&'a str, usize, i32)> {
    let mut totals = BTreeMap::<_, (usize, i32)>::new();
    for (kind, damage) in forecast_projectiles(v) {
        let total = totals.entry(kind).or_default();
        total.0 += 1;
        total.1 += damage;
    }
    for (kind, damage) in forecast_bombs(v) {
        totals.entry(kind).or_default().1 += damage;
    }
    let mut ranked: Vec<_> = totals.into_iter().collect();
    ranked.sort_by_key(|&(kind, (_, damage))| (std::cmp::Reverse(damage), kind));
    ranked
        .into_iter()
        .take(3)
        .map(|(kind, (shots, damage))| (content.objects[&kind].name.as_str(), shots, damage))
        .collect()
}
pub(super) fn health_potion(v: &PlayerView, c: &Content) -> Option<(usize, i32)> {
    if v.character.conditions & crate::condition::bit(crate::condition::SICK) != 0 {
        return None;
    }
    v.character
        .items
        .iter()
        .enumerate()
        .skip(4)
        .filter(|(_, kind)| **kind >= 0)
        .find_map(|(slot, kind)| {
            let item = &c.objects[&(*kind as u16)];
            (item.activate == "Heal").then_some((slot, item.heal))
        })
}

pub(super) fn selected_heal(v: &PlayerView, c: &Content, action: Option<&Action>) -> i32 {
    if let Some(Action::Use { slot, .. }) = action
        && v.character.conditions & crate::condition::bit(crate::condition::SICK) == 0
        && let Ok(kind) = u16::try_from(v.character.items[*slot])
        && matches!(c.objects[&kind].activate.as_str(), "Heal" | "HealNova")
    {
        c.objects[&kind]
            .heal
            .min(v.character.stats[0] - v.character.hp)
    } else {
        0
    }
}

/// Inside a pending bomb's landing circle, with half a tile for the player's own size.
pub(super) fn bombed(t: &crate::world::view::VisibleThrow, p: Pos) -> bool {
    t.position.distance(p) < t.radius + 0.5
}
/// The hardest single hit anything nearby can land, from its bullets in flight and its known attacks.
pub(super) fn biggest_hit(v: &PlayerView, c: &Content, enemies: &[&VisibleObject]) -> i32 {
    let flying = v
        .projectiles
        .iter()
        .filter(|b| hostile(v, b.owner))
        .map(|b| cost(v, b.damage, b.spec.armor_piercing));
    let known = enemies
        .iter()
        .filter(|e| e.position.distance(v.position) < 15.)
        .flat_map(|e| {
            c.objects[&e.kind]
                .projectiles
                .values()
                .map(|p| cost(v, p.max, p.armor_piercing))
        });
    flying.chain(known).max().unwrap_or(0)
}

/// How far off an enemy can be hit.
pub(super) fn range(v: &PlayerView, projectile: &crate::content::Projectile) -> f32 {
    // Shots land up to half a tile short of an enemy's middle, which decides who can stay out of a Tomb boss's mind.
    let reach = projectile.speed * projectile.lifetime / 10000.;
    let counts = tomb::here(v) || cellar::close::alone(v) && reach < 5.;
    reach + if counts { 0.4 } else { 0. }
}
/// Where shots fired now at an enemy meet it.
pub(super) fn meeting(
    v: &PlayerView,
    content: &Content,
    target: Pos,
    (_, _, velocity, turn): &(Pos, u64, Pos, f32),
) -> Pos {
    let weapon = &content.objects[&(v.character.items[0] as u16)];
    lead(v, target, *velocity, *turn, &weapon.projectiles[&0])
}
pub(super) fn lead(
    v: &PlayerView,
    target: Pos,
    velocity: Pos,
    turn: f32,
    projectile: &crate::content::Projectile,
) -> Pos {
    let (heading, speed) = (velocity.y.atan2(velocity.x), velocity.x.hypot(velocity.y));
    let mut point = target;
    for _ in 0..3 {
        let seconds =
            (v.position.distance(point) * 10. / projectile.speed).min(projectile.lifetime / 1000.);
        point = Pos {
            // The chord of the arc walked meanwhile; the heading is from halfway since the last look.
            x: target.x + (heading + turn * (seconds + 0.15) / 2.).cos() * speed * seconds,
            y: target.y + (heading + turn * (seconds + 0.15) / 2.).sin() * speed * seconds,
        };
    }
    point
}

pub(super) fn target<'a>(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemies: &[&'a VisibleObject],
    range: f32,
    passes_cover: bool,
) -> Option<&'a VisibleObject> {
    enemies
        .iter()
        .copied()
        .filter(|enemy| {
            progression::can_fight(v, content, enemy)
                && progression::vulnerable(enemy)
                && !bosses::spared(enemy.kind, enemies)
                && v.position.distance(enemy.position) < range
                && shot_clear(v, grid, enemy.position, passes_cover)
        })
        .max_by(|a, b| {
            let worth = |e: &VisibleObject| {
                let health = if oryx::castle(v) {
                    oryx::nuisance(v, e)
                } else {
                    e.max_hp as f32
                };
                health / (1. + v.position.distance(e.position))
            };
            worth(a).total_cmp(&worth(b))
        })
}

pub(super) fn attack(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemy: &VisibleObject,
    (velocity, turn): (Pos, f32),
    perception: &Perception,
    decision: &mut Decision,
) -> Result<()> {
    // Oryx opens up for a second, about as long as a shot takes to reach him, so firing never stops.
    if !progression::vulnerable(enemy) && enemy.kind != crate::endgame::ORYX {
        return Ok(());
    }
    let weapon = content.get(v.character.items[0] as u16)?;
    let projectile = weapon
        .projectiles
        .get(&0)
        .context("weapon projectile missing")?;
    let lead = lead(
        v,
        enemy.position,
        perception.velocity(velocity),
        turn,
        projectile,
    );
    let estimate = perception.velocity(Pos {
        x: lead.x - v.position.x,
        y: lead.y - v.position.y,
    });
    // Without strafing, the same rounding error sent every shot past a Dragon Egg for minutes.
    let point = if !Brain::in_dungeon(v)
        && velocity.x == 0.
        && velocity.y == 0.
        && v.inputs
            .as_ref()
            .is_some_and(|i| i.fire && i.keys == [0, 0])
    {
        enemy.position
    } else {
        Pos {
            x: v.position.x + estimate.x,
            y: v.position.y + estimate.y,
        }
    };
    tracing::debug!(player=v.session.player,target=enemy.id,velocity=?velocity,estimate=?estimate,aim=angle(v.position,point),"autonomous execution aim estimate");
    let range = range(v, projectile);
    if v.character.conditions & crate::content::STUNNED == 0 {
        // A sloppy aim point behind a tree must not hold fire on a target in plain sight.
        let led = (lead, point);
        // A dungeon target turning round a corner or jittering in place is still worth a straight shot.
        let straight = Brain::in_dungeon(v).then_some((enemy.position, enemy.position));
        let aim = std::iter::once(led).chain(straight).find(|(at, aim)| {
            v.position.distance(*at) < range
                && shot_clear(v, grid, *at, projectile.passes_cover)
                && !perception.strays(v.position, *aim, projectile)
        });
        if let Some((_, aim)) = aim {
            decision.aim = Some(aim);
        }
    }
    // Some bots have no ability equipped.
    let harmless = u16::try_from(v.character.items[1]).is_ok_and(|kind| {
        (content.objects[&kind].abilities.iter())
            .all(|a| matches!(a, crate::content::Ability::Condition { .. }))
    });
    let near = |(p, _): &(Pos, Pos)| p.distance(enemy.position) < 6.;
    if decision.item.is_none()
        && !perception.saving
        && (harmless || !perception.spared.iter().any(near))
    {
        cast(v, content, grid, enemy, decision)?;
        if perception.construct == Some(enemy.id)
            && matches!(v.character.class, 0x31d | 0x31f | 0x323)
            && decision.item.is_none()
            && let Some(item) = ready_ability(v, content)?
        {
            support_construct(v, enemy, item, decision);
        }
    }
    Ok(())
}

fn berserk_ally(v: &PlayerView, content: &Content, grid: &Grid, range: f32) -> Result<bool> {
    use crate::condition::*;
    for ally in &v.objects {
        if ally.hp <= 0
            || ally.equipped.is_empty()
            || v.position.distance(ally.position) > range
            || !ally
                .condition_mask
                // Dazed overrides Berserk in the authoritative attack rate.
                .is_some_and(|mask| {
                    mask & (bit(BERSERK) | bit(DAZED) | bit(STUNNED) | (1 << 20)) == 0
                })
        {
            continue;
        }
        let Ok(kind) = u16::try_from(ally.equipped[0]) else {
            continue;
        };
        let Some(shot) = content.get(kind)?.projectiles.get(&0) else {
            continue;
        };
        for enemy in &v.objects {
            let distance = ally.position.distance(enemy.position);
            if !content.get(enemy.kind)?.enemy
                || enemy.hp <= shot.max
                || enemy.condition_mask.is_none()
                || !progression::vulnerable(enemy)
                || distance >= shot.speed * shot.lifetime / 10000.
            {
                continue;
            }
            // Public weapon reach and clear fire are evidence of a local fight, not peer intent.
            let steps = (distance * 8.).ceil().max(1.) as u32;
            if (0..=steps).all(|step| {
                let f = step as f32 / steps as f32;
                let point = tile(Pos {
                    x: ally.position.x + (enemy.position.x - ally.position.x) * f,
                    y: ally.position.y + (enemy.position.y - ally.position.y) * f,
                });
                grid.known.contains(&point)
                    && (shot.passes_cover
                        || !v
                            .objects
                            .iter()
                            .any(|o| o.blocks && tile(o.position) == point))
            }) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

const ROCK: u16 = 0x905;
const WOOD: u16 = 0x906;
const STEEL: u16 = 0x907;

pub(super) fn construct_focus<'a>(enemies: &[&'a VisibleObject]) -> Option<&'a VisibleObject> {
    // Each heals the next to full every second. Steel explodes below 20%, leaving Rock without its healer.
    enemies
        .iter()
        .copied()
        .filter(|e| matches!(e.kind, ROCK | WOOD | STEEL) && progression::vulnerable(e))
        .min_by_key(|e| (e.kind != STEEL, e.kind, e.id))
}

fn support_construct(
    v: &PlayerView,
    target: &VisibleObject,
    item: &crate::content::Object,
    decision: &mut Decision,
) {
    use crate::condition::*;
    use crate::content::Ability;
    let distance = v.position.distance(target.position);
    for activation in &item.abilities {
        match activation {
            Ability::Condition {
                effect: buff @ (BERSERK | DAMAGING),
                range: Some(range),
                ..
            } if distance < 9. && v.character.conditions & bit(*buff) == 0 => {
                let mut allies = v.objects.iter().filter(|ally| {
                    ally.account.is_some()
                        && ally.hp > 0
                        && ally.position.distance(v.position) <= *range
                        && ally.position.distance(target.position) < 8.
                });
                if allies.nth(1).is_some() {
                    decision.item = Some(Action::Use {
                        slot: 1,
                        x: v.position.x,
                        y: v.position.y,
                    });
                }
            }
            Ability::Stasis { .. }
                if distance <= 8.5 && v.character.hp * 10 >= v.character.stats[0] * 6 =>
            {
                let healer = match target.kind {
                    STEEL => WOOD,
                    ROCK => STEEL,
                    WOOD => ROCK,
                    _ => unreachable!(),
                };
                let Some(other) = v
                    .objects
                    .iter()
                    .filter(|o| {
                        o.kind == healer
                            && o.hp > 0
                            && o.position.distance(v.position) <= 10.
                            && o.condition_mask
                                .is_some_and(|mask| mask & (bit(STASIS) | bit(STASIS_IMMUNE)) == 0)
                    })
                    .min_by(|a, b| {
                        a.position
                            .distance(target.position)
                            .total_cmp(&b.position.distance(target.position))
                    })
                else {
                    return;
                };
                let p = other.position;
                let t = target.position;
                let gap = p.distance(t);
                if gap < 1.25 {
                    return;
                }
                // The orb lands at the current cursor, not the aim request. Keep its three-tile blast off our target.
                if let Some(cursor) = v.inputs.as_ref().and_then(|i| i.cursor)
                    && cursor.distance(p) < 2.95
                    && cursor.distance(t) > 3.05
                {
                    decision.item = Some(Action::Use {
                        slot: 1,
                        x: cursor.x,
                        y: cursor.y,
                    });
                } else {
                    decision.aim = Some(Pos {
                        x: p.x + 2. * (p.x - t.x) / gap,
                        y: p.y + 2. * (p.y - t.y) / gap,
                    });
                }
            }
            _ => {}
        }
    }
}

pub(super) fn ready_ability<'a>(
    v: &PlayerView,
    content: &'a Content,
) -> Result<Option<&'a crate::content::Object>> {
    use crate::condition::*;
    let Ok(kind) = u16::try_from(v.character.items[1]) else {
        return Ok(None);
    };
    let item = content.get(kind)?;
    Ok((v.time_ms >= v.character.ability_ready_ms
        && v.character.mp >= item.mana_cost
        && v.character.conditions & bit(QUIET) == 0)
        .then_some(item))
}

/// Distance to the closest living enemy.
fn room(v: &PlayerView, content: &Content, at: Pos) -> f32 {
    v.objects
        .iter()
        .filter(|o| o.hp > 0 && content.objects[&o.kind].enemy)
        .map(|o| o.position.distance(at))
        .fold(f32::MAX, f32::min)
}

/// Uses the ability, or first moves the cursor off the enemy being shot when that is where a blink would land.
pub(super) fn cast(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemy: &VisibleObject,
    decision: &mut Decision,
) -> Result<()> {
    let Some(Action::Use { slot, x, y }) = ability(v, content, grid, enemy)? else {
        return Ok(());
    };
    let landing = Pos { x, y };
    let blink = content
        .get(v.character.items[1] as u16)?
        .abilities
        .iter()
        .any(|a| matches!(a, crate::content::Ability::Teleport { .. }));
    if blink
        && v.inputs
            .as_ref()
            .and_then(|i| i.cursor)
            .is_none_or(|cursor| cursor.distance(landing) > 1.)
    {
        decision.aim = Some(landing);
    } else {
        decision.item = Some(Action::Use { slot, x, y });
    }
    Ok(())
}

/// A blessing that heals is worth casting with nobody around, too.
pub(super) fn mend(v: &PlayerView, content: &Content) -> Result<Option<Action>> {
    use crate::condition::{HEALING, bit};
    Ok(ready_ability(v, content)?
        .filter(|item| {
            v.character.hp * 4 < v.character.stats[0] * 3
                && v.character.conditions & bit(HEALING) == 0
                && item.abilities.iter().any(|a| {
                    matches!(a, crate::content::Ability::Condition { effect, .. } if *effect == HEALING)
                })
        })
        .map(|_| Action::Use {
            slot: 1,
            x: v.position.x,
            y: v.position.y,
        }))
}

/// Uses the equipped class ability against or away from `enemy`; healing tomes belong to `social`.
pub(super) fn ability(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemy: &VisibleObject,
) -> Result<Option<Action>> {
    use crate::condition::*;
    use crate::content::Ability;
    let kept = cellar::close::cover(v, content).is_some();
    let Some(item) = ready_ability(v, content)?.filter(|_| !kept) else {
        return Ok(None);
    };
    let distance = v.position.distance(enemy.position);
    if distance > 14. {
        return Ok(None);
    }
    let weapon = content.get(v.character.items[0] as u16)?.projectiles[&0].clone();
    let health = v.character.hp as f32 / v.character.stats[0] as f32;
    let endangered = health < 0.6 && distance < 8.;
    let teleport = item
        .abilities
        .iter()
        .any(|a| matches!(a, Ability::Teleport { .. }));
    // A teleporting item's single cursor is the escape landing, so it cannot also aim at the enemy.
    let aimed = !teleport;
    let drains = item
        .abilities
        .iter()
        .any(|a| matches!(a, Ability::Drain { .. }));
    let stuns = (item.projectiles.values()).any(|p| p.effects.iter().any(|(e, _)| *e == STUNNED));
    // Snake Pit keeps a second cast in reserve for its boss; a stunned Brute hurts nobody.
    let worthwhile = |reach: f32, passes_cover: bool| {
        aimed
            && (enemy.hp > weapon.max * 2 || drains && health < 0.7)
            && distance <= reach
            && shot_clear(v, grid, enemy.position, passes_cover)
            && (v.map.template.as_deref() != Some("snake-pit")
                || v.quest == Some(enemy.id)
                || v.character.mp - item.mana_cost >= item.mana_cost)
            && (!oryx::castle(v)
                || !stuns
                || oryx::spearhead(enemy)
                || v.character.mp - item.mana_cost >= item.mana_cost)
    };
    let reach = |p: &crate::content::Projectile| p.speed * p.lifetime / 10000.;
    let mut wanted = false;
    for activation in &item.abilities {
        wanted |= match activation {
            Ability::Shoot => {
                let shot = item
                    .projectiles
                    .get(&0)
                    .context("ability projectile missing")?;
                worthwhile(reach(shot), shot.passes_cover)
            }
            // Area abilities land at the cursor, not after the weapon's flight time.
            Ability::Nova => progression::vulnerable(enemy) && worthwhile(14., false),
            Ability::Drain { .. } if cellar::here(v) => false,
            Ability::Poison { .. }
            | Ability::Drain { .. }
            | Ability::Lightning { .. }
            | Ability::Daze { .. } => worthwhile(14., false),
            Ability::Trap { .. } => {
                worthwhile(14., false) && grid.walkable.contains(&tile(enemy.position))
            }
            Ability::SpiritBomb => worthwhile(3., false),
            // The server charges casts that only reach stasised or immune enemies.
            Ability::Stasis { .. } => {
                let caught = v.objects.iter().filter(|o| {
                    content.objects[&o.kind].enemy
                        && o.hp > 0
                        && o.position.distance(enemy.position) <= 3.
                        && o.condition_mask
                            .is_some_and(|m| m & (bit(STASIS) | bit(STASIS_IMMUNE)) == 0)
                });
                // Alone in a dungeon, a frozen crowd is one a player can walk past or breathe next to.
                let crowd =
                    Brain::in_dungeon(v) && distance < 6. && v.character.mp >= 2 * item.mana_cost;
                aimed
                    && caught.count()
                        >= if endangered {
                            1
                        } else if crowd {
                            4
                        } else {
                            usize::MAX
                        }
            }
            Ability::Decoy { .. } | Ability::Teleport { .. } => endangered,
            Ability::Condition {
                effect: BERSERK,
                range: Some(range),
                ..
            } if v.character.class == 0x031d && berserk_ally(v, content, grid, *range)? => true,
            Ability::Condition { effect, .. } if v.character.conditions & bit(*effect) != 0 => {
                false
            }
            Ability::Condition { effect, .. } => match *effect {
                // Nothing aims at an unseen Rogue, and his dagger still counts.
                INVISIBLE => {
                    endangered || Brain::dungeon_quest(v, enemy.id) && distance <= reach(&weapon)
                }
                INVULNERABLE | ARMORED => endangered,
                HEALING => health < 0.75,
                // Buffs start just before a melee weapon reaches its target.
                BERSERK | DAMAGING | SPEEDY => {
                    enemy.hp > weapon.max && distance <= reach(&weapon) + 2.
                }
                effect => anyhow::bail!("unsupported autonomous condition ability {effect}"),
            },
            Ability::Heal { .. } | Ability::Clear { .. } | Ability::Cleanse { .. } => false,
        };
    }
    if !wanted {
        return Ok(None);
    }
    let point = if teleport {
        // The cursor follows the hand no further than five tiles.
        let away = angle(enemy.position, v.position);
        let Some(landing) = (0..8)
            .map(|turn| away + turn as f32 * std::f32::consts::FRAC_PI_4)
            .map(|heading| Pos {
                x: v.position.x + heading.cos() * 4.5,
                y: v.position.y + heading.sin() * 4.5,
            })
            .filter(|p| grid.segment(v.position, *p))
            .max_by(|a, b| room(v, content, *a).total_cmp(&room(v, content, *b)))
        else {
            return Ok(None);
        };
        landing
    } else {
        enemy.position
    };
    Ok(Some(Action::Use {
        slot: 1,
        x: point.x,
        y: point.y,
    }))
}

/// No hostile shot, landing bomb or enemy near enough to be worth moving for; swordsmen in reach of theirs keep weaving.
pub(super) fn undisturbed(v: &PlayerView, enemies: &[&VisibleObject]) -> bool {
    let near = |p: Pos, reach: f32| p.distance(v.position) < reach;
    !v.projectiles
        .iter()
        .any(|b| near(b.position, 6.) && hostile(v, b.owner))
        && !v.throws.iter().any(|t| bombed(t, v.position))
        && !enemies.iter().any(|e| near(e.position, 4.))
}

#[derive(Clone, Copy)]
pub(super) struct Steering {
    pub heading: f32,
    /// The middle of the train this player fights in.
    pub cohesion: Option<Pos>,
}

/// Beyond the 15-tile pressed radius, so a recovering player stops backing off and can resume its plan.
pub(super) const OUT_OF_REACH: f32 = 16.;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::condition::{BERSERK, DAZED, INVULNERABLE, QUIET, STUNNED, bit};

    #[test]
    fn speed_reads_the_own_known_tile() {
        let (_, v) = quest_tests::fixture();
        let own = tile(v.position);
        let scanned = v.tiles.iter().find(|t| (t.x, t.y) == own).unwrap();
        let looked_up = v.tiles.tile(own).unwrap();
        assert_eq!(
            (looked_up.x, looked_up.y, looked_up.ground),
            (scanned.x, scanned.y, scanned.ground)
        );
        assert_eq!(
            speed(&v),
            (4. + 5.6 * v.character.stats[4] as f32 / 75.) * scanned.ground_speed
        );
    }

    #[test]
    fn movement_keeps_one_enemy_in_range_without_stepping_into_a_second() {
        let (content, mut v) = quest_tests::fixture();
        v.objects[0].position = Pos { x: 14.5, y: 10.5 };
        let mut second = quest_tests::fixture().1.objects.remove(0);
        second.position = Pos { x: 11.5, y: 14.75 };
        v.objects.push(second);
        let enemies: Vec<_> = v.objects.iter().collect();
        let primary = v.objects[0].position;
        let perception = Perception {
            step: 0.5,
            directions: 8,
            attention: 4,
            reaction: 4,
            construct: None,
            stuck: 0.,
            drift: BTreeMap::new(),
            held_up: false,
            berth: None,
            flank: false,
            rush: false,
            fleeing: false,
            saving: false,
            spared: vec![],
            spread: 0.,
            back: HashMap::new(),
        };
        let step = dodge::walk(
            &v,
            &content,
            &Grid::terrain(&v),
            &enemies,
            Some(dodge::Aim::Near(primary, 4.5)),
            &perception,
            None,
        )
        .step
        .unwrap();
        assert!(
            step.y < v.position.y && step.distance(primary) < 4.5,
            "{step:?}"
        );
        assert!(step.distance(v.objects[1].position) > 5.);
    }

    #[test]
    fn local_support_warrior_aura_beyond_self_reach_and_controls() {
        let (content, mut v) = quest_tests::fixture();
        v.character.class = 0x031d;
        v.character.items[0] = 0xa00;
        v.character.items[1] = 0xa66;
        v.objects[0].position = Pos { x: 19.5, y: 10.5 };
        let grid = Grid::terrain(&v);
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        let mut ally = quest_tests::fixture().1.objects.remove(0);
        ally.id = 3;
        ally.kind = crate::content::WIZARD;
        ally.account = Some(3);
        ally.equipped = vec![0xa97, -1, -1, -1];
        ally.position = Pos { x: 14.5, y: 10.5 };
        v.objects.push(ally);
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_some(),
            "four-tile aura boundary is inclusive"
        );
        v.character.conditions = bit(BERSERK);
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_some(),
            "ally benefit is independent of own buff"
        );
        v.character.conditions = 0;
        for mask in [
            None,
            Some(bit(BERSERK)),
            Some(bit(DAZED)),
            Some(bit(STUNNED)),
            Some(1 << 20),
        ] {
            v.objects[1].condition_mask = mask;
            assert!(
                ability(&v, &content, &grid, &v.objects[0])
                    .unwrap()
                    .is_none()
            );
        }
        v.objects[1].condition_mask = Some(0);
        v.objects[1].position.x = 14.51;
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        v.objects[1].position.x = 14.5;
        v.objects[1].hp = 0;
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        v.objects[1].hp = 500;
        v.objects[0].condition_mask = Some(bit(INVULNERABLE));
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        v.objects[0].condition_mask = Some(0);
        v.objects[0].position.x = 30.5;
        assert!(!berserk_ally(&v, &content, &grid, 4.).unwrap());
        v.objects[0].position.x = 19.5;
        v.objects[1].blocks = true;
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        v.objects[1].blocks = false;
        v.character.mp = 59;
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        v.character.mp = 200;
        v.character.ability_ready_ms = v.time_ms + 1;
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        v.character.ability_ready_ms = 0;
        v.character.conditions = bit(QUIET);
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_none()
        );
        v.character.conditions = 0;
        v.objects[1].condition_mask = Some(bit(DAZED));
        v.objects[0].position.x = 14.;
        assert!(
            ability(&v, &content, &grid, &v.objects[0])
                .unwrap()
                .is_some(),
            "existing self-benefit remains despite Dazed ally"
        );
    }
}
