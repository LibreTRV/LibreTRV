//! The Lost Isles' own tests: the capture's per-column rules and
//! distributions its fixture keeps (tests/fixtures/biome_acceptance/isles.yaml), and the sea held
//! at its coasts.

use crate::adventure::shapes::GroundCtx;
use crate::adventure::shapes::harness::fixture::PathRows;
use crate::adventure::shapes::harness::metrics::Metrics;
use crate::adventure::shapes::harness::sample::{BLOCK_COLUMNS, Run, Sample, World};
use crate::adventure::shapes::harness::{self, Extra};
use crate::adventure::tests::ground;
use crate::adventure::{SAND, SEA_LEVEL, water};
use crate::block_kinds;
use crate::worlds::Biome;
use crate::zones::Hex;

/// The kinds the toolkit leaves out of the ground: glass, trees, prefabs, glows, updrafts.
const DROP: [u16; 7] = [18, 21, 23, 54, 55, 56, 159];

/// A block column's cells as the toolkit reads them: its ground runs (colliding, the dropped
/// kinds left out), its liquid's top.
struct Read<'a> {
    runs: Vec<&'a Run>,
    liquid: Option<i32>,
}

impl<'a> Read<'a> {
    fn of(runs: &'a [Run]) -> Self {
        let liquid = (runs.iter())
            .filter(|run| block_kinds::liquid(run.cell.kind))
            .map(|run| i32::from(run.high))
            .max();
        let runs = (runs.iter())
            .filter(|run| block_kinds::collides(run.cell.kind) && !DROP.contains(&run.cell.kind))
            .collect();
        Self { runs, liquid }
    }

    fn top(&self) -> Option<i32> {
        self.runs.last().map(|run| i32::from(run.high))
    }

    /// The top run's cells from the top down: (kind, value, thickness).
    fn stack(&self) -> Vec<(u16, u32, i32)> {
        let mut stack = Vec::new();
        let mut at = self.top();
        for run in self.runs.iter().rev() {
            if Some(i32::from(run.high)) != at {
                break;
            }
            stack.push((
                run.cell.kind,
                run.value(),
                i32::from(run.high) - i32::from(run.low) + 1,
            ));
            at = Some(i32::from(run.low) - 1);
        }
        stack
    }
}

/// The isles' Extra: the per-column rules.
struct Lost;

/// The counts of one world.
#[derive(Default)]
struct Tally {
    columns: u64,
    ruled: u64,
    wet: u64,
    sea_top: u64,
    far: u64,
    far_high: u64,
}

impl Tally {
    fn add(&mut self, other: &Self) {
        self.columns += other.columns;
        self.ruled += other.ruled;
        self.wet += other.wet;
        self.sea_top += other.sea_top;
        self.far += other.far;
        self.far_high += other.far_high;
    }

    /// The counts of `world`'s sample, `far` how far from other zones a top over 64 counts.
    fn of(world: &World, far: f64) -> Self {
        let g = &world.ground;
        let mut tally = Self::default();
        for column in &world.columns {
            for i in 0..BLOCK_COLUMNS {
                if !column.own[i] {
                    continue;
                }
                let [x, z] = column.at(i);
                let Some(zone) = g.zone_at(x, z) else {
                    continue;
                };
                let read = Read::of(column.runs(i));
                let Some(top) = read.top() else {
                    continue;
                };
                tally.columns += 1;
                tally.ruled += u64::from(stacked(&read, x, z, top));
                if let Some(liquid) = read.liquid.filter(|&liquid| liquid > top) {
                    tally.wet += 1;
                    tally.sea_top += u64::from(liquid == SEA_LEVEL);
                }
                let border = GroundCtx::new(g, Some(zone)).borders(x, z).warped_zone;
                if border >= far {
                    tally.far += 1;
                    tally.far_high += u64::from(top > 64);
                }
            }
        }
        tally
    }
}

/// Whether a column's top run is the capture's stack: two cells of sand (a top under the sea or
/// on the beach) or one of grass, then dirt down to the soil tree's depth, then stone.
fn stacked(read: &Read<'_>, x: i32, z: i32, top: i32) -> bool {
    let depth = crate::adventure::shapes::toolbox::soil::depth(
        crate::adventure::shapes::data::Soil::Tree,
        x,
        z,
    )
    .expect("the tree");
    let stack = read.stack();
    let (sand, grass, dirt, stone) = ((20, 1), (2, 10), (1, 9), (3, 0));
    let is = |at: usize, cell: (u16, u32), thick: i32| {
        stack
            .get(at)
            .is_some_and(|&(k, v, t)| (k, v) == cell && t == thick)
    };
    let below = |at: usize| stack.get(at).is_some_and(|&(k, v, _)| (k, v) == stone);
    let sandy = is(0, sand, 2) && is(1, dirt, depth - 2) && below(2);
    let grassy = top >= 60 && is(0, grass, 1) && is(1, dirt, depth - 1) && below(2);
    sandy || grassy
}

impl Extra for Lost {
    fn metrics(&self, sample: &Sample, rows: &PathRows) -> Metrics {
        let far = (rows.quick.get("top_over_64_pct"))
            .and_then(|row| row.within)
            .expect("top_over_64_pct's distance from other zones");
        let mut tally = Tally::default();
        std::thread::scope(|scope| {
            let worlds: Vec<_> = (sample.worlds.iter())
                .map(|world| scope.spawn(move || Tally::of(world, far)))
                .collect();
            for world in worlds {
                tally.add(&world.join().expect("a world's tally"));
            }
        });
        let pct = |n: u64, of: u64| 100.0 * n as f64 / of.max(1) as f64;
        let mut m = Metrics::default();
        m.set("stack_rule_pct", [pct(tally.ruled, tally.columns)]);
        m.set("sea_top_pct", [pct(tally.sea_top, tally.wet)]);
        m.set("top_over_64_pct", [pct(tally.far_high, tally.far)]);
        m
    }
}

#[test]
fn the_isles_match_the_capture() {
    // The fixture's quick rows with every cargo test, all of its rows under TRV_BIOME_FULL=1.
    harness::check("isles", &Lost);
}

#[test]
fn sea_held_at_coasts() {
    // The Lost Isles' water on sand two deep, at the sea's level. No sea water stands against
    // dry ground lower than it, on the isles' side of a border or the land's. The sea's water
    // fills the land's ground as far as the isles' field reaches.
    let g = ground(8, 4242);
    let isles: Vec<usize> = (0..g.recipe().zones.len())
        .filter(|&zone| g.recipe().zones[zone].biome == Biome::Isles)
        .collect();
    let (mut wet, mut coast) = (0, 0);
    for hex in (1..30).flat_map(|ring| Hex::ORIGIN.ring(ring)) {
        if !g
            .layout()
            .zone_of(hex)
            .is_some_and(|zone| isles.contains(&zone))
        {
            continue;
        }
        let [sx, sz] = g.layout().site(hex).map(|v| v as i32);
        for x in (sx - 96..sx + 96).step_by(3) {
            for z in (sz - 96..sz + 96).step_by(3) {
                let height = g.height(x, z);
                if g.water_top(x, z) != SEA_LEVEL || height >= SEA_LEVEL {
                    continue;
                }
                let zone = g.zone_at(x, z);
                if zone.is_some_and(|zone| isles.contains(&zone)) {
                    wet += 1;
                    let cells = [height, height - 1, height - 2].map(|y| g.cell(x, y, z));
                    assert_eq!(cells[..2], [SAND, SAND], "({x}, {z})");
                    assert_ne!(cells[2], SAND, "({x}, {z})");
                    assert_eq!(g.cell(x, SEA_LEVEL, z), water(0));
                }
                for (nx, nz) in [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)] {
                    coast += usize::from(g.zone_at(nx, nz) != zone);
                    let held = g.height(nx, nz) >= SEA_LEVEL || g.water_top(nx, nz) == SEA_LEVEL;
                    assert!(held, "({x}, {z}) leaks to ({nx}, {nz})");
                }
            }
        }
        if wet > 4_000 && coast > 40 {
            break;
        }
    }
    assert!(wet > 4_000 && coast > 40, "{wet} wet, {coast} at a coast");
}
