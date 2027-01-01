//! A land's height: an expression of ramps, read from its row.

use serde::{Deserialize, Deserializer};
use serde_norway::Value;

use super::ramp::{Line, LineRow, Ramp};
use crate::adventure::shapes::toolbox::noise::{Curve, Sampler, clamp01};

/// How much steeper than its noise a mesa's second surface is stretched, in every land.
const STRETCH: f32 = 115.0 / 41.0;

/// An expression as a row writes it: a number, a ramp, or one of [`Joined`] by its tag.
#[derive(Debug, Clone)]
pub(super) enum ExprRow {
    Number(f32),
    Ramp(Box<Ramp>),
    Joined(Box<Joined>),
}

impl<'de> Deserialize<'de> for ExprRow {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let read = match value {
            Value::Number(_) => serde_norway::from_value(value).map(Self::Number),
            Value::Tagged(_) => serde_norway::from_value(value).map(Self::Joined),
            _ => serde_norway::from_value(value).map(Self::Ramp),
        };
        read.map_err(serde::de::Error::custom)
    }
}

/// What joins expressions.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Joined {
    Sum(Vec<ExprRow>),
    Times(Vec<ExprRow>),
    /// The highest of them.
    Highest(Vec<ExprRow>),
    /// A second surface, stretched away from `pivot` until its high parts break through the ground:
    /// `pivot + 115/41 (surface - pivot) push³`.
    Mesa {
        pivot: f32,
        surface: Ramp,
        push: Option<Ramp>,
        /// What the push is at least.
        #[serde(default)]
        least: f32,
    },
    /// 0 up to `from`, 1 from `to` on, a smoothstep between.
    Rise {
        of: Ramp,
        from: f32,
        to: f32,
    },
    /// One land after another along `by`, each edge between two of them laid out from where the
    /// first ends to where the second begins.
    Across {
        by: Ramp,
        lands: Vec<ExprRow>,
        edges: Vec<Edge>,
    },
    /// A river bed in flat ground: `bed` in its middle, a round `rise` more at its edge, `bank`
    /// past it.
    River {
        line: LineRow,
        bed: f32,
        rise: f32,
        bank: f32,
    },
}

/// Where two lands meet along a noise: the first one's share is the curve of how far off `to` the
/// noise still is, 1 at `from`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edge {
    from: f32,
    to: f32,
    curve: Curve,
}

impl ExprRow {
    /// About the middle of what it gives: of the highest, the first.
    pub(super) fn middle(&self) -> f32 {
        match self {
            Self::Number(number) => *number,
            Self::Ramp(ramp) => ramp.middle(),
            Self::Joined(joined) => match &**joined {
                Joined::Sum(all) => all.iter().map(Self::middle).sum(),
                Joined::Times(all) => all.iter().map(Self::middle).product(),
                Joined::Highest(all) => all.first().map_or(0.0, Self::middle),
                Joined::Mesa { pivot, .. } => *pivot,
                Joined::Rise { .. } => 0.5,
                Joined::Across { lands, .. } => lands.last().map_or(0.0, Self::middle),
                Joined::River { bank, .. } => *bank,
            },
        }
    }
}

/// An expression of a world: its ramps at the world's offsets.
#[derive(Debug, Clone)]
pub(super) enum Expr {
    Number(f32),
    Ramp(Sampler),
    Sum(Vec<Self>),
    Times(Vec<Self>),
    Highest(Vec<Self>),
    Mesa(Box<Mesa>),
    Rise(Box<(Sampler, f32, f32)>),
    Across(Box<Across>),
    River(Box<River>),
}

#[derive(Debug, Clone)]
pub(super) struct Mesa {
    pivot: f32,
    surface: Sampler,
    push: Option<Sampler>,
    least: f32,
    /// The most the stretched surface rises for a block over the pivot, under the highest push.
    steepest: f32,
}

#[derive(Debug, Clone)]
pub(super) struct Across {
    by: Sampler,
    lands: Vec<Expr>,
    edges: Vec<Edge>,
}

#[derive(Debug, Clone)]
pub(super) struct River {
    line: Line,
    bed: f32,
    rise: f32,
    bank: f32,
}

impl Expr {
    /// `row` with each of its ramps, as they stand in it, moved by the next of `offset`'s offsets.
    pub(super) fn new(row: &ExprRow, offset: &mut dyn FnMut() -> [f32; 2]) -> Result<Self, String> {
        let joined = match row {
            ExprRow::Number(number) => return Ok(Self::Number(*number)),
            ExprRow::Ramp(ramp) => return Ok(Self::Ramp(ramp.sampler(offset())?)),
            ExprRow::Joined(joined) => &**joined,
        };
        let mut all = |rows: &[ExprRow]| -> Result<Vec<Self>, String> {
            rows.iter().map(|row| Self::new(row, offset)).collect()
        };
        Ok(match joined {
            Joined::Sum(rows) => Self::Sum(all(rows)?),
            Joined::Times(rows) => Self::Times(all(rows)?),
            Joined::Highest(rows) => Self::Highest(all(rows)?),
            Joined::Mesa {
                pivot,
                surface,
                push,
                least,
            } => Self::Mesa(Box::new(Mesa {
                pivot: *pivot,
                surface: surface.sampler(offset())?,
                push: (push.as_ref())
                    .map(|push| push.sampler(offset()))
                    .transpose()?,
                least: *least,
                steepest: {
                    let most = (push.as_ref()).map_or(1.0, |push| push.most().max(*least));
                    STRETCH * most * most * most
                },
            })),
            Joined::Rise { of, from, to } => {
                Self::Rise(Box::new((of.sampler(offset())?, *from, *to)))
            }
            Joined::Across { by, lands, edges } => {
                if edges.len() + 1 != lands.len() {
                    return Err("across: an edge between each two lands".to_owned());
                }
                let by = by.sampler(offset())?;
                Self::Across(Box::new(Across {
                    by,
                    lands: (lands.iter().map(|row| Self::new(row, offset)))
                        .collect::<Result<_, _>>()?,
                    edges: edges.clone(),
                }))
            }
            Joined::River {
                line,
                bed,
                rise,
                bank,
            } => Self::River(Box::new(River {
                line: Line::new(line, offset)?,
                bed: *bed,
                rise: *rise,
                bank: *bank,
            })),
        })
    }

    /// Its value at the block column `(x, z)`: of a land's height, the top block is the floor.
    pub(super) fn at(&self, x: f32, z: f32) -> f32 {
        match self {
            Self::Number(number) => *number,
            Self::Ramp(ramp) => ramp.eval2(x, z),
            Self::Sum(all) => all.iter().map(|each| each.at(x, z)).sum(),
            Self::Times(all) => all.iter().map(|each| each.at(x, z)).product(),
            Self::Highest(all) => {
                (all.iter()).fold(f32::NEG_INFINITY, |high, each| each.over(x, z, high))
            }
            Self::Mesa(mesa) => mesa.over(x, z, f32::NEG_INFINITY),
            Self::Rise(rise) => {
                let (of, from, to) = &**rise;
                Curve::Smoothstep.at(clamp01((of.eval2(x, z) - from) / (to - from)))
            }
            Self::Across(across) => across.at(x, z),
            Self::River(river) => {
                let off = river.line.off(x, z);
                if off < 1.0 {
                    river.bed + (river.rise * off * off).round()
                } else {
                    river.bank
                }
            }
        }
    }

    /// The higher of `high` and its value.
    fn over(&self, x: f32, z: f32, high: f32) -> f32 {
        match self {
            Self::Mesa(mesa) => mesa.over(x, z, high),
            _ => high.max(self.at(x, z)),
        }
    }
}

impl Mesa {
    fn over(&self, x: f32, z: f32, high: f32) -> f32 {
        let over = self.surface.eval2(x, z) - self.pivot;
        // Where it can't break through at its steepest, the push needn't be read.
        if self.pivot + self.steepest * over.max(0.0) <= high {
            return high;
        }
        let push = (self.push.as_ref()).map_or(1.0, |push| push.eval2(x, z).max(self.least));
        high.max(self.pivot + STRETCH * over * (push * push * push))
    }
}

impl Across {
    fn at(&self, x: f32, z: f32) -> f32 {
        let by = self.by.eval2(x, z);
        // The edges rise along `by`.
        let past = self.edges.partition_point(|edge| edge.to <= by);
        let land = |at: usize| self.lands[at].at(x, z);
        match self.edges.get(past).filter(|edge| edge.from < by) {
            None => land(past),
            Some(edge) => {
                let (first, second) = (land(past), land(past + 1));
                let share = edge.curve.at((edge.to - by) / (edge.to - edge.from));
                second + (first - second) * share
            }
        }
    }
}
