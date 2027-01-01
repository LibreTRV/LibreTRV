//! How the cells near a block column weigh in its height where official lands meet by their own
//! formulas ([`super::super::formula`]): the official blend, as Mi describes it. Each cell weighs
//! for itself, two of one land as much as two of two lands. Its weight is the smoothstep of `1/2 +
//! d/40`, `d` the distance to its warped outline, positive inside. That ramp is worked out every 4
//! blocks and laid out straight between. So a border reaches 20 blocks to each side.

use std::sync::{Arc, OnceLock};

use super::borders::{self, Pieces};
use crate::adventure::{AdventureGround, Sites};
use crate::columns::COLUMN_EDGE;
use crate::worldgen::smoothstep;

/// How far from its outline a cell's weight still changes, in blocks.
const REACH: f64 = 20.0;

/// The blocks between two points the ramps are worked out at, and the points along a map column.
const STEP: i32 = 4;
const POINTS: usize = (COLUMN_EDGE / STEP) as usize + 1;

/// How far a map column's block columns lie from its centre, in blocks, at most.
const HALF_DIAGONAL: f64 = 11.4;

/// A cell's ramp over a map column.
#[derive(Debug)]
struct Ramp {
    zone: Option<usize>,
    outline: Arc<Pieces>,
    /// By `x`, then `z`, each worked out when first read: a planner reads a block column here and
    /// there, and the outline is long.
    points: [[OnceLock<f64>; POINTS]; POINTS],
}

impl Ramp {
    /// The ramp at the block column `x` and `z` into the map column at `origin`.
    fn at(&self, origin: [i32; 2], x: i32, z: i32) -> f64 {
        // Both within the map column: the conversions are exact.
        let (i, j) = ((x / STEP) as usize, (z / STEP) as usize);
        let point = |i: usize, j: usize| {
            *self.points[i][j].get_or_init(|| {
                let at = |k: usize, axis: usize| f64::from(origin[axis] + STEP * k as i32);
                let depth = self.outline.depth([at(i, 0), at(j, 1)], REACH);
                0.5 + depth / (2.0 * REACH)
            })
        };
        let part = |v: i32| f64::from(v % STEP) / f64::from(STEP);
        let (tx, tz) = (part(x), part(z));
        let along = |j: usize| {
            let near = point(i, j);
            if x % STEP == 0 {
                near
            } else {
                near + (point(i + 1, j) - near) * tx
            }
        };
        let near = along(j);
        if z % STEP == 0 {
            near
        } else {
            near + (along(j + 1) - near) * tz
        }
    }
}

/// The cells that weigh in the map column at `origin`; none where one ground fills all of it.
#[derive(Debug)]
pub(crate) struct Weights {
    origin: [i32; 2],
    ramps: Vec<Ramp>,
}

/// What [`Weights::blend`] gives a block column.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Blended {
    pub(crate) height: f64,
    /// How far a cell of a ground without a formula reaches into the column: 0 to 1 on its outline.
    pub(crate) other: f64,
}

impl Weights {
    /// The weights over the map column at `origin`, `sites` the cells near it.
    pub(crate) fn of(ground: &AdventureGround, sites: &Sites, origin: [i32; 2]) -> Arc<Self> {
        let hexes = ground.site_hexes(origin);
        let centre = origin.map(|at| f64::from(at + COLUMN_EDGE / 2));
        let apart = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
        let nearest = (0..sites.len())
            .min_by(|&a, &b| apart(sites[a].at, centre).total_cmp(&apart(sites[b].at, centre)))
            .unwrap_or_default();
        let mine = sites[nearest];
        // The cells whose straight border with the nearest one's the warp may bring this near.
        let near = (0..sites.len()).filter(|&at| {
            at == nearest || {
                let site = sites[at].at;
                let border = (apart(site, centre) - apart(mine.at, centre))
                    / (2.0 * apart(site, mine.at).sqrt());
                border < REACH + borders::WARP_SHIFT + HALF_DIAGONAL
            }
        });
        if near.clone().all(|at| sites[at].zone == mine.zone) {
            return Arc::new(Self::over(origin, std::iter::empty()));
        }
        let cells = near.map(|at| (sites[at].zone, borders::pieces(ground, hexes[at])));
        Arc::new(Self::over(origin, cells))
    }

    /// The weights of `cells`, each its ground's index and its outline, over the map column at
    /// `origin`.
    pub(crate) fn over(
        origin: [i32; 2],
        cells: impl Iterator<Item = (Option<usize>, Arc<Pieces>)>,
    ) -> Self {
        let ramps = cells.map(|(zone, outline)| Ramp {
            zone,
            outline,
            points: Default::default(),
        });
        Self {
            origin,
            ramps: ramps.collect(),
        }
    }

    /// The cells that reach the block column `x` and `z` into the map column, each its ground and its
    /// ramp there: 1/2 on its outline, 1 from [`REACH`] blocks inside it, 0 from as far outside.
    pub(crate) fn ramps(&self, [x, z]: [i32; 2]) -> impl Iterator<Item = (Option<usize>, f64)> {
        (self.ramps.iter())
            .map(move |ramp| (ramp.zone, ramp.at(self.origin, x, z).clamp(0.0, 1.0)))
            .filter(|&(_, u)| u > 0.0)
    }

    /// The blend at the block column `x` and `z` into the map column, of the ground `own`: `field`
    /// gives a ground's height there, `formula` whether it is a formula's.
    pub(crate) fn blend(
        &self,
        [x, z]: [i32; 2],
        own: Option<usize>,
        mut field: impl FnMut(Option<usize>) -> f64,
        formula: impl Fn(Option<usize>) -> bool,
    ) -> Blended {
        let (mut sum, mut weights, mut other) = (0.0, 0.0, 0.0f64);
        for ramp in &self.ramps {
            let u = ramp.at(self.origin, x, z);
            if u > 0.0 {
                let weight = smoothstep(u);
                sum += weight * field(ramp.zone);
                weights += weight;
                if !formula(ramp.zone) {
                    other = other.max(u);
                }
            }
        }
        Blended {
            height: if weights > 0.0 {
                sum / weights
            } else {
                field(own)
            },
            other: (2.0 * other).min(1.0),
        }
    }
}
