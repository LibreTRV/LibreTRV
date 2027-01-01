//! The Permafrost's own tests: the capture's rules and
//! distributions its fixture keeps (tests/fixtures/biome_acceptance/tundra.yaml), and the Adept
//! arrival over solid ground.

use std::collections::HashMap;

use super::SPAWN_CLEAR;
use crate::adventure::shapes::GroundCtx;
use crate::adventure::shapes::harness::fixture::PathRows;
use crate::adventure::shapes::harness::metrics::{self, Metrics};
use crate::adventure::shapes::harness::sample::{BLOCK_COLUMNS, Run, Sample, World};
use crate::adventure::shapes::harness::{self, Extra};
use crate::adventure::tests::ground;
use crate::block_kinds;
use crate::worlds::Biome;

/// The kinds the survey leaves out of the ground: lot bases, glass, trees, prefabs, glows,
/// updrafts.
const DROP: [u16; 9] = [6, 18, 21, 23, 24, 54, 55, 56, 159];

/// The soil's kinds: snow and permafrost.
const SOIL: [u16; 2] = [100, 102];

/// How far from another zone's warped outline a column is an interior one, in blocks.
const INTERIOR: f64 = 24.0;

/// Each path's lens band, which every gap of its ground lies in.
fn band(path: &str) -> std::ops::RangeInclusive<i32> {
    match path {
        "tundra01" => 70..=126,
        "tundra03" => 95..=131,
        _ => 60..=108,
    }
}

/// A block column as the checks read it, from its runs as the toolkit keeps them.
#[derive(Debug, Clone, Copy)]
struct Col {
    /// The thickest gap: its lowest and highest air `y`.
    gap: Option<[i32; 2]>,
    gaps: u32,
    liquid: bool,
    snow: bool,
    /// The soil's depth, where it ends on ground under a dry top.
    soil: Option<i32>,
    /// Plain stone 3:0 in its top run.
    wedge: bool,
    /// The distance to another zone's warped outline.
    border: f64,
}

impl Col {
    fn of(runs: &[Run], border: f64) -> Option<Self> {
        let ground: Vec<&Run> = (runs.iter())
            .filter(|run| block_kinds::collides(run.cell.kind) && !DROP.contains(&run.cell.kind))
            .collect();
        let last = ground.last()?;
        let top = i32::from(last.high);
        let liquid =
            (runs.iter()).any(|run| block_kinds::liquid(run.cell.kind) && i32::from(run.low) > top);
        let (mut gap, mut gaps, mut top_run) = (None::<[i32; 2]>, 0, i32::from(ground[0].low));
        for pair in ground.windows(2) {
            let [low, high] = [i32::from(pair[0].high) + 1, i32::from(pair[1].low) - 1];
            if high < low {
                continue;
            }
            gaps += 1;
            top_run = high + 1;
            if gap.is_none_or(|[l, h]| high - low > h - l) {
                gap = Some([low, high]);
            }
        }
        // Down from the top through the soil to the first other cell, which must be ground.
        let (mut depth, mut soil, mut at) = (0, None, top);
        for run in ground.iter().rev() {
            if i32::from(run.high) != at {
                break;
            }
            if !SOIL.contains(&run.cell.kind) {
                soil = Some(depth);
                break;
            }
            depth += i32::from(run.high) - i32::from(run.low) + 1;
            at = i32::from(run.low) - 1;
        }
        let wedge = (ground.iter())
            .any(|run| i32::from(run.low) >= top_run && run.cell.kind == 3 && run.value() == 0);
        Some(Self {
            gap,
            gaps,
            liquid,
            snow: last.cell.kind == 100,
            soil: soil.filter(|_| !liquid),
            wedge,
            border,
        })
    }
}

/// The counted block columns of a world, by position.
fn cols_of(world: &World) -> HashMap<[i32; 2], Col> {
    let g = &world.ground;
    let mut cols = HashMap::new();
    for column in &world.columns {
        for i in (0..BLOCK_COLUMNS).filter(|&i| column.own[i]) {
            let [x, z] = column.at(i);
            let border = GroundCtx::new(g, g.zone_at(x, z)).borders(x, z).warped_zone;
            if let Some(col) = Col::of(column.runs(i), border) {
                cols.insert([x, z], col);
            }
        }
    }
    cols
}

/// `n` of `of` in percent; `empty` where `of` is 0 (a rule held by no column holds).
fn pct(n: usize, of: usize, empty: f64) -> f64 {
    if of == 0 {
        empty
    } else {
        100.0 * n as f64 / of as f64
    }
}

/// The Permafrost's Extra: the per-column rules and the survey's measures.
struct Permafrost;

impl Extra for Permafrost {
    fn metrics(&self, sample: &Sample, _: &PathRows) -> Metrics {
        let band = band(&sample.path);
        let worlds: Vec<HashMap<[i32; 2], Col>> = std::thread::scope(|scope| {
            let each: Vec<_> = (sample.worlds.iter())
                .map(|world| scope.spawn(move || cols_of(world)))
                .collect();
            each.into_iter()
                .map(|world| world.join().expect("a world's columns"))
                .collect()
        });
        let all = || worlds.iter().flat_map(HashMap::values);
        let interior: Vec<&Col> = all().filter(|col| col.border >= INTERIOR).collect();
        let mut m = Metrics::default();

        // The rules every column keeps.
        let wet = interior.iter().filter(|c| c.liquid).count();
        m.set("liquid_interior_pct", [pct(wet, interior.len(), 0.0)]);
        let gapped: Vec<&Col> = all().filter(|c| c.gap.is_some()).collect();
        let banded = (gapped.iter())
            .filter(|c| (c.gap).is_some_and(|gap| gap.iter().all(|y| band.contains(y))))
            .count();
        m.set("gaps_in_band_pct", [pct(banded, gapped.len(), 100.0)]);
        let two = all().filter(|c| c.gaps >= 2).count();
        m.set("two_gaps_pct", [pct(two, all().count(), 0.0)]);
        let snow = interior.iter().filter(|c| c.snow).count();
        m.set("snow_top_pct", [pct(snow, interior.len(), 100.0)]);

        // The soil and the wedge.
        let dry: Vec<i32> = all().filter_map(|c| c.soil).collect();
        let soil_hist: Vec<f64> = (4..=11)
            .map(|d| {
                pct(
                    dry.iter().filter(|&&depth| depth == d).count(),
                    dry.len(),
                    0.0,
                )
            })
            .collect();
        m.set("soil_hist_4_11", soil_hist);
        let single: Vec<&Col> = all().filter(|c| c.gaps == 0).collect();
        let wedged = single.iter().filter(|c| c.wedge).count();
        m.set("stone30_pct", [pct(wedged, single.len(), 0.0)]);

        // The toolkit's, as the survey picks them.
        let generic = metrics::ground(&sample.columns());
        let pick = |name: &str, at: &[usize]| -> Vec<f64> {
            let all = generic.get(name).unwrap_or(&[]);
            at.iter().filter_map(|&i| all.get(i).copied()).collect()
        };
        m.set("cave_floor_q50", pick("major_2_1_top_q", &[1]));
        m.set("gap_q50", pick("gap_q", &[5]));
        m
    }
}

#[test]
fn the_permafrost_matches_the_capture() {
    // Quick rows with every cargo test, all rows under TRV_BIOME_FULL=1.
    harness::check("tundra", &Permafrost);
}

#[test]
fn adept_arrival_on_solid_ground() {
    // Adept worlds start in the Dead of Winter's outpost. Near the spawn the lens does not run
    // (settle leaves the ground whole there, mouths too), so the arrival, its shrine and the
    // plateau stand on solid ground; past the clearance it runs.
    let (mut near, mut far) = (0, 0);
    for seed in [0, 9, 7919, 0x5EED] {
        let g = ground(1, seed);
        let [sx, sz] = g.spawn_column();
        let zone = g.zone_at(sx, sz).expect("the spawn's zone");
        assert_eq!(g.recipe().zones[zone].biome, Biome::Tundra);
        let reach = SPAWN_CLEAR as i32 + 24;
        for x in (sx - reach..=sx + reach).step_by(2) {
            for z in (sz - reach..=sz + reach).step_by(2) {
                if g.zone_at(x, z) != Some(zone) {
                    continue;
                }
                let profile = g.profile_alone(x, z);
                let banded = profile.layers.bands.iter().any(Option::is_some);
                let (dx, dz) = (f64::from(x - sx), f64::from(z - sz));
                if dx * dx + dz * dz < (SPAWN_CLEAR - 1.0) * (SPAWN_CLEAR - 1.0) {
                    assert!(!banded, "seed {seed}: a void near the spawn at ({x}, {z})");
                    near += 1;
                } else {
                    far += usize::from(banded);
                }
            }
        }
    }
    assert!(
        near > 0 && far > 0,
        "near the spawns {near}, lens past them {far}"
    );
}
