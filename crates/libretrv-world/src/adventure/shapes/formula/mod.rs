//! The lands whose hills and caves come from the official generator's own formulas instead of a
//! family's fits. **Mi** (Discord: mi.2) worked the formulas out and wrote them down in "How Trove
//! builds its worlds" (31 December 2026); the noises under them are the exe's
//! ([`super::toolbox::noise`]).
//!
//! There is one evaluator ([`terms`]) and a row a land in data/shapes/formulas.yaml, which reads
//! like Mi's tables. A land's other parts (cells, soil, wedge, plants) stay its family's row's. Only
//! the official zones of the adventure worlds take a formula ([`super::shape_of`]). A club's world
//! keeps the families' shapes, as its players built on them.

mod terms;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::data::{Soil, Wedge};
use super::toolbox::{soil, wedge};
use super::{
    AltStone, Band, BandKind, Build, ComposeAt, Layers, SettleAt, Settled, Shape, ShapeRow,
};
use crate::adventure::{MAX_GROUND, Natural, PLATEAU_RADIUS, PLATEAU_RAMP, solid};
use crate::columns::{FNV_START, fnv};
use crate::worldgen::mix;
use terms::{Caves, Height, LandRow, Sand};

/// Its version in the profile id, with its file's digest: a change of this module's code bumps it.
const VERSION: u32 = 1;

/// The salt of a layer's offset.
const OFFSET: u64 = 0x0FF5_E700_0001;

/// Sand's cell: desert rock (kind 22 value 0).
const SAND: Cell = solid(22, 0);

/// How far from the spawn no cave runs, in blocks: the plateau, its ramp and 16 more, as far as
/// every family's caves keep off it.
const SPAWN_CLEAR: f64 = PLATEAU_RADIUS + PLATEAU_RAMP + 16.0;

/// The bits of a column's `extra`: a cave's lowest air in bits 0 to 7, its highest in 8 to 15, the
/// ground without its sand in 16 to 23, and which of them it holds.
const CAVE: u32 = 1 << 24;
const SANDED: u32 = 1 << 25;

/// data/shapes/formulas.yaml.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    lands: BTreeMap<String, LandRow>,
}

static FILE: LazyLock<File> = LazyLock::new(|| {
    serde_norway::from_str(crate::data::FORMULAS_YAML)
        .unwrap_or_else(|error| panic!("data/shapes/formulas.yaml: {error}"))
});

/// The formulas of the land `key`, a biome path's last part, if it has any.
pub(super) fn row(key: &str) -> Option<&'static LandRow> {
    FILE.lands.get(key)
}

/// The shape of `land`, `build` its family's.
pub(super) fn build(build: &Build, land: &LandRow) -> Result<Arc<dyn Shape>, String> {
    Ok(Arc::new(Land::new(build, land)?))
}

/// A land's ground.
#[derive(Debug)]
struct Land {
    row: &'static ShapeRow,
    height: Height,
    sand: Option<Sand>,
    caves: Option<Caves>,
    /// The middle of its rolling ground.
    base: f64,
    /// How far around a footprint its floor eases from the ground under the sand, in blocks.
    keep_out: i32,
    /// Whether ground under water shows its soil.
    bare_beds: bool,
    wedge: Option<Wedge>,
    /// Whether the wedge's law counts from under the soil.
    wedge_under_soil: bool,
    /// The wedge's seed, the same on both sides of a border.
    world: u64,
    surface: Cell,
    soil: Cell,
    stone: Cell,
}

impl Land {
    fn new(build: &Build, land: &LandRow) -> Result<Self, String> {
        if build.row.soil == Soil::Legacy {
            return Err("a formula's soil is the soil tree's".to_owned());
        }
        // Each layer by an offset of its own, the same in every zone of the land. 16 bits along
        // each axis: the conversions are exact.
        let along = |bits: u64| f32::from((bits & 0xFFFF) as u16) - 32_768.0;
        let mut words = (1..).map(|layer| mix(build.seeds.key ^ mix(OFFSET ^ layer)));
        let mut offset = || {
            let word = words.next().unwrap_or_default();
            [along(word), along(word >> 16)]
        };
        let ground = &build.biome.ground;
        let sand = land.fixed.sand.as_ref();
        Ok(Self {
            row: build.row,
            height: Height::new(&land.shifted, &mut offset)?,
            sand: sand.map(Sand::new).transpose()?,
            caves: land.fixed.caves.as_ref().map(Caves::new).transpose()?,
            base: land.shifted.middle(),
            keep_out: sand.map_or(0, |sand| sand.keep_out),
            bare_beds: land.bare_beds,
            wedge: build.row.wedge,
            wedge_under_soil: land.wedge_under_soil,
            world: build.seeds.world,
            surface: ground.surface,
            soil: ground.soil,
            stone: ground.stone,
        })
    }

    /// The block column `(x, z)` of the blended height `blended`: the sand up to its level, as much
    /// of it as `sanded`, then, where it is `clear`, the cave under the top. A closed cave goes into
    /// `extra`; one with less than two blocks over it opens the column to its floor.
    fn column(&self, [x, z]: [i32; 2], blended: f64, sanded: f64, clear: bool) -> Settled {
        let ground = Settled::plain(blended).height.clamp(1, MAX_GROUND);
        let sand = self.sand.as_ref().and_then(|sand| sand.at(x, z));
        let top = match sand {
            Some(sand) if sand > ground => {
                // Between the ground and the sand: the conversion is exact.
                let eased = (blended + sanded * (f64::from(sand) - blended)).round() as i32;
                eased.max(ground)
            }
            _ => ground,
        };
        let cave = (self.caves.as_ref())
            .filter(|_| clear)
            .and_then(|caves| caves.at(x, z, top))
            .filter(|&(low, _)| (1..=top).contains(&low));
        // Every height lies within 1 to 255: the conversions are exact.
        let extra = |ground: i32| {
            let sanded = sand.is_some_and(|sand| sand >= ground);
            ((ground as u32) << 16) | if sanded { SANDED } else { 0 }
        };
        let (height, extra) = match cave {
            Some((low, high)) if high >= top - 1 => {
                (sand.map_or(low, |sand| sand.clamp(low, top)), extra(low))
            }
            Some((low, high)) => {
                let held = CAVE | low as u32 | ((high as u32) << 8);
                (top, held | extra(ground))
            }
            None => (top, extra(ground)),
        };
        Settled {
            height,
            liquid: None,
            extra,
        }
    }

    /// The ground under a sanded column's sand.
    fn under_sand(extra: u32) -> Option<i32> {
        // A byte: the conversion is exact.
        (extra & SANDED != 0).then_some(((extra >> 16) & 0xFF) as i32)
    }

    /// A column's cave: its lowest and its highest air, the sand in it counted as air.
    fn cave(extra: u32) -> Option<(i32, i32)> {
        // A byte each: the conversions are exact.
        (extra & CAVE != 0).then_some(((extra & 0xFF) as i32, ((extra >> 8) & 0xFF) as i32))
    }

    /// Lays sand into `layers`: `deep` cells of it from the column's top down, over what is left of
    /// its soil and of the wedge.
    fn lay_sand(&self, layers: &mut Layers, deep: i32) {
        let soil = layers.soil_depth;
        if soil > deep {
            layers.alt[1] = layers.alt[0];
            layers.alt[0] = Some(AltStone {
                from_depth: deep,
                to_depth: soil - 1,
                cell: self.soil,
            });
        }
        layers.surface = SAND;
        layers.soil = SAND;
        layers.soil_depth = deep;
    }
}

impl Shape for Land {
    /// The height before its floor, less a half: the foundation rounds the blend, so a column's
    /// top block lies at the floor of the height.
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        f64::from(self.height.at(x, z)) - 0.5
    }

    /// The column as [`Land::column`] gives it. The sand eases off toward the plateau, and no cave
    /// lies near the spawn.
    fn settle(&self, at: &SettleAt<'_>) -> Settled {
        let [sx, sz] = at.ctx.spawn();
        let (dx, dz) = (f64::from(at.x) + 0.5 - sx, f64::from(at.z) + 0.5 - sz);
        let clear = dx * dx + dz * dz > SPAWN_CLEAR * SPAWN_CLEAR;
        self.column([at.x, at.z], at.blended, at.plateau, clear)
    }

    /// The surface block over the soil tree's soil over the land's stone, plain stone in the
    /// hex-border wedge, the cave as covered air, and the sand over all of it.
    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        // The tree or its offset: the build refused the legacy soil.
        let depth = soil::depth(self.row.soil, at.x, at.z).unwrap_or(1);
        let bed = self.bare_beds && at.height < at.water;
        let surface = if bed { self.soil } else { self.surface };
        let mut layers = Layers::plain(surface, self.soil, depth, self.stone);
        if let Some(rule) = &self.wedge {
            let under = if self.wedge_under_soil { depth } else { 0 };
            let rule = Wedge {
                depth: [rule.depth[0] + f64::from(under), rule.depth[1]],
                ..*rule
            };
            layers.alt[0] = wedge::of(at, &rule, self.world, depth);
        }
        let sand = (self.sand.as_ref()).and_then(|sand| sand.at(at.x, at.z));
        if let Some((low, high)) = Self::cave(at.natural.extra) {
            let filled = sand.map_or(low - 1, |sand| sand.clamp(low - 1, high));
            let bands = [
                (low, filled, BandKind::Solid(SAND)),
                (filled + 1, high, BandKind::Air),
            ];
            for (low, high, kind) in bands.into_iter().filter(|(low, high, _)| low <= high) {
                // A byte each, as `extra` held them: the conversions are exact.
                layers.push_band(Band {
                    low: low as u8,
                    high: high as u8,
                    kind,
                });
            }
        }
        // None where a floor moved the column: a building stands on the land, not on its sand.
        if let Some(ground) = Self::under_sand(at.natural.extra)
            && at.height == at.natural.height
        {
            self.lay_sand(&mut layers, at.height - ground + 1);
        }
        layers
    }

    /// The ground under the sand: dungeons, lots and shrines stand on it.
    fn plan_height(&self, natural: &Natural) -> i32 {
        Self::under_sand(natural.extra).unwrap_or(natural.height)
    }

    fn keep_out(&self) -> i32 {
        self.keep_out
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    fn base(&self) -> f64 {
        self.base
    }

    /// Its own height there: an outpost stands on the land as it lies.
    fn base_at(&self, x: i32, z: i32) -> f64 {
        self.field(x, z, 0.0)
    }

    /// Dunes and pits have walls.
    #[cfg(test)]
    fn stepped(&self) -> bool {
        self.sand.is_some()
    }

    fn version(&self) -> u32 {
        static DIGEST: LazyLock<u32> = LazyLock::new(|| {
            let mut digest = FNV_START;
            fnv(&mut digest, crate::data::FORMULAS_YAML.as_bytes());
            digest as u32
        });
        VERSION ^ *DIGEST
    }

    /// No water of its own.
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
