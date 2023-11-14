//! Alone with a sword or a prism against Oryx 2: in under cover of the ability, and out again before it wears off.
use super::*;
use crate::condition::{BERSERK, DAMAGING, QUIET, SLOWED, STUNNED};

const DECOY: u16 = 0x715;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::bots) enum Cover {
    /// Oryx has no immunity to a Knight's shield.
    Stun,
    /// A decoy draws whatever is nearer to it than to its owner.
    Decoy,
    /// A Warrior or Paladin has nothing to hide behind, but strikes half as hard again.
    Fury,
}
/// In company others draw the fire, and none of this is needed.
pub(in crate::bots) fn alone(v: &PlayerView) -> bool {
    here(v) && (v.objects.iter()).all(|o| o.account.is_none() || o.id == v.session.player)
}
/// What this player's ability is kept for, and how long it lasts.
pub(in crate::bots) fn cover(v: &PlayerView, content: &Content) -> Option<(Cover, u64)> {
    if !alone(v) {
        return None;
    }
    let item = &content.objects[&u16::try_from(v.character.items[1]).ok()?];
    item.abilities.iter().find_map(|a| match a {
        Ability::Shoot => (item.projectiles.get(&0)?.effects.iter())
            .find(|(effect, _)| *effect == STUNNED)
            .map(|(_, ms)| (Cover::Stun, *ms)),
        Ability::Decoy { duration, .. } => Some((Cover::Decoy, *duration)),
        Ability::Condition {
            effect: BERSERK | DAMAGING,
            duration,
            ..
        } => Some((Cover::Fury, *duration)),
        _ => None,
    })
}
/// When the ability was last used, which shows only until it is ready again.
pub(in crate::bots) fn cast(v: &PlayerView, content: &Content) -> Option<u64> {
    let item = &content.objects[&u16::try_from(v.character.items[1]).ok()?];
    (v.character.ability_ready_ms > v.time_ms).then(|| {
        v.character
            .ability_ready_ms
            .saturating_sub(item.cooldown_ms)
    })
}
fn left(v: &PlayerView, (cover, lasts): (Cover, u64), cast: Option<u64>) -> u64 {
    let left = cast.map_or(0, |at| (at + lasts).saturating_sub(v.time_ms));
    let missed = cover == Cover::Stun && left + 300 < lasts && !stunned(v);
    if missed { 0 } else { left }
}
pub(in crate::bots) fn stunned(v: &PlayerView) -> bool {
    let stunned = |o: &VisibleObject| o.condition_mask.is_some_and(|m| m & bit(STUNNED) != 0);
    alone(v) && oryx(v).is_some_and(stunned)
}
/// Whether this player's decoy, and not the player, is what `e` aims at.
pub(in crate::bots) fn lured(v: &PlayerView, content: &Content, e: &VisibleObject) -> bool {
    let gap = v.position.distance(e.position);
    matches!(cover(v, content), Some((Cover::Decoy, _)))
        && (v.objects.iter()).any(|o| o.kind == DECOY && o.position.distance(e.position) < gap)
}
fn ready(v: &PlayerView, cost: i32) -> bool {
    v.time_ms >= v.character.ability_ready_ms
        && v.character.mp >= cost
        && v.character.conditions & bit(QUIET) == 0
}
fn cost(v: &PlayerView, content: &Content) -> i32 {
    content.objects[&(v.character.items[1] as u16)].mana_cost
}
/// Within Oryx's sight with cover gone or about to go.
pub(super) fn exposed(v: &PlayerView, content: &Content, cast: Option<u64>) -> bool {
    let (Some(kind), Some(oryx)) = (cover(v, content), oryx(v)) else {
        return false;
    };
    let gap = oryx.position.distance(v.position);
    let ready = ready(v, cost(v, content));
    // Whoever stayed on after a puddle was still among the guards when his cover ran out.
    let mired = v.character.conditions & bit(SLOWED) != 0;
    // Time to get out of his reach; a dagger strikes from farther off.
    mired && gap < 15.
        || left(v, kind, cast) < if kind.0 == Cover::Decoy { 800 } else { 1200 }
            && match kind.0 {
                // One stun is not worth the way in.
                Cover::Stun => {
                    gap < 22. && (!ready || gap >= 14. && v.character.mp < 2 * cost(v, content))
                }
                // On the way round to where the next decoy starts from, he only has to stay out of range.
                Cover::Decoy => gap < if ready { 15. } else { 21. },
                Cover::Fury => gap < 13. || gap < 22. && !ready,
            }
}
/// The ability at the moment it is kept for.
pub(in crate::bots) fn ability(
    v: &PlayerView,
    content: &Content,
    cast: Option<u64>,
) -> Option<Action> {
    let kind = cover(v, content)?;
    let oryx = oryx(v).filter(|o| progression::vulnerable(o))?;
    let gap = oryx.position.distance(v.position);
    let due = match kind.0 {
        Cover::Stun => gap < 3.1 && left(v, kind, cast) < 500,
        // A Warrior's makes him faster, too.
        Cover::Fury => {
            let far = if v.character.class == 0x31d { 19. } else { 16. };
            left(v, kind, cast) == 0 && (13. ..far).contains(&gap)
        }
        Cover::Decoy => false,
    };
    (due && ready(v, cost(v, content))).then_some(Action::Use {
        slot: 1,
        x: oryx.position.x,
        y: oryx.position.y,
    })
}
pub(in crate::bots) fn escape(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemies: &[&VisibleObject],
    decision: &mut Decision,
) {
    // A slowed Trickster cannot outrun a pack of Scarabs when its decoy fades.
    if !matches!(cover(v, content), Some((Cover::Decoy, _)))
        || !ready(v, cost(v, content))
        || v.character.conditions & bit(SLOWED) == 0 && v.character.hp * 2 > v.character.stats[0]
        || !enemies
            .iter()
            .any(|e| e.kind == SCARAB && v.position.distance(e.position) < 6.)
    {
        return;
    }
    let Some(boss) = oryx(v) else { return };
    let gap = v.position.distance(boss.position);
    if gap > 17. {
        return;
    }
    let safety = |p: Pos| {
        enemies
            .iter()
            .map(|e| p.distance(e.position))
            .fold(20., f32::min)
    };
    let Some(to) = (0..8)
        .map(|n| n as f32 * std::f32::consts::FRAC_PI_4)
        .map(|a| Pos {
            x: v.position.x + 4.5 * a.cos(),
            y: v.position.y + 4.5 * a.sin(),
        })
        .filter(|p| grid.segment(v.position, *p) && p.distance(boss.position) > gap + 2.)
        .max_by(|a, b| safety(*a).total_cmp(&safety(*b)))
    else {
        return;
    };
    decision.aim = Some(to);
    if let Some(cursor) = v.inputs.as_ref().and_then(|i| i.cursor)
        && cursor.distance(to) < 1.
        && grid.segment(v.position, cursor)
        && safety(cursor) > 2.
    {
        decision.item = Some(Action::Use {
            slot: 1,
            x: to.x,
            y: to.y,
        });
    }
}
/// A decoy runs on the way its owner was running for half its time, so one let go from the right place comes to rest by Oryx.
pub(in crate::bots) fn stage(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    cast: Option<u64>,
    before: Option<Pos>,
    decision: &mut Decision,
) {
    let (Some((Cover::Decoy, lasts)), Some(oryx)) = (cover(v, content), oryx(v)) else {
        return;
    };
    if !matches!(decision.goal, Goal::Hunt(id) | Goal::Fight(id) if id == oryx.id)
        || !(15. ..45.).contains(&oryx.position.distance(v.position))
        || !ready(v, cost(v, content))
        // The next one costs twenty seconds of rest.
        || left(v, (Cover::Decoy, lasts), cast) > 0
    {
        return;
    }
    let run = combat::speed(v) * lasts as f32 / 2000.;
    let at = |from: Pos, (x, y): (f32, f32), far: f32| Pos {
        x: from.x + x * far,
        y: from.y + y * far,
    };
    let moved = before.map_or((0., 0.), |p| (v.position.x - p.x, v.position.y - p.y));
    let going = |way: (f32, f32)| {
        moved.0 * way.0 + moved.1 * way.1 > 0.98 * moved.0.hypot(moved.1).max(0.2)
    };
    // Which way to let it go from `from` to stop by him. Held keys only point eight ways, and walls stop it, too.
    let launch = |from: Pos, under_way: bool| {
        let (x, y) = (oryx.position.x - from.x, oryx.position.y - from.y);
        let lands = |way: (f32, f32)| {
            let (ahead, aside) = (x * way.0 + y * way.1, (x * way.1 - y * way.0).abs());
            if ahead < 0. || aside > if under_way { 2.5 } else { 1.5 } {
                return false;
            }
            let steps = (run * 2.) as usize;
            let far = (1..=steps)
                .take_while(|i| grid.clear(at(from, way, *i as f32 / 2.)))
                .count();
            // Whoever has yet to turn round goes on a few steps before the cursor has followed.
            let past = if far < steps || under_way && going(way) {
                4.
            } else {
                0.5
            };
            (-3.5..past).contains(&(far as f32 / 2. - ahead))
        };
        (0..8)
            .map(|octant| octant as f32 * std::f32::consts::FRAC_PI_4)
            .map(|heading| (heading.cos(), heading.sin()))
            .filter(|way| lands(*way))
            .max_by_key(|way| going(*way))
    };
    let Some(way) = launch(v.position, true) else {
        // Straight there would often lead past him.
        let round = dodge::refuge(v, grid, &[oryx], 16., |p| launch(p, false).is_some());
        // On the right tile already, what is missing is its middle.
        let middle = |p: Pos| {
            if p.distance(v.position) == 0. {
                center(tile(p))
            } else {
                p
            }
        };
        decision.movement = round.map(middle).or(decision.movement);
        return;
    };
    decision.movement = Some(at(v.position, way, 1.5));
    // The prism also blinks to the cursor, which has to stay behind the decoy.
    let cursor = v.inputs.as_ref().and_then(|i| i.cursor);
    if cursor.is_none_or(|c| c.distance(v.position) > 2.5) {
        decision.aim = Some(v.position);
    } else if going(way) {
        decision.item = Some(Action::Use {
            slot: 1,
            x: v.position.x,
            y: v.position.y,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::quest_tests::fixture;

    #[test]
    fn a_knight_goes_in_with_two_stuns_and_leaves_with_the_last() {
        let (content, mut v) = fixture();
        v.map.template = Some("wine-cellar".into());
        (v.objects[0].kind, v.objects[0].condition_mask) = (ORYX2, Some(0));
        v.objects[0].position = Pos {
            x: v.position.x + 2.,
            ..v.position
        };
        // A Colossus Shield costs 100 mana and stuns for three seconds.
        (v.character.items[1], v.character.mp) = (0xb22, 200);
        assert!(!exposed(&v, &content, None) && ability(&v, &content, None).is_some());
        v.character.mp = 99;
        assert!(exposed(&v, &content, None));
        v.objects[0].condition_mask = Some(bit(STUNNED));
        v.time_ms += 3000;
        let cast = |ago| Some(v.time_ms - ago);
        assert!(!exposed(&v, &content, cast(1000)) && exposed(&v, &content, cast(2000)));
        v.objects[0].position.x += 14.;
        v.character.mp = 199;
        assert!(exposed(&v, &content, None));
        let mut friend = fixture().1.objects.remove(0);
        (friend.id, friend.account) = (3, Some(3));
        v.objects.push(friend);
        assert!(cover(&v, &content).is_none() && !exposed(&v, &content, None));
    }

    #[test]
    fn a_trickster_finds_the_place_to_let_his_decoy_run_to_oryx() {
        let (content, mut v) = fixture();
        v.map.template = Some("wine-cellar".into());
        v.objects[0].kind = ORYX2;
        // A Prism of Apparitions, whose decoy runs for 2.75 seconds.
        (v.character.items[1], v.character.mp, v.character.stats[4]) = (0xb23, 200, 80);
        v.inputs = Some(Default::default());
        let grid = Grid::terrain(&v);
        for (x, y) in [(60.5, 60.5), (12.3, 14.8), (9.2, 60.1), (110.7, 9.4)] {
            let oryx = Pos { x, y };
            v.objects[0].position = oryx;
            for (turn, far) in (0..12).flat_map(|t| [17., 22., 31.].map(|far| (t, far))) {
                let heading = turn as f32 * std::f32::consts::TAU / 12.;
                v.position = Pos {
                    x: x + heading.cos() * far,
                    y: y + heading.sin() * far,
                };
                if !grid.clear(v.position) {
                    continue;
                }
                let start = v.position;
                let mut before = None;
                let cast = (0..80).any(|_| {
                    let mut decision = Decision {
                        goal: Goal::Hunt(v.objects[0].id),
                        movement: None,
                        aim: None,
                        item: None,
                        journey: None,
                        chat: None,
                    };
                    stage(&v, &content, &grid, None, before, &mut decision);
                    if decision.item.is_some() {
                        return true;
                    }
                    before = Some(v.position);
                    v.inputs.as_mut().unwrap().cursor = decision.aim.or(Some(oryx));
                    let to = decision.movement.unwrap_or(v.position);
                    v.position =
                        runtime::held_movement(&grid, v.position, to, 1.5).unwrap_or(v.position);
                    assert!(
                        v.position.distance(oryx) > 14.5,
                        "{start:?} {:?} {oryx:?}",
                        v.position
                    );
                    false
                });
                assert!(cast, "{start:?} to {:?} by {oryx:?}", v.position);
                let from = before.unwrap();
                let length = v.position.distance(from);
                let mut end = v.position;
                for _ in 0..274 {
                    let next = Pos {
                        x: end.x + (v.position.x - from.x) / length * 0.1,
                        y: end.y + (v.position.y - from.y) / length * 0.1,
                    };
                    if grid.walkable.contains(&tile(next)) {
                        end = next;
                    }
                }
                assert!(end.distance(oryx) < 5., "{start:?} {end:?} {oryx:?}");
            }
        }
    }
}
