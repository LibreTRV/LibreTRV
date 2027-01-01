//! `ramp(noise, low, high, curve)`, which every formula is made of.

use serde::Deserialize;

use crate::adventure::shapes::toolbox::noise::{
    Bomb, Curve, Flow, Node, Sampler, Simplex, Spiral, SpiralStyle,
};
use crate::adventure::shapes::toolbox::pattern::Pattern;

/// One noise, stretched along x and z, moved to 0..1, bent by the curve and laid onto `to`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ramp {
    /// Simplex noise: its octaves and its stretch along x and z.
    noise: Option<(i32, f32, f32)>,
    /// The octaves' absolute values added up: 0 is the ramp's middle.
    absnoise: Option<(i32, f32, f32)>,
    /// The same of the flat slice at 0 through the noise in space.
    absslice: Option<(i32, f32, f32)>,
    /// Simplex noise with turned gradients.
    flow: Option<(u8, f32, f32)>,
    /// Half the distance to the nearest of scattered points: its stretch.
    cell: Option<(f32, f32)>,
    /// How much farther the second nearest point lies: 0 on the cells' edges.
    edges: Option<(f32, f32)>,
    /// The squared distance to the nearest of one point a box: its stretch.
    cell2d: Option<(f32, f32)>,
    pinwheels: Option<Pinwheels>,
    /// A picture that repeats every so many blocks ([`Pattern`]).
    hexagons: Option<f32>,
    lumps: Option<f32>,
    passages: Option<f32>,
    /// How much finer and how much weaker each further octave is, where not as usual (2.1379 and
    /// 1.88).
    octaves: Option<(f32, f32)>,
    /// The side of the squares that hold one value, as a share of the stretch.
    squares: Option<f32>,
    to: (f32, f32),
    #[serde(default)]
    curve: Curve,
}

/// One centre at a random spot in each square of `size` blocks, each turned at random, with
/// spiral arms: `1 - distance / (reach size)` times the arms' value.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pinwheels {
    size: f32,
    /// How far a centre reaches, as a share of the size.
    #[serde(default = "one")]
    reach: f32,
    arms: f32,
    /// How far the arms wind over the size, in radians.
    twist: f32,
    /// The power of the arms' value.
    power: f32,
    /// What the arms stand on: their value runs from it to 1.
    #[serde(default)]
    from: f32,
    #[serde(default)]
    style: Arms,
}

/// What an arm is across: a sine's upper half, a sine without its sign, or a saw's tooth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Arms {
    #[default]
    Waves,
    Both,
    Saw,
}

fn one() -> f32 {
    1.0
}

impl Pinwheels {
    fn node(&self) -> Node {
        let arms = Spiral {
            radial: self.twist,
            abs: self.style == Arms::Both,
            exponent: self.power,
            max: 1.0,
            min: self.from,
            arms: self.arms,
            style: match self.style {
                Arms::Saw => SpiralStyle::Inwards,
                Arms::Waves | Arms::Both => SpiralStyle::Sin,
            },
        };
        Node::Bomb(Box::new(Bomb {
            radius: self.reach,
            ..Bomb::new(Node::Spiral(arms))
        }))
    }
}

impl Ramp {
    /// The ramp as the exe's `sampler` node, its input moved by `offset` blocks.
    pub(super) fn sampler(&self, offset: [f32; 2]) -> Result<Sampler, String> {
        let (node, [x, z]) = self.source()?;
        let mut ramp = Sampler::new(node)
            .out(self.to.0, self.to.1)
            .offset(offset)
            .curve(self.curve);
        ramp.scale = [x, z];
        ramp.step = self.squares;
        Ok(ramp)
    }

    /// [`Ramp::sampler`] at the same place in every world.
    pub(super) fn fixed(&self) -> Result<Sampler, String> {
        self.sampler([0.0; 2])
    }

    /// Its noise and the noise's stretch.
    fn source(&self) -> Result<(Node, [f32; 2]), String> {
        let (finer, weaker) = self.octaves.unwrap_or({
            let usual = Simplex::default();
            (usual.lacunarity, usual.divisor)
        });
        let simplex = |octaves: i32, absolute: bool| Simplex {
            octaves,
            divisor: weaker,
            lacunarity: finer,
            absolute,
        };
        let mut sources = [
            (self.noise).map(|(octaves, x, z)| (Node::Simplex(simplex(octaves, false)), [x, z])),
            (self.absnoise).map(|(octaves, x, z)| (Node::Simplex(simplex(octaves, true)), [x, z])),
            (self.absslice)
                .map(|(octaves, x, z)| (Node::SimplexSlice(simplex(octaves, true)), [x, z])),
            (self.flow)
                .map(|(octaves, x, z)| (Node::Flow(Flow::new(octaves, finer, weaker)), [x, z])),
            self.cell.map(|(x, z)| (Node::Cellular3, [x, z])),
            self.edges.map(|(x, z)| (Node::Cellular3Edges, [x, z])),
            self.cell2d.map(|(x, z)| (Node::Cellular2, [x, z])),
            (self.pinwheels).map(|wheels| (wheels.node(), [wheels.size; 2])),
            (self.hexagons).map(|period| (Node::Pattern(Pattern::Hexagons), [period; 2])),
            (self.lumps).map(|period| (Node::Pattern(Pattern::Lumps), [period; 2])),
            (self.passages).map(|period| (Node::Pattern(Pattern::Passages), [period; 2])),
        ]
        .into_iter()
        .flatten();
        match (sources.next(), sources.next()) {
            (Some(source), None) => Ok(source),
            _ => Err("a ramp is of one noise".to_owned()),
        }
    }

    /// The middle of its range.
    pub(super) fn middle(&self) -> f32 {
        f32::midpoint(self.to.0, self.to.1)
    }

    /// The most it gives. Only a straight ramp runs on past its ends, as far as its octaves add up.
    pub(super) fn most(&self) -> f32 {
        let high = self.to.0.max(self.to.1);
        let Some((octaves, ..)) = self.noise.filter(|_| self.curve == Curve::Linear) else {
            return high;
        };
        let weaker = self
            .octaves
            .map_or(Simplex::default().divisor, |(_, weaker)| weaker);
        let sum: f32 = (0..octaves).map(|octave| weaker.powi(-octave)).sum();
        high + (self.to.1 - self.to.0).abs() * (sum - 1.0) / 2.0
    }
}

/// `|noise - at|` as a share of the half width: under 1 on a line that winds through the land
/// (a river, a channel of lava).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LineRow {
    noise: Ramp,
    at: f32,
    width: f32,
    /// What the half width varies by.
    rough: Option<Ramp>,
}

#[derive(Debug, Clone)]
pub(super) struct Line {
    noise: Sampler,
    at: f32,
    width: f32,
    rough: Option<Sampler>,
}

impl Line {
    /// The line of `row`, its noises moved by the offsets that `offset` gives.
    pub(super) fn new(row: &LineRow, offset: &mut dyn FnMut() -> [f32; 2]) -> Result<Self, String> {
        Ok(Self {
            noise: row.noise.sampler(offset())?,
            at: row.at,
            width: row.width,
            rough: (row.rough.as_ref())
                .map(|rough| rough.sampler(offset()))
                .transpose()?,
        })
    }

    /// The line at the same place in every world.
    pub(super) fn fixed(row: &LineRow) -> Result<Self, String> {
        Self::new(row, &mut || [0.0; 2])
    }

    /// How far off its middle the block column `(x, z)` lies, 1 on its edge.
    pub(super) fn off(&self, x: f32, z: f32) -> f32 {
        let away = (self.noise.eval2(x, z) - self.at).abs();
        let rough = (self.rough.as_ref()).map_or(0.0, |rough| rough.eval2(x, z));
        away / (self.width + rough)
    }
}
