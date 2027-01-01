//! The spires' own tests: the capture's measures its fixture keeps
//! (tests/fixtures/biome_acceptance/spires.yaml; the capture study's checkers in Rust), and no
//! water by another path's ground.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::adventure::shapes::harness::fixture::PathRows;
use crate::adventure::shapes::harness::metrics::Metrics;
use crate::adventure::shapes::harness::sample::{BLOCK_COLUMNS, Run, Sample};
use crate::adventure::shapes::harness::{self, Extra};
use crate::adventure::tests::ground;
use crate::block_kinds::liquid;
use crate::zones::Hex;

/// The kinds the checkers count as ground: dirt, grass, stone, bedrock and the dungeons' hard dirt
/// and stone (no plant).
const TERRAIN: [u16; 7] = [1, 2, 3, 15, 35, 50, 51];

const N4: [[i32; 2]; 4] = [[1, 0], [-1, 0], [0, 1], [0, -1]];
/// The floor of a path: spires01's plain and the family's own recipes' at the sea's level,
/// spires02's basins one higher.
fn floor_of(path: &str) -> i32 {
    if path == "spires02" { 61 } else { 60 }
}

/// A block column as the checkers read it: the ground's top and the water's over it.
#[derive(Debug, Clone, Copy)]
struct Col {
    top: i32,
    water: Option<i32>,
    top_cell: (u16, u32),
}

impl Col {
    fn of(runs: &[Run]) -> Option<Self> {
        let last = (runs.iter()).rfind(|run| TERRAIN.contains(&run.cell.kind))?;
        let top = i32::from(last.high);
        let water = (runs.iter())
            .filter(|run| liquid(run.cell.kind) && i32::from(run.low) > top)
            .map(|run| i32::from(run.high))
            .max();
        Some(Self {
            top,
            water,
            top_cell: (last.cell.kind, last.value()),
        })
    }

    fn depth(&self) -> Option<i32> {
        self.water.map(|water| water - self.top)
    }
}

/// The values at `qs` of sorted `values`, as the checkers take them (the nearest rank).
fn quantiles(values: &mut [f64], qs: &[f64]) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    if values.is_empty() {
        return Vec::new();
    }
    // Within the list: the conversion is exact.
    let last = (values.len() - 1) as f64;
    (qs.iter())
        .map(|&q| values[((q * last + 0.5) as usize).min(values.len() - 1)])
        .collect()
}

fn pct(n: usize, of: usize) -> f64 {
    100.0 * n as f64 / of.max(1) as f64
}

/// The share of columns that keep a rule, of `of` that it applies to: 100 where it applies to
/// none.
fn kept(n: usize, of: usize) -> f64 {
    if of == 0 { 100.0 } else { pct(n, of) }
}

/// Breadth-first distances inside `set` from its columns beside a dry one of `cols` (1 there).
fn inner(set: &HashSet<[i32; 2]>, cols: &HashMap<[i32; 2], Col>) -> HashMap<[i32; 2], u32> {
    let mut sorted: Vec<[i32; 2]> = set.iter().copied().collect();
    sorted.sort_unstable();
    let (mut dist, mut queue) = (HashMap::new(), VecDeque::new());
    for [x, z] in sorted {
        let shore = N4
            .iter()
            .any(|[dx, dz]| (cols.get(&[x + dx, z + dz])).is_some_and(|col| col.water.is_none()));
        if shore {
            dist.insert([x, z], 1);
            queue.push_back([x, z]);
        }
    }
    while let Some(at) = queue.pop_front() {
        let next = dist[&at] + 1;
        for [dx, dz] in N4 {
            let n = [at[0] + dx, at[1] + dz];
            if set.contains(&n) && !dist.contains_key(&n) {
                dist.insert(n, next);
                queue.push_back(n);
            }
        }
    }
    dist
}

#[derive(Default)]
struct Tally {
    floor: i32,
    columns: usize,
    dry: usize,
    dry_under: usize,
    wet: usize,
    water_at_floor: usize,
    wet_dirt: usize,
    stone_tops: usize,
    by_inner: [Vec<f64>; 4],
    banks: usize,
    banks_at_floor: usize,
}

impl Tally {
    fn world(&mut self, cols: &HashMap<[i32; 2], Col>) {
        let floor = self.floor;
        let mut wet: HashMap<[i32; 2], i32> = HashMap::new();
        for (&at, col) in cols {
            self.columns += 1;
            self.stone_tops += usize::from(col.top_cell.0 == 3);
            if let Some(depth) = col.depth() {
                wet.insert(at, depth);
                self.wet += 1;
                self.water_at_floor += usize::from(col.water == Some(floor));
                self.wet_dirt += usize::from(col.top_cell.0 == 1);
                continue;
            }
            self.dry += 1;
            self.dry_under += usize::from(col.top < floor);
        }
        self.water(cols, &wet, floor);
    }

    /// The water's depths by distance from its shore, its banks.
    fn water(&mut self, cols: &HashMap<[i32; 2], Col>, wet: &HashMap<[i32; 2], i32>, floor: i32) {
        let set: HashSet<[i32; 2]> = wet.keys().copied().collect();
        let dist = inner(&set, cols);
        for (at, &d) in &dist {
            if let Some(k) = [1, 3, 6, 10].iter().position(|&want| want == d.min(10)) {
                self.by_inner[k].push(f64::from(wet[at]));
            }
        }
        for &[x, z] in wet.keys() {
            for [dx, dz] in N4 {
                let Some(col) = cols.get(&[x + dx, z + dz]) else {
                    continue;
                };
                if col.water.is_none() {
                    self.banks += 1;
                    self.banks_at_floor += usize::from(col.top == floor);
                }
            }
        }
    }

    fn metrics(mut self) -> Metrics {
        let mut m = Metrics::default();
        m.set("dry_under_floor_pct", [pct(self.dry_under, self.dry)]);
        m.set("stone_top_pct", [pct(self.stone_tops, self.columns)]);
        m.set("water_at_floor_pct", [kept(self.water_at_floor, self.wet)]);
        m.set("water_on_dirt_pct", [kept(self.wet_dirt, self.wet)]);
        if self.wet > 0 {
            let medians = (self.by_inner.iter_mut())
                .map(|depths| quantiles(depths, &[0.5]).first().copied().unwrap_or(0.0))
                .collect::<Vec<f64>>();
            m.set("depth_by_inner", medians);
            m.set("banks_at_floor_pct", [pct(self.banks_at_floor, self.banks)]);
        }
        m
    }
}

/// The spires' [`Extra`]: the checkers' measures.
struct Spires;

impl Extra for Spires {
    fn metrics(&self, sample: &Sample, _: &PathRows) -> Metrics {
        let floor = floor_of(&sample.path);
        let mut tally = Tally {
            floor,
            ..Tally::default()
        };
        for world in &sample.worlds {
            let mut cols = HashMap::new();
            for column in &world.columns {
                for i in (0..BLOCK_COLUMNS).filter(|&i| column.own[i]) {
                    if let Some(col) = Col::of(column.runs(i)) {
                        cols.insert(column.at(i), col);
                    }
                }
            }
            tally.world(&cols);
        }
        tally.metrics()
    }
}

#[test]
fn the_forbidden_spires_match_the_capture() {
    harness::check("spires", &Spires);
}

/// How near another path's ground no water lies, in blocks: the shape's fade starts 8 out along
/// the warped outline, which this reads in straight lines (with slack for the outline).
const DRY_BY_OTHERS: i32 = 5;

/// The water keeps off other paths' ground. No water column has another path's within
/// [`DRY_BY_OTHERS`] (none in the last 16 blocks before a border). The plain at the
/// water's level still runs up to it, so no river runs into a neighbour's hill. So on a club's
/// ground: the official land's water reaches past its borders.
#[test]
fn water_avoids_other_paths() {
    let g = ground(7, 11).of_families();
    let (layout, zones) = (g.layout(), &g.recipe().zones);
    let row = |x: i32, z: i32| g.zone_at(x, z).map(|zone| zones[zone].row_name());
    let by_others = |x: i32, z: i32| {
        let r = DRY_BY_OTHERS;
        (-r..=r).any(|dx| {
            (-r..=r).any(|dz| dx * dx + dz * dz <= r * r && row(x + dx, z + dz) != row(x, z))
        })
    };
    let spires = |hex: Hex| {
        layout
            .zone_of(hex)
            .is_some_and(|z| zones[z].row_name() == "spires")
    };
    // The middle of each border between a spires hex and another path's, the first 60.
    let hexes = (1..30).flat_map(|ring| Hex::ORIGIN.ring(ring));
    let borders = (hexes.filter(|&hex| spires(hex))).flat_map(|hex| {
        (Hex::ORIGIN.ring(1).into_iter())
            .map(move |step| (hex, Hex::new(hex.q + step.q, hex.r + step.r)))
            .filter(|&(_, other)| !spires(other) && layout.zone_of(other).is_some())
    });
    let (mut plain, mut water) = (0, 0);
    for (hex, other) in borders.take(60) {
        let ([ax, az], [bx, bz]) = (layout.site(hex), layout.site(other));
        // Within the map: the conversions are exact.
        let [mx, mz] = [((ax + bx) / 2.0) as i32, ((az + bz) / 2.0) as i32];
        for x in mx - 16..=mx + 16 {
            for z in mz - 16..=mz + 16 {
                if row(x, z) != Some("spires") {
                    continue;
                }
                let natural = g.natural_at(x, z);
                let wet = natural.wet.liquid.is_some();
                if (natural.height == 60 || wet) && by_others(x, z) {
                    plain += usize::from(!wet);
                    water += usize::from(wet);
                }
            }
        }
    }
    assert!(plain >= 50, "{plain} plain columns by another path");
    assert_eq!(water, 0, "water columns by another path");
}
