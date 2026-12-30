use super::{
    Grid,
    dodge::{self, Aim},
    progression,
};
use crate::{
    dungeon::manor::*,
    world::{
        Pos,
        view::{PlayerView, VisibleObject},
    },
};

/// Bats that lost their swarm never go away by themselves and chase whoever is near.
pub(super) fn stray(kind: u16, enemies: &[&VisibleObject]) -> bool {
    let swarm = match kind {
        ESCORT => SWARM,
        CHASER => DECOY,
        _ => return false,
    };
    enemies.iter().all(|e| e.kind != swarm)
}
/// Enemies better left alone: the other bats are replaced at once, and Ruthven stays open longer while a coffin stands.
pub(super) fn spared(kind: u16, enemies: &[&VisibleObject]) -> bool {
    matches!(kind, BAT | CREATURE | SWARM | ESCORT | DECOY | CHASER) && !stray(kind, enemies)
}
/// Enemies stand still while everybody is over 20 tiles away, so waiting farther off waits forever.
const AWAKE: f32 = 19.5;
/// The rhythm of the boss fight.
#[derive(Default)]
pub(super) struct Shield {
    closed_since: Option<u64>,
    /// Where he was first seen.
    home: Option<Pos>,
    /// The corner being run to.
    corner: Option<Pos>,
}
impl Shield {
    pub(super) fn home(&self) -> Option<Pos> {
        self.home
    }
    pub(super) fn observe(&mut self, boss: &VisibleObject, now: u64) {
        self.home.get_or_insert(boss.position);
        self.closed_since =
            (!progression::vulnerable(boss)).then(|| self.closed_since.unwrap_or(now));
    }
    /// Whether to stay out of reach. His bats vanish a second before he opens up again, which is the time to close in.
    pub(super) fn holding(
        &self,
        v: &PlayerView,
        boss: &VisibleObject,
        enemies: &[&VisibleObject],
    ) -> bool {
        boss.kind == BOSS
            && v.position.distance(boss.position) < AWAKE
            && self.closed_since.is_some_and(|since| {
                v.time_ms < since + 10_000
                    || enemies
                        .iter()
                        .any(|e| matches!(e.kind, BAT | SWARM | DECOY))
            })
    }
    /// Where to spend Ruthven's bat phases: far enough off that he leaves the player alone, or running round his room.
    pub(super) fn wait(&mut self, v: &PlayerView, grid: &Grid, enemies: &[&VisibleObject]) -> Aim {
        let (Some(home), Some(boss)) = (self.home, enemies.iter().find(|e| e.kind == BOSS)) else {
            return Aim::Away;
        };
        // He leaves by the south door only after a player, and flying straight home he catches on the wall beside it.
        let inside = |p: Pos| p.y < home.y + 15.;
        let spot = |x: f32, y: f32| Pos {
            x: home.x + x,
            y: home.y + y,
        };
        let post = if !inside(boss.position) && (boss.position.x - home.x).abs() > 2.5 {
            // Drawn to the middle of the hall, he can follow back in through the door.
            Some(spot(0.5, 20.))
        } else {
            // His coffins always land here and fire nine tiles; as bats he splits up here and charges whoever is within twelve.
            let coffins = [spot(8.5, 0.), spot(-8.5, 0.), spot(0., 8.5), spot(0., -8.5)];
            let parts = [spot(-4., 0.), spot(4., 0.), spot(0., -4.)];
            let clear = |at: Pos| {
                inside(at)
                    && coffins.iter().all(|c| at.distance(*c) >= 9.2)
                    && parts.iter().all(|p| at.distance(*p) >= 12.5)
                    && enemies.iter().all(|e| match e.kind {
                        BOSS => (12.5..AWAKE).contains(&at.distance(e.position)),
                        SWARM | DECOY => at.distance(e.position) >= 12.5,
                        BAT | ESCORT | CHASER => at.distance(e.position) >= 4.,
                        _ => true,
                    })
            };
            if let Some(step) = dodge::refuge(v, grid, enemies, 5., clear) {
                self.corner = None;
                return Aim::Near(step, 0.);
            }
            // Thirty bats at once kill in half a second, so never turn back into them.
            let lead = |p: &Pos| {
                enemies
                    .iter()
                    .filter(|e| matches!(e.kind, BOSS | SWARM | DECOY))
                    .map(|e| e.position.distance(*p))
                    .fold(f32::MAX, f32::min)
                    - v.position.distance(*p)
            };
            let far = |p: &Pos| v.position.distance(*p) > 3.;
            self.corner = self.corner.filter(far).or_else(|| {
                [(-12., -7.), (12., -7.), (12., 7.), (-12., 7.)]
                    .map(|(x, y)| spot(x, y))
                    .into_iter()
                    .filter(far)
                    .max_by(|a, b| lead(a).total_cmp(&lead(b)))
            });
            self.corner
        };
        match post.and_then(|p| grid.next(v.position, p)) {
            Some(step) => Aim::Near(step, 0.),
            None => Aim::Away,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bots::quest_tests::fixture, condition::*};

    #[test]
    fn waits_out_ruthvens_bats_in_a_far_corner_then_closes_in() {
        let (_, mut v) = fixture();
        let home = Pos { x: 60.5, y: 60.5 };
        v.position = Pos { x: 64.5, y: 58.5 };
        v.objects[0].kind = BOSS;
        v.objects[0].position = home;
        v.objects[0].condition_mask = Some(bit(INVULNERABLE));
        let mut shield = Shield::default();
        shield.observe(&v.objects[0], v.time_ms);
        for _ in 0..30 {
            let enemies: Vec<_> = v.objects.iter().collect();
            assert!(shield.holding(&v, enemies[0], &enemies));
            let Aim::Near(step, _) = shield.wait(&v, &Grid::terrain(&v), &enemies) else {
                panic!("no place to wait");
            };
            v.position = step;
        }
        assert!(v.position.distance(home) > 12.5 && v.position.y < home.y + 15.);
        v.time_ms += 11_000;
        let mut bat = fixture().1.objects.remove(0);
        bat.kind = BAT;
        v.objects.push(bat);
        let enemies: Vec<_> = v.objects.iter().collect();
        assert!(shield.holding(&v, enemies[0], &enemies));
        assert!(!shield.holding(&v, enemies[0], &enemies[..1]));
    }

    #[test]
    fn only_bats_without_a_swarm_are_worth_killing() {
        let (_, mut v) = fixture();
        v.objects[0].kind = SWARM;
        let enemies: Vec<_> = v.objects.iter().collect();
        assert!(spared(ESCORT, &enemies) && !spared(ESCORT, &[]));
        assert!(spared(BAT, &[]) && spared(CREATURE, &[]) && !spared(BOSS, &[]));
    }
}
