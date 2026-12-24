use super::{PlayerView, Pos, TilePoint, center, tile};
use crate::navigation::{Scratch, Tiles, Walkable};
use anyhow::{Context, Result};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, VecDeque},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
const MAX_EXPLORE_STEPS: usize = 23;

struct LocalReach {
    start: TilePoint,
    tiles: Arc<BTreeSet<TilePoint>>,
}
#[derive(Default)]
pub(super) struct Grid {
    pub(super) walkable: Walkable,
    pub(super) known: Arc<Tiles>,
    pub(super) dimensions: (i32, i32),
    pub(super) full_occupy: BTreeSet<TilePoint>,
    reached: Mutex<Option<(TilePoint, Arc<BTreeSet<TilePoint>>)>>,
    local_reached: Mutex<Option<LocalReach>>,
    frontiers: Mutex<BTreeMap<TilePoint, bool>>,
    frontier_candidates: OnceLock<BTreeSet<TilePoint>>,
    candidates: AtomicU64,
    pub(super) performance: Arc<Mutex<crate::performance::Window>>,
    searches: AtomicU64,
    cache_hits: AtomicU64,
    reachable_nodes: AtomicU64,
    route_nodes: AtomicU64,
}
impl Clone for Grid {
    fn clone(&self) -> Self {
        // Obstacle edits keep terrain geometry, but invalidate component caches.
        Self {
            walkable: self.walkable.clone(),
            known: self.known.clone(),
            dimensions: self.dimensions,
            full_occupy: self.full_occupy.clone(),
            frontiers: Mutex::new(
                self.frontiers
                    .lock()
                    .expect("frontier cache poisoned")
                    .clone(),
            ),
            frontier_candidates: self.frontier_candidates.clone(),
            performance: self.performance.clone(),
            ..Self::default()
        }
    }
}
impl Grid {
    pub(super) fn terrain(v: &PlayerView) -> Self {
        assert_eq!(
            v.tiles.dimensions(),
            (v.map.width, v.map.height),
            "navigation view dimensions mismatch"
        );
        Self {
            walkable: Walkable::new(v.tiles.clone()),
            known: v.tiles.clone(),
            dimensions: v.tiles.dimensions(),
            ..Self::default()
        }
    }
    pub(super) fn invalidate(&mut self) {
        *self.reached.get_mut().expect("navigation cache poisoned") = None;
        *self
            .local_reached
            .get_mut()
            .expect("local navigation cache poisoned") = None;
        self.searches.store(0, Ordering::Relaxed);
        self.cache_hits.store(0, Ordering::Relaxed);
        self.reachable_nodes.store(0, Ordering::Relaxed);
        self.route_nodes.store(0, Ordering::Relaxed);
        self.candidates.store(0, Ordering::Relaxed);
    }
    pub(super) fn towards(&self, from: Pos, target: Pos) -> Option<Pos> {
        self.towards_kept(from, target, &mut None)
    }
    /// Toward an unseen target, the known edge nearest it; a chosen edge is kept until reached or gone.
    pub(super) fn towards_kept(
        &self,
        from: Pos,
        target: Pos,
        kept: &mut Option<(TilePoint, TilePoint)>,
    ) -> Option<Pos> {
        if self.walkable.contains(&tile(target)) {
            return self.next(from, target);
        }
        let reachable = self.reachable(from);
        let measuring = crate::performance::Measure::start();
        let usable = |p: &TilePoint| {
            self.frontier_tiles().contains(p)
                && reachable.contains(p)
                && center(*p).distance(from) > 3.
        };
        let best = self
            .frontier_tiles()
            .intersection(&reachable)
            .inspect(|_| {
                self.candidates.fetch_add(1, Ordering::Relaxed);
            })
            .min_by(|a, b| {
                center(**a)
                    .distance(target)
                    .total_cmp(&center(**b).distance(target))
            })
            .copied()
            // Standing at the known edge nearest the target, with nothing revealed beyond, it is out of reach.
            .filter(usable);
        let closer = |e: &TilePoint| center(*e).distance(target);
        // Live: near-equal edges swapped as tiles were revealed, so trips flipped between two waypoints for minutes.
        // Live: a kept edge outlived far better ones and Godlands trips walked away from the Godlands for minutes.
        let edge = kept
            .filter(|(t, e)| {
                *t == tile(target) && usable(e) && best.is_none_or(|b| closer(&b) + 8. > closer(e))
            })
            .map(|(_, e)| e)
            .or(best);
        self.performance
            .lock()
            .expect("bot timings poisoned")
            .work("frontier_selection", measuring);
        *kept = edge.map(|e| (tile(target), e));
        self.next(from, center(edge?))
    }
    pub(super) fn reachable(&self, from: Pos) -> Arc<BTreeSet<TilePoint>> {
        let start = tile(from);
        let mut cache = self.reached.lock().expect("navigation cache poisoned");
        if let Some((origin, reached)) = &*cache
            && (*origin == start
                || (self.walkable.contains(origin)
                    && self.walkable.contains(&start)
                    && reached.contains(&start)))
        {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            return reached.clone();
        }
        let measuring = crate::performance::Measure::start();
        let mut queue = VecDeque::from([start]);
        let mut visited = Scratch::new(self.dimensions);
        visited.insert(start);
        let mut reached = vec![start];
        while let Some((x, y)) = queue.pop_front() {
            for next in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                if self.walkable.contains(&next) && visited.insert(next) {
                    reached.push(next);
                    queue.push_back(next);
                }
            }
        }
        let reached: Arc<BTreeSet<TilePoint>> = Arc::new(reached.into_iter().collect());
        *cache = Some((start, reached.clone()));
        drop(cache);
        self.performance
            .lock()
            .expect("bot timings poisoned")
            .work("reachability", measuring);
        self.searches.fetch_add(1, Ordering::Relaxed);
        self.reachable_nodes
            .fetch_add(reached.len() as u64, Ordering::Relaxed);
        reached
    }
    pub(super) fn exploration_waypoint(&self, from: Pos, target: TilePoint) -> Result<TilePoint> {
        let start = tile(from);
        self.path(start, target)
            .and_then(|path| path.into_iter().rev().take(MAX_EXPLORE_STEPS).next_back())
            .with_context(|| format!("no exploration step from {start:?} to {target:?}"))
    }
    pub(super) fn exploration_tiles(&self, from: Pos) -> Arc<BTreeSet<TilePoint>> {
        let start = tile(from);
        let mut cache = self
            .local_reached
            .lock()
            .expect("local navigation cache poisoned");
        if let Some(old) = &*cache
            && old.start == start
        {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            self.candidates
                .fetch_add(old.tiles.len() as u64, Ordering::Relaxed);
            return old.tiles.clone();
        }
        let measuring = crate::performance::Measure::start();
        let mut visited = Scratch::new(self.dimensions);
        visited.insert(start);
        let mut queue = VecDeque::from([(start, 0)]);
        while let Some(((x, y), steps)) = queue.pop_front() {
            // A tile across a barrier may be close on the map but take a long detour to visit.
            if steps == MAX_EXPLORE_STEPS {
                continue;
            }
            for next in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                if self.walkable.contains(&next) && visited.insert(next) {
                    queue.push_back((next, steps + 1));
                }
            }
        }
        let nodes = visited.len() as u64;
        let tiles: Arc<BTreeSet<_>> = Arc::new(visited.points().collect());
        *cache = Some(LocalReach {
            start,
            tiles: tiles.clone(),
        });
        drop(cache);
        self.searches.fetch_add(1, Ordering::Relaxed);
        self.reachable_nodes.fetch_add(nodes, Ordering::Relaxed);
        self.candidates.fetch_add(nodes, Ordering::Relaxed);
        let mut performance = self.performance.lock().expect("bot timings poisoned");
        performance.count("local_reachability_nodes", nodes);
        performance.work("local_reachability", measuring);
        tiles
    }
    pub(super) fn frontier(&self, (x, y): TilePoint, width: i32, height: i32) -> bool {
        assert_eq!(
            (width, height),
            self.dimensions,
            "frontier dimensions changed"
        );
        assert!(
            x >= 0 && y >= 0 && i32::from(x) < width && i32::from(y) < height,
            "frontier outside map"
        );
        *self
            .frontiers
            .lock()
            .expect("frontier cache poisoned")
            .entry((x, y))
            .or_insert_with(|| {
                [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
                    .iter()
                    .any(|n| {
                        n.0 >= 0
                            && n.1 >= 0
                            && i32::from(n.0) < width
                            && i32::from(n.1) < height
                            && !self.known.contains(n)
                    })
            })
    }
    fn frontier_tiles(&self) -> &BTreeSet<TilePoint> {
        self.frontier_candidates.get_or_init(|| {
            let measuring = crate::performance::Measure::start();
            let candidates = self
                .known
                .points()
                .filter(|&(x, y)| {
                    [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
                        .iter()
                        .any(|n| {
                            n.0 >= 0
                                && n.1 >= 0
                                && i32::from(n.0) < self.dimensions.0
                                && i32::from(n.1) < self.dimensions.1
                                && !self.known.contains(n)
                        })
                })
                .collect();
            self.performance
                .lock()
                .expect("bot timings poisoned")
                .work("frontier_build", measuring);
            candidates
        })
    }
    fn clear(&self, position: Pos) -> bool {
        let (x, y) = tile(position);
        let side = |n: f32| {
            if n.fract() < 0.5 {
                -1
            } else if n.fract() > 0.5 {
                1
            } else {
                0
            }
        };
        let (dx, dy) = (side(position.x), side(position.y));
        // FullOccupy reaches the neighboring half-cell: selected 123.5.1 Player._M_S_/_g7, https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Rotmg123.5.1/src/com/company/assembleegameclient/objects/Player.as#L427-L503
        self.walkable.contains(&(x, y))
            && [(x + dx, y), (x, y + dy), (x + dx, y + dy)]
                .into_iter()
                .filter(|p| *p != (x, y))
                .all(|p| {
                    !self.full_occupy.contains(&p) && self.known.ground(p).is_some_and(|g| g != 255)
                })
    }
    pub(super) fn segment(&self, from: Pos, to: Pos) -> bool {
        let steps = (from.distance(to) * 4.).ceil().max(1.) as i32;
        // Like the 2012 client's Player._A_y, a position is only re-checked after crossing a half-cell edge.
        let half = |p: Pos| ((p.x * 2.).floor() as i32, (p.y * 2.).floor() as i32);
        self.walkable.contains(&tile(to))
            && (0..=steps).all(|i| {
                let f = i as f32 / steps as f32;
                let point = Pos {
                    x: from.x + (to.x - from.x) * f,
                    y: from.y + (to.y - from.y) * f,
                };
                half(point) == half(from) || self.clear(point)
            })
    }
    pub(super) fn metrics(&self) -> serde_json::Value {
        let reached = self.reached.lock().expect("navigation cache poisoned");
        serde_json::json!({"known_tiles":self.known.len(),"walkable_tiles":self.walkable.len(),
            "reachable_tiles":reached.as_ref().map_or(0, |(_,r)|r.len()),"local_reachable_tiles":self.local_reached.lock().expect("local navigation cache poisoned").as_ref().map_or(0,|r|r.tiles.len()),
            "frontier_entries":self.frontiers.lock().expect("frontier cache poisoned").len(),"frontier_candidates":self.frontier_candidates.get().map_or(0,BTreeSet::len),"candidate_tiles_inspected":self.candidates.load(Ordering::Relaxed),
            "searches":self.searches.load(Ordering::Relaxed),"cache_hits":self.cache_hits.load(Ordering::Relaxed),
            "reachable_nodes_visited":self.reachable_nodes.load(Ordering::Relaxed),"route_nodes_visited":self.route_nodes.load(Ordering::Relaxed)})
    }
    /// Shortest walkable tile path, finish first, excluding the start.
    pub(super) fn path(&self, start: TilePoint, finish: TilePoint) -> Option<Vec<TilePoint>> {
        if !self.walkable.contains(&finish) {
            return None;
        }
        // A sealed destination can be ruled out without flooding all reachable terrain from the player.
        let measuring = crate::performance::Measure::start();
        let mut queue = VecDeque::from([finish]);
        let mut parent = HashMap::from([(finish, finish)]);
        let mut visited = 0;
        while let Some((x, y)) = queue.pop_front() {
            visited += 1;
            if (x, y) == start {
                break;
            }
            for next in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if (next == start || self.walkable.contains(&next)) && !parent.contains_key(&next) {
                    parent.insert(next, (x, y));
                    queue.push_back(next);
                }
            }
        }
        self.route_nodes.fetch_add(visited, Ordering::Relaxed);
        {
            let mut p = self.performance.lock().expect("bot timings poisoned");
            p.count("route_nodes", visited);
            p.work("routing", measuring);
        }
        let mut path = vec![];
        let mut next = start;
        while next != finish {
            next = *parent.get(&next)?;
            path.push(next);
        }
        path.reverse();
        Some(path)
    }
    /// Cheapest 4-connected route from the start (excluded) to the finish, and its first breakable tile:
    /// walkable 1, unknown 2, remembered breakable cover 4, anything else impassable, the finish included.
    pub(super) fn cover_path(
        &self,
        start: TilePoint,
        finish: TilePoint,
        cover: &BTreeSet<TilePoint>,
    ) -> Option<(Vec<TilePoint>, Option<TilePoint>)> {
        let mut best = HashMap::from([(start, 0)]);
        let mut parent = HashMap::new();
        let mut queue = BinaryHeap::from([Reverse((0, start))]);
        while let Some(Reverse((cost, at))) = queue.pop() {
            if at == finish {
                break;
            }
            if best.get(&at).is_some_and(|b| *b < cost) {
                continue;
            }
            let (x, y) = at;
            for next in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                let inside = next.0 >= 0
                    && next.1 >= 0
                    && i32::from(next.0) < self.dimensions.0
                    && i32::from(next.1) < self.dimensions.1;
                let step = if cover.contains(&next) {
                    4
                } else if self.walkable.contains(&next) {
                    1
                } else if inside && !self.known.contains(&next) {
                    2
                } else {
                    continue;
                };
                if best.get(&next).is_none_or(|b| cost + step < *b) {
                    best.insert(next, cost + step);
                    parent.insert(next, at);
                    queue.push(Reverse((cost + step, next)));
                }
            }
        }
        let mut path = vec![];
        let mut next = finish;
        while next != start {
            path.push(next);
            next = *parent.get(&next)?;
        }
        path.reverse();
        let wall = path.iter().find(|p| cover.contains(p)).copied();
        Some((path, wall))
    }
    pub(super) fn next(&self, from: Pos, to: Pos) -> Option<Pos> {
        let start = tile(from);
        let finish = tile(to);
        if !self.walkable.contains(&finish) {
            return None;
        }
        // A distant sampling grid can miss the nearby waypoint's blocked cell.
        let fraction = 4. / from.distance(to).max(4.);
        let waypoint = Pos {
            x: from.x + (to.x - from.x) * fraction,
            y: from.y + (to.y - from.y) * fraction,
        };
        if self.segment(from, to) && self.segment(from, waypoint) {
            return Some(waypoint);
        }
        if start == finish {
            return None;
        }
        self.path_step(from, *self.path(start, finish)?.last()?)
    }
    pub(super) fn path_step(&self, from: Pos, next: TilePoint) -> Option<Pos> {
        let start = tile(from);
        let target = center(next);
        if self.segment(from, target) {
            return Some(target);
        }
        // Live: held keys snap to eight directions, so a small correction across the route was lost while moving
        // along it; between trees bots flipped between two tile centers. Line up across the route first.
        let middle = center(start);
        let across = if next.0 != start.0 {
            Pos {
                x: from.x,
                y: middle.y,
            }
        } else {
            Pos {
                x: middle.x,
                y: from.y,
            }
        };
        [across, middle]
            .into_iter()
            .find(|p| p.distance(from) > 0.01 && self.segment(from, *p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A direct corridor along y=5 with a detour of about 39 tiles around the south side; every other tile is wall.
    // The walls of `blocked` are removed from the corridor, and `unknown` is left out of the known tiles.
    fn corridor(unknown: Option<TilePoint>, blocked: &BTreeSet<TilePoint>) -> Grid {
        let geometry = crate::navigation::Geometry::new(
            (12, 24),
            vec![1; 12 * 24],
            &BTreeMap::from([(1, 1.)]),
        );
        let open: BTreeSet<TilePoint> = (1..=10)
            .map(|x| (x, 5))
            .chain((5..=20).map(|y| (3, y)))
            .chain((3..=7).map(|x| (x, 20)))
            .chain((5..=20).map(|y| (7, y)))
            .collect();
        let everything: Vec<TilePoint> =
            (0..12).flat_map(|x| (0..24).map(move |y| (x, y))).collect();
        let tiles = Arc::new(Tiles::new(
            geometry,
            everything.iter().copied().filter(|p| Some(*p) != unknown),
        ));
        let mut walkable = Walkable::new(tiles.clone());
        for point in &everything {
            if !open.contains(point) || blocked.contains(point) {
                walkable.remove(point);
            }
        }
        Grid {
            walkable,
            known: tiles,
            dimensions: (12, 24),
            ..Grid::default()
        }
    }

    #[test]
    fn cover_path_goes_through_cheap_cover_and_reports_the_first_wall() {
        let cover = BTreeSet::from([(4, 5), (5, 5), (6, 5)]);
        let (path, wall) = corridor(None, &cover)
            .cover_path((1, 5), (10, 5), &cover)
            .unwrap();
        assert_eq!(path.len(), 9);
        assert_eq!(wall, Some((4, 5)));
    }

    #[test]
    fn cover_path_takes_the_detour_when_the_cover_is_indestructible() {
        let cover = BTreeSet::from([(4, 5), (5, 5), (6, 5)]);
        let (path, wall) = corridor(None, &cover)
            .cover_path((1, 5), (10, 5), &BTreeSet::new())
            .unwrap();
        assert!(path.len() > 30, "{path:?}");
        assert_eq!(wall, None);
        assert!(!path.iter().any(|p| cover.contains(p)));
    }

    #[test]
    fn cover_path_crosses_unknown_tiles() {
        let (path, wall) = corridor(Some((5, 5)), &BTreeSet::new())
            .cover_path((1, 5), (10, 5), &BTreeSet::new())
            .unwrap();
        assert_eq!(path.len(), 9);
        assert!(path.contains(&(5, 5)));
        assert_eq!(wall, None);
    }
}
