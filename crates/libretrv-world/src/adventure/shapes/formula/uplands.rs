//! The Sundered Uplands: low rolling ground, thin plates of rock that float some 60 blocks over it,
//! and spiral ramps that join the two.

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::height::Expr;
use super::ramp::Ramp;
use crate::adventure::shapes::giantlands::helix;
use crate::adventure::shapes::giantlands::slab::Slab;
use crate::adventure::shapes::toolbox::detmath;
use crate::adventure::shapes::toolbox::lattice::Lattice;
use crate::adventure::shapes::toolbox::noise::{Sampler, simplex3};
use crate::adventure::shapes::{
    Add, Build, ComposeAt, GroundCtx, Layers, Level, SettleAt, Settled, Shape, ShapeRow,
};
use crate::adventure::{Natural, Plant};
use crate::columns::{COLUMN_EDGE, column_origin};
use crate::worldgen::mix;

/// The bits of a column's `extra` that hold its plate's thickness.
const THICKNESS: u32 = 0xFF;

/// The salts of the ramps' draws and of the plates' thickness a map column.
const RAMPS: u64 = 0x5EA1_4E11_F000_0128;
const PLATES: u64 = 0x5EA1_4E11_F000_0008;

/// How many blocks apart the plates' thickness is read: it runs straight between.
const STEP: i32 = 8;
const POINTS: usize = (COLUMN_EDGE / STEP) as usize + 1;
type Points = [[f32; POINTS]; POINTS];

/// How many of its eight neighbours must hold a plate for a plate of one block to stay.
const RIM: usize = 3;

/// The plates and the ramps: a row's `fixed.plates`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PlatesRow {
    /// Their thickness in blocks.
    thick: Ramp,
    /// Nothing of it where a cell's ramp is under the first of these, all of it from the second.
    rim: [f64; 2],
    slab: Slab,
    ramps: RampsRow,
}

/// The ramps, one a square of `cell` blocks: each number drawn evenly between its two. The climb of
/// a turn is its gap and its thickness.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct RampsRow {
    cell: i32,
    gap: [f64; 2],
    thick: [f64; 2],
    /// Its open middle and its outer edge.
    inner: [f64; 2],
    outer: [f64; 2],
    /// The highest block, and from which `y` it narrows to nothing at the second.
    high: i32,
    taper: [f64; 2],
}

/// A ramp of a world.
#[derive(Debug, Clone, Copy)]
struct Spiral {
    centre: [f64; 2],
    climb: f64,
    thick: f64,
    inner: f64,
    outer: f64,
    /// Which way it turns: 1 or -1.
    hand: f64,
    /// The `y` of its middle where the angle is 0, modulo its climb.
    phase: f64,
    high: i32,
    taper: [f64; 2],
}

/// The Sundered Uplands' ground.
#[derive(Debug)]
pub(super) struct Uplands {
    row: &'static ShapeRow,
    height: Expr,
    base: f64,
    thick: Sampler,
    rim: [f64; 2],
    slab: Slab,
    ramps: RampsRow,
    grass: Cell,
    stone: Cell,
}

impl Uplands {
    pub(super) fn new(
        build: &Build,
        plates: &PlatesRow,
        height: Expr,
        base: f64,
    ) -> Result<Self, String> {
        let ground = &build.biome.ground;
        Ok(Self {
            row: build.row,
            height,
            base,
            thick: plates.thick.fixed()?,
            rim: plates.rim,
            slab: plates.slab,
            ramps: plates.ramps,
            grass: ground.surface,
            stone: ground.stone,
        })
    }

    /// The thickness that the plates' noise has at the points of the map column at `origin`.
    fn points(&self, origin: [i32; 2]) -> Points {
        let at = |axis: usize, k: usize| (origin[axis] + STEP * k as i32) as f32;
        std::array::from_fn(|i| std::array::from_fn(|j| self.thick.eval2(at(0, i), at(1, j))))
    }

    /// The plate at the block column `x` and `z` into a map column of `points`, `inside` how deep
    /// its cell's ramp has it there: how many blocks lower the ground lies for it, and its own
    /// blocks. A plate of one block that hardly any neighbour in its map column touches is none, its
    /// dip left.
    fn plate(&self, points: &Points, within: [i32; 2], inside: f64) -> (i32, i32) {
        let blocks = self.blocks(points, within, inside);
        if blocks != 1 {
            return (blocks, blocks);
        }
        let beside = (-1..=1).flat_map(|dx| (-1..=1).map(move |dz| [dx, dz]));
        let held = beside
            .filter(|&[dx, dz]| [dx, dz] != [0, 0])
            .map(|[dx, dz]| [within[0] + dx, within[1] + dz])
            .filter(|near| near.iter().all(|v| (0..COLUMN_EDGE).contains(v)))
            .filter(|&near| self.blocks(points, near, inside) > 0)
            .count();
        (blocks, if held < RIM { 0 } else { blocks })
    }

    /// How much lower the ground lies at the block column `(x, z)`, and its plate's lowest and highest
    /// block.
    #[cfg(test)]
    pub(super) fn plate_at(&self, [x, z]: [i32; 2], inside: f64) -> (i32, Option<(i32, i32)>) {
        let origin = column_origin(x, z);
        let within = [x - origin[0], z - origin[1]];
        let (sunk, plate) = self.plate(&self.points(origin), within, inside);
        (sunk, self.slab.plate(plate, None))
    }

    /// The plate's blocks at the block column `x` and `z` into a map column of `points`, `inside`
    /// how deep its cell's ramp has it there.
    fn blocks(&self, points: &Points, [x, z]: [i32; 2], inside: f64) -> i32 {
        // Both within the map column: the conversions are exact.
        let (i, j) = ((x / STEP) as usize, (z / STEP) as usize);
        let part = |v: i32| (v % STEP) as f32 / STEP as f32;
        let (tx, tz) = (part(x), part(z));
        let along = |j: usize| points[i][j] + (points[i + 1][j] - points[i][j]) * tx;
        let thick = f64::from(along(j) + (along(j + 1) - along(j)) * tz);
        let [from, to] = self.rim;
        let left = ((inside - from) / (to - from)).clamp(0.0, 1.0);
        // At most the slab's most: the conversion is exact.
        ((thick * left).floor() as i32).clamp(0, self.slab.most)
    }

    /// The ramp of the square that holds the block column `(x, z)`.
    fn spiral(&self, ctx: &GroundCtx<'_>, x: i32, z: i32) -> Option<Spiral> {
        let row = &self.ramps;
        let cell = [x, z].map(|v| v.div_euclid(row.cell));
        let made = ctx.stamp(RAMPS, cell, || {
            let lattice = Lattice {
                cell: row.cell,
                jitter: 1.0,
                salt: mix(ctx.ground.seed ^ RAMPS),
            };
            let between =
                |k: u64, [low, high]: [f64; 2]| low + (high - low) * lattice.draw(cell, k);
            let (thick, outer) = (between(2, row.thick), between(4, row.outer));
            let side = f64::from(row.cell);
            let along = |axis: usize| {
                let room = side - 2.0 * outer;
                f64::from(cell[axis]) * side + outer + room * lattice.draw(cell, axis as u64)
            };
            let centre = [along(0), along(1)];
            let climb = thick + between(5, row.gap);
            helix::clear_of_starts(ctx, centre, outer).then(|| Spiral {
                centre,
                climb,
                thick,
                inner: between(3, row.inner),
                outer,
                hand: if lattice.draw(cell, 6) < 0.5 {
                    1.0
                } else {
                    -1.0
                },
                phase: climb * lattice.draw(cell, 7),
                high: row.high,
                taper: row.taper,
            })
        });
        made.map(|made| *made)
    }
}

/// What a ramp makes of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Made {
    Nothing,
    Stone,
    /// Air where a plate would lie.
    Hole,
}

impl Spiral {
    /// The column's distance from its axis.
    fn away(&self, x: i32, z: i32) -> f64 {
        let (dx, dz) = (f64::from(x) - self.centre[0], f64::from(z) - self.centre[1]);
        (dx * dx + dz * dz).sqrt()
    }

    /// The `y` of its middle over the block column `(x, z)`, modulo its climb.
    fn middle(&self, x: i32, z: i32) -> f64 {
        let (dx, dz) = (f64::from(x) - self.centre[0], f64::from(z) - self.centre[1]);
        let turn = detmath::atan2(dz, dx) / std::f64::consts::TAU;
        self.phase + self.hand * turn * self.climb
    }

    /// What it makes of the block at `y` of the block column `(x, z)`, `r` from its axis and its
    /// middle at `middle`; `inside` how deep the land's cell has the column.
    fn at(&self, [x, y, z]: [i32; 3], r: f64, middle: f64, inside: f64) -> Made {
        let [from, to] = self.taper;
        let over = f64::from(y);
        let t = ((to - over) / (to - from)).min(1.0);
        let inner = self.inner * t;
        let across = (r / inner)
            .min(1.0 - (r - inner) / ((self.outer - inner) * t))
            .min(t);
        let strength = 5.0 * inside * across;
        if strength <= 1.0 {
            return Made::Nothing;
        }
        let off = over - middle;
        let off = (off - self.climb * (off / self.climb).round()).abs();
        let through = (self.thick / 2.0 - off + 0.5).clamp(0.0, 1.0);
        let crumbled = 0.95 + 0.05 * simplex3(f64::from(x), over, f64::from(z));
        if strength * t * through * crumbled > 1.0 {
            Made::Stone
        } else if over > from {
            Made::Hole
        } else {
            Made::Nothing
        }
    }
}

impl Shape for Uplands {
    /// The low ground, without its dips: the plates never enter the blend.
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        // Block coordinates of a world are well within an f32's whole numbers.
        f64::from(self.height.at(x as f32, z as f32)) - 0.5
    }

    /// The plate's thickness in `extra`, the ground as many blocks lower. Around the spawn it eases
    /// into the arrival's.
    fn settle(&self, at: &SettleAt<'_>) -> Settled {
        let plain = Settled::plain(at.blended);
        let origin = column_origin(at.x, at.z);
        let made = (at.ctx).stamp(PLATES, origin, || Some(self.points(origin)));
        let points = made.map_or_else(|| self.points(origin), |made| *made);
        let within = [at.x - origin[0], at.z - origin[1]];
        let (mut sunk, mut plate) = self.plate(&points, within, at.inside());
        if at.plateau < 1.0 {
            let arrival = f64::from(self.slab.arrival);
            let eased = arrival + at.plateau * (f64::from(plate) - arrival);
            // Between the two thicknesses: the conversion is exact.
            plate = (eased + 0.5).floor() as i32;
            sunk = plate;
        }
        Settled {
            height: plain.height - sunk,
            // Within the slab's most: the conversion is exact.
            extra: plate as u32,
            ..plain
        }
    }

    /// Bare stone; the plate over it as a `level` run, grass where it reaches the plates' middle; the
    /// ramp's turns, and its hole in the plate.
    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let (x, z) = (at.x, at.z);
        let mut layers = Layers::plain(self.stone, self.stone, 1, self.stone);
        let ctx = at.ctx();
        // Eight bits: the conversion is exact.
        let mut plate = self
            .slab
            .plate((at.natural.extra & THICKNESS) as i32, at.upper);
        let spiral = (self.spiral(&ctx, x, z)).filter(|spiral| spiral.away(x, z) < spiral.outer);
        let mut turns: Vec<(i32, i32)> = Vec::new();
        if let Some(spiral) = spiral {
            let (r, middle) = (spiral.away(x, z), spiral.middle(x, z));
            // It stands where the land does; the official one's last blocks past the outline are left out.
            let made = |y: i32| spiral.at([x, y, z], r, middle, 1.0);
            for y in at.height + 1..=spiral.high {
                match made(y) {
                    Made::Stone => match turns.last_mut() {
                        Some((_, high)) if *high == y - 1 => *high = y,
                        _ => turns.push((y, y)),
                    },
                    Made::Hole if plate.is_some_and(|(low, high)| (low..=high).contains(&y)) => {
                        plate = None;
                    }
                    Made::Hole | Made::Nothing => {}
                }
            }
        }
        let grassed = |add: Add, high: i32| Add {
            top: if high >= self.slab.mid {
                self.grass
            } else {
                self.stone
            },
            ..add
        };
        // A turn in a plate is part of it.
        if let Some((low, high)) = plate
            && let Some(add) = Add::of(low, high, self.stone, true)
        {
            turns.retain(|&(from, to)| from < low || to > high);
            layers.push_add(grassed(add, high));
        }
        // From the plates down: what finds no room lies deepest.
        for &(low, high) in turns.iter().rev() {
            if let Some(add) = Add::of(low, high, self.stone, false) {
                layers.push_add(grassed(add, high));
            }
        }
        layers
    }

    fn upper(&self, natural: &Natural) -> Option<i32> {
        // Eight bits: the conversion is exact.
        let blocks = (natural.extra & THICKNESS) as i32;
        (blocks > 0).then(|| self.slab.top(blocks))
    }

    /// The upper level for a floor at plate height or over it, the floor's below.
    fn pad_level(&self, _: &Natural, floor: i32) -> Level {
        if floor >= self.slab.bottom(self.slab.most) {
            Level::Upper
        } else {
            Level::Base
        }
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    fn base(&self) -> f64 {
        self.base
    }

    fn base_at(&self, x: i32, z: i32) -> f64 {
        self.field(x, z, 0.0)
    }

    /// The top of the arrival's plate.
    fn spawn_floor(&self, _: &SettleAt<'_>) -> Option<i32> {
        Some(self.slab.top(self.slab.arrival))
    }

    fn plants(&self, level: Level) -> Option<&'static [Plant]> {
        let plants = self.row.plants.as_ref()?;
        Some(match level {
            Level::Base => &plants.lower,
            Level::Upper => &plants.upper,
        })
    }

    /// Lots keep off the ramps' discs.
    fn reserved(&self, ctx: &GroundCtx<'_>, low: [i32; 2], high: [i32; 2]) -> bool {
        let corners = |axis: usize| [low[axis], high[axis]];
        corners(0).into_iter().any(|x| {
            corners(1).into_iter().any(|z| {
                (self.spiral(ctx, x, z)).is_some_and(|spiral| {
                    // The box's column nearest the axis, which lies in its square: the conversions
                    // are exact after the floor.
                    let near = |axis: usize| {
                        (spiral.centre[axis].floor() as i32).clamp(low[axis], high[axis])
                    };
                    spiral.away(near(0), near(1)) <= spiral.outer + 2.0
                })
            })
        })
    }

    fn version(&self) -> u32 {
        super::version()
    }

    fn floods(&self) -> bool {
        false
    }

    fn shore(&self) -> Option<Cell> {
        None
    }

    fn tunnels(&self) -> f64 {
        self.row.tunnels()
    }
}
