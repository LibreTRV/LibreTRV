//! What the formulas are made of: a noise pushed through a curve onto a range, a land's height of
//! a few of them, and its lens of caves.

use serde::Deserialize;

use crate::adventure::shapes::toolbox::noise::{Curve, Flow, Node, Sampler, Simplex, clamp01};

/// How much steeper than its noise a mesa's second surface is stretched, in every land.
const STRETCH: f32 = 115.0 / 41.0;

/// `ramp(noise, low, high, curve)`: one of the four noises, stretched along x and z, moved to
/// 0..1, bent by the curve and laid onto `to`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ramp {
    /// Simplex noise: its octaves and its stretch along x and z.
    noise: Option<(i32, f32, f32)>,
    /// Simplex noise with turned gradients.
    flow: Option<(u8, f32, f32)>,
    /// Half the distance to the nearest of scattered points: its stretch.
    cell: Option<(f32, f32)>,
    /// The squared distance to the nearest of one point a box: its stretch.
    cell2d: Option<(f32, f32)>,
    /// How much finer and how much weaker each further octave is, where not as usual (2.1379 and
    /// 1.88).
    octaves: Option<(f32, f32)>,
    to: (f32, f32),
    #[serde(default)]
    curve: Curve,
}

impl Ramp {
    /// The ramp as the exe's `sampler` node, its input moved by `offset` blocks.
    fn sampler(&self, offset: [f32; 2]) -> Result<Sampler, String> {
        let (finer, weaker) = self.octaves.unwrap_or({
            let usual = Simplex::default();
            (usual.lacunarity, usual.divisor)
        });
        let (node, (x, z)) = match (&self.noise, &self.flow, &self.cell, &self.cell2d) {
            (&Some((octaves, x, z)), None, None, None) => {
                let noise = Simplex {
                    octaves,
                    divisor: weaker,
                    lacunarity: finer,
                };
                (Node::Simplex(noise), (x, z))
            }
            (None, &Some((octaves, x, z)), None, None) => {
                (Node::Flow(Flow::new(octaves, finer, weaker)), (x, z))
            }
            (None, None, &Some(stretch), None) => (Node::Cellular3, stretch),
            (None, None, None, &Some(stretch)) => (Node::Cellular2, stretch),
            _ => return Err("a ramp is of one noise, flow, cell or cell2d".to_owned()),
        };
        let mut ramp = Sampler::new(node)
            .out(self.to.0, self.to.1)
            .offset(offset)
            .curve(self.curve);
        ramp.scale = [x, z];
        Ok(ramp)
    }
}

/// A land's formulas: a row of data/shapes/formulas.yaml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::adventure::shapes) struct LandRow {
    pub(super) shifted: ShiftedRow,
    pub(super) fixed: FixedRow,
    /// Whether its ground under water shows its soil.
    #[serde(default)]
    pub(super) bare_beds: bool,
    /// Whether its family's wedge reaches as deep under the soil, not under the top.
    #[serde(default)]
    pub(super) wedge_under_soil: bool,
}

/// A land's layers that lie at the same place in every world.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FixedRow {
    pub(super) sand: Option<SandRow>,
    pub(super) caves: Option<CavesRow>,
}

/// A land's caves.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum CavesRow {
    Lens(Box<LensRow>),
    Balls(BallsRow),
}

/// A sum of ramps at the block column `(x, z)`.
fn sum(ramps: &[Sampler], x: f32, z: f32) -> f32 {
    ramps.iter().map(|ramp| ramp.eval2(x, z)).sum()
}

/// `ramps` at the offsets `offset` gives, one after another.
fn samplers(ramps: &[Ramp], offset: &mut dyn FnMut() -> [f32; 2]) -> Result<Vec<Sampler>, String> {
    ramps.iter().map(|ramp| ramp.sampler(offset())).collect()
}

/// A land's layers that every world moves by offsets of its own.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ShiftedRow {
    /// The rolling ground, a sum.
    ground: Vec<Ramp>,
    mesa: Option<MesaRow>,
}

impl ShiftedRow {
    /// The middle of the rolling ground's range.
    pub(super) fn middle(&self) -> f64 {
        let middle = |ramp: &Ramp| f64::from(ramp.to.0 + ramp.to.1) / 2.0;
        self.ground.iter().map(middle).sum()
    }
}

/// A second surface, stretched away from `pivot` until its high parts break through the ground:
/// `pivot + 115/41 (surface - pivot) push³`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct MesaRow {
    pivot: f32,
    surface: Ramp,
    push: Option<Ramp>,
    /// What the push is at least.
    #[serde(default)]
    least: f32,
}

/// Sand that holds the ground up to its own level.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SandRow {
    level: Ramp,
    /// Where it lies: none under 0, the level from 0, `lift` blocks more from 1.
    dunes: Ramp,
    lift: f32,
    /// How far around a footprint the floor eases from the ground under it, in blocks.
    pub(super) keep_out: i32,
}

#[derive(Debug, Clone)]
struct Mesa {
    pivot: f32,
    surface: Sampler,
    push: Option<Sampler>,
    least: f32,
    /// The most the stretched surface rises for a block over the pivot, under the highest push.
    steepest: f32,
}

/// A land's height.
#[derive(Debug, Clone)]
pub(super) struct Height {
    ground: Vec<Sampler>,
    mesa: Option<Mesa>,
}

impl Height {
    /// The height of `row`, each of its layers moved by the next of `offset`'s offsets.
    pub(super) fn new(
        row: &ShiftedRow,
        offset: &mut dyn FnMut() -> [f32; 2],
    ) -> Result<Self, String> {
        let ground = samplers(&row.ground, offset)?;
        let mesa = match &row.mesa {
            Some(mesa) => Some(Mesa {
                pivot: mesa.pivot,
                surface: mesa.surface.sampler(offset())?,
                push: (mesa.push.as_ref())
                    .map(|push| push.sampler(offset()))
                    .transpose()?,
                least: mesa.least,
                steepest: {
                    // No curve that a push goes through passes its ends.
                    let most = mesa
                        .push
                        .as_ref()
                        .map_or(1.0, |push| push.to.0.max(push.to.1));
                    STRETCH * most * most * most
                },
            }),
            None => None,
        };
        Ok(Self { ground, mesa })
    }

    /// The height at the block column `(x, z)`: its top block is the floor of it.
    pub(super) fn at(&self, x: i32, z: i32) -> f32 {
        // Block coordinates of a world are well within an f32's whole numbers.
        let (x, z) = (x as f32, z as f32);
        let ground = sum(&self.ground, x, z);
        let Some(mesa) = &self.mesa else {
            return ground;
        };
        let over = mesa.surface.eval2(x, z) - mesa.pivot;
        // Where it can't break through at its steepest, the push needn't be read.
        if mesa.pivot + mesa.steepest * over.max(0.0) <= ground {
            return ground;
        }
        let push = (mesa.push.as_ref()).map_or(1.0, |push| push.eval2(x, z).max(mesa.least));
        ground.max(mesa.pivot + STRETCH * over * (push * push * push))
    }
}

/// Sand.
#[derive(Debug, Clone)]
pub(super) struct Sand {
    level: Sampler,
    dunes: Sampler,
    lift: f32,
}

impl Sand {
    pub(super) fn new(row: &SandRow) -> Result<Self, String> {
        Ok(Self {
            level: row.level.sampler([0.0; 2])?,
            dunes: row.dunes.sampler([0.0; 2])?,
            lift: row.lift,
        })
    }

    /// The highest sand of the block column `(x, z)`, if it holds any.
    pub(super) fn at(&self, x: i32, z: i32) -> Option<i32> {
        let (x, z) = (x as f32, z as f32);
        let dunes = self.dunes.eval2(x, z);
        if dunes < 0.0 {
            return None;
        }
        let top = self.level.eval2(x, z) + if dunes >= 1.0 { self.lift } else { 0.0 };
        // Within a column's heights: the conversion is exact.
        Some(top.floor() as i32)
    }
}

/// Caves like balls near one height, as wide as a noise runs over a level: fixed as a lens is.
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
            centre: row.centre.sampler([0.0; 2])?,
            open: row.open.sampler([0.0; 2])?,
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
    lift: Lift<Ramp>,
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
/// for the floor.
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
            rough: samplers(&row.rough, &mut || [0.0; 2])?,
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
    lift: Lift<Sampler>,
}

impl Lens {
    pub(super) fn new(row: &LensRow) -> Result<Self, String> {
        let lift = &row.lift;
        Ok(Self {
            open: row.open.sampler([0.0; 2])?,
            region: (row.region.as_ref())
                .map(|region| region.sampler([0.0; 2]))
                .transpose()?,
            ceiling: Side::new(&row.ceiling)?,
            floor: Side::new(&row.floor)?,
            shift: row.shift,
            lift: Lift {
                noise: lift.noise.sampler([0.0; 2])?,
                squared: lift.squared,
                ceiling: lift.ceiling,
                floor: lift.floor,
                fall: lift.fall,
                curve: lift.curve,
                over: lift.over,
                rough: lift.rough,
            },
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
        let lift = &self.lift;
        let n = lift.noise.eval2(x, z);
        let fall = lift.fall * if lift.squared { n * n } else { n };
        if lift.ceiling > fall {
            let span = h + lift.over + lift.rough * rough - floor;
            ceiling += (lift.ceiling - fall) * span;
            let t = clamp01(lift.floor - fall);
            floor += Curve::Mirror(lift.curve).at(t) * span;
        }
        // Within a column's heights, or the lens is left out: the conversions are exact.
        let (floor, ceiling) = ((floor + 0.5).floor() as i32, (ceiling + 0.5).floor() as i32);
        (floor <= ceiling).then_some((floor, ceiling))
    }
}
