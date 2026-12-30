use super::{PlayerView, Pos, TilePoint, center, tile};
use crate::navigation::{Scratch, Tiles, Walkable};
use anyhow::{Context, Result};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, VecDeque},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
const MAX_EXPLORE_STEPS: usize = 23;

struct LocalReach {
    start: TilePoint,
    tiles: Arc<Scratch>,
}
#[derive(Default)]
pub(super) struct Grid {
    pub(super) walkable: Walkable,
    pub(super) known: Arc<Tiles>,
    pub(super) dimensions: (i32, i32),
    pub(super) full_occupy: Scratch,
    reached: Mutex<Option<(TilePoint, Arc<Scratch>)>>,
    local_reached: Mutex<Option<LocalReach>>,
    frontier_candidates: OnceLock<Scratch>,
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
            walkable: Walkable::new(v.tiles.clone(), Scratch::new(v.tiles.dimensions())),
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
        self.edge_towards(from, target, kept)
    }
    pub(super) fn edge_towards(
        &self,
        from: Pos,
        target: Pos,
        kept: &mut Option<(TilePoint, TilePoint)>,
    ) -> Option<Pos> {
        let reachable = self.reachable(from);
        let measuring = crate::performance::Measure::start();
        let usable = |p: &TilePoint| {
            self.frontier_tiles().contains(p)
                && reachable.contains(p)
                && center(*p).distance(from) > 3.
        };
        self.candidates
            .fetch_add(self.frontier_tiles().len() as u64, Ordering::Relaxed);
        let best = self
            .frontier_tiles()
            .points()
            .filter(|p| reachable.contains(p))
            .min_by(|a, b| {
                center(*a)
                    .distance(target)
                    .total_cmp(&center(*b).distance(target))
            })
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
    pub(super) fn reachable(&self, from: Pos) -> Arc<Scratch> {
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
        let reached = Arc::new(self.walkable.reachable(start));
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
    pub(super) fn exploration_tiles(&self, from: Pos) -> Arc<Scratch> {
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
        let tiles = Arc::new(visited);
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
    /// Seen tiles beside unseen ones.
    pub(super) fn frontier_tiles(&self) -> &Scratch {
        self.frontier_candidates.get_or_init(|| {
            let measuring = crate::performance::Measure::start();
            let candidates = self.known.edge();
            self.performance
                .lock()
                .expect("bot timings poisoned")
                .work("frontier_build", measuring);
            candidates
        })
    }
    pub(super) fn clear(&self, position: Pos) -> bool {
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
            "frontier_candidates":self.frontier_candidates.get().map_or(0,Scratch::len),"candidate_tiles_inspected":self.candidates.load(Ordering::Relaxed),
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
        let mut seen = Scratch::new(self.dimensions);
        seen.insert(finish);
        // Each tile with the index of the one it was found from.
        let mut queue = vec![(finish, 0)];
        let mut at = 0;
        while let Some(&((x, y), _)) = queue.get(at).filter(|q| q.0 != start) {
            for next in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if (next == start || self.walkable.contains(&next)) && seen.insert(next) {
                    queue.push((next, at));
                }
            }
            at += 1;
        }
        let visited = at as u64;
        self.route_nodes.fetch_add(visited, Ordering::Relaxed);
        {
            let mut p = self.performance.lock().expect("bot timings poisoned");
            p.count("route_nodes", visited);
            p.work("routing", measuring);
        }
        queue.get(at)?;
        let mut path = vec![];
        while at != 0 {
            at = queue[at].1;
            path.push(queue[at].0);
        }
        path.reverse();
        Some(path)
    }
    /// How many steps it is to `finish` from every tile that leads there.
    pub(super) fn steps_to(&self, finish: TilePoint) -> HashMap<TilePoint, f32> {
        let mut steps = HashMap::from([(finish, 0.)]);
        let mut queue = VecDeque::from([finish]);
        while let Some((x, y)) = queue.pop_front() {
            let next = steps[&(x, y)] + 1.;
            for at in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if self.walkable.contains(&at) && !steps.contains_key(&at) {
                    steps.insert(at, next);
                    queue.push_back(at);
                }
            }
        }
        steps
    }
    /// The next waypoint down the counts of `steps_to`.
    pub(super) fn descend(&self, from: Pos, steps: &HashMap<TilePoint, f32>) -> Option<Pos> {
        let mut path = vec![tile(from)];
        while path.len() < 6 {
            let (x, y) = path[path.len() - 1];
            let next = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                .into_iter()
                .filter(|p| steps.get(p) < steps.get(&(x, y)) && steps.contains_key(p))
                .min_by(|a, b| steps[a].total_cmp(&steps[b]));
            let Some(next) = next else { break };
            path.push(next);
        }
        self.follow(from, &path[1..])
    }
    /// Cheapest walks (start excluded) to every `wanted` tile within `limit`; each step costs 1 plus `extra`.
    pub(super) fn walks_to(
        &self,
        from: Pos,
        limit: u32,
        extra: &HashMap<TilePoint, (u32, u64)>,
        wanted: impl Fn(&TilePoint) -> bool,
    ) -> Vec<(TilePoint, u32, Vec<TilePoint>)> {
        let start = tile(from);
        let mut found = vec![];
        let mut best = HashMap::from([(start, (0, start))]);
        let mut queue = BinaryHeap::from([Reverse((0, start))]);
        while let Some(Reverse((cost, at))) = queue.pop() {
            if best[&at].0 < cost {
                continue;
            }
            if wanted(&at) {
                let mut path = vec![];
                let mut next = at;
                while next != start {
                    path.push(next);
                    next = best[&next].1;
                }
                path.reverse();
                found.push((at, cost, path));
            }
            let (x, y) = at;
            for next in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                let cost = cost + 1 + extra.get(&next).map_or(0, |e| e.0);
                if self.walkable.contains(&next)
                    && cost <= limit
                    && best.get(&next).is_none_or(|(b, _)| cost < *b)
                {
                    best.insert(next, (cost, at));
                    queue.push(Reverse((cost, next)));
                }
            }
        }
        found
    }
    /// Cheapest route from the start (excluded) to the nearest `done` tile: walkable 1, unknown 2, and what `through`
    /// charges for walls and hazards. Counting on unknown ground until it is seen keeps a trip from dithering.
    pub(super) fn cover_search(
        &self,
        start: TilePoint,
        extra: &HashMap<TilePoint, (u32, u64)>,
        through: impl Fn(&TilePoint) -> Option<u32>,
        done: impl Fn(&TilePoint) -> bool,
    ) -> Option<Vec<TilePoint>> {
        let measuring = crate::performance::Measure::start();
        let (width, height) = self.dimensions;
        let index = |(x, y): TilePoint| y as usize * width as usize + x as usize;
        let mut best = vec![u32::MAX; (width * height) as usize];
        let mut parent = vec![start; best.len()];
        best[index(start)] = 0;
        // Tiles by cost; a step costs so little that sorting each batch is far cheaper than a heap.
        let mut batches = vec![vec![start]];
        let (mut visited, mut cost) = (0, 0_u32);
        let finish = loop {
            let Some(at) = batches[cost as usize].pop() else {
                cost += 1;
                let Some(batch) = batches.get_mut(cost as usize) else {
                    break None;
                };
                batch.sort_unstable_by(|a, b| b.cmp(a));
                continue;
            };
            if best[index(at)] < cost {
                continue;
            }
            visited += 1;
            if at != start && done(&at) {
                break Some(at);
            }
            let (x, y) = at;
            for (dx, dy) in [
                (-1, 0),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (-1, 1),
                (1, -1),
                (1, 1),
            ] {
                let next = (x + dx, y + dy);
                if next.0 < 0
                    || next.1 < 0
                    || i32::from(next.0) >= width
                    || i32::from(next.1) >= height
                    || best[index(next)] <= cost + 1
                {
                    continue;
                }
                let step = if dx != 0 && dy != 0 {
                    // Lava can be passed corner to corner; dodging leaves players on such islands.
                    if !self.walkable.contains(&next)
                        || self.walkable.contains(&(x, next.1))
                        || self.walkable.contains(&(next.0, y))
                        || !self.segment(center(at), center(next))
                    {
                        continue;
                    }
                    3
                } else if let Some(cost) = through(&next) {
                    cost
                } else if self.walkable.contains(&next) {
                    1 + extra.get(&next).map_or(0, |e| e.0)
                } else if !self.known.contains(&next) {
                    2
                } else {
                    continue;
                };
                if cost + step < best[index(next)] {
                    best[index(next)] = cost + step;
                    parent[index(next)] = at;
                    let batch = (cost + step) as usize;
                    if batches.len() <= batch {
                        batches.resize(batch + 1, vec![]);
                    }
                    batches[batch].push(next);
                }
            }
        };
        {
            let mut p = self.performance.lock().expect("bot timings poisoned");
            p.count("cover_route_nodes", visited);
            p.work("cover_routing", measuring);
        }
        let mut path = vec![];
        let mut next = finish?;
        while next != start {
            path.push(next);
            next = parent[index(next)];
        }
        path.reverse();
        Some(path)
    }
    /// Along a route's walkable tiles: straight to the farthest one in the clear.
    pub(super) fn follow(&self, from: Pos, path: &[TilePoint]) -> Option<Pos> {
        path.iter()
            .take(5)
            .rev()
            .map(|p| center(*p))
            .find(|p| self.segment(from, *p) && self.keyed(from, *p))
            .or_else(|| self.path_step(from, *path.first()?))
    }
    /// Whether the held keys nearest this direction are open; going round a corner by its edge, they may not be.
    fn keyed(&self, from: Pos, to: Pos) -> bool {
        let octant = std::f32::consts::FRAC_PI_4;
        let heading = ((to.y - from.y).atan2(to.x - from.x) / octant).round() * octant;
        let length = from.distance(to).min(1.);
        self.segment(
            from,
            Pos {
                x: from.x + heading.cos() * length,
                y: from.y + heading.sin() * length,
            },
        )
    }
    /// The nearest walkable place within reach of a target on ground nobody can walk; otherwise the target itself.
    pub(super) fn beside(&self, from: Pos, target: Pos, reach: f32) -> Pos {
        let (x, y) = tile(target);
        if self
            .known
            .tile((x, y))
            .is_none_or(|t| t.ground == 255 || t.ground_speed > 0.)
        {
            return target;
        }
        let r = reach as i16;
        (x - r..=x + r)
            .flat_map(|x| (y - r..=y + r).map(move |y| (x, y)))
            .filter(|p| self.walkable.contains(p) && center(*p).distance(target) <= reach)
            .map(center)
            .min_by(|a, b| a.distance(from).total_cmp(&b.distance(from)))
            .unwrap_or(target)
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
            .find(|p| p.distance(from) > 0. && self.segment(from, *p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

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
        let mut walkable = Walkable::new(tiles.clone(), Scratch::new(tiles.dimensions()));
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

    // Beside a Tesla Coil two tiles up the way was in sight, but no key led there: the bot rocked in place until it stalled.
    #[test]
    fn follow_heads_for_a_tile_the_keys_lead_to() {
        let blocked = BTreeSet::from([(4, 5), (5, 5), (6, 5)]);
        let grid = corridor(None, &blocked);
        // Column 3 goes on south; the square's next tile east is shut.
        let from = Pos { x: 3.98, y: 5.4 };
        let step = grid
            .follow(from, &[(3, 6), (3, 7), (3, 8), (3, 9)])
            .unwrap();
        assert!(super::super::runtime::held_movement(&grid, from, step, 0.8).is_some());
        assert!(grid.keyed(from, step));
    }

    // Castle bots died beside the one-tile holes they had dug: straight for the exit is a wall, and the way out leads round.
    #[test]
    fn descend_leads_out_through_narrow_ground() {
        let grid = corridor(None, &BTreeSet::from([(4, 5), (5, 5), (6, 5)]));
        let steps = grid.steps_to((1, 5));
        let from = Pos { x: 7.5, y: 8.5 };
        let next = grid.descend(from, &steps).unwrap();
        assert!(next.y > from.y && steps[&tile(next)] < steps[&tile(from)]);
        assert!(grid.descend(Pos { x: 1.5, y: 5.5 }, &steps).is_none());
    }

    #[test]
    fn cover_search_goes_through_cheap_cover() {
        let cover = BTreeSet::from([(4, 5), (5, 5), (6, 5)]);
        let path = corridor(None, &cover)
            .cover_search(
                (1, 5),
                &HashMap::new(),
                |p| cover.contains(p).then_some(4),
                |p| *p == (10, 5),
            )
            .unwrap();
        assert_eq!(path.len(), 9);
    }

    #[test]
    fn cover_search_takes_the_detour_when_the_cover_is_indestructible() {
        let cover = BTreeSet::from([(4, 5), (5, 5), (6, 5)]);
        let path = corridor(None, &cover)
            .cover_search((1, 5), &HashMap::new(), |_| None, |p| *p == (10, 5))
            .unwrap();
        assert!(path.len() > 30, "{path:?}");
        assert!(!path.iter().any(|p| cover.contains(p)));
    }

    #[test]
    fn cover_search_crosses_unknown_tiles_and_finds_the_nearest_one() {
        let grid = corridor(Some((5, 5)), &BTreeSet::new());
        let path = grid
            .cover_search((1, 5), &HashMap::new(), |_| None, |p| *p == (10, 5))
            .unwrap();
        assert_eq!(path.len(), 9);
        assert!(path.contains(&(5, 5)));
        let edge = grid
            .cover_search(
                (1, 5),
                &HashMap::new(),
                |_| None,
                |p| !grid.known.contains(p),
            )
            .unwrap();
        assert_eq!(edge.last(), Some(&(5, 5)));
    }
}
