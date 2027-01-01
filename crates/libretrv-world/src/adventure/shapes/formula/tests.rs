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

/// What the land `key` is built from, its seeds all 1.
fn build_of(key: &str) -> Build {
    let biome = Biome::of_official_path(key).unwrap_or(Biome::Sea);
    Build {
        key: FILE.lands.get_key_value(key).unwrap().0,
        row: Family::of(biome).map_or(&*PLAIN, |family| &data::file(family).rows[key]),
        shared: None,
        biome: biome.row(),
        seeds: Seeds {
            world: 1,
            zone: 1,
            key: 1,
            family: 1,
        },
        floor_capped: false,
    }
}

/// The land `key`, its layers moved by `offsets` one after another.
fn land(key: &str, offsets: &[[f32; 2]]) -> Land {
    let (build, formulas) = (build_of(key), &FILE.lands[key]);
    let mut given = offsets.iter().copied();
    let mut next = || given.next().expect("an offset a layer");
    let height = Expr::new(&formulas.shifted, &mut next).unwrap();
    Land::new(&build, formulas, height, 0.0).unwrap()
}

/// The lands that [`Land`] makes: all but the Sundered Uplands, whose plates are a shape of their
/// own.
fn lands() -> impl Iterator<Item = &'static String> {
    (FILE.lands.iter())
        .filter(|(_, land)| land.fixed.plates.is_none())
        .map(|(key, _)| key)
}

/// Block columns cut from recorded worlds, for a check by hand: `TRV_LAND_COLUMNS` names their
/// folder, which isn't in the repository.
struct Recorded {
    root: std::path::PathBuf,
    /// By land and world, an offset a layer: `offsets.txt`, a line `<land> <world> <x> <z> ...`.
    offsets: BTreeMap<(String, String), Vec<[f32; 2]>>,
}

/// A recorded block column: a line of `<land>.txt`, `<x> <z> <world> <inner> <top> <soil> <liquid>
/// <level> <n>`, then the lowest and the highest cell of its `n` voids. `liquid` is the kind of what
/// lies on its top, 0 for none; a void's liquid counts as air. `inner` and `soil` aren't read here.
struct Column {
    at: [i32; 2],
    top: i32,
    liquid: Option<(i32, u16)>,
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
            let voids = (9..words.len()).step_by(2).map(|at| (n(at), n(at + 1)));
            worlds.entry(words[2].to_owned()).or_default().push(Column {
                at: [n(0), n(1)],
                top: n(4),
                // A kind: the conversion is exact.
                liquid: (n(6) > 0).then(|| (n(7), n(6) as u16)),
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

/// How many columns were looked at, had the recorded top and the liquid on it, were the same whole,
/// hold a void, and hold the same one.
#[derive(Default, Clone, Copy)]
struct Count([usize; 6]);

/// A column deep inside its land, far from any spawn.
const DEEP: Lie = Lie {
    sanded: 1.0,
    clear: true,
    held: 1.0,
};

impl Count {
    /// Counts `column` against `made`, what `land` makes of it.
    fn add(&mut self, land: &Land, column: &Column, made: Settled) {
        let [x, z] = column.at;
        let sand = land.sand.as_ref().and_then(|sand| sand.at(x, z));
        let void = Land::void(made.extra)
            .map(|(low, high)| (sand.map_or(low, |sand| low.max(sand + 1)), high))
            .filter(|(low, high)| low <= high);
        let liquid = made.liquid.map(|(top, kind)| (top, kind.still()));
        // Where the streets run is ours.
        let street = matches!(land.dress, Dress::Streets(_));
        let held = void.is_some() || column.void.is_some();
        // Where frosting lies is ours: both tops are the grass's under it.
        let frost = made.extra & LOOSE != 0 && Land::under(made.extra) < made.height;
        let top = made.height - i32::from(frost);
        let (same, topped) = (void == column.void, top == column.top);
        let topped = topped && (street || liquid == column.liquid);
        let hits = [
            true,
            topped,
            topped && same,
            held,
            held && same,
            void.is_some(),
        ];
        for (count, hit) in self.0.iter_mut().zip(hits) {
            *count += usize::from(hit);
        }
        if std::env::var_os("TRV_LAND_MISSES").is_some()
            && !hits[2]
            && (x * 7 + z * 13).rem_euclid(197) == 0
        {
            println!(
                "   {x} {z}: recorded {} {:?} {:?}, made {} {liquid:?} {void:?}",
                column.top, column.liquid, column.void, top
            );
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
        let [columns, tops, whole, caves, same, made] = self.0;
        println!(
            "{name}: {columns} columns, tops {:.2} %, whole {:.2} %; of {caves} over a cave {:.2} %, \
             {made} made",
            share(tops, columns),
            share(whole, columns),
            share(same, caves),
        );
        share(whole, columns)
    }
}

/// A recorded world: its cells, each with its zone, its outline and its bounds, and the land of each
/// zone as its place in [`lands`].
#[derive(Default)]
struct RecordedWorld {
    cells: Vec<(Option<usize>, Arc<Pieces>, [f64; 4])>,
    lands: BTreeMap<usize, usize>,
}

/// How far from a map column's middle the official generator still sees another zone, in blocks:
/// measured on the Uplands' plates, which thin out toward their land's edge only where it does.
const SEEN: f64 = 50.0;

impl RecordedWorld {
    /// The worlds of `outlines.txt`, a line a cell, `<world> <q> <r> <land> <x> <z> ...`, and its
    /// zone in `zones.txt`, `<world> <q> <r> <zone>`.
    fn all(recorded: &Recorded) -> BTreeMap<String, Self> {
        let zones = recorded.read("zones.txt");
        let zones: BTreeMap<String, usize> = (zones.lines())
            .filter_map(|line| line.rsplit_once(' '))
            .filter_map(|(cell, zone)| Some((cell.to_owned(), zone.parse().ok()?)))
            .collect();
        let mut worlds: BTreeMap<String, Self> = BTreeMap::new();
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
            let zone = zones.get(&words[..3].join(" ")).copied();
            let world = worlds.entry(words[0].to_owned()).or_default();
            let land = lands().position(|key| key == words[3]);
            world.lands.extend(zone.zip(land));
            let outline = Arc::new(Pieces::through(points()));
            world.cells.push((zone, outline, bounds));
        }
        worlds
    }

    /// The land of `zone`.
    fn land(&self, zone: Option<usize>) -> Option<usize> {
        self.lands.get(&zone?).copied()
    }

    /// How its cells weigh in the map column at `origin`: none where one zone alone lies within
    /// [`SEEN`] blocks of its middle.
    fn weights(&self, origin: [i32; 2]) -> Weights {
        let [x, z] = origin.map(f64::from);
        let mut near: Vec<_> = (self.cells.iter())
            .filter(|(_, _, [x0, x1, z0, z1])| {
                *x0 < x + 66.0 && *x1 > x - 50.0 && *z0 < z + 66.0 && *z1 > z - 50.0
            })
            .filter(|(_, outline, _)| outline.depth([x + 8.0, z + 8.0], SEEN) > -SEEN)
            .collect();
        if near.iter().all(|(zone, ..)| *zone == near[0].0) {
            near.clear();
        }
        let near = near.into_iter();
        Weights::over(
            origin,
            near.map(|(zone, outline, _)| (*zone, Arc::clone(outline))),
        )
    }
}

/// `columns` by map column.
fn tiled(columns: Vec<Column>) -> BTreeMap<[i32; 2], Vec<Column>> {
    let mut tiles: BTreeMap<[i32; 2], Vec<Column>> = BTreeMap::new();
    for column in columns {
        let origin = crate::columns::column_origin(column.at[0], column.at[1]);
        tiles.entry(origin).or_default().push(column);
    }
    tiles
}

/// Every land by its formula, 20 blocks and more from every other zone. The official pictures stand
/// in for our patterns where the folder has them. Ground over the highest we make is left out: our
/// mountains are cut there.
#[test]
fn recorded_lands_stand() {
    let Some(recorded) = Recorded::open() else {
        return;
    };
    let worlds = RecordedWorld::all(&recorded);
    let mut wrong = Vec::new();
    for key in lands() {
        let mut all = Count::default();
        for (name, columns) in recorded.columns(key) {
            let (Some(land), Some(world)) = (recorded.land(key, &name), worlds.get(&name)) else {
                continue;
            };
            let mut count = Count::default();
            for (origin, columns) in tiled(columns) {
                let weights = world.weights(origin);
                for column in columns.iter().filter(|column| column.top <= MAX_GROUND) {
                    let [x, z] = column.at;
                    let mut met = weights.ramps([x - origin[0], z - origin[1]]);
                    let own = met.next().map(|(zone, _)| zone);
                    if met.all(|(zone, _)| Some(zone) == own) {
                        count.add(
                            &land,
                            column,
                            land.column([x, z], land.field(x, z, 0.0), DEEP),
                        );
                    }
                }
            }
            count.report(&format!("{key} {name}"));
            all.join(count);
        }
        let least = match key.as_str() {
            // Half of its recorded columns lie round one of the big hills, whose picture is measured
            // too roughly there.
            "candy01" => 90.0,
            // The cave under it is a maze of our own.
            "faewilds02" => 80.0,
            _ => 95.0,
        };
        if all.report(key) < least {
            wrong.push(key);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The Sundered Uplands' low ground and plates: of a line of `giantlands_01.txt` the top is the low
/// ground's, and the void is the plate over it.
#[test]
fn recorded_plates_stand() {
    let Some(recorded) = Recorded::open() else {
        return;
    };
    let key = "giantlands_01";
    let worlds = RecordedWorld::all(&recorded);
    let (mut all, mut ground, mut plates) = (0, 0, 0);
    for (name, columns) in recorded.columns(key) {
        let offsets = &recorded.offsets[&(key.to_owned(), name.clone())];
        let (row, mut given) = (super::row(key).unwrap(), offsets.iter().copied());
        let build = build_of(key);
        let height = Expr::new(&row.shifted, &mut || given.next().unwrap()).unwrap();
        let plates_row = row.fixed.plates.as_ref().unwrap();
        let land = uplands::Uplands::new(&build, plates_row, height, 0.0).unwrap();
        for (origin, columns) in tiled(columns) {
            let weights = worlds[&name].weights(origin);
            for column in columns {
                let [x, z] = column.at;
                let met: Vec<_> = weights.ramps([x - origin[0], z - origin[1]]).collect();
                let zone = met.first().and_then(|&(zone, _)| zone);
                if met.iter().any(|&(other, _)| other != zone) {
                    continue;
                }
                let most = met.iter().map(|&(_, u)| u).reduce(f64::max);
                let (sunk, plate) = land.plate_at([x, z], most.unwrap_or(1.0));
                let top = (land.field(x, z, 0.0) + 0.5).floor() as i32 - sunk;
                all += 1;
                ground += usize::from(top == column.top);
                plates += usize::from(plate == column.void);
                if std::env::var_os("TRV_LAND_MISSES").is_some()
                    && (top, plate) != (column.top, column.void)
                    && (x * 7 + z * 13).rem_euclid(997) == 0
                {
                    println!(
                        "   {x} {z}: recorded {} {:?}, made {top} {plate:?} {most:?}",
                        column.top, column.void
                    );
                }
            }
        }
    }
    let share = |n: usize| 100.0 * n as f64 / all.max(1) as f64;
    println!(
        "{key}: {all} columns, low ground {:.2} %, plates {:.2} %",
        share(ground),
        share(plates)
    );
    assert!(share(ground) >= 95.0 && share(plates) >= 95.0);
}

/// Every square of the Sundered Uplands holds a ramp that a player can walk, block by block, from
/// the low ground up to the plates.
#[test]
fn ramps_lead_up_to_the_plates() {
    const SQUARE: i32 = 128;
    let g = ground(13, 5);
    let uplands = |x: i32, z: i32| {
        g.zone_at(x, z).is_some_and(|zone| {
            g.recipe().zones[zone]
                .biome_path()
                .ends_with("giantlands_01")
        })
    };
    let squares = (-16..16).flat_map(|i| (-16..16).map(move |j| [i, j]));
    let (mut walked, mut seen) = (0, 0);
    for [i, j] in squares {
        let low = [i * SQUARE, j * SQUARE];
        let near = (-1..=5).flat_map(|a| (-1..=5).map(move |b| [32 * a, 32 * b]));
        if !near
            .into_iter()
            .all(|[a, b]| uplands(low[0] + a, low[1] + b))
        {
            continue;
        }
        let columns: Vec<_> = (0..SQUARE / 16)
            .flat_map(|a| (0..SQUARE / 16).map(move |b| [low[0] + 16 * a, low[1] + 16 * b]))
            .map(|origin| g.column(origin).unwrap())
            .collect();
        let solid = |[x, y, z]: [i32; 3]| {
            // Within the square and a column: the conversions are exact.
            let column = &columns[(x / 16 * (SQUARE / 16) + z / 16) as usize];
            let cell = column.cell((x % 16) as usize, y as usize, (z % 16) as usize);
            cell.is_some_and(|cell| matches!(cell.kind, 1..=3))
        };
        let stands = |[x, y, z]: [i32; 3]| {
            solid([x, y, z]) && !solid([x, y + 1, z]) && !solid([x, y + 2, z])
        };
        let mut next: Vec<[i32; 3]> = (0..SQUARE)
            .flat_map(|x| (0..SQUARE).map(move |z| [x, z]))
            .filter_map(|[x, z]| {
                let y = (4..100).find(|&y| !solid([x, y, z]))? - 1;
                stands([x, y, z]).then_some([x, y, z])
            })
            .collect();
        let mut been: std::collections::BTreeSet<[i32; 3]> = next.iter().copied().collect();
        let mut up = false;
        while let Some([x, y, z]) = next.pop() {
            if y >= 124 {
                up = true;
                break;
            }
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (x, z) = (x + dx, z + dz);
                if !(0..SQUARE).contains(&x) || !(0..SQUARE).contains(&z) {
                    continue;
                }
                let step = (y - 2..=y + 1).map(|y| [x, y, z]).filter(|&at| stands(at));
                next.extend(step.filter(|&at| been.insert(at)));
            }
        }
        seen += 1;
        walked += usize::from(up);
        if seen >= 12 {
            break;
        }
    }
    assert!(seen >= 6, "{seen} squares");
    assert_eq!(walked, seen);
}

/// Where two zones meet, by the official blend over the recorded worlds' outlines, and the liquids
/// that stand past them.
#[test]
fn recorded_borders_stand() {
    let Some(recorded) = Recorded::open() else {
        return;
    };
    let keys: Vec<&String> = lands().collect();
    let worlds = RecordedWorld::all(&recorded);
    let mut total: BTreeMap<String, Count> = BTreeMap::new();
    for (own, key) in keys.iter().enumerate() {
        for (name, columns) in recorded.columns(key) {
            let Some(world) = worlds.get(&name) else {
                continue;
            };
            let made: Vec<Option<Land>> =
                (keys.iter()).map(|key| recorded.land(key, &name)).collect();
            let Some(land) = &made[own] else { continue };
            let of = |zone: Option<usize>| made[world.land(zone)?].as_ref();
            for (origin, columns) in tiled(columns) {
                let weights = world.weights(origin);
                for column in columns {
                    let [x, z] = column.at;
                    let within = [x - origin[0], z - origin[1]];
                    let mut met: Vec<(Option<usize>, f64)> = weights.ramps(within).collect();
                    met.sort_by(|a, b| b.1.total_cmp(&a.1));
                    let zone = met.first().and_then(|&(zone, _)| zone);
                    if met.iter().all(|&(other, _)| other == zone) {
                        continue;
                    }
                    let field = |zone| of(zone).map_or(0.0, |land| land.field(x, z, 0.0));
                    let blend = weights.blend(within, zone, field, |zone| of(zone).is_some());
                    if blend.other > 0.0 || world.land(zone) != Some(own) {
                        continue;
                    }
                    let standing = |zone| of(zone)?.standing();
                    // Which of two lands is made later isn't known: either way is right.
                    let settled = land.column([x, z], blend.height, DEEP);
                    let washed = [true, false].map(|later| {
                        settled.washed(zone, met.iter().copied(), standing, |_| later)
                    });
                    let recorded = washed.iter().find(|made| made.height == column.top);
                    let column_made = *recorded.unwrap_or(&washed[0]);
                    let mut names: Vec<&str> = (met.iter())
                        .filter_map(|&(zone, _)| Some(keys[world.land(zone)?].as_str()))
                        .collect();
                    names.sort_unstable();
                    names.dedup();
                    let count = total.entry(names.join(" + ")).or_default();
                    count.add(land, &column, column_made);
                }
            }
        }
    }
    let mut all = Count::default();
    for (names, count) in total {
        count.report(&names);
        all.join(count);
    }
    assert!(all.report("all borders") >= 90.0);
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

/// What a land's row promises lies in it: caves under roofs and their mouths, hollows with their
/// liquid, water over ground under its level, crusts and pillars. Nothing opens a roof thinner than
/// its shape's least.
#[test]
fn lands_hold_what_their_rows_say() {
    for key in lands() {
        let (row, land) = (super::row(key).unwrap(), land(key, &[[400.0, -700.0]; 8]));
        let (mut voids, mut mouths, mut wet, mut covered) = (0, 0, 0, 0);
        let mut tops = (i32::MAX, 0);
        for x in (-4_000..4_000).step_by(61) {
            for z in (-4_000..4_000).step_by(67) {
                let ground = land.field(x, z, 0.0).round() as i32;
                tops = (tops.0.min(ground), tops.1.max(ground));
                let made = land.column([x, z], f64::from(ground), DEEP);
                if let Some((low, high)) = Land::void(made.extra) {
                    let roof = made.height - high;
                    assert!(1 <= low && low <= high && roof >= 1, "{key} {x} {z}");
                    voids += 1;
                }
                let under = land.plan_height(&natural(made));
                mouths += usize::from(under < ground);
                covered += usize::from(under < made.height);
                let liquid = made.liquid.filter(|&(top, _)| top > made.height);
                wet += usize::from(liquid.is_some() || made.extra & WET != 0);
            }
        }
        let fixed = &row.fixed;
        let open = fixed.caves.is_some() || !fixed.hollows.is_empty();
        // The channels of lava lie in flat ground, and no land but the Uncanny Valley's tunnels
        // keeps all of its hollows shut.
        let roofed = open && key != "dragon01";
        let opened = open && key != "faewilds03";
        assert!(!roofed || voids > 200, "{key}: {voids} voids");
        assert!(!opened || mouths > 50, "{key}: {mouths} open");
        let fills = !fixed.hollows.is_empty() || (row.standing.is_some() && key != "pirate01");
        assert!(!fills || wet > 50, "{key}: {wet} wet");
        let covers = [
            fixed.sand.is_some(),
            fixed.pillars.is_some(),
            fixed.crust.is_some(),
        ];
        assert!(!covers.contains(&true) || covered > 50, "{key}: {covered}");
        // A sea's floor is held at the lowest bed, and a mountain at the highest ground.
        let lowest = if row.standing.is_some() { 0 } else { 4 };
        assert!(tops.0 >= lowest && tops.1 <= 400, "{key}: {tops:?}");
        // Near the spawn nothing is open and nothing lies over the ground.
        let near = Lie {
            sanded: 0.0,
            clear: false,
            held: 1.0,
        };
        for x in 0..400 {
            let solid = land.column([x, 7], 90.0, near);
            assert_eq!((solid.height, Land::void(solid.extra)), (90, None));
        }
    }
}

/// `settled` as the ground keeps it.
fn natural(settled: Settled) -> Natural {
    Natural {
        zone: None,
        height: settled.height,
        wet: crate::adventure::Wet {
            liquid: settled.liquid,
            under: None,
            sea: false,
        },
        extra: settled.extra,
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
                && Land::void(natural.extra).is_none()
            {
                assert!((hill..=natural.height).all(|y| cell(y) == SAND), "{x} {z}");
                assert_ne!(cell(hill - 1), SAND);
                dunes += 1;
            }
            if let Some((low, high)) = Land::void(natural.extra)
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
