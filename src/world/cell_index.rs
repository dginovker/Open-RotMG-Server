use std::{collections::BTreeSet, ops::Range};

const EMPTY: i32 = i32::MIN;
const SECTION: usize = 16;

// Most tiles have at most one entity; tree headers and singleton allocations dwarf the IDs.
#[derive(Clone)]
pub struct CellIndex {
    width: usize,
    heads: Vec<i32>,
    overflow: Vec<Vec<i32>>,
    free: Vec<usize>,
    sections_wide: usize,
    actors: Vec<Vec<i32>>,
    obstructions: BTreeSet<(usize, i32)>,
}

impl CellIndex {
    pub fn new(width: usize, height: usize) -> Self {
        let sections_wide = width.div_ceil(SECTION);
        Self {
            width,
            heads: vec![EMPTY; width * height],
            overflow: Vec::new(),
            free: Vec::new(),
            sections_wide,
            actors: vec![Vec::new(); sections_wide * height.div_ceil(SECTION)],
            obstructions: BTreeSet::new(),
        }
    }
    pub fn len(&self) -> usize {
        self.heads.len()
    }
    fn section(&self, cell: usize) -> usize {
        (cell / self.width / SECTION) * self.sections_wide + (cell % self.width) / SECTION
    }
    pub fn ids(&self, cell: usize) -> &[i32] {
        self.occupants(&self.heads[cell])
    }
    fn occupants<'a>(&'a self, head: &'a i32) -> &'a [i32] {
        match *head {
            EMPTY => &[],
            n if n >= 0 => std::slice::from_ref(head),
            n => &self.overflow[(-n - 1) as usize],
        }
    }
    pub fn ids_in_rect(&self, x: Range<usize>, y: Range<usize>) -> impl Iterator<Item = i32> + '_ {
        self.heads
            .chunks_exact(self.width)
            .skip(y.start)
            .take(y.len())
            .flat_map(move |row| row[x.clone()].iter())
            .filter(|&&head| head != EMPTY)
            .flat_map(|head| self.occupants(head).iter().copied())
    }
    pub fn obstructions(&self, cell: usize) -> impl Iterator<Item = i32> + '_ {
        // Most tiles are empty; reading the head avoids searching every obstruction on the map.
        (self.heads[cell] != EMPTY)
            .then(|| self.obstructions.range((cell, 0)..=(cell, i32::MAX)))
            .into_iter()
            .flatten()
            .map(|&(_, id)| id)
    }
    pub fn update_obstruction(&mut self, cell: usize, id: i32, was: bool, blocks: bool) {
        if was != blocks {
            let changed = if blocks {
                self.obstructions.insert((cell, id))
            } else {
                self.obstructions.remove(&(cell, id))
            };
            assert!(
                changed,
                "collision index out of sync for entity {id} at cell {cell}"
            );
        }
    }
    pub fn insert(&mut self, cell: usize, id: i32, actor: bool, obstruction: bool) {
        assert!(id >= 0, "cell index requires non-negative entity ids");
        self.update_obstruction(cell, id, false, obstruction);
        match self.heads[cell] {
            EMPTY => self.heads[cell] = id,
            head if head >= 0 => {
                assert_ne!(head, id, "entity already indexed in cell");
                let mut ids = vec![head.min(id), head.max(id)];
                let slot = match self.free.pop() {
                    Some(slot) => {
                        std::mem::swap(&mut self.overflow[slot], &mut ids);
                        slot
                    }
                    None => {
                        self.overflow.push(ids);
                        self.overflow.len() - 1
                    }
                };
                self.heads[cell] = -(slot as i32) - 1;
            }
            head => {
                let ids = &mut self.overflow[(-head - 1) as usize];
                let at = ids
                    .binary_search(&id)
                    .expect_err("entity already indexed in cell");
                ids.insert(at, id);
            }
        }
        if actor {
            let section = self.section(cell);
            let ids = &mut self.actors[section];
            let at = ids
                .binary_search(&id)
                .expect_err("actor already indexed in section");
            ids.insert(at, id);
        }
    }
    pub fn remove(&mut self, cell: usize, id: i32, obstruction: bool) -> bool {
        let removed = match self.heads[cell] {
            EMPTY => false,
            head if head >= 0 => {
                let found = head == id;
                if found {
                    self.heads[cell] = EMPTY;
                }
                found
            }
            head => {
                let slot = (-head - 1) as usize;
                let ids = &mut self.overflow[slot];
                let Ok(at) = ids.binary_search(&id) else {
                    return false;
                };
                ids.remove(at);
                if ids.len() == 1 {
                    self.heads[cell] = ids[0];
                    ids.clear();
                    self.free.push(slot);
                }
                true
            }
        };
        if removed {
            self.update_obstruction(cell, id, obstruction, false);
            let section = self.section(cell);
            if let Ok(at) = self.actors[section].binary_search(&id) {
                self.actors[section].remove(at);
            }
        }
        removed
    }
    pub fn sections_near(&self, x: usize, y: usize, radius: usize) -> impl Iterator<Item = usize> {
        let (sx, sy) = (x / SECTION, y / SECTION);
        let right = (sx + radius).min(self.sections_wide - 1);
        let bottom = (sy + radius).min(self.actors.len() / self.sections_wide - 1);
        (sy.saturating_sub(radius)..=bottom).flat_map(move |row| {
            (sx.saturating_sub(radius)..=right).map(move |col| row * self.sections_wide + col)
        })
    }
    pub fn actors_in_section(&self, section: usize) -> impl Iterator<Item = i32> + '_ {
        self.actors[section].iter().copied()
    }
    pub fn sections_in(
        &self,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
    ) -> impl Iterator<Item = usize> + '_ {
        (y0 / SECTION..=y1 / SECTION).flat_map(move |sy| {
            (x0 / SECTION..=x1 / SECTION).map(move |sx| sy * self.sections_wide + sx)
        })
    }
}
