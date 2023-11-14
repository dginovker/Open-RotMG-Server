use super::Rect;
use crate::content::game::geometry::{Generator, GeneratorLayout, GroupSelection, RoomShape, Span};
use crate::content::{Cell, Content, Map};
use anyhow::{Context, Result, ensure};
use rand::{
    Rng, SeedableRng, distributions::WeightedIndex, prelude::Distribution, seq::SliceRandom,
};

pub const HERMIT: u16 = 0xd61;
pub const THESSAL: u16 = 0x1706;
pub const VENT: u16 = 0x731;

type Point = (i32, i32);
#[derive(Clone, Copy)]
struct Chamber {
    center: Point,
    radius: i32,
}
impl Chamber {
    fn bounds(self) -> Rect {
        let ((x, y), r) = (self.center, self.radius);
        Rect::span((x - r, y - r), (x + r, y + r))
    }
}

fn draw(span: Span, rng: &mut impl Rng) -> i32 {
    rng.gen_range(span.min..=span.max) as i32
}

const SIDES: [Point; 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

fn distance_squared((x, y): Point, (tx, ty): Point) -> i32 {
    (x - tx).pow(2) + (y - ty).pow(2)
}

fn touches(hall: Rect, chamber: Chamber, padding: i32) -> bool {
    let (x, y) = chamber.center;
    let nearest = (
        x.clamp(hall.x, hall.x + hall.w - 1),
        y.clamp(hall.y, hall.y + hall.h - 1),
    );
    distance_squared((x, y), nearest) <= (chamber.radius + padding).pow(2)
}

fn fit(
    [width, height]: [i32; 2],
    rooms: &mut [Chamber],
    links: &[(usize, i32, i32)],
    padding: i32,
    rng: &mut impl Rng,
) -> Option<Vec<Rect>> {
    rooms[0].center = (0, 0);
    let mut bounds = rooms[0].bounds();
    let mut halls: Vec<Rect> = Vec::with_capacity(links.len());
    for (edge, &(parent, length, width_tiles)) in links.iter().enumerate() {
        let child = edge + 1;
        let from = rooms[parent];
        let (x, y) = from.center;
        let (a, b) = (from.radius, rooms[child].radius);
        let low = width_tiles / 2;
        let high = width_tiles - 1 - low;
        let offsets = |r: i32| (-r / 2..=r / 2).step_by(2).collect::<Vec<_>>();
        let (mut offsets_a, mut offsets_b) = (offsets(a), offsets(b));
        offsets_a.shuffle(rng);
        offsets_b.shuffle(rng);
        let mut sides = SIDES;
        sides.shuffle(rng);
        // Staggered mouths fit round chambers more closely without shortening or narrowing the hall.
        let mouth = |r: i32, offset: i32| {
            (r * r - (offset - low).abs().max((offset + high).abs()).pow(2)).isqrt()
        };
        let (room, hall, extent) = offsets_a
            .into_iter()
            .zip(offsets_b)
            .flat_map(|(oa, ob)| sides.into_iter().map(move |side| (oa, ob, side)))
            .find_map(|(oa, ob, (dx, dy))| {
                let (ma, mb) = (mouth(a, oa), mouth(b, ob));
                let (ux, uy) = (dy.abs(), dx.abs());
                let distance = ma + mb + length + 1;
                let room = Chamber {
                    center: (
                        x + dx * distance + ux * (oa - ob),
                        y + dy * distance + uy * (oa - ob),
                    ),
                    radius: b,
                };
                let r = room.bounds();
                let extent = Rect::span(
                    (bounds.x.min(r.x), bounds.y.min(r.y)),
                    (
                        (bounds.x + bounds.w).max(r.x + r.w) - 1,
                        (bounds.y + bounds.h).max(r.y + r.h) - 1,
                    ),
                );
                let hall = Rect::span(
                    (x + dx * ma + ux * (oa - low), y + dy * ma + uy * (oa - low)),
                    (
                        x + dx * (ma + length + 1) + ux * (oa + high),
                        y + dy * (ma + length + 1) + uy * (oa + high),
                    ),
                );
                (extent.w + 2 * padding <= width
                    && extent.h + 2 * padding <= height
                    && rooms[..child].iter().enumerate().all(|(i, placed)| {
                        distance_squared(room.center, placed.center)
                            > (b + placed.radius + padding).pow(2)
                            && (i == parent || !touches(hall, *placed, padding))
                    })
                    && halls.iter().all(|&placed| {
                        !touches(placed, room, padding) && !hall.grow(padding).overlaps(placed)
                    }))
                .then_some((room, hall, extent))
            })?;
        rooms[child] = room;
        halls.push(hall);
        bounds = extent;
    }
    let x = rng.gen_range(padding..=width - padding - bounds.w) - bounds.x;
    let y = rng.gen_range(padding..=height - padding - bounds.h) - bounds.y;
    for room in rooms {
        room.center.0 += x;
        room.center.1 += y;
    }
    for hall in &mut halls {
        hall.x += x;
        hall.y += y;
    }
    Some(halls)
}

pub(super) fn generate_for(_: &Content, generator: &Generator, seed: u64) -> Result<Map> {
    let GeneratorLayout::Branches {
        main_branch,
        sub_branches,
        sub_branch_length,
        corridor_length,
        corridor_width,
    } = generator.layout
    else {
        anyhow::bail!("Ocean Trench requires a branching layout");
    };
    let default = generator
        .rooms
        .iter()
        .find(|r| r.id == "default")
        .context("Ocean Trench lacks default room")?;
    let RoomShape::Circle { radius, floor } = default.shape else {
        anyhow::bail!("Ocean Trench default room must be circular");
    };
    let background = generator
        .background
        .common
        .ground
        .context("Ocean Trench lacks background ground")?;
    let hallway = generator
        .hallway
        .as_ref()
        .and_then(|t| t.common.ground)
        .context("Ocean Trench lacks hallway ground")?;
    let wall = generator
        .wall
        .as_ref()
        .and_then(|t| t.common.object)
        .context("Ocean Trench lacks wall object")?;
    let [vent, boss, retreat] = generator.placements("endpoints")?;
    let padding = generator.padding.max(default.padding) as i32;
    let [width, height] = generator.dimensions.map(|n| n as i32);
    let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
    // The Wild Shadow example has twelve links from start to Thessal, plus dead ends.
    // https://web.archive.org/web/20130508110511/https://forums.wildshadow.com/wiki/realm-mad-god/ocean-trench
    let boss_index = draw(main_branch, &mut rng) as usize;
    let branches = draw(sub_branches, &mut rng) as usize;
    ensure!(
        boss_index > branches,
        "Ocean Trench has too few main-branch rooms for {branches} side branches"
    );
    let mut parents: Vec<_> = (0..boss_index).collect();
    let mut roots: Vec<_> = (1..boss_index).collect();
    roots.shuffle(&mut rng);
    for mut parent in roots.into_iter().take(branches) {
        for _ in 0..draw(sub_branch_length, &mut rng) {
            parents.push(parent);
            parent = parents.len();
        }
    }
    ensure!(
        padding > 0 && radius.min >= 3 && corridor_length.min > 0 && corridor_width.max <= 3,
        "Ocean Trench needs separated rooms and corridors at most three tiles wide"
    );
    // Reject geometry that does not fit, without dropping branches or switching to a fixed map.
    let (attempt, rooms, halls) = (1..=4096)
        .find_map(|attempt| {
            let mut rooms: Vec<_> = (0..=parents.len())
                .map(|i| Chamber {
                    center: (0, 0),
                    // Endpoint templates are missing; keep the reconstructed vent and encounter arenas.
                    radius: if i == 0 {
                        8
                    } else if i == boss_index {
                        17
                    } else {
                        draw(radius, &mut rng)
                    },
                })
                .collect();
            let links: Vec<_> = parents
                .iter()
                .map(|&parent| {
                    (
                        parent,
                        draw(corridor_length, &mut rng),
                        draw(corridor_width, &mut rng),
                    )
                })
                .collect();
            let halls = fit([width, height], &mut rooms, &links, padding, &mut rng)?;
            Some((attempt, rooms, halls))
        })
        .with_context(|| {
            format!(
                "Ocean Trench seed {seed}: could not fit {} rooms in {width}x{height}",
                parents.len() + 1
            )
        })?;

    let index = |x, y| (y * width + x) as usize;
    let (sx, sy) = rooms[0].center;
    let mut map = Map {
        elevation: None,
        width,
        height,
        cells: vec![
            Cell {
                ground: background,
                object: None,
                config: String::new(),
                terrain: 0,
                region: 0
            };
            (width * height) as usize
        ],
        spawns: vec![(sx as f32 + 0.5, sy as f32 + 0.5)],
    };
    for hall in halls {
        for y in hall.y..hall.y + hall.h {
            for x in hall.x..hall.x + hall.w {
                map.cells[index(x, y)].ground = hallway;
            }
        }
    }
    let groups = default
        .groups
        .iter()
        .map(|group| match group.selection {
            GroupSelection::Weighted => {
                WeightedIndex::new(group.choices.iter().map(|p| p.probability))
                    .map(Some)
                    .context("Ocean Trench has invalid room population weights")
            }
            GroupSelection::Independent => Ok(None),
        })
        .collect::<Result<Vec<_>>>()?;
    for (
        i,
        &Chamber {
            center: (cx, cy),
            radius: r,
        },
    ) in rooms.iter().enumerate()
    {
        let mut slots = Vec::new();
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                let d = (x - cx).pow(2) + (y - cy).pow(2);
                if d <= r * r {
                    map.cells[index(x, y)].ground = floor;
                }
                if d <= (r - 1).pow(2) {
                    slots.push(index(x, y));
                }
            }
        }
        if i == 0 {
            // The spawn vent cluster also appears in the Nov. 9, 2012 run (2:34).
            for dy in -2..=2i32 {
                for dx in -2..=2i32 {
                    if dx.abs() + dy.abs() < 4 {
                        map.cells[index(cx + dx, cy + dy)].object = Some(vent);
                    }
                }
            }
            map.cells[index(cx, cy - 3)].object = Some(retreat);
            map.cells[index(cx, cy)].region = 1;
        } else if i == boss_index {
            for (dx, dy) in SIDES {
                map.cells[index(cx + 14 * dx, cy + 14 * dy)].object = Some(vent);
            }
            map.cells[index(cx, cy)].object = Some(boss);
        } else {
            slots.shuffle(&mut rng);
            for (group, weights) in default.groups.iter().zip(&groups) {
                let selected = weights.as_ref().map(|w| w.sample(&mut rng));
                for (choice, p) in group.choices.iter().enumerate() {
                    if !selected.map_or_else(|| rng.gen_bool(p.probability), |pick| choice == pick)
                    {
                        continue;
                    }
                    let [kind] = p.population.selector.candidates() else {
                        anyhow::bail!("Ocean Trench room population requires a single object");
                    };
                    for _ in 0..rng.gen_range(p.population.min..=p.population.max) {
                        let slot = slots
                            .pop()
                            .context("Ocean Trench room population exceeds its floor area")?;
                        map.cells[slot].object = Some(*kind);
                    }
                }
            }
        }
    }
    for y in 0..height {
        for x in 0..width {
            if map.cells[index(x, y)].ground == background
                && SIDES.iter().any(|&(dx, dy)| {
                    let (tx, ty) = (x + dx, y + dy);
                    (0..width).contains(&tx)
                        && (0..height).contains(&ty)
                        && map.cells[index(tx, ty)].ground != background
                })
            {
                map.cells[index(x, y)].object = Some(wall);
            }
        }
    }
    tracing::info!(
        seed,
        rooms = rooms.len(),
        branches,
        attempt,
        "generated Ocean Trench layout"
    );
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn trench_layout_keeps_branches_vents_and_a_walkable_boss_route() {
        let content = crate::world::test_content();
        for seed in (0..64).chain([12351, u64::MAX]) {
            let map = crate::dungeon::generate_selected(&content, "ocean-trench", seed).unwrap();
            assert_eq!((map.width, map.height), (128, 128));
            let cell = |(x, y): Point| &map.cells[(y * map.width + x) as usize];
            let walkable = |p| {
                let (x, y) = p;
                (0..map.width).contains(&x)
                    && (0..map.height).contains(&y)
                    && cell(p).ground == 0x2e
                    && cell(p)
                        .object
                        .is_none_or(|kind| !content.get(kind).unwrap().blocks)
            };
            let (sx, sy) = map.spawns[0];
            let spawn = (sx as i32, sy as i32);
            let flood = |seen: &mut HashSet<Point>, start, allowed: &dyn Fn(Point) -> bool| {
                let mut stack = vec![start];
                assert!(allowed(start));
                while let Some((x, y)) = stack.pop() {
                    for (dx, dy) in SIDES {
                        let next = (x + dx, y + dy);
                        if allowed(next) && seen.insert(next) {
                            stack.push(next);
                        }
                    }
                }
            };
            let mut visited = HashSet::from([spawn]);
            flood(&mut visited, spawn, &walkable);
            assert_eq!(
                visited.len(),
                map.cells.iter().filter(|c| c.ground == 0x2e).count(),
                "unreachable floor, seed {seed}"
            );
            for (kind, count) in [(THESSAL, 1), (0x703, 1)] {
                assert_eq!(
                    visited
                        .iter()
                        .filter(|&&p| cell(p).object == Some(kind))
                        .count(),
                    count,
                    "encounter or retreat absent, seed {seed}"
                );
            }
            let vents = visited
                .iter()
                .filter(|&&(x, y)| {
                    (x - spawn.0).abs().max((y - spawn.1).abs()) <= 2
                        && cell((x, y)).object == Some(VENT)
                })
                .count();
            assert_eq!(vents, 21, "spawn cluster, seed {seed}");
            // A five-wide erosion separates the chambers by removing the three-wide halls.
            let interior =
                |(x, y)| (-2..=2).all(|dy| (-2..=2).all(|dx| walkable((x + dx, y + dy))));
            let mut seen = HashSet::new();
            let mut chambers = 0;
            for &p in &visited {
                if !seen.contains(&p) && interior(p) {
                    seen.insert(p);
                    flood(&mut seen, p, &interior);
                    chambers += 1;
                }
            }
            assert!(
                (17..=21).contains(&chambers),
                "{chambers} separated chambers, seed {seed}"
            );
            let coral = visited
                .iter()
                .filter(|&&p| cell(p).object == Some(0x1711))
                .count();
            assert!(
                ((chambers - 2) * 3..=(chambers - 2) * 9).contains(&coral),
                "{coral} coral, seed {seed}"
            );
            if [0, 12351, u64::MAX].contains(&seed)
                && let Some(results) = std::env::var_os("QA_RESULTS_DIR")
            {
                let path = std::path::Path::new(&results).join(format!("after-{seed}.json"));
                std::fs::write(path, serde_json::to_vec(&map).unwrap()).unwrap();
            }
        }
    }
}
