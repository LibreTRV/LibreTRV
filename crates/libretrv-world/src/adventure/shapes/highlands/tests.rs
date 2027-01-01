//! The highlands' own tests: the capture's per-column rules and
//! distributions their fixture keeps (tests/fixtures/biome_acceptance/highlands.yaml) and the
//! fjord's rivers held by their banks. The measures are the capture study's B checks.

use std::collections::{HashMap, VecDeque};

use crate::adventure::shapes::harness::fixture::PathRows;
use crate::adventure::shapes::harness::metrics::{self, Metrics};
use crate::adventure::shapes::harness::sample::{BLOCK_COLUMNS, Run, Sample, World};
use crate::adventure::shapes::harness::{self, Extra};
use crate::adventure::tests::ground;
use crate::adventure::{WATER_KIND, water};
use crate::block_kinds;
use crate::zones::Hex;

/// The kinds the toolkit leaves out of the ground: glass, trees, prefabs, glows, updrafts.
const DROP: [u16; 7] = [18, 21, 23, 54, 55, 56, 159];

/// A block column as the checks read it: its ground runs and its water runs, bottom up, each
/// `[lowest, highest]`.
struct Col {
    ground: Vec<[i32; 2]>,
    water: Vec<[i32; 2]>,
}

impl Col {
    fn of(runs: &[Run]) -> Option<Self> {
        let (mut ground, mut water): (Vec<[i32; 2]>, Vec<[i32; 2]>) = (Vec::new(), Vec::new());
        for run in runs {
            let (low, high) = (i32::from(run.low), i32::from(run.high));
            let list = if run.cell.kind == WATER_KIND {
                &mut water
            } else if block_kinds::collides(run.cell.kind) && !DROP.contains(&run.cell.kind) {
                &mut ground
            } else {
                continue;
            };
            match list.last_mut() {
                Some(last) if last[1] + 1 >= low => last[1] = last[1].max(high),
                _ => list.push([low, high]),
            }
        }
        (!ground.is_empty()).then_some(Self { ground, water })
    }

    fn top(&self) -> i32 {
        self.ground.last().map_or(0, |run| run[1])
    }

    /// The air gaps between its ground runs: first and last air.
    fn gaps(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        (self.ground.windows(2)).map(|pair| (pair[0][1] + 1, pair[1][0] - 1))
    }

    /// Its cave: the first gap of 2 or more whose first air lies in y 60 to 95.
    fn cave(&self) -> Option<(i32, i32)> {
        self.gaps()
            .find(|&(first, last)| last > first && (60..=95).contains(&first))
    }

    /// Its river: the water run topped in y 100 to 110 on ground, its top, depth and the roof's
    /// lowest `y` over it if one covers it.
    fn river(&self) -> Option<(i32, i32, Option<i32>)> {
        self.water.iter().find_map(|&[low, high]| {
            let on_ground = self.ground.iter().any(|run| run[1] == low - 1);
            ((100..=110).contains(&high) && high - low < 12 && on_ground).then(|| {
                let roof = (self.ground.iter())
                    .find(|run| run[0] > high)
                    .map(|run| run[0]);
                (high, high - low + 1, roof)
            })
        })
    }

    /// Its dry top: the top of a column no water stands over.
    fn dry(&self) -> Option<i32> {
        let top = self.top();
        (!self.water.iter().any(|run| run[0] > top)).then_some(top)
    }
}

/// A world's own block columns, read.
fn columns(world: &World) -> HashMap<(i32, i32), Col> {
    let mut found = HashMap::new();
    for column in &world.columns {
        for i in 0..BLOCK_COLUMNS {
            if !column.own[i] {
                continue;
            }
            let [x, z] = column.at(i);
            if let Some(col) = Col::of(column.runs(i)) {
                found.insert((x, z), col);
            }
        }
    }
    found
}

/// Each of `set`'s columns' 4-neighbour distance from the set's edge, 1 on the edge.
fn distances<T>(set: &HashMap<(i32, i32), T>) -> HashMap<(i32, i32), u32> {
    const AROUND: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    let mut d = HashMap::new();
    let mut queue = VecDeque::new();
    for &(x, z) in set.keys() {
        if AROUND
            .iter()
            .any(|(dx, dz)| !set.contains_key(&(x + dx, z + dz)))
        {
            d.insert((x, z), 1);
            queue.push_back((x, z));
        }
    }
    while let Some((x, z)) = queue.pop_front() {
        let next = d[&(x, z)] + 1;
        for (dx, dz) in AROUND {
            let n = (x + dx, z + dz);
            if set.contains_key(&n) && !d.contains_key(&n) {
                d.insert(n, next);
                queue.push_back(n);
            }
        }
    }
    d
}

fn pct(n: usize, of: usize) -> f64 {
    100.0 * n as f64 / of.max(1) as f64
}

/// The share `n` of `of`, 100 where there is nothing to count (a rule nothing broke).
fn pct_or_all(n: usize, of: usize) -> f64 {
    if of == 0 { 100.0 } else { pct(n, of) }
}

/// The `p` quantile of `values`, the toolkit's (nearest rank, rounding half up).
fn quantile(values: &mut [f64], p: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    let at = (p * (values.len() - 1) as f64 + 0.5).floor() as usize;
    values[at.min(values.len() - 1)]
}

/// The highlands' Extra: the per-column rules and the survey's B checks.
struct Highlands;

impl Highlands {
    /// highlands02's cave band.
    fn caves(sample: &Sample, m: &mut Metrics) {
        let (mut caves, mut floor, mut steps, mut cliffs) = (0, 0, 0, 0);
        let mut inner = Vec::new();
        for world in &sample.worlds {
            let cols = columns(world);
            let mut cave: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
            for (&(x, z), col) in &cols {
                if let Some((first, last)) = col.cave() {
                    cave.insert((x, z), (first, last));
                    floor += usize::from((71..=75).contains(&first));
                }
                if let (Some(a), Some(b)) = (col.dry(), cols.get(&(x + 1, z)).and_then(Col::dry)) {
                    steps += 1;
                    cliffs += usize::from((a - b).abs() >= 9);
                }
            }
            caves += cave.len();
            for (at, d) in distances(&cave) {
                if d >= 5 {
                    inner.push(cave[&at]);
                }
            }
        }
        m.set("cliff_pct", [pct(cliffs, steps)]);
        m.set("first_71_75_pct", [pct(floor, caves)]);
        let of = |f: fn(&(i32, i32)) -> i32| -> f64 {
            let mut v: Vec<f64> = inner.iter().map(|p| f64::from(f(p))).collect();
            quantile(&mut v, 0.5)
        };
        let d5 = [of(|p| p.0), of(|p| p.1), of(|p| p.1 - p.0 + 1)];
        m.set("d5_first_last_height_q50", d5);
    }

    /// highlands_oxbow's rivers.
    fn fjord(sample: &Sample, m: &mut Metrics) {
        let (mut wet, mut topped, mut bedded, mut all, mut stray) = (0, 0, 0, 0, 0);
        let mut depths: [Vec<f64>; 3] = Default::default();
        let (mut d1_roofs, mut d4_roofs) = (Vec::new(), Vec::new());
        for world in &sample.worlds {
            let cols = columns(world);
            let mut river = HashMap::new();
            let (mut dry, mut high) = (0, 0);
            for (&(x, z), col) in &cols {
                all += 1;
                if !col.water.is_empty() {
                    wet += 1;
                    topped += usize::from(col.water.iter().all(|run| run[1] == 106));
                    let beds = [100, 102, 103];
                    let bed = |run: &[i32; 2]| beds.contains(&(run[0] - 1));
                    bedded += usize::from(col.water.iter().all(bed));
                }
                // Covered air only over a river's water, under its vault.
                let watered = |first: i32, last: i32| {
                    (col.water.iter()).any(|run| run[0] == first || run[1] + 1 == first)
                        && last <= 122
                };
                stray += usize::from(col.gaps().any(|(first, last)| !watered(first, last)));
                if let Some(found) = col.river() {
                    river.insert((x, z), found);
                }
                if let Some(top) = col.dry() {
                    dry += 1;
                    high += usize::from(top > 130);
                }
            }
            let has_uplands = high * 20 >= dry;
            for (at, d) in distances(&river) {
                let (_, depth, roof) = river[&at];
                depths[match d {
                    1 => 0,
                    2 | 3 => 1,
                    _ => 2,
                }]
                .push(f64::from(depth));
                if d == 1 {
                    d1_roofs.extend(roof.map(f64::from));
                } else if d >= 4 && has_uplands {
                    d4_roofs.extend(roof.map(f64::from));
                }
            }
        }
        m.set("water_top_pct", [pct_or_all(topped, wet)]);
        m.set("bed_levels_pct", [pct_or_all(bedded, wet)]);
        m.set("stray_air_pct", [pct(stray, all)]);
        let [mut a, mut b, mut c] = depths;
        let q50 = |v: &mut Vec<f64>| quantile(v, 0.5);
        m.set(
            "river_depth_q50_d1_d23_d4",
            [q50(&mut a), q50(&mut b), q50(&mut c)],
        );
        m.set("d1_roof_bottom_q50", [q50(&mut d1_roofs)]);
        m.set("d4_roof_bottom_q50", [q50(&mut d4_roofs)]);
    }
}

impl Extra for Highlands {
    fn metrics(&self, sample: &Sample, _: &PathRows) -> Metrics {
        let generic = metrics::ground(&sample.columns());
        let pick = |name: &str, at: &[usize]| -> Vec<f64> {
            let all = generic.get(name).unwrap_or(&[]);
            at.iter().filter_map(|&i| all.get(i).copied()).collect()
        };
        let mut m = Metrics::default();
        if sample.path == "highlands02" {
            Self::caves(sample, &mut m);
            m.set("major_2_0_bottom_q50", pick("major_2_0_bottom_q", &[1]));
            m.set("gap_q_50_75", pick("gap_q", &[5, 6]));
        } else {
            Self::fjord(sample, &mut m);
            m.set("water_depth_q50", pick("water_depth_q", &[5]));
        }
        m
    }
}

#[test]
fn the_highlands_match_the_capture() {
    // The fixture's quick rows with every cargo test, all of its rows under TRV_BIOME_FULL=1.
    harness::check("highlands", &Highlands);
}

#[test]
fn fjord_rivers_stay_banked() {
    // Water stands at y 106 in the fjord's channels, open on the plain and in tunnels under the
    // uplands, and nowhere against air: each water cell's neighbours at its level are water or
    // ground. Uber 5's worlds hold Frigga's Fjord (its zone list).
    let g = ground(8, 4242);
    let fjord: Vec<usize> = (0..g.recipe().zones.len())
        .filter(|&zone| g.recipe().zones[zone].biome_path() == "biome/highlands_oxbow")
        .collect();
    assert!(!fjord.is_empty(), "Uber 5 holds Frigga's Fjord");
    let (mut open, mut covered) = (0, 0);
    for hex in (1..30).flat_map(|ring| Hex::ORIGIN.ring(ring)) {
        if !(g.layout().zone_of(hex)).is_some_and(|zone| fjord.contains(&zone)) {
            continue;
        }
        let [sx, sz] = g.layout().site(hex).map(|v| v as i32);
        for x in sx - 80..sx + 80 {
            for z in sz - 80..sz + 80 {
                if g.cell(x, 106, z) != water(0) {
                    continue;
                }
                if (107..=123).any(|y| g.solid(x, y, z)) {
                    covered += 1;
                } else {
                    open += 1;
                }
                for (nx, nz) in [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)] {
                    let held = g.solid(nx, 106, nz) || g.cell(nx, 106, nz).kind == WATER_KIND;
                    assert!(held, "({x}, 106, {z}) leaks to ({nx}, {nz})");
                }
            }
        }
        if open > 3_000 && covered > 300 {
            break;
        }
    }
    assert!(
        open > 3_000 && covered > 300,
        "{open} open, {covered} covered"
    );
}
