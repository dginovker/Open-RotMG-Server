//! Tomb of the Ancients: three bosses share one hall, sleep until hurt, and command each other once awake.
use super::*;
use crate::dungeon::tomb::{BES, NUT};

const MUMMY: u16 = 0xd1a;
pub(super) const SCARAB: u16 = 0xd1b;
const ARTIFACTS: std::ops::RangeInclusive<u16> = 0xd1c..=0xd24;
/// Jackal Warriors, Veterans and Assassins.
const PACK: std::ops::RangeInclusive<u16> = 0xd16..=0xd18;

pub(super) fn here(v: &PlayerView) -> bool {
    v.map.template.as_deref() == Some("tomb-of-the-ancients")
}
pub(super) fn boss(kind: u16) -> bool {
    (NUT..=BES).contains(&kind)
}
fn left(o: &VisibleObject) -> f32 {
    o.hp as f32 / o.max_hp as f32
}
/// The boss to fight: Nut heals the others; then one already deep in its fight; then Bes, as Geb only guards him while Bes would fire all round.
pub(super) fn foe(v: &PlayerView) -> Option<&VisibleObject> {
    v.objects
        .iter()
        .filter(|o| boss(o.kind) && o.hp > 0)
        .min_by(|a, b| {
            let rank = |o: &VisibleObject| match o.kind {
                NUT => -1.,
                _ if left(o) < 0.72 => left(o),
                BES => 1.,
                _ => 2.,
            };
            rank(a).total_cmp(&rank(b))
        })
}
/// Another boss, best left alone: until it has lost a quarter of its health it hardly fights or goes back to sleep.
/// So is a Jackal Lord while his pack lives: wounded, he promotes all of it at once to Assassins that fire together.
pub(super) fn spared(v: &PlayerView, o: &VisibleObject) -> bool {
    boss(o.kind) && left(o) > 0.72 && foe(v).is_some_and(|foe| foe.id != o.id)
        || lord(o)
            && v.objects
                .iter()
                .any(|p| PACK.contains(&p.kind) && p.position.distance(o.position) < 12.)
}
fn lord(o: &VisibleObject) -> bool {
    o.kind == 0xd19
}
/// Rooms with a Lord or a Bloated Mummy, which throws Scarabs until it dies, are worth a long way round.
pub(super) fn rough(o: &VisibleObject) -> bool {
    lord(o) || o.kind == MUMMY
}
/// Goes before anything else: Scarabs, which run up to paralyze, a Lord's pack, and what clings to the player in a boss fight.
pub(super) fn urgent(v: &PlayerView, fighting: bool, o: &VisibleObject, range: f32) -> bool {
    let distance = o.position.distance(v.position);
    match o.kind {
        SCARAB => distance < range,
        kind if kind == MUMMY || PACK.contains(&kind) => distance < range + 1.,
        // An Artifact circling a boss is replaced as fast as it is shot; what a dead one leaves behind blocks doors.
        kind => {
            (fighting || ARTIFACTS.contains(&kind))
                && !boss(kind)
                && distance < range.min(4.)
                && !v
                    .objects
                    .iter()
                    .any(|b| boss(b.kind) && b.position.distance(o.position) < 3.5)
        }
    }
}
/// Bosses, even asleep, and Lords fire rings that kill whoever walks over them.
pub(super) fn looming(v: &PlayerView) -> bool {
    foe(v).is_some()
        || v.objects
            .iter()
            .any(|o| lord(o) && o.position.distance(v.position) < 5.)
}
pub(super) fn sleeps(v: &PlayerView, o: &VisibleObject) -> bool {
    boss(o.kind) && spared(v, o) && left(o) >= 0.98
}
/// Below a sixteenth of its health a boss goes wild: Nut and Geb run at the player, faster than anyone can walk away for long.
pub(super) fn wild(v: &PlayerView) -> bool {
    foe(v).is_some_and(|foe| left(foe) < 0.06)
}
/// Weapon range to fight at. Wild Nut and Geb only run at players within ten tiles, and wands reach just past that.
pub(super) fn reach(v: &PlayerView, range: f32, idle: bool) -> f32 {
    match () {
        // Close by, a pillar hides less.
        _ if wild(v) && idle => range.min(5.),
        _ if wild(v) && range > 10. => 10.25 / 0.8,
        _ => range,
    }
}
/// How far to keep from bosses, and how much each tile closer matters.
pub(super) fn berth(v: &PlayerView, range: f32, rush: bool) -> Option<(f32, f32)> {
    let scarabs =
        || (v.objects.iter()).any(|o| o.kind == SCARAB && o.position.distance(v.position) < 10.);
    here(v).then(|| match () {
        _ if rush => (0., 0.),
        _ if wild(v) => (reach(v, range, false) * 0.8, 40.),
        // Whoever a Scarab paralyzes near its master dies there, so the Scarabs are led away and shot first.
        _ if scarabs() => (12., 40.),
        _ => (range * 0.75, 15.),
    })
}
/// Wild Bes stuns more than he hurts, and the others get stuck behind corners, where nothing is gained by waiting.
pub(super) fn worth_a_rush(v: &PlayerView, idle: bool) -> bool {
    foe(v).is_some_and(|foe| wild(v) && (foe.kind == BES || idle))
}
/// Just before a boss goes wild: the time to rest, so it can be done in one go.
pub(super) fn on_the_brink(v: &PlayerView) -> bool {
    foe(v).is_some_and(|foe| (0.06..0.1).contains(&left(foe)))
}
