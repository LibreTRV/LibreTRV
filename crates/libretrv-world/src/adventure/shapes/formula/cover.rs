//! What lies over a land's own ground: sand, pillars of rock, a crust and its slabs. All of it is at
//! the same place in every world.

use serde::Deserialize;

use super::ramp::Ramp;
use crate::adventure::shapes::toolbox::noise::Sampler;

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
            level: row.level.fixed()?,
            dunes: row.dunes.fixed()?,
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

/// Pillars of plain stone: where a picture is as high as `over`, up to `top`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PillarsRow {
    stand: Ramp,
    over: f32,
    top: Ramp,
    /// How far around a footprint the floor eases from the ground under one, in blocks.
    pub(super) keep_out: i32,
}

#[derive(Debug, Clone)]
pub(super) struct Pillars {
    stand: Sampler,
    over: f32,
    top: Sampler,
}

impl Pillars {
    pub(super) fn new(row: &PillarsRow) -> Result<Self, String> {
        Ok(Self {
            stand: row.stand.fixed()?,
            over: row.over,
            top: row.top.fixed()?,
        })
    }

    /// The top of the pillar at the block column `(x, z)`, if one stands there.
    pub(super) fn at(&self, x: i32, z: i32) -> Option<i32> {
        let (x, z) = (x as f32, z as f32);
        // Within a column's heights: the conversion is exact.
        (self.stand.eval2(x, z) >= self.over).then(|| self.top.eval2(x, z).floor() as i32)
    }
}

/// A crust on the ground, its first layer in the top block's place, and slabs on it or, where it has
/// no layer, in its place.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CrustRow {
    layers: LayersRow,
    slabs: Option<LayersRow>,
    /// Lava on it where the layers' noise is at least so far along and the ground at least so high,
    /// under fewer than so many blocks of slab.
    vents: Option<Vents>,
    /// Whether the land's caves hang under its layers as if they lay on the ground, not under the
    /// ground itself.
    #[serde(default)]
    hill: bool,
    /// How far around a footprint the floor eases from the ground under it, in blocks.
    #[serde(default)]
    pub(super) keep_out: i32,
}

/// Blocks laid on a ground: as many as the ramp, which is held at its high end, less `by` for every
/// block the ground lies under `under`, and at most `most`. None on ground lower than `from`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LayersRow {
    thick: Ramp,
    under: i32,
    by: f32,
    #[serde(default)]
    from: i32,
    most: Option<i32>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Vents {
    over: f32,
    from: i32,
    slab: i32,
}

#[derive(Debug, Clone)]
struct Layers {
    thick: Sampler,
    /// The ramp's high end.
    high: f32,
    under: i32,
    by: f32,
    from: i32,
    most: i32,
}

impl Layers {
    fn new(row: &LayersRow) -> Result<Self, String> {
        let thick = row.thick.fixed()?;
        Ok(Self {
            high: thick.max.max(thick.min),
            thick,
            under: row.under,
            by: row.by,
            from: row.from,
            most: row.most.unwrap_or(i32::MAX),
        })
    }

    /// The blocks on a ground whose top lies at `top`, and how thick the ramp alone has them.
    fn on(&self, x: f32, z: f32, top: i32) -> (i32, f32) {
        if top < self.from {
            return (0, 0.0);
        }
        let thick = self.thick.eval2(x, z).min(self.high);
        let less = self.by * (self.under - top).max(0) as f32;
        // A few blocks: the conversion is exact.
        let blocks = ((thick - less).floor() as i32).clamp(0, self.most);
        (blocks, thick)
    }
}

#[derive(Debug, Clone)]
pub(super) struct Crust {
    layers: Layers,
    slabs: Option<Layers>,
    /// As the row's, `over` the layers' thickness there.
    vents: Option<Vents>,
    hill: bool,
}

/// The crust of a block column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Crusted {
    /// The top with it.
    pub(super) top: i32,
    /// The height that the caves under it read.
    pub(super) hill: i32,
    /// Whether lava lies on it.
    pub(super) vent: bool,
}

impl Crust {
    pub(super) fn new(row: &CrustRow) -> Result<Self, String> {
        let layers = Layers::new(&row.layers)?;
        let vents = row.vents.map(|vents| Vents {
            over: layers.thick.min + (layers.thick.max - layers.thick.min) * vents.over,
            ..vents
        });
        Ok(Self {
            layers,
            slabs: row.slabs.as_ref().map(Layers::new).transpose()?,
            vents,
            hill: row.hill,
        })
    }

    /// The crust on the ground of the block column `(x, z)` whose top lies at `top`, if any does.
    pub(super) fn on(&self, x: i32, z: i32, top: i32) -> Option<Crusted> {
        let (x, z) = (x as f32, z as f32);
        let (layers, thick) = self.layers.on(x, z, top);
        let crust = top + layers - 1;
        let slab = (self.slabs.as_ref()).map_or(0, |slabs| slabs.on(x, z, crust).0);
        if layers + slab == 0 {
            return None;
        }
        let vent = (self.vents)
            .is_some_and(|vents| thick >= vents.over && top >= vents.from && slab < vents.slab);
        Some(Crusted {
            top: crust + slab,
            hill: if self.hill { top + layers } else { top },
            vent,
        })
    }
}
