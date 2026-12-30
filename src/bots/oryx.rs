//! Oryx's Castle, where two sleeping statues guard the way on, and the Chamber, where he opens up only now and then.
use super::*;
use crate::endgame::{CASTLE, GUARDIANS, ORYX};

pub(super) const COMMANDER: u16 = 0xd7f;
pub(super) const BRUTE: u16 = 0xd82;
pub(super) const KNIGHT: u16 = 0xd83;
const BOMB: u16 = 0xd86;
const FLOOR: u16 = 0xd87;
/// A Brute more than five tiles from its prey dashes up to it, in tiles a second.
pub(super) const DASH: f32 = 11.25;
/// Nearly dead, it runs its prey down almost as fast.
pub(super) fn pace(e: &VisibleObject) -> f32 {
    if dying(e) { 8.25 } else { 5. }
}
fn dying(e: &VisibleObject) -> bool {
    e.hp * 20 < e.max_hp * 7
}

pub(super) fn castle(v: &PlayerView) -> bool {
    v.map.template.as_deref() == Some(CASTLE)
}
pub(super) fn chamber(v: &PlayerView) -> bool {
    v.map.template.as_deref() == Some("oryx-chamber")
}
pub(super) fn foe(v: &PlayerView) -> Option<&VisibleObject> {
    (v.objects.iter()).find(|o| chamber(v) && o.kind == ORYX && o.hp > 0)
}
/// How near to go to where the objective stands. The statues wake for whoever comes within four tiles.
pub(super) fn approach(v: &PlayerView) -> f32 {
    let asleep = |o: &VisibleObject| {
        GUARDIANS.contains(&o.kind) && o.hp >= o.max_hp && !progression::vulnerable(o)
    };
    if v.objects.iter().any(asleep) {
        3.5
    } else {
        8.
    }
}
fn near(v: &PlayerView, o: &VisibleObject, reach: f32) -> bool {
    o.position.distance(v.position) < reach
}
/// Whoever has to stand next to a Brute first waits until he can stun it, or hit harder.
pub(super) fn winded(v: &PlayerView, content: &Content, enemies: &[&VisibleObject]) -> bool {
    let Ok(ability) = u16::try_from(v.character.items[1]) else {
        return false;
    };
    unaided(v)
        && alone(v, enemies)
        && combat::range(
            v,
            &content.objects[&(v.character.items[0] as u16)].projectiles[&0],
        ) < 5.
        && v.character.mp
            < content.objects[&ability]
                .mana_cost
                .min(v.character.stats[1])
}
/// In the Castle with nobody else in sight. A crew wins by shooting whatever comes, so what only pays alone waits for this.
pub(super) fn unaided(v: &PlayerView) -> bool {
    castle(v) && !company(v, f32::MAX)
}
fn company(v: &PlayerView, reach: f32) -> bool {
    (v.objects.iter()).any(|o| o.account.is_some() && o.id != v.session.player && near(v, o, reach))
}
fn alone(v: &PlayerView, enemies: &[&VisibleObject]) -> bool {
    let guardian = |e: &&VisibleObject| GUARDIANS.contains(&e.kind) && near(v, e, 20.);
    castle(v) && !company(v, 10.) && !enemies.iter().any(guardian)
}
/// Alone with a Brute about to get hold of him, and whether it is on its way, in sight or not.
pub(super) fn hunted(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemies: &[&VisibleObject],
    drift: &BTreeMap<i32, Pos>,
    retreating: bool,
) -> (bool, bool) {
    if !alone(v, enemies) {
        return (false, false);
    }
    let weapon = &content.objects[&(v.character.items[0] as u16)];
    // Falling back before a wounded Brute is in range leads nowhere: it only follows whoever comes near.
    let grip = if retreating {
        10.
    } else {
        combat::range(v, &weapon.projectiles[&0]).clamp(5.5, 8.5) - 0.5
    };
    let brutes = || (enemies.iter()).filter(|e| rushing(v, content, e) && near(v, e, grip));
    let comes = unaided(v)
        && brutes().any(|e| {
            let (x, y) = (v.position.x - e.position.x, v.position.y - e.position.y);
            (drift.get(&e.id)).is_some_and(|to| to.x * x + to.y * y > 2. * x.hypot(y))
        });
    (
        comes || brutes().any(|e| shot_clear(v, grid, e.position, false)),
        comes,
    )
}
/// Alone against a crowd, a player falls back the way he came and shoots what follows.
pub(super) fn swamped(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    enemies: &[&VisibleObject],
    retreating: bool,
) -> bool {
    if !alone(v, enemies) {
        return false;
    }
    let share = if retreating { 0.08 } else { 0.2 };
    let crowd: Vec<_> = (enemies.iter().copied())
        .filter(|e| !matches!(e.kind, BOMB | FLOOR) && near(v, e, 10.))
        .filter(|e| shot_clear(v, grid, e.position, false))
        .collect();
    dodge::exposure(&dodge::foes(v, content, &crowd), v.position)
        > v.character.stats[0] as f32 * share
}
/// A Brute sleeps until it is hit or somebody comes within six tiles.
fn asleep(e: &VisibleObject) -> bool {
    use crate::condition::{ARMORED, bit};
    e.kind == BRUTE && e.hp >= e.max_hp && e.condition_mask.is_none_or(|m| m & bit(ARMORED) == 0)
}
/// The Brutes to let sleep while something else has come to fight.
pub(super) fn sleepers<'a>(
    v: &PlayerView,
    enemies: &[&'a VisibleObject],
) -> Vec<&'a VisibleObject> {
    let brutes = enemies.iter().copied().filter(|e| asleep(e));
    brutes
        .filter(|brute| {
            enemies.iter().any(|e| {
                !matches!(e.kind, BOMB | FLOOR | BRUTE)
                    && progression::vulnerable(e)
                    && near(v, e, e.position.distance(brute.position).min(10.))
            }) && unaided(v)
        })
        .collect()
}
/// A Brute runs its prey down while armored, and for good once it is nearly dead; in between a sword can cut it down.
/// Longer weapons gain nothing by letting it come near.
pub(super) fn rushing(v: &PlayerView, content: &Content, e: &VisibleObject) -> bool {
    use crate::condition::{ARMORED, STUNNED, bit};
    let has = |c| e.condition_mask.is_some_and(|m| m & bit(c) != 0);
    let weapon = &content.objects[&(v.character.items[0] as u16)];
    e.kind == BRUTE
        && !has(STUNNED)
        && (combat::range(v, &weapon.projectiles[&0]) > 5. && e.hp < e.max_hp
            || has(ARMORED)
            || dying(e))
}
/// Worth everything a player has got.
pub(super) fn spearhead(e: &VisibleObject) -> bool {
    matches!(e.kind, BRUTE | COMMANDER) || GUARDIANS.contains(&e.kind)
}
/// Which of a crowd to shoot: a Brute kills whoever it catches, a commander replaces its insects as fast as they are shot,
/// and of the rest each one that falls is that much less fire. Alone, a Brute asleep is best left so, and Knights slow down
/// whoever a Brute then kills.
pub(super) fn nuisance(v: &PlayerView, e: &VisibleObject) -> f32 {
    let weight = if asleep(e) && unaided(v) {
        100.
    } else if spearhead(e) || e.kind == KNIGHT && unaided(v) {
        10_000.
    } else {
        1000.
    };
    weight / (e.hp + 200) as f32
}
/// Nothing in the Chamber moves or fires while nobody is within twenty tiles.
pub(super) const QUIET: f32 = 21.;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_mana_rest_for_an_empty_ability_slot() {
        let (content, mut v) = quest_tests::fixture();
        v.map.template = Some(CASTLE.into());
        v.character.items[0] = 0xa00;
        v.character.items[1] = -1;
        v.character.mp = 0;
        assert!(!winded(&v, &content, &[]));
    }

    #[test]
    fn a_brute_sleeps_on_while_a_knight_comes_for_whoever_is_alone() {
        let (_, mut v) = quest_tests::fixture();
        v.map.template = Some(CASTLE.into());
        let actor = |id, kind, hp, x| {
            let mut o = quest_tests::fixture().1.objects.remove(0);
            (o.id, o.kind, o.hp, o.max_hp) = (id, kind, hp, hp);
            (o.condition_mask, o.position) = (Some(0), Pos { x, y: 10.5 });
            o
        };
        let (knight, mut brute) = (actor(2, KNIGHT, 2500, 14.5), actor(3, BRUTE, 7000, 19.5));
        let mut friend = actor(4, crate::content::WIZARD, 500, 11.5);
        friend.account = Some(9);
        v.objects.clear();
        assert_eq!(sleepers(&v, &[&knight, &brute])[0].id, 3);
        assert!(sleepers(&v, &[&brute]).is_empty());
        assert!(nuisance(&v, &knight) > nuisance(&v, &brute));
        v.objects.push(friend);
        assert!(sleepers(&v, &[&knight, &brute]).is_empty());
        assert!(nuisance(&v, &knight) < nuisance(&v, &brute));
        v.objects.clear();
        brute.hp -= 1;
        assert!(sleepers(&v, &[&knight, &brute]).is_empty());
    }
}
