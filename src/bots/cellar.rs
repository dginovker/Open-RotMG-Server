//! The Wine Cellar: Oryx never heals and hardly gives chase, so one player can wear him down between rests.
use super::*;
use crate::{
    condition::{INVISIBLE, WEAK, bit},
    content::Ability,
    endgame::ORYX2,
};

pub(super) mod close;

const MONSTROSITY: u16 = 0xde1;
/// Runs up and bursts in the player's face.
pub(super) const SCARAB: u16 = 0xde2;
/// Barrels in the corners, and puddles nobody can hurt.
pub(super) const SCENERY: [u16; 2] = [0xde5, 0xdf0];
/// Below three tenths of his health Oryx fires a ring this often that leaves whoever it touches Weak for a minute.
const RING_MS: u64 = 7500;

pub(super) fn here(v: &PlayerView) -> bool {
    v.map.template.as_deref() == Some("wine-cellar")
}
/// Whoever stands around Oryx is left out of the ordinary choice of fights.
pub(super) fn spared(v: &PlayerView, o: &VisibleObject) -> bool {
    here(v) && v.quest.is_some_and(|quest| quest != o.id)
}
/// Uses of an ability that only make sense here: a Rogue fights unseen or not at all, and a skull heals by the crowd.
pub(super) fn ability(
    v: &PlayerView,
    content: &Content,
    enemies: &[&VisibleObject],
) -> Result<Option<Action>> {
    if !here(v) {
        return Ok(None);
    }
    let (Some(oryx), Some(item)) = (oryx(v), combat::ready_ability(v, content)?) else {
        return Ok(None);
    };
    let at = item.abilities.iter().find_map(|a| match a {
        Ability::Condition { effect, .. } if *effect == INVISIBLE => {
            (v.character.conditions & bit(INVISIBLE) == 0
                && progression::vulnerable(oryx)
                && oryx.position.distance(v.position) < 13.)
                .then_some(v.position)
        }
        Ability::Drain { radius, .. } if v.character.hp * 100 < v.character.stats[0] * 65 => {
            let crowd = |at: Pos| {
                (enemies.iter())
                    .filter(|e| e.position.distance(at) < *radius)
                    .count()
            };
            (enemies.iter())
                .map(|e| e.position)
                .filter(|p| p.distance(v.position) < 10. && crowd(*p) > 2)
                .max_by_key(|p| crowd(*p))
        }
        _ => None,
    });
    Ok(at.map(|p| Action::Use {
        slot: 1,
        x: p.x,
        y: p.y,
    }))
}
/// Out of cloaks, or nearly: time to leave, and to stay away until there is mana for a few.
fn uncovered(v: &PlayerView, content: &Content) -> bool {
    let Ok(kind) = u16::try_from(v.character.items[1]) else {
        return false;
    };
    let item = &content.objects[&kind];
    let left = |ms: u64| {
        v.character.conditions & bit(INVISIBLE) != 0
            // A cloak can be used again a second after it wears off.
            && v.character.ability_ready_ms > v.time_ms + 1000 + ms
    };
    (item.abilities.iter())
        .any(|a| matches!(a, Ability::Condition { effect, .. } if *effect == INVISIBLE))
        && v.character.mp < item.mana_cost
        && !left(1200)
        && oryx(v).is_some_and(|o| o.position.distance(v.position) < 22.)
}
fn oryx(v: &PlayerView) -> Option<&VisibleObject> {
    v.objects.iter().find(|o| o.kind == ORYX2 && o.hp > 0)
}
/// What to shoot instead of `enemy`: a Scarab about to arrive, or without Oryx in reach whatever sends them.
pub(super) fn urgent<'a>(
    v: &PlayerView,
    grid: &Grid,
    enemies: &[&'a VisibleObject],
    range: f32,
    enemy: &'a VisibleObject,
) -> &'a VisibleObject {
    if !here(v) {
        return enemy;
    }
    let nearest = |kind: u16, reach: f32| {
        // Enemies come sorted by distance.
        enemies.iter().copied().find(|e| {
            e.kind == kind
                && e.position.distance(v.position) < reach
                && progression::vulnerable(e)
                && shot_clear(v, grid, e.position, false)
        })
    };
    // The sword cuts through an approaching Scarab in one shot. Keep aiming through it at Oryx.
    if range < 5.
        && close::alone(v)
        && let Some(boss) = nearest(ORYX2, range)
    {
        return boss;
    }
    let reach = range - 0.3;
    nearest(SCARAB, reach.min(3.5))
        .filter(|_| !close::stunned(v))
        .or_else(|| nearest(ORYX2, reach))
        .or_else(|| nearest(MONSTROSITY, reach))
        .unwrap_or(enemy)
}
/// Where every step counts, shots in the air or not: near Oryx, and with a long weapon among his henchmen on the way too.
pub(super) fn looming(v: &PlayerView, range: f32) -> bool {
    here(v) && (range > 7.5 || oryx(v).is_some_and(|o| o.position.distance(v.position) < 16.))
}
/// How far to back off from an enemy: Oryx and his henchmen stand still, calling nobody new, while everybody is far away.
pub(super) fn retreat(e: &VisibleObject) -> f32 {
    if e.kind == ORYX2 && progression::vulnerable(e) {
        21.5
    } else {
        combat::OUT_OF_REACH
    }
}
/// When the last weakening ring left Oryx, if one is in sight.
pub(super) fn ring(v: &PlayerView) -> Option<u64> {
    (v.projectiles.iter())
        .find(|b| b.source_kind == ORYX2 && b.spec.effects.iter().any(|(e, _)| *e == WEAK))
        .map(|b| v.time_ms.saturating_sub(b.age_ms as u64))
}
/// Nothing is gained near a shielded Oryx, or with an arm too weak to hurt him.
pub(super) fn pointless(v: &PlayerView, content: &Content, cast: Option<u64>) -> bool {
    here(v)
        && (v.character.conditions & bit(WEAK) != 0
            || uncovered(v, content)
            || close::exposed(v, content, cast)
            || oryx(v).is_some_and(|o| {
                // Everything stands still while everybody is more than twenty tiles away.
                !progression::vulnerable(o) && o.position.distance(v.position) < 19.
            }))
}
/// A short weapon only pays by getting in and out quickly.
pub(super) fn dive(v: &PlayerView, content: &Content, range: f32) -> bool {
    here(v) && oryx(v).is_some_and(|o| range < 5. || close::lured(v, content, o))
}
/// Where to stand: past his blades and the narrow pairs of stars, but near enough to hit him as he strolls.
pub(super) fn stand(v: &PlayerView, range: f32) -> f32 {
    if range < 5. && close::stunned(v) {
        // Nobody gets in between.
        1.
    } else if range < 5. {
        range * 0.8
    } else if range > 7.5 {
        5.3
    } else {
        range - 0.7
    }
}
/// How far to keep from Oryx, and how much each tile closer matters.
pub(super) fn berth(v: &PlayerView, range: f32, ring: Option<u64>) -> Option<(f32, f32)> {
    // The gaps in a ring are wide enough to stand in from eight tiles on.
    let due = ring.is_some_and(|at| {
        let since = v.time_ms - at;
        since < 4 * RING_MS && since % RING_MS > RING_MS - 1100
    });
    here(v).then(|| match () {
        _ if due => (9., 60.),
        _ if range < 5. => (0., 0.),
        _ => (stand(v, range) - 0.4, 15.),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bots::quest_tests::fixture, condition::INVULNERABLE};

    #[test]
    fn rests_while_weak_or_out_of_cloaks_and_waits_for_oryx_within_his_sight() {
        let (content, mut v) = fixture();
        v.map.template = Some("wine-cellar".into());
        v.objects[0].kind = ORYX2;
        v.objects[0].position = v.position;
        v.objects[0].condition_mask = Some(0);
        assert!(!pointless(&v, &content, None));
        v.character.conditions = bit(WEAK);
        assert!(pointless(&v, &content, None));
        v.character.conditions = 0;
        // Ghostly Concealment costs 85 mana.
        (v.character.items[1], v.character.mp) = (0xb27, 84);
        assert!(pointless(&v, &content, None));
        v.character.mp = 85;
        assert!(!pointless(&v, &content, None));
        v.objects[0].condition_mask = Some(bit(INVULNERABLE));
        assert!(pointless(&v, &content, None));
        v.objects[0].position.x += 19.5;
        assert!(!pointless(&v, &content, None));
        assert!(looming(&v, 8.5) && !looming(&v, 7.));
    }
}
