//! What lies open in a land: its caves, and the hollows that hold its rivers, lakes and lava. None of
//! it is shifted: it lies at the same place in every world, and only the hill over it is another.

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::ramp::{Line, LineRow, Ramp};
use crate::adventure::shapes::LiquidKind;
use crate::adventure::shapes::toolbox::noise::{Curve, Sampler, clamp01};

/// A sum of ramps at the block column `(x, z)`.
fn sum(ramps: &[Sampler], x: f32, z: f32) -> f32 {
    ramps.iter().map(|ramp| ramp.eval2(x, z)).sum()
}

/// `ramps` at the same place in every world.
fn fixed(ramps: &[Ramp]) -> Result<Vec<Sampler>, String> {
    ramps.iter().map(Ramp::fixed).collect()
}

/// A land's caves.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum CavesRow {
    Lens(Box<LensRow>),
    Balls(Box<BallsRow>),
}

/// Caves like balls near one height, as wide as a noise runs over a level.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BallsRow {
    /// The `y` of a ball's middle.
    centre: Ramp,
    /// How far its noise runs over the level, 0 to 1 at the widest: a radius holds where that is
    /// more than the smoothstep of it over `radius`.
    open: Ramp,
    /// The widest radius, in blocks.
    radius: f32,
}

/// Balls.
#[derive(Debug, Clone)]
pub(super) struct Balls {
    centre: Sampler,
    open: Sampler,
    radius: f32,
}

impl Balls {
    fn new(row: &BallsRow) -> Result<Self, String> {
        Ok(Self {
            centre: row.centre.fixed()?,
            open: row.open.fixed()?,
            radius: row.radius,
        })
    }

    /// The ball at the block column `(x, z)`: its lowest and its highest air.
    fn at(&self, x: i32, z: i32) -> Option<(i32, i32)> {
        let (x, z) = (x as f32, z as f32);
        let open = self.open.eval2(x, z);
        if open <= 0.0 {
            return None;
        }
        let holds = |r: i32| open > Curve::Smoothstep.at(r as f32 / self.radius);
        // A few tens at most: the conversions are exact.
        let r = (1..=self.radius as i32)
            .take_while(|&r| holds(r))
            .last()
            .unwrap_or(0);
        let centre = self.centre.eval2(x, z).floor() as i32;
        Some((centre - r, centre + r))
    }
}

/// A lens of caves: a floor and a ceiling that hang under the hill. None of it is shifted: a cave
/// lies at the same place in every world, and only the hill over it is another.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LensRow {
    /// Where it opens and how wide, 0 to 1.
    open: Ramp,
    /// The regions that hold caves, 0 to 1: how much of `open` is left.
    region: Option<Ramp>,
    ceiling: SideRow,
    floor: SideRow,
    /// How far over the middle between ceiling and floor the lens closes.
    shift: f32,
    /// What lifts it to the surface here and there.
    lift: Option<Lift<Ramp>>,
}

/// A side of a lens: how it lies under the hill, and its roughness.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SideRow {
    level: Level,
    rough: Vec<Ramp>,
}

/// How deep a side lies under the hill.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Level {
    /// `depth` under it up to `knee`; over that it rises by `width` at most.
    Soft { knee: f32, depth: f32, width: f32 },
    /// Measured: heights of the hill and the depth under each, straight between them and on past
    /// the last.
    Measured { below: Vec<(f32, f32)> },
}

impl Level {
    /// Its `y` under a hill of height `h`.
    fn at(&self, h: f32) -> f32 {
        match self {
            &Self::Soft { knee, depth, width } => {
                let over = h - knee;
                let eased = if over <= 0.0 {
                    over
                } else {
                    width * over / (width + over)
                };
                knee - depth + eased
            }
            Self::Measured { below } => {
                let next = (1..below.len() - 1).find(|&k| h <= below[k].0);
                let next = next.unwrap_or(below.len() - 1);
                let ((h0, d0), (h1, d1)) = (below[next - 1], below[next]);
                h - (d0 + (d1 - d0) * ((h - h0) / (h1 - h0)).max(0.0))
            }
        }
    }
}

/// The lift where `noise` is low: of the way from the lens' floor to `over` blocks above the
/// hill, `ceiling - fall * n` for the ceiling and `floor - fall * n` mirrored by the power `curve`
/// for the floor, neither under 0.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lift<N> {
    noise: N,
    /// Whether `n` is the noise squared.
    #[serde(default)]
    squared: bool,
    ceiling: f32,
    floor: f32,
    fall: f32,
    curve: f32,
    over: f32,
    /// How much of the floor's roughness the way holds.
    #[serde(default = "one")]
    rough: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone)]
struct Side {
    level: Level,
    rough: Vec<Sampler>,
}

impl Side {
    fn new(row: &SideRow) -> Result<Self, String> {
        if let Level::Measured { below } = &row.level
            && !(below.len() > 1 && below.is_sorted_by(|a, b| a.0 < b.0))
        {
            return Err("a measured level is two heights or more, rising".to_owned());
        }
        Ok(Self {
            level: row.level.clone(),
            rough: fixed(&row.rough)?,
        })
    }
}

/// The caves of a land.
#[derive(Debug, Clone)]
pub(super) enum Caves {
    Lens(Box<Lens>),
    Balls(Balls),
}

impl Caves {
    pub(super) fn new(row: &CavesRow) -> Result<Self, String> {
        Ok(match row {
            CavesRow::Lens(row) => Self::Lens(Box::new(Lens::new(row)?)),
            CavesRow::Balls(row) => Self::Balls(Balls::new(row)?),
        })
    }

    /// The cave under the block column `(x, z)` whose top block lies at `top`: its lowest and its
    /// highest air, if it lies there.
    pub(super) fn at(&self, x: i32, z: i32, top: i32) -> Option<(i32, i32)> {
        match self {
            Self::Lens(lens) => lens.at(x, z, top),
            Self::Balls(balls) => balls.at(x, z),
        }
    }
}

/// A lens.
#[derive(Debug, Clone)]
pub(super) struct Lens {
    open: Sampler,
    region: Option<Sampler>,
    ceiling: Side,
    floor: Side,
    shift: f32,
    lift: Option<Lift<Sampler>>,
}

impl Lens {
    pub(super) fn new(row: &LensRow) -> Result<Self, String> {
        let lift = |lift: &Lift<Ramp>| -> Result<Lift<Sampler>, String> {
            Ok(Lift {
                noise: lift.noise.fixed()?,
                squared: lift.squared,
                ceiling: lift.ceiling,
                floor: lift.floor,
                fall: lift.fall,
                curve: lift.curve,
                over: lift.over,
                rough: lift.rough,
            })
        };
        Ok(Self {
            open: row.open.fixed()?,
            region: (row.region.as_ref()).map(Ramp::fixed).transpose()?,
            ceiling: Side::new(&row.ceiling)?,
            floor: Side::new(&row.floor)?,
            shift: row.shift,
            lift: row.lift.as_ref().map(lift).transpose()?,
        })
    }

    /// The lens under the block column `(x, z)` whose top block lies at `top`: its lowest and its
    /// highest air, if it lies there.
    pub(super) fn at(&self, x: i32, z: i32, top: i32) -> Option<(i32, i32)> {
        let (x, z, h) = (x as f32, z as f32, top as f32);
        // The region is held to 0..1 and the opening only after it: over 1 it makes up for a
        // region's edge.
        let region = (self.region.as_ref()).map_or(1.0, |region| clamp01(region.eval2(x, z)));
        if region <= 0.0 {
            return None;
        }
        let open = clamp01(self.open.eval2(x, z) * region);
        if open <= 0.0 {
            return None;
        }
        let (high, low) = (self.ceiling.level.at(h), self.floor.level.at(h));
        let pinch = (high + low) / 2.0 + self.shift;
        let rough = sum(&self.floor.rough, x, z);
        let mut ceiling = pinch + open * (high + sum(&self.ceiling.rough, x, z) - pinch);
        let mut floor = pinch + open * (low + rough - pinch);
        if let Some(lift) = &self.lift {
            let n = lift.noise.eval2(x, z);
            let fall = lift.fall * if lift.squared { n * n } else { n };
            let span = h + lift.over + lift.rough * rough - floor;
            if lift.ceiling > fall {
                ceiling += (lift.ceiling - fall) * span;
            }
            if lift.floor > fall {
                let t = clamp01(lift.floor - fall);
                floor += Curve::Mirror(lift.curve).at(t) * span;
            }
        }
        // Within a column's heights, or the lens is left out: the conversions are exact.
        let (floor, ceiling) = ((floor + 0.5).floor() as i32, (ceiling + 0.5).floor() as i32);
        (floor <= ceiling).then_some((floor, ceiling))
    }
}

/// A hollow: a winding line, a ring of spirals or a round crater cut into the ground, open up to
/// one height and filled with a liquid up to another.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HollowRow {
    /// How far off its middle a column lies.
    line: LineRow,
    /// The bed's `y` up to so far off its middle, rising outward: past the last it holds none.
    beds: Vec<(f32, i32)>,
    /// What its shallower beds are laid up with from the deepest one's level; what the ground held
    /// there where it is left out.
    #[serde(default, deserialize_with = "crate::adventure::yaml_cell_or_none")]
    mud: Option<Cell>,
    /// What stands in it, and up to which `y`.
    fill: LiquidKind,
    level: i32,
    /// How high it is open.
    open: Open,
}

/// How high a hollow is open so far off its middle.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum Open {
    /// Up to so far off its middle, its highest air's `y`: farther in higher. Measured.
    Steps(Vec<(f32, i32)>),
    /// At each `y` up to `high` as far off as `least + more ((under - y) / over)^4`.
    Bowl {
        least: f32,
        more: f32,
        under: f32,
        over: f32,
        high: i32,
    },
}

impl Open {
    /// The highest air `off` its middle, `low` the lowest.
    fn top(&self, off: f32, low: i32) -> i32 {
        match self {
            Self::Steps(steps) => (steps.iter().rev())
                .find(|(within, _)| off < *within)
                .map_or(low - 1, |&(_, high)| high),
            &Self::Bowl {
                least,
                more,
                under,
                over,
                high,
            } => (low..=high)
                .take_while(|&y| {
                    let part = (under - y as f32) / over;
                    off < least + more * (part * part * part * part)
                })
                .last()
                .unwrap_or(low - 1),
        }
    }
}

/// A hollow.
#[derive(Debug, Clone)]
pub(super) struct Hollow {
    line: Line,
    beds: Vec<(f32, i32)>,
    mud: Option<Cell>,
    pub(super) fill: LiquidKind,
    pub(super) level: i32,
    open: Open,
}

impl Hollow {
    pub(super) fn new(row: &HollowRow) -> Result<Self, String> {
        Ok(Self {
            line: Line::fixed(&row.line)?,
            beds: row.beds.clone(),
            mud: row.mud,
            fill: row.fill,
            level: row.level,
            open: row.open.clone(),
        })
    }

    /// The mud on the bed of the block column `(x, z)`, if it lies there: its lowest and highest
    /// block and its cell.
    pub(super) fn mud(&self, x: i32, z: i32) -> Option<(i32, i32, Cell)> {
        let cell = self.mud?;
        let off = self.line.off(x as f32, z as f32);
        let &(_, bed) = self.beds.iter().find(|(within, _)| off < *within)?;
        let low = self.beds.first()?.1 + 1;
        (low <= bed).then_some((low, bed, cell))
    }

    /// The hollow under the block column `(x, z)`, if it lies there: its lowest and its highest
    /// air, its liquid counted as air. `held` under 1 draws it in.
    pub(super) fn at(&self, x: i32, z: i32, held: f32) -> Option<(i32, i32)> {
        if held <= 0.0 {
            return None;
        }
        let off = self.line.off(x as f32, z as f32) / held;
        let &(_, bed) = self.beds.iter().find(|(within, _)| off < *within)?;
        let low = bed + 1;
        let high = self.open.top(off, low).max(self.level);
        (high >= low).then_some((low, high))
    }
}
