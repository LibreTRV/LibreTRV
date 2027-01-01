//! The lands whose ground comes from the official generator's own formulas instead of a family's
//! fits: hills, caves, standing liquids, sand, crusts and plates. **Mi** (Discord: mi.2) worked the
//! formulas out and wrote them down in "How Trove builds its worlds" (31 December 2026); the noises
//! under them are the exe's ([`super::toolbox::noise`]), and the pictures that only the official
//! server has are patterns of our own ([`super::toolbox::pattern`]).
//!
//! There is one evaluator and a row a land in data/shapes/formulas.yaml, which reads like Mi's
//! tables: its height ([`height`], of ramps, [`ramp`]), what lies over it ([`cover`]) and what is
//! open in it ([`voids`]). The Sundered Uplands' plates and ramps stand in [`uplands`]. A land's
//! other parts (cells, soil, wedge, plants, strata, canopy, beach, streets) stay its family's row's.
//! Only the official zones of the adventure worlds take a formula ([`super::shape_of`]). A club's
//! world keeps the families' shapes, as its players built on them.

mod cover;
mod height;
mod ramp;
#[cfg(test)]
mod tests;
mod uplands;
mod voids;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::data::{Soil, Wedge};
use super::dino::canopy::Canopy;
use super::dragon::teeth::Paint;
use super::neon::channels::Channels;
use super::toolbox::{soil, wedge};
use super::{
    Add, AltStone, Band, BandKind, Build, ComposeAt, Layers, Level, LiquidKind, SettleAt, Settled,
    Shape, ShapeRow, candy, dino, isles, neon,
};
use crate::adventure::{
    MAX_GROUND, MIN_GROUND, Natural, PLATEAU_RADIUS, PLATEAU_RAMP, Plant, solid,
};
use crate::columns::{FNV_START, fnv};
use crate::worldgen::mix;
use cover::{Crust, CrustRow, Pillars, PillarsRow, Sand, SandRow};
use height::{Expr, ExprRow};
use voids::{Caves, CavesRow, Hollow, HollowRow};

/// Its version in the profile id, with its file's digest: a change of this module's code bumps it.
const VERSION: u32 = 2;

/// The salt of a layer's offset.
const OFFSET: u64 = 0x0FF5_E700_0001;

/// Sand's cell: desert rock (kind 22 value 0).
const SAND: Cell = solid(22, 0);

/// A pillar's cell: plain stone.
const PILLAR: Cell = solid(3, 0);

/// How far from the spawn nothing is open and nothing lies over the ground, in blocks: the plateau,
/// its ramp and 16 more, as far as every family's caves keep off it.
const SPAWN_CLEAR: f64 = PLATEAU_RADIUS + PLATEAU_RAMP + 16.0;

/// The lowest ground a land with standing water has: a block over the floor's own.
const LOWEST_BED: i32 = 4;

/// Beside a lower land a hollow is as wide as its own law has it where the border takes `SLOPE[0]`
/// blocks of its height at most, and gone where it takes `SLOPE[1]`, unless the ground still stands
/// `BRIM` blocks over its liquid: it would pour out.
const SLOPE: [f64; 2] = [0.5, 3.0];
const BRIM: [f64; 2] = [2.0, 5.0];

/// The bits of a column's `extra`: a void's lowest air in bits 0 to 7, its highest in 8 to 15, the
/// ground under what covers it or before what is cut out of it in 16 to 23, and what these hold.
const VOID: u32 = 1 << 24;
/// The void is a hollow's: its liquid stands in it.
const WET: u32 = 1 << 25;
/// A second, lower void lies under it: worked out again where the column is composed.
const SECOND: u32 = 1 << 26;
const SANDED: u32 = 1 << 27;
const PILLARED: u32 = 1 << 28;
const CRUSTED: u32 = 1 << 29;
/// A hollow opens the column: its bed is what the ground held there.
const CUT: u32 = 1 << 30;
/// A cave's mouth opens it, or frosting lies on its grass.
const LOOSE: u32 = 1 << 31;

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

/// The row of a land of no family.
pub(super) static PLAIN: LazyLock<ShapeRow> = LazyLock::new(ShapeRow::default);

/// A land's formulas: a row of data/shapes/formulas.yaml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LandRow {
    /// Its height: every layer of it is moved by an offset of each world's own.
    shifted: ExprRow,
    /// What lies at the same place in every world.
    #[serde(default)]
    fixed: FixedRow,
    /// What stands over all ground under a level, and a few blocks past the land's borders.
    standing: Option<Standing>,
    /// Its soil, where its family's row has it otherwise.
    soil: Option<Soil>,
    /// Whether it is bare stone.
    #[serde(default)]
    bare: bool,
    /// Whether its ground under water shows its soil.
    #[serde(default)]
    bare_beds: bool,
    /// Whether its family's wedge reaches as deep under the soil, not under the top.
    #[serde(default)]
    wedge_under_soil: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FixedRow {
    sand: Option<SandRow>,
    pillars: Option<PillarsRow>,
    crust: Option<CrustRow>,
    caves: Option<CavesRow>,
    #[serde(default)]
    hollows: Vec<HollowRow>,
    /// Whether its hollows' liquid stands in its caves too.
    #[serde(default)]
    flooded: bool,
    /// Whether its caves are a level of their own under the ground, where creatures stand: they open
    /// under most of it.
    #[serde(default)]
    hall: bool,
    plates: Option<uplands::PlatesRow>,
}

/// A liquid that stands everywhere up to one level.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Standing {
    liquid: LiquidKind,
    level: i32,
}

/// The formulas of the land `key`, a biome path's last part, if it has any.
pub(super) fn row(key: &str) -> Option<&'static LandRow> {
    FILE.lands.get(key)
}

/// The shape of `land`, `build` its family's.
pub(super) fn build(build: &Build, land: &LandRow) -> Result<Arc<dyn Shape>, String> {
    let height = heights(build, land)?;
    let base = f64::from(land.shifted.middle());
    Ok(match &land.fixed.plates {
        Some(plates) => Arc::new(uplands::Uplands::new(build, plates, height, base)?),
        None => Arc::new(Land::new(build, land, height, base)?),
    })
}

/// The land's height in the world of `build`. Each layer moves by an offset of its own, the same in
/// every zone of the land.
fn heights(build: &Build, land: &LandRow) -> Result<Expr, String> {
    // 16 bits along each axis: the conversions are exact.
    let along = |bits: u64| f32::from((bits & 0xFFFF) as u16) - 32_768.0;
    let mut words = (1..).map(|layer| mix(build.seeds.key ^ mix(OFFSET ^ layer)));
    let mut offset = || {
        let word = words.next().unwrap_or_default();
        [along(word), along(word >> 16)]
    };
    Expr::new(&land.shifted, &mut offset)
}

/// The formulas' part of the profile id.
fn version() -> u32 {
    static DIGEST: LazyLock<u32> = LazyLock::new(|| {
        let mut digest = FNV_START;
        fnv(&mut digest, crate::data::FORMULAS_YAML.as_bytes());
        digest as u32
    });
    VERSION ^ *DIGEST
}

/// What a land's family gives its columns beside cells and soil.
#[derive(Debug)]
enum Dress {
    Plain,
    /// Candoria's strata and frosting.
    Candy(candy::Dress),
    /// The Primal Preserve's canopy.
    Canopy(Canopy),
    /// The Lost Isles' beach.
    Shore(isles::Shore),
    /// Neon City's streets: plasma in the top block's place.
    Streets(Channels),
    /// The colours of Dragon's Teeth's crust.
    Paint(Paint),
}

impl Dress {
    fn of(build: &Build) -> Result<Self, String> {
        Ok(match build.row.shape.as_str() {
            "steppes" | "canyon" | "craters" => Self::Candy(candy::Dress::new(build)?),
            "dino" => dino::canopy(build)?.map_or(Self::Plain, Self::Canopy),
            "isles" => Self::Shore(isles::Shore::new(build)?),
            "neon" => Self::Streets(neon::streets(build)?),
            "teeth" => Self::Paint(Paint::new(build)?),
            _ => Self::Plain,
        })
    }
}

/// A void of a column: the air of a cave, a hollow or both together, their liquid counted as air.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Air {
    low: i32,
    high: i32,
    /// The ground's top where it opens the column.
    bed: i32,
    /// Whether a hollow's liquid stands in it, where that reaches.
    wet: bool,
    /// How much ground over it still falls in.
    roof: i32,
}

impl Air {
    /// The two as one, where they touch.
    fn joined(self, other: Self) -> Option<Self> {
        let (under, over) = if self.low <= other.low {
            (self, other)
        } else {
            (other, self)
        };
        (over.low <= under.high + 1).then(|| Self {
            low: under.low,
            high: under.high.max(over.high),
            bed: under.bed,
            wet: self.wet || other.wet,
            roof: self.roof.max(other.roof),
        })
    }
}

/// How a column lies: what the spawn and its borders leave of its land's own.
#[derive(Debug, Clone, Copy)]
struct Lie {
    /// How much of its sand it has, 0 to 1.
    sanded: f64,
    /// Whether caves, hollows and covers may lie there.
    clear: bool,
    /// How much of its hollows' width it has, 0 to 1.
    held: f32,
}

/// A land's ground.
#[derive(Debug)]
struct Land {
    row: &'static ShapeRow,
    height: Expr,
    sand: Option<Sand>,
    pillars: Option<Pillars>,
    crust: Option<Crust>,
    caves: Option<Caves>,
    hollows: Vec<Hollow>,
    /// Whether the hollows' liquid stands in its caves too.
    flooded: bool,
    /// Whether its caves are a level of their own.
    hall: bool,
    standing: Option<Standing>,
    dress: Dress,
    /// The middle of its rolling ground.
    base: f64,
    /// How far around a footprint its floor eases from the ground under a cover, in blocks.
    keep_out: i32,
    /// Whether ground under water shows its soil.
    bare_beds: bool,
    soil: Soil,
    wedge: Option<Wedge>,
    /// Whether the wedge's law counts from under the soil.
    wedge_under_soil: bool,
    /// The wedge's seed, the same on both sides of a border.
    world: u64,
    cells: [Cell; 3],
}

impl Land {
    fn new(build: &Build, land: &LandRow, height: Expr, base: f64) -> Result<Self, String> {
        let soil = land.soil.unwrap_or(build.row.soil);
        if soil == Soil::Legacy {
            return Err("a formula's soil is the soil tree's".to_owned());
        }
        let ground = &build.biome.ground;
        let fixed = &land.fixed;
        let keep_out = [
            fixed.sand.as_ref().map(|row| row.keep_out),
            fixed.pillars.as_ref().map(|row| row.keep_out),
            fixed.crust.as_ref().map(|row| row.keep_out),
        ];
        Ok(Self {
            row: build.row,
            height,
            sand: fixed.sand.as_ref().map(Sand::new).transpose()?,
            pillars: fixed.pillars.as_ref().map(Pillars::new).transpose()?,
            crust: fixed.crust.as_ref().map(Crust::new).transpose()?,
            caves: fixed.caves.as_ref().map(Caves::new).transpose()?,
            hollows: fixed
                .hollows
                .iter()
                .map(Hollow::new)
                .collect::<Result<_, _>>()?,
            flooded: fixed.flooded,
            hall: fixed.hall,
            standing: land.standing,
            dress: Dress::of(build)?,
            base,
            keep_out: keep_out.into_iter().flatten().max().unwrap_or(0),
            bare_beds: land.bare_beds,
            soil,
            wedge: build.row.wedge,
            wedge_under_soil: land.wedge_under_soil,
            world: build.seeds.world,
            cells: if land.bare {
                [ground.stone; 3]
            } else {
                [ground.surface, ground.soil, ground.stone]
            },
        })
    }

    /// The voids under the block column `(x, z)` whose top lies at `top`, those that touch as one,
    /// the highest first.
    fn voids(&self, [x, z]: [i32; 2], top: i32, held: f32) -> [Option<Air>; 2] {
        let cave = (self.caves.as_ref())
            .and_then(|caves| caves.at(x, z, top))
            .filter(|&(low, _)| (1..=top).contains(&low))
            .map(|(low, high)| Air {
                low,
                high,
                bed: low,
                wet: self.flooded && self.fill().is_some_and(|(level, _)| low <= level),
                roof: 1,
            });
        let hollows = (self.hollows.iter())
            .filter(|hollow| top >= hollow.level)
            .filter_map(|hollow| {
                let (low, high) = hollow.at(x, z, held)?;
                Some(Air {
                    low,
                    high,
                    bed: low - 1,
                    wet: low <= hollow.level,
                    roof: 0,
                })
            });
        let mut voids: [Option<Air>; 2] = [None; 2];
        for air in cave.into_iter().chain(hollows) {
            let [first, second] = voids;
            voids = match (first, second) {
                (None, _) => [Some(air), None],
                (Some(first), second) => match first.joined(air) {
                    Some(joined) => [Some(joined), second],
                    None if air.high > first.high => [Some(air), Some(first)],
                    None => [Some(first), second.or(Some(air))],
                },
            };
        }
        voids
    }

    /// The liquid that stands in its hollows, and up to which `y`.
    fn fill(&self) -> Option<(i32, LiquidKind)> {
        (self.hollows.first()).map(|hollow| (hollow.level, hollow.fill))
    }

    /// The block column `at` of the blended height `blended`: what covers its ground, as much sand
    /// as its `lie` has, and then what is open under the top. A closed void goes into `extra`; one
    /// that reaches the top opens the column to its bed. Then the streets' plasma in the top block's
    /// place, and what stands over the land.
    fn column(&self, at: [i32; 2], blended: f64, lie: Lie) -> Settled {
        let [x, z] = at;
        let ground = Settled::plain(blended).height.clamp(1, MAX_GROUND);
        let sand = self.sand.as_ref().and_then(|sand| sand.at(x, z));
        let crust = (self.crust.as_ref())
            .filter(|_| lie.clear)
            .and_then(|crust| crust.on(x, z, ground));
        let top = match (sand, crust) {
            (Some(sand), _) if sand > ground => {
                // Between the ground and the sand: the conversion is exact.
                let eased = (blended + lie.sanded * (f64::from(sand) - blended)).round() as i32;
                eased.max(ground)
            }
            (_, Some(crust)) => crust.top,
            _ => ground,
        };
        let hill = crust.map_or(top, |crust| crust.hill);
        let voids = if lie.clear {
            self.voids(at, hill, lie.held)
        } else {
            [None; 2]
        };
        let (mut settled, mut under) = (Settled::plain(f64::from(top)), ground);
        let [first, second] = voids;
        let (open, closed) = match first {
            Some(air) if air.high >= hill - air.roof => (Some(air), second),
            _ => (None, first),
        };
        if let Some(air) = open {
            settled.height = sand.map_or(air.bed, |sand| sand.clamp(air.bed, top));
            if air.wet {
                settled.liquid = self.fill();
                settled.extra |= CUT;
                under = top;
            } else {
                settled.extra |= LOOSE;
                under = if self.sand.is_some() { air.bed } else { top };
            }
        } else if let Some(crust) = crust {
            settled.extra |= CRUSTED;
            if crust.vent {
                settled.liquid = Some((top + 1, LiquidKind::Lava));
            }
        } else if let Some(pillar) = (self.pillars.as_ref())
            .filter(|_| lie.clear)
            .and_then(|pillars| pillars.at(x, z))
            .filter(|&pillar| pillar > top)
        {
            settled.height = pillar;
            settled.extra |= PILLARED;
        } else if let Dress::Candy(dress) = &self.dress
            && lie.clear
            && dress.frosted(x, z, top)
        {
            settled.height = top + 1;
            settled.extra |= LOOSE;
        }
        if sand.is_some_and(|sand| sand >= under) {
            settled.extra |= SANDED;
        }
        if let Some(air) = closed {
            // Within a column: the conversions are exact.
            settled.extra |= VOID | air.low as u32 | (air.high as u32) << 8;
            settled.extra |= if air.wet { WET } else { 0 };
            settled.extra |= if open.is_none() && second.is_some() {
                SECOND
            } else {
                0
            };
        }
        // Every height lies within 1 to 255: the conversion is exact.
        settled.extra |= (under as u32) << 16;
        if let Dress::Streets(streets) = &self.dress
            && lie.clear
            && streets.wet(x, z)
        {
            settled.liquid = Some((settled.height, LiquidKind::Plasma));
        }
        if let Some(standing) = self.standing
            && settled.height < standing.level
        {
            settled.liquid = Some((standing.level, standing.liquid));
        }
        settled
    }

    /// The ground a column's `extra` holds: under a cover, or before something was cut out of it.
    fn under(extra: u32) -> i32 {
        // A byte: the conversion is exact.
        ((extra >> 16) & 0xFF) as i32
    }

    /// The ground under a sanded column's sand.
    fn under_sand(extra: u32) -> Option<i32> {
        (extra & SANDED != 0).then(|| Self::under(extra))
    }

    /// A column's closed void: its lowest and its highest air, what fills it counted as air.
    fn void(extra: u32) -> Option<(i32, i32)> {
        // A byte each: the conversions are exact.
        (extra & VOID != 0).then_some(((extra & 0xFF) as i32, ((extra >> 8) & 0xFF) as i32))
    }

    /// The height that the caves under the column `at` read.
    fn hill(&self, at: &ComposeAt<'_, '_>) -> i32 {
        let extra = at.natural.extra;
        (self.crust.as_ref())
            .filter(|_| extra & CRUSTED != 0)
            .and_then(|crust| crust.on(at.x, at.z, Self::under(extra)))
            .map_or(at.natural.height, |crust| crust.hill)
    }

    /// Lays sand into `layers`: `deep` cells of it from the column's top down, over what is left of
    /// its soil and of the wedge.
    fn lay_sand(&self, layers: &mut Layers, deep: i32) {
        self.lay(layers, deep, SAND, SAND);
    }

    /// Lays `deep` cells from the column's top down, `top` and then `body`, over what is left of its
    /// soil and of the wedge.
    fn lay(&self, layers: &mut Layers, deep: i32, top: Cell, body: Cell) {
        if deep <= 0 {
            return;
        }
        let soil = layers.soil_depth;
        if soil > deep {
            layers.alt[1] = layers.alt[0];
            layers.alt[0] = Some(AltStone {
                from_depth: deep,
                to_depth: soil - 1,
                cell: self.cells[1],
            });
        }
        layers.surface = top;
        layers.soil = body;
        layers.soil_depth = deep;
    }

    /// Pushes the void from `low` to `high` into `layers`: sand on its floor up to the sand's level,
    /// or its liquid.
    fn open(&self, layers: &mut Layers, [low, high]: [i32; 2], sand: Option<i32>, wet: bool) {
        // A byte each, as `extra` held them: the conversions are exact.
        let (bottom, top) = (low as u8, high as u8);
        if wet && let Some((level, kind)) = self.fill() {
            layers.push_band(Band {
                low: bottom,
                high: top,
                kind: BandKind::Liquid {
                    top: level as u8,
                    kind,
                },
            });
            return;
        }
        let filled = sand.map_or(low - 1, |sand| sand.clamp(low - 1, high));
        if filled >= low {
            layers.push_band(Band {
                low: bottom,
                high: filled as u8,
                kind: BandKind::Solid(SAND),
            });
        }
        if filled < high {
            layers.push_band(Band {
                low: (filled + 1) as u8,
                high: top,
                kind: BandKind::Air,
            });
        }
    }

    /// The layers of a column's own ground, before its covers: the surface over the soil over the
    /// land's stone, what is left of both in a hollow's bed, and the plain stone of the hex-border
    /// wedge.
    fn grounded(&self, at: &mut ComposeAt<'_, '_>, extra: u32) -> Layers {
        let [grass, dirt, stone] = self.cells;
        if let Dress::Shore(shore) = &self.dress {
            return shore.layers(at.x, at.z, at.height);
        }
        // The tree or its offset: the build refused the legacy soil.
        let depth = soil::depth(self.soil, at.x, at.z).unwrap_or(1);
        let cut = Self::under(extra) - at.height;
        let mut layers = if extra & CUT != 0 {
            let left = depth - cut;
            if left > 0 {
                Layers::plain(dirt, dirt, left, stone)
            } else {
                Layers::plain(stone, stone, 1, stone)
            }
        } else {
            let bed = self.bare_beds && at.height < at.water;
            Layers::plain(if bed { dirt } else { grass }, dirt, depth, stone)
        };
        if let Some(rule) = &self.wedge {
            let soil = layers.soil_depth;
            let under = if self.wedge_under_soil { soil } else { 0 };
            let rule = Wedge {
                depth: [rule.depth[0] + f64::from(under), rule.depth[1]],
                ..*rule
            };
            layers.alt[0] = wedge::of(at, &rule, self.world, soil);
        }
        layers
    }

    /// The crust's layers over the ground at `under`.
    fn lay_crust(&self, at: &ComposeAt<'_, '_>, layers: &mut Layers, under: i32) {
        let deep = at.height - under + 1;
        let [top, body] = [0, 1].map(|k| match &self.dress {
            Dress::Paint(paint) => paint.at(at.x, at.z, k),
            _ => self.cells[1],
        });
        self.lay(layers, deep, top, body);
        layers.plantless = true;
    }

    /// A bank of soil up to the hollows' liquid where a column beside one lies under it: a floor
    /// lowered it. Most columns stand over the liquid and read no neighbour.
    fn bank(&self, at: &mut ComposeAt<'_, '_>, layers: &mut Layers) {
        let Some((level, _)) = self.fill().filter(|&(level, _)| at.height < level) else {
            return;
        };
        let zone = at.natural.zone;
        let beside = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .any(|(dx, dz)| {
                let near = at.heights.natural(at.x + dx, at.z + dz);
                near.zone == zone && near.extra & (CUT | WET) != 0
            });
        if beside && let Some(mut add) = Add::of(at.height + 1, level, self.cells[1], false) {
            add.top = self.cells[0];
            layers.push_add(add);
            layers.plantless = true;
        }
    }

    /// The pillar over the ground at `under`, lava between the two where the ground was cut for it.
    fn raise(&self, at: &mut ComposeAt<'_, '_>, under: i32) -> Layers {
        let [grass, dirt, stone] = self.cells;
        let deep = at.height - under;
        let depth = soil::depth(self.soil, at.x, at.z).unwrap_or(1);
        let mut layers = Layers::plain(PILLAR, PILLAR, deep, stone);
        layers.alt = [
            Some(AltStone {
                from_depth: deep,
                to_depth: deep,
                cell: grass,
            }),
            Some(AltStone {
                from_depth: deep + 1,
                to_depth: deep + depth - 1,
                cell: dirt,
            }),
        ];
        layers.plantless = true;
        layers
    }
}

impl Shape for Land {
    /// The height before its floor, less a half: the foundation rounds the blend, so a column's
    /// top block lies at the floor of the height.
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        // Block coordinates of a world are well within an f32's whole numbers.
        f64::from(self.height.at(x as f32, z as f32)) - 0.5
    }

    /// The column as [`Land::column`] gives it. The sand eases off toward the plateau, and nothing is open near the spawn. A
    /// hollow beside another land narrows where the ground hardly stands over its liquid.
    fn settle(&self, at: &SettleAt<'_>) -> Settled {
        let [sx, sz] = at.ctx.spawn();
        let (dx, dz) = (f64::from(at.x) + 0.5 - sx, f64::from(at.z) + 0.5 - sz);
        let held = match self.fill() {
            Some((level, _)) if at.beside_others() => {
                let part =
                    |v: f64, [from, to]: [f64; 2]| ((v - from) / (to - from)).clamp(0.0, 1.0);
                let taken = self.field(at.x, at.z, 0.0) - at.blended;
                let over = at.blended - f64::from(level);
                (1.0 - part(taken, SLOPE)).max(part(over, BRIM)) as f32
            }
            _ => 1.0,
        };
        let lie = Lie {
            sanded: at.plateau,
            clear: dx * dx + dz * dz > SPAWN_CLEAR * SPAWN_CLEAR,
            held,
        };
        let mut settled = self.column([at.x, at.z], at.blended, lie);
        // A sea's own water is the ground's, at its level.
        if self.floods()
            && settled
                .liquid
                .is_some_and(|(_, kind)| kind == LiquidKind::Water)
        {
            settled.liquid = None;
        }
        settled
    }

    /// The land's own ground, what is open in it as bands, and what covers it. None of a cover where
    /// a floor moved the column: a building stands on the land.
    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let own = at.height == at.natural.height;
        let extra = if own {
            at.natural.extra
        } else {
            at.natural.extra & (VOID | WET | SECOND | 0xFFFF)
        };
        let under = Self::under(extra);
        let mut layers = if extra & PILLARED != 0 {
            self.raise(at, under)
        } else {
            self.grounded(at, extra)
        };
        let sand = (self.sand.as_ref()).and_then(|sand| sand.at(at.x, at.z));
        if let Some((low, high)) = Self::void(extra) {
            self.open(&mut layers, [low, high], sand, extra & WET != 0);
            if extra & SECOND != 0 {
                // Where a border drew the hollows in, the lower one stays shut.
                let voids = self.voids([at.x, at.z], self.hill(at), 1.0);
                if let [Some(first), Some(air)] = voids
                    && (first.low, first.high) == (low, high)
                {
                    self.open(&mut layers, [air.low, air.high], sand, air.wet);
                }
            }
        }
        if extra & (CUT | WET) != 0 {
            for hollow in &self.hollows {
                if let Some((low, high, cell)) = hollow.mud(at.x, at.z) {
                    // Within a column: the conversions are exact.
                    layers.push_band(Band {
                        low: low as u8,
                        high: high as u8,
                        kind: BandKind::Solid(cell),
                    });
                }
            }
        }
        if let Some(ground) = Self::under_sand(extra) {
            self.lay_sand(&mut layers, at.height - ground + 1);
        }
        if extra & CRUSTED != 0 {
            self.lay_crust(at, &mut layers, under);
        }
        if extra & CUT == 0 {
            self.bank(at, &mut layers);
        }
        match &self.dress {
            Dress::Candy(dress) => {
                // A lake's bed keeps the strata of the ground it was cut out of; a mouth has its own.
                let over = if extra & CUT != 0 {
                    under - at.height
                } else {
                    0
                };
                let frosted = extra & LOOSE != 0 && under < at.height;
                dress.over(&mut layers, over, frosted);
            }
            Dress::Canopy(canopy) if !at.cleared => {
                if let Some(run) = canopy.run(at.x, at.z, at.height) {
                    layers.push_add(run);
                }
            }
            Dress::Streets(_) => {
                let plasma = (at.natural.wet.liquid).is_some_and(|(top, kind)| {
                    kind == LiquidKind::Plasma && top == at.natural.height
                });
                if plasma && at.water == at.height {
                    layers.top = Some(LiquidKind::Plasma.cell(0));
                }
            }
            _ => {}
        }
        layers
    }

    /// The ground under what covers it: dungeons, lots and shrines stand on it.
    fn plan_height(&self, natural: &Natural) -> i32 {
        if natural.extra & (SANDED | PILLARED | CRUSTED) != 0 {
            Self::under(natural.extra)
        } else {
            natural.height
        }
    }

    fn keep_out(&self) -> i32 {
        self.keep_out
    }

    /// The floor of its halls, where no liquid stands in them.
    fn lower(&self, natural: &Natural) -> Option<i32> {
        let (low, _) = Self::void(natural.extra)?;
        (self.hall && natural.extra & WET == 0).then_some(low - 1)
    }

    fn upper(&self, natural: &Natural) -> Option<i32> {
        match &self.dress {
            Dress::Canopy(canopy) => Some(natural.height + canopy.top()),
            _ => None,
        }
    }

    fn canopy(&self) -> bool {
        matches!(self.dress, Dress::Canopy(_))
    }

    fn plants(&self, level: Level) -> Option<&'static [Plant]> {
        let plants = self.row.plants.as_ref()?;
        Some(match level {
            Level::Base => &plants.lower,
            Level::Upper => &plants.upper,
        })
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

    fn lowest(&self) -> i32 {
        self.standing.map_or(MIN_GROUND, |_| LOWEST_BED)
    }

    /// Dunes, pillars, hexagons and gorges have walls.
    #[cfg(test)]
    fn stepped(&self) -> bool {
        self.sand.is_some()
            || self.pillars.is_some()
            || self.crust.is_some()
            || !self.hollows.is_empty()
            || !matches!(self.dress, Dress::Plain)
    }

    /// One cell of grass may roof a hollow.
    fn min_roof(&self) -> i32 {
        if self.hollows.is_empty() { 2 } else { 1 }
    }

    fn version(&self) -> u32 {
        version()
    }

    fn standing(&self) -> Option<(i32, LiquidKind)> {
        self.standing
            .map(|standing| (standing.level, standing.liquid))
    }

    /// Whether it is a sea: its starts float, and land beside it takes its water.
    fn floods(&self) -> bool {
        self.shore().is_some()
    }

    fn shore(&self) -> Option<Cell> {
        match &self.dress {
            Dress::Shore(shore) => Some(shore.sand),
            _ => None,
        }
    }

    fn tunnels(&self) -> f64 {
        self.row.tunnels()
    }
}
