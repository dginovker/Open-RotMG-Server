use crate::world::view::Tile;
use std::{
    collections::BTreeMap,
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

type Point = (i16, i16);
const SIDE: usize = 64;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
fn identity() -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    assert_ne!(id, u64::MAX, "navigation identity exhausted");
    id
}

#[derive(Clone)]
pub(crate) struct Geometry {
    dimensions: (i32, i32),
    // Painting one arena copies only its pages, however many bots still hold the previous geometry.
    ground: Vec<Arc<[u8; SIDE * SIDE]>>,
    speed: [f32; 256],
}
impl Geometry {
    pub(crate) fn new(
        dimensions: (i32, i32),
        ground: Vec<u8>,
        speeds: &BTreeMap<u8, f32>,
    ) -> Arc<Self> {
        assert!(
            dimensions.0 > 0
                && dimensions.1 > 0
                && dimensions.0 <= i16::MAX.into()
                && dimensions.1 <= i16::MAX.into(),
            "invalid navigation dimensions"
        );
        assert_eq!(
            ground.len(),
            dimensions.0 as usize * dimensions.1 as usize,
            "navigation geometry size mismatch"
        );
        let mut speed = [f32::NAN; 256];
        for (&kind, &value) in speeds {
            speed[kind as usize] = value;
        }
        assert!(
            ground.iter().all(|&g| speed[g as usize].is_finite()),
            "navigation geometry has unknown ground"
        );
        let (width, height) = (dimensions.0 as usize, dimensions.1 as usize);
        let mut pages = vec![[0; SIDE * SIDE]; width.div_ceil(SIDE) * height.div_ceil(SIDE)];
        for (y, row) in ground.chunks(width).enumerate() {
            for (x, &ground) in row.iter().enumerate() {
                let (page, offset) = Self::address(dimensions, (x as i16, y as i16));
                pages[page][offset] = ground;
            }
        }
        Arc::new(Self {
            dimensions,
            ground: pages.into_iter().map(Arc::new).collect(),
            speed,
        })
    }
    fn address(dimensions: (i32, i32), (x, y): Point) -> (usize, usize) {
        let (x, y) = (x as usize, y as usize);
        (
            y / SIDE * (dimensions.0 as usize).div_ceil(SIDE) + x / SIDE,
            y % SIDE * SIDE + x % SIDE,
        )
    }
    pub(crate) fn paint(&mut self, tiles: &[(i16, i16, u8)]) {
        for &(x, y, ground) in tiles {
            assert!(
                self.speed[ground as usize].is_finite(),
                "painted unknown ground {ground:#x} at {x},{y}"
            );
            let (page, offset) = Self::address(self.dimensions, (x, y));
            Arc::make_mut(&mut self.ground[page])[offset] = ground;
        }
    }
    fn tile(&self, (x, y): Point) -> Tile {
        let (page, offset) = Self::address(self.dimensions, (x, y));
        let ground = self.ground[page][offset];
        Tile {
            x,
            y,
            ground,
            ground_speed: self.speed[ground as usize],
        }
    }
}

type Words = [u64; SIDE];
pub(crate) trait Page: Clone + Deref<Target = Words> {
    fn zero() -> Self;
    fn edit(&mut self) -> &mut Words;
}
impl Page for Arc<Words> {
    fn zero() -> Self {
        Arc::new([0; SIDE])
    }
    fn edit(&mut self) -> &mut Words {
        Arc::make_mut(self)
    }
}
impl Page for Box<Words> {
    fn zero() -> Self {
        Box::new([0; SIDE])
    }
    fn edit(&mut self) -> &mut Words {
        self
    }
}
// Only retained knowledge needs copy-on-write; disposable search pages must not pay atomic ownership costs per tile.
pub(crate) type Mask = Bits<Arc<Words>>;
pub(crate) type Scratch = Bits<Box<Words>>;
#[derive(Clone)]
pub(crate) struct Bits<P: Page> {
    dimensions: (i32, i32),
    pages: Vec<Option<P>>,
    len: usize,
}
impl<P: Page> Default for Bits<P> {
    fn default() -> Self {
        Self {
            dimensions: (0, 0),
            pages: vec![],
            len: 0,
        }
    }
}
impl<P: Page> Bits<P> {
    pub(crate) fn new(dimensions: (i32, i32)) -> Self {
        Self {
            dimensions,
            pages: vec![
                None;
                (dimensions.0 as usize).div_ceil(SIDE)
                    * (dimensions.1 as usize).div_ceil(SIDE)
            ],
            len: 0,
        }
    }
    fn address(&self, (x, y): Point) -> Option<(usize, usize, u64)> {
        if x < 0 || y < 0 || i32::from(x) >= self.dimensions.0 || i32::from(y) >= self.dimensions.1
        {
            return None;
        }
        let (x, y) = (x as usize, y as usize);
        Some((x / SIDE * self.tall() + y / SIDE, x % SIDE, 1 << (y % SIDE)))
    }
    pub(crate) fn contains(&self, point: &Point) -> bool {
        self.address(*point).is_some_and(|(page, word, bit)| {
            self.pages[page]
                .as_ref()
                .is_some_and(|p| p[word] & bit != 0)
        })
    }
    pub(crate) fn insert(&mut self, point: Point) -> bool {
        let (page, word, bit) = self
            .address(point)
            .expect("knowledge outside navigation geometry");
        self.add(page, word, bit) != 0
    }
    /// The points on the map; whatever lies off it is dropped.
    pub(crate) fn of(dimensions: (i32, i32), points: impl IntoIterator<Item = Point>) -> Self {
        let mut bits = Self::new(dimensions);
        for point in points {
            if let Some((page, word, bit)) = bits.address(point) {
                bits.add(page, word, bit);
            }
        }
        bits
    }
    fn word(&self, page: usize, word: usize) -> u64 {
        self.pages[page].as_ref().map_or(0, |p| p[word])
    }
    /// Which of `bits` were missing.
    fn add(&mut self, page: usize, word: usize, bits: u64) -> u64 {
        let fresh = bits & !self.word(page, word);
        if fresh != 0 {
            self.pages[page].get_or_insert_with(P::zero).edit()[word] |= fresh;
            self.len += fresh.count_ones() as usize;
        }
        fresh
    }
    fn tall(&self) -> usize {
        (self.dimensions.1 as usize).div_ceil(SIDE).max(1)
    }
    /// Points beside a missing one; there is nothing to miss off the map.
    pub(crate) fn edge(&self) -> Scratch {
        let (width, height) = (self.dimensions.0 as usize, self.dimensions.1 as usize);
        let tall = self.tall();
        let filled = |x: usize, page: usize| {
            if x >= width || page >= tall {
                return !0;
            }
            let outside = if (page + 1) * SIDE > height {
                !0 << (height % SIDE)
            } else {
                0
            };
            self.word(x / SIDE * tall + page, x % SIDE) | outside
        };
        let mut edge = Scratch::new(self.dimensions);
        for index in (0..self.pages.len()).filter(|i| self.pages[*i].is_some()) {
            for word in 0..SIDE {
                let (x, y) = (index / tall * SIDE + word, index % tall);
                let own = filled(x, y);
                let inside = filled(x.wrapping_sub(1), y)
                    & filled(x + 1, y)
                    & (own << 1 | filled(x, y.wrapping_sub(1)) >> 63)
                    & (own >> 1 | filled(x, y + 1) << 63);
                edge.add(index, word, self.word(index, word) & !inside);
            }
        }
        edge
    }
    pub(crate) fn remove(&mut self, point: &Point) -> bool {
        let Some((page, word, bit)) = self.address(*point) else {
            return false;
        };
        let Some(p) = self.pages[page].as_mut() else {
            return false;
        };
        if p[word] & bit == 0 {
            return false;
        }
        p.edit()[word] &= !bit;
        self.len -= 1;
        true
    }
    pub(crate) fn len(&self) -> usize {
        self.len
    }
    pub(crate) fn points(&self) -> impl Iterator<Item = Point> + '_ {
        self.beyond(None)
    }
    /// The points missing from an earlier copy.
    fn beyond<'a>(&'a self, before: Option<&'a Self>) -> impl Iterator<Item = Point> + 'a {
        // Column words retain the observation API's x/y ordering without sorting snapshots.
        let tall = self.tall();
        self.pages
            .chunks(tall)
            .enumerate()
            .filter(|(_, column)| column.iter().any(Option::is_some))
            .flat_map(move |(cx, column)| {
                (0..SIDE).flat_map(move |x| {
                    column.iter().enumerate().flat_map(move |(cy, page)| {
                        let mut bits = page.as_ref().map_or(0, |p| p[x])
                            & !before.map_or(0, |b| b.word(cx * tall + cy, x));
                        std::iter::from_fn(move || {
                            if bits == 0 {
                                return None;
                            }
                            let y = bits.trailing_zeros() as usize;
                            bits &= bits - 1;
                            Some(((cx * SIDE + x) as i16, (cy * SIDE + y) as i16))
                        })
                    })
                })
            })
    }
    pub(crate) fn allocated_bytes(&self) -> usize {
        self.pages.capacity() * std::mem::size_of::<Option<P>>()
            + self.pages.iter().filter(|p| p.is_some()).count() * SIDE * 8
    }
}
impl<P: Page> PartialEq for Bits<P> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len
            && self.dimensions == other.dimensions
            && (0..self.pages.len())
                .filter(|i| self.pages[*i].is_some())
                .all(|i| (0..SIDE).all(|word| self.word(i, word) == other.word(i, word)))
    }
}

#[derive(Clone, Default)]
pub(crate) struct Tiles {
    geometry: Option<Arc<Geometry>>,
    known: Mask,
    id: u64,
    revision: u64,
    walkable: Mask,
}
impl Tiles {
    pub(crate) fn new(geometry: Arc<Geometry>, points: impl IntoIterator<Item = Point>) -> Self {
        let mut result = Self {
            known: Mask::new(geometry.dimensions),
            walkable: Mask::new(geometry.dimensions),
            geometry: Some(geometry.clone()),
            id: identity(),
            ..Self::default()
        };
        result.discover(&geometry, points);
        result
    }
    pub(crate) fn discover(
        &mut self,
        authority: &Arc<Geometry>,
        points: impl IntoIterator<Item = Point>,
    ) {
        let geometry = self
            .geometry
            .as_ref()
            .expect("navigation knowledge not initialized");
        // Snapshots cannot grant themselves more knowledge: only the world owns this capability.
        assert!(
            Arc::ptr_eq(geometry, authority),
            "navigation discovery authority mismatch"
        );
        for point in points {
            assert!(self.known.insert(point), "navigation tile discovered twice");
            if geometry.tile(point).ground_speed > 0. {
                self.walkable.insert(point);
            }
        }
        self.revision = self
            .revision
            .checked_add(1)
            .expect("navigation revision exhausted");
    }
    /// Moves this knowledge onto repainted `geometry`; `known` are the painted tiles already discovered.
    pub(crate) fn repaint(&mut self, geometry: &Arc<Geometry>, known: &[(i16, i16, u8)]) {
        for &(x, y, _) in known {
            assert!(self.contains(&(x, y)), "painted navigation tile unknown");
            if geometry.tile((x, y)).ground_speed > 0. {
                self.walkable.insert((x, y));
            } else {
                self.walkable.remove(&(x, y));
            }
        }
        self.geometry = Some(geometry.clone());
        if !known.is_empty() {
            // Bots reread only new tiles of a version they know, which would miss fresh lava on old ones.
            self.id = identity();
        }
    }
    pub(crate) fn initialized(&self) -> bool {
        self.geometry.is_some()
    }
    pub(crate) fn version(&self) -> (u64, u64) {
        (self.id, self.revision)
    }
    pub(crate) fn len(&self) -> usize {
        self.known.len()
    }
    pub(crate) fn contains(&self, point: &Point) -> bool {
        self.known.contains(point)
    }
    pub(crate) fn points(&self) -> impl Iterator<Item = Point> + '_ {
        self.known.points()
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = Tile> + '_ {
        self.discovered(None)
    }
    /// The tiles missing from an earlier copy.
    pub(crate) fn discovered<'a>(
        &'a self,
        before: Option<&'a Self>,
    ) -> impl Iterator<Item = Tile> + 'a {
        self.known.beyond(before.map(|b| &b.known)).map(|p| {
            self.geometry
                .as_ref()
                .expect("known terrain has no geometry")
                .tile(p)
        })
    }
    /// A tile this player has seen; unseen tiles stay unknown.
    pub(crate) fn tile(&self, p: Point) -> Option<Tile> {
        self.contains(&p).then(|| {
            self.geometry
                .as_ref()
                .expect("known terrain has no geometry")
                .tile(p)
        })
    }
    pub(crate) fn ground(&self, p: Point) -> Option<u8> {
        self.tile(p).map(|t| t.ground)
    }
    pub(crate) fn dimensions(&self) -> (i32, i32) {
        self.geometry
            .as_ref()
            .expect("navigation knowledge not initialized")
            .dimensions
    }
    pub(crate) fn allocated_bytes(&self) -> usize {
        self.known.allocated_bytes() + self.walkable.allocated_bytes()
    }
    pub(crate) fn edge(&self) -> Scratch {
        self.known.edge()
    }
}
impl serde::Serialize for Tiles {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

#[derive(Clone, Default)]
pub(crate) struct Walkable {
    pub(crate) terrain: Arc<Tiles>,
    // Walkable terrain that something stands on.
    blocked: Scratch,
}
impl PartialEq for Walkable {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.terrain, &other.terrain) && self.blocked == other.blocked
    }
}
impl Walkable {
    pub(crate) fn new(terrain: Arc<Tiles>, mut blocked: Scratch) -> Self {
        for (index, page) in blocked.pages.iter_mut().enumerate() {
            for (word, bits) in page.iter_mut().flat_map(|p| p.iter_mut().enumerate()) {
                let kept = *bits & terrain.walkable.word(index, word);
                blocked.len -= (*bits ^ kept).count_ones() as usize;
                *bits = kept;
            }
        }
        Self { terrain, blocked }
    }
    pub(crate) fn contains(&self, p: &Point) -> bool {
        self.terrain.walkable.contains(p) && !self.blocked.contains(p)
    }
    #[cfg(test)]
    pub(crate) fn remove(&mut self, p: &Point) -> bool {
        self.terrain.walkable.contains(p) && self.blocked.insert(*p)
    }
    pub(crate) fn open(&mut self, p: &Point) {
        self.blocked.remove(p);
    }
    pub(crate) fn len(&self) -> usize {
        self.terrain.walkable.len() - self.blocked.len()
    }
    /// Every tile steps along the axes lead to from `start`, filled a word of a column at a time.
    pub(crate) fn reachable(&self, start: Point) -> Scratch {
        let mut reached = Scratch::new(self.terrain.dimensions());
        let tall = reached.tall();
        let (page, word, bit) = reached.address(start).expect("search starts off the map");
        reached.add(page, word, bit);
        let mut queue = vec![(page, word, bit)];
        while let Some((page, word, mut fill)) = queue.pop() {
            let open = |page, word| {
                self.terrain.walkable.word(page, word) & !self.blocked.word(page, word)
            };
            let own = open(page, word);
            loop {
                let more = fill | (fill << 1 | fill >> 1) & own;
                if more == fill {
                    break;
                }
                fill = more;
            }
            reached.add(page, word, fill);
            let beside = [
                (
                    page.wrapping_sub(usize::from(word == 0) * tall),
                    word.wrapping_sub(1) % SIDE,
                    fill,
                ),
                (
                    page + usize::from(word + 1 == SIDE) * tall,
                    (word + 1) % SIDE,
                    fill,
                ),
                (
                    if page % tall == 0 {
                        usize::MAX
                    } else {
                        page - 1
                    },
                    word,
                    fill << 63,
                ),
                (
                    if (page + 1) % tall == 0 {
                        usize::MAX
                    } else {
                        page + 1
                    },
                    word,
                    fill >> 63,
                ),
            ];
            for (page, word, bits) in beside {
                if page < reached.pages.len() {
                    let fresh = reached.add(page, word, bits & open(page, word));
                    if fresh != 0 {
                        queue.push((page, word, fresh));
                    }
                }
            }
        }
        reached
    }
}
