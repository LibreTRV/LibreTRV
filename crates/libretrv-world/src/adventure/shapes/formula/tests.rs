//! The formulas against the recorded ground, and what every land of them keeps.

use std::collections::BTreeMap;

use super::*;
use crate::adventure::dungeons::FLOOR_RAMP_MOST;
use crate::adventure::shapes::toolbox::borders::Pieces;
use crate::adventure::shapes::toolbox::weights::Weights;
use crate::adventure::shapes::{Family, Seeds, data};
use crate::adventure::tests::{counted, ground, made_up_kits};
use crate::adventure::{AdventureGround, CAVE_AIR};
use crate::club_world::ClubTemplate;
use crate::clubs::ClubId;
use crate::columns::ShellTemplate;
use crate::worlds::{Biome, TierWorld};

/// The land `key`, its layers moved by `offsets` one after another.
fn land(key: &str, offsets: &[[f32; 2]]) -> Land {
    let biome = Biome::of_official_path(key).unwrap();
    let (key, row) = data::file(Family::of(biome).unwrap())
        .rows
        .get_key_value(key)
        .unwrap();
    let seeds = Seeds {
        world: 1,
        zone: 1,
        key: 1,
        family: 1,
    };
    let build = Build {
        key,
        row,
        shared: None,
        biome: biome.row(),
        seeds,
        floor_capped: false,
    };
    let formulas = super::row(key).unwrap();
    let mut given = offsets.iter().copied();
    let mut next = || given.next().expect("an offset a layer");
    Land {
        height: Height::new(&formulas.shifted, &mut next).unwrap(),
        ..Land::new(&build, formulas).unwrap()
    }
}

/// Block columns cut from recorded worlds, for a check by hand: `TRV_LAND_COLUMNS` names their
/// folder, which isn't in the repository.
struct Recorded {
    root: std::path::PathBuf,
    /// By land and world, an offset a layer: `offsets.txt`, a line `<land> <world> <x> <z> ...`.
    offsets: BTreeMap<(String, String), Vec<[f32; 2]>>,
}

/// A recorded block column: a line of `<land>.txt`, `<x> <z> <world> <inner> <top> <soil> <n>`, then
/// the first and last air of its `n` voids. `inner` is how many map columns it lies inside its
/// land, -1 in a column of two lands.
struct Column {
    at: [i32; 2],
    inner: i32,
    top: i32,
    /// Its highest void.
    void: Option<(i32, i32)>,
}

impl Recorded {
    fn open() -> Option<Self> {
        let root = std::path::PathBuf::from(std::env::var_os("TRV_LAND_COLUMNS")?);
        let mut recorded = Self {
            root,
            offsets: BTreeMap::new(),
        };
        for line in recorded.read("offsets.txt").lines() {
            let mut words = line.split(' ');
            let key = (words.next().unwrap().into(), words.next().unwrap().into());
            let numbers: Vec<f32> = words.map(|word| word.parse().unwrap()).collect();
            recorded.offsets.insert(key, numbers.as_chunks().0.to_vec());
        }
        Some(recorded)
    }

    fn read(&self, name: &str) -> String {
        let path = self.root.join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    /// The columns of the land `key`, by world.
    fn columns(&self, key: &str) -> BTreeMap<String, Vec<Column>> {
        let mut worlds: BTreeMap<String, Vec<Column>> = BTreeMap::new();
        for line in self.read(&format!("{key}.txt")).lines() {
            let words: Vec<&str> = line.split(' ').collect();
            let n = |at: usize| words[at].parse().unwrap();
            let voids = (7..words.len()).step_by(2).map(|at| (n(at), n(at + 1)));
            worlds.entry(words[2].to_owned()).or_default().push(Column {
                at: [n(0), n(1)],
                inner: n(3),
                top: n(4),
                void: voids.max_by_key(|(low, high)| high - low),
            });
        }
        worlds
    }

    /// The land `key` as it lies in `world`, where its offsets are known.
    fn land(&self, key: &str, world: &str) -> Option<Land> {
        let offsets = self.offsets.get(&(key.to_owned(), world.to_owned()))?;
        Some(land(key, offsets))
    }
}

/// How many columns were looked at, had the recorded top, were the same whole, hold a cave, and
/// hold the same one.
#[derive(Default, Clone, Copy)]
struct Count([usize; 5]);

impl Count {
    /// Counts `column` against what `land` makes of its blended height.
    fn add(&mut self, land: &Land, column: &Column, blended: f64) {
        let [x, z] = column.at;
        let made = land.column([x, z], blended, 1.0, true);
        let sand = land.sand.as_ref().and_then(|sand| sand.at(x, z));
        let cave = Land::cave(made.extra)
            .map(|(low, high)| (sand.map_or(low, |sand| low.max(sand + 1)), high))
            .filter(|(low, high)| low <= high);
        let caved = cave.is_some() || column.void.is_some();
        let same = cave == column.void;
        let hits = [
            true,
            made.height == column.top,
            made.height == column.top && same,
            caved,
            caved && same,
        ];
        for (count, hit) in self.0.iter_mut().zip(hits) {
            *count += usize::from(hit);
        }
    }

    fn join(&mut self, other: Self) {
        for (count, more) in self.0.iter_mut().zip(other.0) {
            *count += more;
        }
    }

    /// Prints it, and returns the share of whole columns.
    fn report(&self, name: &str) -> f64 {
        let share = |part: usize, of: usize| 100.0 * part as f64 / of.max(1) as f64;
        let [columns, tops, whole, caves, same] = self.0;
        println!(
            "{name}: {columns} columns, tops {:.2} %, whole {:.2} %; of {caves} over a cave {:.2} %",
            share(tops, columns),
            share(whole, columns),
            share(same, caves),
        );
        share(whole, columns)
    }
}

/// Every land by its formula, two map columns or more inside it (one where it has no more).
#[test]
fn recorded_lands_stand() {
    let Some(recorded) = Recorded::open() else {
        return;
    };
    for key in FILE.lands.keys() {
        let mut all = Count::default();
        for (world, columns) in recorded.columns(key) {
            let Some(land) = recorded.land(key, &world) else {
                continue;
            };
            let most = columns.iter().map(|column| column.inner).max().unwrap();
            let mut count = Count::default();
            for column in columns.iter().filter(|column| column.inner >= most.min(2)) {
                let [x, z] = column.at;
                count.add(&land, column, land.field(x, z, 0.0));
            }
            count.report(&format!("{key} {world}"));
            all.join(count);
        }
        assert!(all.report(key) >= 95.0, "{key}");
    }
}

/// Where the lands meet each other, by the official blend over the recorded worlds' outlines:
/// `outlines.txt`, a line a cell, `<world> <q> <r> <land> <x> <z> ...`.
#[test]
fn recorded_borders_stand() {
    let Some(recorded) = Recorded::open() else {
        return;
    };
    type Cell = (Option<usize>, Arc<Pieces>, [f64; 4]);
    let keys: Vec<&String> = FILE.lands.keys().collect();
    let mut worlds: BTreeMap<String, Vec<Cell>> = BTreeMap::new();
    for line in recorded.read("outlines.txt").lines() {
        let words: Vec<&str> = line.split(' ').collect();
        let numbers: Vec<f32> = words[4..]
            .iter()
            .map(|word| word.parse().unwrap())
            .collect();
        let points = || numbers.as_chunks::<2>().0.iter().copied();
        let bound = |axis: usize, pick: fn(f32, f32) -> f32| -> f64 {
            points().map(|p| p[axis]).reduce(pick).unwrap().into()
        };
        let bounds = [
            bound(0, f32::min),
            bound(0, f32::max),
            bound(1, f32::min),
            bound(1, f32::max),
        ];
        let land = keys.iter().position(|key| *key == words[3]);
        let outline = Arc::new(Pieces::through(points()));
        let cells = worlds.entry(words[0].to_owned()).or_default();
        cells.push((land, outline, bounds));
    }
    let mut all = Count::default();
    let mut by_land: Vec<BTreeMap<String, Vec<Column>>> =
        keys.iter().map(|key| recorded.columns(key)).collect();
    for (world, cells) in worlds {
        let lands: Vec<Option<Land>> = keys.iter().map(|key| recorded.land(key, &world)).collect();
        let mut pairs: BTreeMap<String, Count> = BTreeMap::new();
        for (own, columns) in by_land.iter_mut().enumerate() {
            let Some(land) = &lands[own] else { continue };
            let mut tiles: BTreeMap<[i32; 2], Vec<Column>> = BTreeMap::new();
            for column in columns.remove(&world).unwrap_or_default() {
                let origin = crate::columns::column_origin(column.at[0], column.at[1]);
                tiles.entry(origin).or_default().push(column);
            }
            for (origin, columns) in tiles {
                let [x, z] = origin.map(f64::from);
                let near = cells.iter().filter(|(_, _, [x0, x1, z0, z1])| {
                    *x0 < x + 40.0 && *x1 > x - 24.0 && *z0 < z + 40.0 && *z1 > z - 24.0
                });
                let weights = Weights::over(
                    origin,
                    near.map(|(land, outline, _)| (*land, Arc::clone(outline))),
                );
                for column in columns {
                    let mut met = Vec::new();
                    let [x, z] = column.at;
                    let field = |zone: Option<usize>| {
                        met.extend(zone);
                        zone.and_then(|zone| lands[zone].as_ref())
                            .map_or(0.0, |land| land.field(x, z, 0.0))
                    };
                    let known =
                        |zone: Option<usize>| zone.is_some_and(|zone| lands[zone].is_some());
                    let within = [x - origin[0], z - origin[1]];
                    let blend = weights.blend(within, Some(own), field, known);
                    met.sort_unstable();
                    met.dedup();
                    if blend.other > 0.0 || met.len() < 2 {
                        continue;
                    }
                    let names: Vec<&str> = met.iter().map(|&zone| keys[zone].as_str()).collect();
                    let pair = pairs.entry(names.join(" + ")).or_default();
                    pair.add(land, &column, blend.height);
                }
            }
        }
        for (names, count) in pairs {
            count.report(&format!("{world} {names}"));
            all.join(count);
        }
    }
    assert!(all.report("all borders") >= 95.0);
}

/// Only an adventure world's official zones stand on a formula: not the tutorial's, whose village
/// has its own hills, and not a club's world.
#[test]
fn adventure_worlds_alone_take_formulas() {
    let formulas = |g: &AdventureGround| -> Vec<bool> {
        let of_row = |zone: usize| {
            let path = g.ground_path(zone).and_then(|path| path.rsplit('/').next());
            path.is_some_and(|key| super::row(key).is_some())
        };
        (0..g.shapes.len())
            .filter(|&zone| of_row(zone))
            .map(|zone| g.shapes[zone].formula)
            .collect()
    };
    let adventure = formulas(&ground(15, 3));
    assert!(adventure.len() >= 8 && adventure.iter().all(|&formula| formula));
    let tutorial = AdventureGround::new(TierWorld::tutorial(5), ShellTemplate::blank()).unwrap();
    let club = ClubTemplate::of(crate::data::Data::builtin().clubs(), 2, false).unwrap();
    let club = club.land(ClubId(5), ShellTemplate::blank());
    for g in [tutorial, club] {
        assert!(!formulas(&g).contains(&true));
    }
}

/// Every land has hills, roofed caves and mouths. A cave keeps two blocks over it, and a mouth's
/// floor lies under the hill.
#[test]
fn lands_hold_caves_and_mouths() {
    for key in FILE.lands.keys() {
        let land = land(key, &[[400.0, -700.0]; 4]);
        let (mut caves, mut mouths, mut tops) = (0, 0, (i32::MAX, 0));
        for x in (-4_000..4_000).step_by(61) {
            for z in (-4_000..4_000).step_by(67) {
                let ground = land.field(x, z, 0.0).round() as i32;
                tops = (tops.0.min(ground), tops.1.max(ground));
                let made = land.column([x, z], f64::from(ground), 1.0, true);
                if let Some((low, high)) = Land::cave(made.extra) {
                    assert!(1 <= low && low <= high && high <= made.height - 2);
                    caves += 1;
                }
                mouths += usize::from(made.height < ground);
            }
        }
        assert!(caves > 200 && mouths > 50, "{key}: {caves} and {mouths}");
        assert!(tops.0 >= 65 && tops.1 <= 200, "{key}: {tops:?}");
        // Near the spawn there is none.
        let solid = land.column([0, 0], 90.0, 0.0, false);
        assert_eq!((solid.height, Land::cave(solid.extra)), (90, None));
    }
}

/// The Boneyard's dunes: sand from the hill's own top up, the land's stone under it, and planners
/// read the hill. Sand lies in the caves too, up to the same level as outside.
#[test]
fn sand_fills_lows_caves_and_dunes() {
    let g = counted(ground(4, 11).with_dungeons(made_up_kits()));
    let (mut dunes, mut filled) = (0, 0);
    for x in (-2_400..2_400).step_by(5) {
        for z in (-2_400..2_400).step_by(37) {
            let natural = g.natural_at(x, z);
            let path = natural.zone.and_then(|zone| g.ground_path(zone));
            if path != Some("biome/frontier01") || g.near_dungeon(x, z) || g.lot_of(x, z).is_some()
            {
                continue;
            }
            let profile = g.profile_alone(x, z);
            let cell = |y: i32| {
                let layers = &profile.layers;
                layers.cell(profile.height, profile.water, None, y)
            };
            if let Some(hill) = Land::under_sand(natural.extra)
                && natural.height > hill + 20
                && profile.height == natural.height
                && Land::cave(natural.extra).is_none()
            {
                assert!((hill..=natural.height).all(|y| cell(y) == SAND), "{x} {z}");
                assert_ne!(cell(hill - 1), SAND);
                dunes += 1;
            }
            if let Some((low, high)) = Land::cave(natural.extra)
                && profile.height == natural.height
                && cell(low) == SAND
                && cell(high) == CAVE_AIR
            {
                let first = (low..=high).find(|&y| cell(y) != SAND).unwrap();
                assert!((60..=71).contains(&first), "{x} {z}: sand to {first}");
                filled += 1;
            }
        }
    }
    assert!(dunes > 50 && filled > 5, "{dunes} and {filled}");
}

/// No dune stands within the row's `keep_out` of a dungeon: the floors there ease from the hill
/// under it, not from its top, and no sand tops the column.
#[test]
fn no_dune_stands_by_a_dungeon() {
    let sand = super::row("frontier01").unwrap().fixed.sand.as_ref();
    let keep_out = sand.unwrap().keep_out;
    let mut by = 0;
    for (tier, seed) in [(3, 7), (4, 11), (7, 5), (3, 23)] {
        let g = counted(ground(tier, seed).with_dungeons(made_up_kits()));
        for (_, dungeon) in g.mapped_dungeons() {
            let ([x0, z0], [x1, z1]) = dungeon.extent();
            for x in x0 - 12..=x1 + 12 {
                for z in z0 - 12..=z1 + 12 {
                    let natural = g.natural_at(x, z);
                    let path = natural.zone.and_then(|zone| g.ground_path(zone));
                    let hill = Land::under_sand(natural.extra);
                    let (Some("biome/frontier01"), Some(hill)) = (path, hill) else {
                        continue;
                    };
                    let dune = natural.height > hill + 20;
                    if !dune || !g.meets_footprint([x, z], [x, z], keep_out) {
                        continue;
                    }
                    by += 1;
                    let floors = g.dungeons_covering(x, z, FLOOR_RAMP_MOST);
                    let floor = floors.iter().map(|dungeon| dungeon.floor()).max();
                    let height = g.height(x, z);
                    let most = floor.map_or(hill, |floor| floor.max(hill));
                    assert!(height <= most, "({x}, {z}) at {height} over {most}");
                    let top = g.cell(x, height, z);
                    assert_ne!(top.kind, SAND.kind, "({x}, {z}) sand at {height}");
                }
            }
        }
    }
    assert!(by >= 10, "{by} dune columns by a dungeon");
}
