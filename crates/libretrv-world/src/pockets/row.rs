//! The long random row: two owners build in their five slots each, in two worlds that are threads
//! of their own as trvd's are, claim, switch, clear, stand slots in pockets, leave and come back,
//! while the store refuses to write now and then and the server crashes. They lay portal panes too:
//! what is linked stands and goes by itself (`crate::links`), and they walk through the doors. After
//! each step every slot is compared, wherever it is, with a plain model of what its owner built, and
//! every door with what the rules make of the panes there. Each run plays a few
//! known rows and a new one, in uneven steps of time, or what hangs on two clocks that never meet
//! stays hidden; `POCKETS_SEED=<seed>` plays one alone, `POCKETS_ROWS=<n>` that many
//! new ones.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_content::portals::{PANE, PANE_ITEM};
use libretrv_doors::shapes::Panes;
use libretrv_doors::{Carry, Front, Opening};
use libretrv_store::{Aabb, AccountId, Actor, Store, WorldId, WorldKind};

use super::*;
use crate::block::BlockId;
use crate::cornerstone::{Change, CornerstoneSettings, SLOTS, fixtures_of};
use crate::cornerstone_file::LotBuild;
use crate::doors::{Door, DoorState};
use crate::garden::GardenEntry;
use crate::geom::local_of_index;
use crate::guard::EditCause;
use crate::test_rig::{account, class, flat_hub, palette, registry};
use crate::voxels;
use crate::{Block, BlockCatalog, ClassCatalog, PlayerSeed, Registry, WorldContent};

/// A cell in the lot's frame.
type At = [u32; 3];

/// A build as its owner knows it, in the lot's frame.
#[derive(Clone, Debug, Default, PartialEq)]
struct Build {
    /// The cells built or dug, each with its quarter turns.
    cells: BTreeMap<At, (Block, u8)>,
    /// The objects standing in it, each with its quarter turns.
    things: BTreeMap<At, (String, u8)>,
    /// The plants, each with its seed and when it was planted, Unix ms.
    plants: BTreeMap<At, (String, i64)>,
}

impl Build {
    /// Read as a save holds it.
    fn read(blob: &[u8], fixtures: Option<&serde_json::Value>, blocks: &BlockCatalog) -> Self {
        let set = voxels::decode(blob, blocks).unwrap();
        assert_eq!((set.dims, set.unresolved), (crate::LOT_DIMS, 0));
        let (things, garden, left_out) = fixtures_of(fixtures, &set.voxels);
        assert_eq!(left_out, 0);
        let turns = |index| {
            set.words
                .get(index)
                .map_or(0, |word| (word >> 27) as u8 & 3)
        };
        let cells = set.voxels.iter().map(|(index, &block)| {
            let at = local_of_index(*index, set.dims).unwrap();
            (at, (block, turns(index)))
        });
        let count = things.len();
        let things = things.into_iter().map(|f| (f.cell, (f.path, f.turn)));
        let things: BTreeMap<_, _> = things.collect();
        assert_eq!(things.len(), count, "two things on one cell");
        let plant = |entry: GardenEntry| (entry.cell, (entry.seed, entry.planted));
        Self {
            cells: cells.collect(),
            things,
            plants: garden.into_values().map(plant).collect(),
        }
    }

    /// The shapes its panes make, read anew from every cell.
    fn shapes(&self, pane: Block) -> Vec<Opening> {
        let cells = self.cells.iter().filter(|(_, (block, _))| *block == pane);
        let faced =
            |(at, (_, turns)): (&At, &(Block, u8))| (at.map(|v| v as i32), Front::of_turn(*turns));
        cells.map(faced).collect::<Panes>().shapes()
    }

    /// The cells of the panes `pane` that hang together with one at `at` in its layer, which one goes
    /// through along z where `turns` is even: `at` itself, if one is there, the first.
    fn group(&self, at: At, turns: u8, pane: Block) -> BTreeSet<At> {
        let is_like = |at: &At| {
            let lies = self.cells.get(at);
            lies.is_some_and(|(block, its)| *block == pane && its % 2 == turns % 2)
        };
        let (mut group, mut next) = (BTreeSet::new(), vec![at]);
        while let Some([x, y, z]) = next.pop() {
            if !is_like(&[x, y, z]) || !group.insert([x, y, z]) {
                continue;
            }
            next.extend([[x, y + 1, z], [x, y.wrapping_sub(1), z]]);
            if turns.is_multiple_of(2) {
                next.extend([[x + 1, y, z], [x.wrapping_sub(1), y, z]]);
            } else {
                next.extend([[x, y, z + 1], [x, y, z.wrapping_sub(1)]]);
            }
        }
        group
    }

    /// Its owner lays a pane at `at` turned so, on an empty cell or on one that lies: all that hang
    /// together there have one front after it. Whether several had two before.
    fn lay_pane(&mut self, at: At, turns: u8, pane: Block) -> bool {
        let mut group = self.group(at, turns, pane);
        let front = if group.is_empty() {
            // What it joins, by the four cells beside it: the front of the first of all those.
            let [x, y, z] = at;
            let (dx, dz) = if turns.is_multiple_of(2) {
                (1, 0)
            } else {
                (0, 1)
            };
            let beside = [
                [x, y + 1, z],
                [x, y.wrapping_sub(1), z],
                [x + dx, y, z + dz],
                [x.wrapping_sub(dx), y, z.wrapping_sub(dz)],
            ];
            group.extend(beside.iter().flat_map(|at| self.group(*at, turns, pane)));
            let first = group.iter().min_by_key(|[x, y, z]| (*y, *x, *z));
            first.map_or(turns, |first| self.cells[first].1)
        } else {
            turns
        };
        let mixed = group.iter().any(|at| self.cells[at].1 != front);
        for at in group.into_iter().chain([at]) {
            self.cells.insert(at, (pane, front));
        }
        mixed || front != turns
    }

    /// The block it shows at `at`.
    fn block(&self, at: At) -> Block {
        let base = if at[1] < FLOOR { STONE } else { Block::Air };
        self.cells.get(&at).map_or(base, |(block, _)| *block)
    }
}

/// The floor's height in the lot's frame.
const FLOOR: u32 = crate::BAND_BELOW as u32;
/// The ground, as which a base is solid.
const STONE: Block = Block::Palette(BlockId(3));

/// Where a build stands: on this plot of its world, or in a pocket.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Home(usize),
    Pocket,
}

#[derive(Clone, Debug)]
struct Standing {
    place: Place,
    build: Build,
    change: Change,
}

/// What becomes of one slot.
#[derive(Clone, Debug, Default)]
struct Slot {
    /// The store's latest revision.
    saved: Build,
    /// A failed save, and the thread that keeps it.
    pending: Option<(usize, Build)>,
    standing: Option<Standing>,
    /// The world it last stood in, if in a pocket.
    last: Option<usize>,
    /// Since when nobody is in its pocket or near a door to it, and since when no door leads home
    /// from it for a guest, as the calls of `tend_links` found it.
    idle: Option<Instant>,
    cut_off: Option<Instant>,
    /// How many calls it has been due to stand.
    due: usize,
}

impl Slot {
    /// What it holds, wherever that is.
    fn build(&self) -> &Build {
        let standing = self.standing.as_ref().map(|standing| &standing.build);
        let pending = self.pending.as_ref().map(|(_, build)| build);
        standing.or(pending).unwrap_or(&self.saved)
    }
}

#[derive(Clone, Debug)]
struct Owner {
    account: AccountId,
    session: SessionId,
    slots: [Slot; SLOTS],
    selected: usize,
    /// The world it is in.
    world: Option<usize>,
    /// Whether its client knows portals.
    portals: bool,
    /// The pocket it is in, by its owner and slot.
    inside: Option<(usize, usize)>,
    switched: Option<Instant>,
}

impl Owner {
    fn home(&self) -> Option<(usize, usize)> {
        let mut slots = self.slots.iter().enumerate();
        slots.find_map(|(slot, of)| match of.standing.as_ref()?.place {
            Place::Home(plot) => Some((slot, plot)),
            Place::Pocket => None,
        })
    }

    fn stands(&self, slot: usize) -> bool {
        self.slots[slot].standing.is_some()
    }
}

/// The thread that writes what a leave could not: trvd's store thread.
const DESK: usize = 2;
/// The plots of each world, by origin and facing.
const PLOTS: [[([i32; 2], u8); 3]; 2] = [
    [([512, 512], 0), ([544, 512], 1), ([512, 560], 2)],
    [([512, 512], 3), ([576, 512], 0), ([512, 640], 1)],
];

fn spec((origin, facing): ([i32; 2], u8)) -> PlotSpec {
    PlotSpec {
        origin,
        floor: crate::provisional::FLAT_SURFACE_Y + 1,
        facing,
    }
}

/// The cells all builds use, the same ones: two layers over the floor and two under it.
const WINDOW: [[u32; 2]; 3] = [[7, 8], [FLOOR - 2, FLOOR + 1], [7, 8]];
const BLOCKS: u32 = 4;
/// The things: a post, a chest and a decoration, all alike to a lot.
const THINGS: [&str; 3] = [
    "placeable/zq_post",
    "placeable/zq_chest",
    "placeable/zq_deco",
];

/// Where shapes of panes are laid, each three cells every way, apart from each other and from
/// [`WINDOW`].
const SPOTS: [At; 4] = [
    [1, FLOOR, 1],
    [1, FLOOR + 1, 11],
    [11, FLOOR, 2],
    [12, FLOOR + 6, 12],
];

/// How many kinds of shapes there are.
const KINDS: usize = 8;

/// A shape laid in a spot.
#[derive(Clone, Copy, Debug)]
struct Laid {
    kind: usize,
    /// Whether its cells run along z, else along x.
    along_z: bool,
    /// Which of the spot's three layers across that it is in.
    layer: u32,
    /// How each pane is turned from the way that makes them one: 0, 2 the other way round, or 1
    /// across, which makes them no shape.
    turned: u8,
}

/// The cells of `laid` in its spot, each with its quarter turns. The shapes, by the cells along them
/// and up as one sees them from the fixed side: a door, a boot and its mirror image, a wide one, a
/// tall one, a T, a step and an arch.
fn shape(laid: Laid) -> BTreeMap<At, u8> {
    let flat: &[(u32, u32)] = match laid.kind {
        0 => &[(0, 0), (1, 0), (0, 1), (1, 1)],
        1 => &[(0, 0), (1, 0), (0, 1)],
        2 => &[(0, 0), (1, 0), (1, 1)],
        3 => &[(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)],
        4 => &[(0, 0), (1, 0), (0, 1), (1, 1), (0, 2), (1, 2)],
        5 => &[(1, 0), (0, 1), (1, 1), (2, 1)],
        6 => &[(0, 0), (1, 0), (1, 1), (2, 1)],
        _ => &[(0, 0), (2, 0), (0, 1), (1, 1), (2, 1)],
    };
    let turns = (u8::from(laid.along_z) + laid.turned) % 4;
    let cell = |&(along, up): &(u32, u32)| match laid.along_z {
        false => ([along, up, laid.layer], turns),
        true => ([laid.layer, up, 2 - along], turns),
    };
    flat.iter().map(cell).collect()
}

/// An open door: the space it is in, its cells there, the space it leads into and how, and the plot
/// of the build there.
type OpenDoor = (Space, Opening, Space, Carry, EntityId);

/// The pockets `at` in `own` is as near to as `blocks` through `doors`, its own aside: by a door of
/// its space, or for one in a pocket by one beyond a door of it.
fn behind(doors: &[OpenDoor], own: Space, at: [f32; 3], blocks: f32) -> BTreeSet<EntityId> {
    let mut found = BTreeSet::new();
    for (space, opening, into, leads, plot) in doors.iter().filter(|door| door.0 == own) {
        let way = gap(opening, at);
        if *into != Space::World && way <= blocks {
            found.insert(*plot);
        }
        if *space == Space::World {
            continue;
        }
        // On from the place of the door it is nearest to.
        let cells: Vec<[i32; 3]> = opening.cells().collect();
        let on_door = std::array::from_fn(|axis| {
            let low = cells.iter().map(|cell| cell[axis]).min().unwrap() as f32;
            let high = cells.iter().map(|cell| cell[axis]).max().unwrap() as f32 + 1.0;
            at[axis].clamp(low, high)
        });
        let there = leads.place(on_door);
        let next = doors.iter().filter(|door| door.0 == *into);
        for (_, opening, into, _, plot) in next {
            let on = way + gap(opening, there);
            if *into != Space::World && *into != own && on <= blocks {
                found.insert(*plot);
            }
        }
    }
    found
}

/// How often everybody looks through the doors before it, tuning.yaml's `links.look_every_ms`.
const LOOKS: Duration = Duration::from_millis(200);

/// How far `at` is from the box about the cells of `opening`, in blocks.
fn gap(opening: &Opening, at: [f32; 3]) -> f32 {
    let gap = |axis: usize| {
        let cells = || opening.cells().map(|cell| cell[axis]);
        let low = cells().min().unwrap() as f32;
        let high = cells().max().unwrap() as f32 + 1.0;
        (low - at[axis]).max(at[axis] - high).max(0.0)
    };
    gap(0).hypot(gap(1)).hypot(gap(2))
}

/// A splitmix64 row.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn cell(&mut self) -> At {
        WINDOW.map(|[low, high]| low + self.below((high - low + 1) as usize) as u32)
    }
}

/// One step of a row. `works` is whether the store takes a build then.
#[derive(Clone, Debug)]
enum Step {
    /// `portals` is whether its client knows them, and the fifth slot with them.
    Join {
        who: usize,
        world: usize,
        portals: bool,
    },
    Leave {
        who: usize,
        works: bool,
    },
    Claim {
        who: usize,
        plot: usize,
        works: bool,
    },
    Switch {
        who: usize,
        slot: usize,
        works: bool,
    },
    Clear {
        who: usize,
        slot: usize,
        works: bool,
    },
    PickUp {
        who: usize,
        works: bool,
    },
    Stand {
        who: usize,
        slot: usize,
    },
    Close {
        who: usize,
        slot: usize,
        works: bool,
    },
    Enter {
        who: usize,
        of: usize,
        slot: usize,
    },
    GoOut {
        who: usize,
    },
    /// `who` builds in `of`'s slot.
    Edit {
        who: usize,
        of: usize,
        slot: usize,
        at: At,
        block: Block,
        turns: u8,
    },
    Put {
        who: usize,
        of: usize,
        slot: usize,
        at: At,
        thing: usize,
        turns: u8,
    },
    Take {
        who: usize,
        of: usize,
        slot: usize,
        at: At,
    },
    Plant {
        who: usize,
        slot: usize,
        at: At,
        block: Block,
    },
    Age {
        who: usize,
        ms: i64,
    },
    Import {
        who: usize,
        slot: usize,
        at: At,
        block: Block,
    },
    /// One thread's timer, or its last write at a stop.
    Flush {
        thread: usize,
        stops: bool,
        works: bool,
    },
    Crash,
    Restart,
    /// `who` has a spot of its build of `slot` hold this shape of panes, or none; and nothing else
    /// but where it is laid `beside` what is there.
    Lay {
        who: usize,
        slot: usize,
        spot: usize,
        shape: Option<Laid>,
        beside: bool,
    },
    /// `who` breaks one pane of its build of `slot`, the `nth`.
    Break {
        who: usize,
        slot: usize,
        nth: usize,
    },
    /// `who` lays a pane turned so, as the world sees it, onto the `nth` that lies in `of`'s build of
    /// `slot`.
    Turn {
        who: usize,
        of: usize,
        slot: usize,
        nth: usize,
        turns: u8,
    },
    /// `who` has the shape that the `nth` pane of `of`'s build of `slot` is of turned round.
    TurnRound {
        who: usize,
        of: usize,
        slot: usize,
        nth: usize,
    },
    Walk {
        who: usize,
        to: Goal,
    },
    /// `who` goes through a door, the `nth` of those there are, by it or beside it.
    Cross {
        who: usize,
        nth: usize,
        beside: bool,
    },
    /// `who` has itself taken into its `slot` to lay a twin.
    Twin {
        who: usize,
        slot: usize,
    },
    Wait {
        seconds: u64,
        works: bool,
    },
}

/// Where somebody walks that is in no pocket.
#[derive(Clone, Copy, Debug)]
enum Goal {
    /// Before the home of this owner.
    Home(usize),
    Away,
}

struct Row {
    dice: Dice,
    _dir: tempfile::TempDir,
    path: PathBuf,
    content: Arc<WorldContent>,
    stores: [Store; 3],
    threads: [Registry; 3],
    worlds: [WorldId; 2],
    owners: [Owner; 2],
    now: Instant,
    /// When each owner, by world, last had its turn in a call of `tend_links`, and was last taken to
    /// lay a twin.
    seen: [[Option<Instant>; 2]; 2],
    twins: [[Option<Instant>; 2]; 2],
    /// Since when, as the calls found it, a player is to look into a pocket, and since when it looks
    /// into one though it isn't: by player and the pocket's plot.
    owed: BTreeMap<(usize, EntityId), Instant>,
    stray: BTreeMap<(usize, EntityId), Instant>,
    /// The open doors of each world that the last call left, and those that closed a moment before,
    /// each with when.
    open: [Vec<OpenDoor>; 2],
    closed: [Vec<(OpenDoor, Instant)>; 2],
    /// The time of the next plant, Unix ms.
    planted: i64,
    /// How often each of [`TOLD`] came about.
    told: [usize; TOLD.len()],
}

/// What a row is there for: one in which it never came about proves nothing.
const TOLD: [&str; 29] = [
    "an owner leaves with pockets standing",
    "a slot that was a pocket stands in the other world next",
    "a pocket's save fails",
    "a failed save is placed again",
    "blocks on one cell of two standing builds",
    "things on one cell of two standing builds",
    "plants on one cell of two standing builds",
    "a line breaks in a pocket",
    "a guest is put out",
    "a linked slot stands up by itself",
    "a linked slot stands up out of a failed save",
    "an idle pocket goes by itself",
    "the save of an idle pocket fails",
    "a guest is put out of a pocket that is cut off",
    "somebody goes through a door",
    "a stranger goes through a door",
    "nobody goes through beside a door",
    "a third shape keeps a pair closed",
    "a door leads back into its own slot",
    "an owner is taken to lay a twin",
    "a pane is turned the other way in its cell",
    "shapes stand a layer apart",
    "an owner waits for its turn",
    "somebody goes on looking through a door",
    "somebody is shown in a moment what is behind a door",
    "somebody looks on through a door that closed",
    "a pane is turned where it lies, for nothing",
    "panes take one front",
    "a shape is turned round",
];

/// Three registries over one database, each with a connection of its own: two that hold a world
/// each, and the desk.
fn threads(
    path: &std::path::Path,
    content: &Arc<WorldContent>,
) -> ([Store; 3], [Registry; 3], [WorldId; 2]) {
    let mut stores = [0, 1, 2].map(|_| Store::open(path).unwrap());
    let mut threads = PLOTS.iter().chain([&PLOTS[0]]).map(|plots| {
        let mut flat = flat_hub(&content.blocks);
        let bounds = Aabb::from_corners([-4096, 0, -4096], [4095, 255, 4095]);
        for config in [&mut flat.hub.config, &mut flat.adventure.config] {
            config.bounds = bounds;
            config.plots = plots.map(spec).to_vec();
        }
        registry(Arc::clone(content), flat)
    });
    let mut threads = [(); 3].map(|()| threads.next().unwrap());
    let hub = threads[0].ensure_hub(&mut stores[0]).unwrap();
    let there = stores[1].worlds().get_by_name("zq").unwrap();
    let there = match there {
        Some(world) => world.id,
        None => {
            let kind = WorldKind::Adventure;
            let made = threads[1].create_world(&mut stores[1], "zq", kind, Some(1));
            made.unwrap().id
        }
    };
    threads[1].load(&mut stores[1], there).unwrap();
    (stores, threads, [hub, there])
}

impl Row {
    fn new(seed: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trvd.db");
        // Each a block of kind 1 with a colour of its own, which a turn shows on.
        let mut palette = palette();
        for (value, entry) in (1..).zip(&mut palette.entries) {
            entry.raw = [Some(2), Some(0), Some(value)];
        }
        let pane = libretrv_content::tables::PlaceableItem {
            path: PANE_ITEM.into(),
            material: PANE,
            places: None,
            record: Vec::new(),
        };
        let items = libretrv_content::tables::PlaceableItems { items: vec![pane] };
        let blocks = BlockCatalog::from_palette(&palette).unwrap();
        let blocks = blocks.with_items(&items).unwrap();
        let classes = ClassCatalog::from_classes(&[class("knight")]).unwrap();
        let pane = libretrv_content::tables::ItemDef {
            category: "Blocks".into(),
            stackable: true,
            ..libretrv_content::tables::ItemDef::new(PANE_ITEM)
        };
        let items = libretrv_content::tables::ItemCatalog::from_items(vec![pane]);
        let mut content = WorldContent::new(blocks, classes).with_items(items);
        content.linked_slots = true;
        let content = Arc::new(content);
        let (mut stores, threads, worlds) = threads(&path, &content);
        let owners = [1, 2].map(|session| Owner {
            account: account(&mut stores[0], session),
            session: SessionId(session),
            slots: Default::default(),
            selected: 0,
            world: None,
            portals: true,
            inside: None,
            switched: None,
        });
        Self {
            dice: Dice(seed),
            _dir: dir,
            path,
            content,
            stores,
            threads,
            worlds,
            owners,
            now: Instant::now(),
            seen: Default::default(),
            twins: Default::default(),
            owed: BTreeMap::new(),
            stray: BTreeMap::new(),
            open: Default::default(),
            closed: Default::default(),
            planted: 1_000_000_000_000,
            told: Default::default(),
        }
    }

    fn tells(&mut self, what: &str) {
        let at = TOLD.iter().position(|told| *told == what);
        self.told[at.unwrap()] += 1;
    }

    /// From now on the store refuses every build, or takes them again.
    fn store_works(&self, works: bool) {
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        // As the store's own commits: no wait for the disk.
        conn.pragma_update(None, "synchronous", "OFF").unwrap();
        let each = ["INSERT", "UPDATE"].map(|on| {
            if works {
                format!("DROP TRIGGER IF EXISTS zq_{on};")
            } else {
                format!(
                    "CREATE TRIGGER zq_{on} BEFORE {on} ON cornerstones
                     BEGIN SELECT RAISE(ABORT, 'zq'); END;"
                )
            }
        });
        conn.execute_batch(&each.concat()).unwrap();
    }

    fn draw(&mut self) -> Step {
        let away = [0, 1].map(|who| self.owners[who].inside.is_none() && self.is_away(who));
        let dice = &mut self.dice;
        let who = dice.below(2);
        let of = if dice.below(8) == 0 { 1 - who } else { who };
        let works = dice.below(3) != 0;
        // Mostly a slot that stands, for what needs one; any, for what mustn't.
        let any = dice.below(SLOTS);
        let standing = |of: usize| {
            let standing = (0..SLOTS).filter(|&slot| self.owners[of].stands(slot));
            standing.collect::<Vec<usize>>()
        };
        let picks = [0, 1].map(|of| match &standing(of)[..] {
            [] => any,
            _ if dice.below(8) == 0 => any,
            some => some[dice.below(some.len())],
        });
        let (slot, its) = (picks[who], picks[of]);
        // Mostly where the other one is.
        let world = dice.below(2);
        let world = (self.owners[1 - who].world.filter(|_| dice.below(2) == 0)).unwrap_or(world);
        let portals = dice.below(4) != 0 || self.owners[who].selected == SLOTS - 1;
        if self.owners[who].world.is_none() && dice.below(3) != 0 {
            return Step::Join {
                who,
                world,
                portals,
            };
        }
        if self.owners[who].home().is_none() && dice.below(2) != 0 {
            return Step::Claim {
                who,
                plot: dice.below(3),
                works,
            };
        }
        let at = dice.cell();
        let block = match dice.below(BLOCKS as usize + 2) as u32 {
            n if n < BLOCKS => Block::Palette(BlockId(n)),
            _ => Block::Air,
        };
        let solid = Block::Palette(BlockId(dice.below(BLOCKS as usize) as u32));
        let turns = dice.below(4) as u8;
        if dice.below(5) < 2 {
            let slot = match dice.below(3) {
                // Those that stand, among them those it is in.
                0 => self.owners[who]
                    .inside
                    .filter(|(of, _)| *of == who)
                    .map_or(slot, |(_, s)| s),
                _ => slot,
            };
            // Mostly before the home of one of them, where the doors are.
            let step = if away[who] && dice.below(2) == 0 {
                8
            } else {
                dice.below(29)
            };
            return match step {
                0..7 => Step::Lay {
                    who,
                    slot,
                    spot: dice.below(SPOTS.len()),
                    shape: (dice.below(4) != 0).then(|| Laid {
                        kind: dice.below(KINDS),
                        along_z: dice.below(2) == 0,
                        layer: dice.below(3) as u32,
                        turned: [0, 0, 0, 2, 2, 2, 1][dice.below(7)],
                    }),
                    beside: dice.below(3) == 0,
                },
                7 => Step::Break {
                    who,
                    slot,
                    nth: dice.below(8),
                },
                8 | 20..24 => Step::Walk {
                    who,
                    to: match dice.below(8) {
                        0 => Goal::Away,
                        1..4 => Goal::Home(1 - who),
                        _ => Goal::Home(who),
                    },
                },
                9..17 => Step::Cross {
                    who,
                    nth: dice.below(8),
                    beside: dice.below(5) == 0,
                },
                17 => Step::Twin { who, slot: any },
                27..29 => Step::TurnRound {
                    who,
                    of,
                    slot: if of == who { slot } else { its },
                    nth: dice.below(8),
                },
                24..27 => Step::Turn {
                    who,
                    of,
                    slot: if of == who { slot } else { its },
                    nth: dice.below(8),
                    turns,
                },
                _ => Step::Wait {
                    seconds: [0, 31, 310, 310][dice.below(4)],
                    works: dice.below(2) == 0,
                },
            };
        }
        match dice.below(100) {
            0..3 => Step::Join {
                who,
                world,
                portals,
            },
            3..6 => Step::Leave { who, works },
            6..9 => Step::Claim {
                who,
                plot: dice.below(3),
                works,
            },
            9..12 => Step::Switch {
                who,
                slot: any,
                works,
            },
            12 => Step::Clear { who, slot, works },
            13 => Step::PickUp { who, works },
            14..26 => Step::Stand { who, slot: any },
            26..28 => Step::Close { who, slot, works },
            28..34 => {
                let there = self.owners[0].world == self.owners[1].world;
                let of = if there { dice.below(2) } else { who };
                let slot = picks[of];
                Step::Enter { who, of, slot }
            }
            34..36 => Step::GoOut { who },
            36..62 => Step::Edit {
                who,
                of,
                slot: its,
                at,
                block,
                turns,
            },
            62..73 => Step::Put {
                who,
                of,
                slot: its,
                at,
                thing: dice.below(3),
                turns,
            },
            73..79 => Step::Take {
                who,
                of,
                slot: its,
                at,
            },
            79..86 => Step::Plant {
                who,
                slot,
                at,
                block: solid,
            },
            86..88 => Step::Age {
                who,
                ms: 1 + dice.below(5000) as i64,
            },
            88..90 => Step::Import {
                who,
                slot: any,
                at,
                block: solid,
            },
            90..98 => Step::Flush {
                thread: dice.below(3),
                stops: dice.below(2) == 0,
                works,
            },
            98 => Step::Crash,
            _ => Step::Restart,
        }
    }

    /// Whether `who` stands before nobody's home.
    fn is_away(&self, who: usize) -> bool {
        let owner = &self.owners[who];
        let Some(world) = owner.world else {
            return false;
        };
        self.threads[world].place_of(owner.session) == Some(self.instance(world).spawn())
    }

    /// The spec of the lot `of`'s build of `slot` stands on.
    fn lot(&self, of: usize, slot: usize) -> Option<(usize, PlotSpec)> {
        let owner = &self.owners[of];
        let world = owner.world?;
        owner.slots[slot].standing.as_ref()?;
        let instance = self.threads[world].instance(self.worlds[world]).unwrap();
        let plot = instance.plots.of(owner.account, slot as u8);
        let plot = plot.unwrap_or_else(|| panic!("slot {slot} of {of} does not stand"));
        Some((world, plot.spec))
    }

    // the model

    /// Every standing build of `who`, or its build of `only`, is taken up: saved if it changed,
    /// kept by the thread of its world if the store refuses. Who was in a pocket of it is out.
    fn taken_up(&mut self, who: usize, only: Option<usize>, works: bool) {
        let thread = self.owners[who].world.unwrap();
        for slot in 0..SLOTS {
            if only.is_some_and(|only| only != slot) {
                continue;
            }
            let of = &mut self.owners[who].slots[slot];
            let Some(standing) = of.standing.take() else {
                continue;
            };
            let pocket = standing.place == Place::Pocket;
            of.last = pocket.then_some(thread);
            (of.idle, of.cut_off, of.due) = (None, None, 0);
            if standing.change != Change::None {
                if works {
                    of.saved = standing.build;
                } else {
                    of.pending = Some((thread, standing.build));
                    if pocket {
                        self.tells("a pocket's save fails");
                    }
                }
            }
            for guest in 0..2 {
                let inside = &mut self.owners[guest].inside;
                if *inside == Some((who, slot)) {
                    *inside = None;
                    if guest != who {
                        self.tells("a guest is put out");
                    }
                }
            }
        }
    }

    /// `who`'s claim of `plot`, which is free: its cornerstone moves there, or its selected slot's
    /// build comes from a failed save, else from the store.
    fn claimed(&mut self, who: usize, plot: usize, works: bool) {
        let moves = self.owners[who].home().map(|(slot, _)| slot);
        let slot = moves.unwrap_or(self.owners[who].selected);
        let its = self.owners[who].slots[slot].standing.as_ref();
        let change = its.map_or(Change::None, |standing| standing.change);
        self.taken_up(who, None, works);
        self.stood(who, slot, Place::Home(plot));
        // What moves is no older for a save that failed on the way.
        if let Some(standing) = &mut self.owners[who].slots[slot].standing
            && moves.is_some()
            && standing.change == Change::Built
        {
            standing.change = change;
        }
    }

    fn stood(&mut self, who: usize, slot: usize, place: Place) {
        let world = self.owners[who].world;
        let of = &mut self.owners[who].slots[slot];
        let (moved, again) = (of.last.take(), of.pending.is_some());
        if moved.is_some() && moved != world {
            self.tells("a slot that was a pocket stands in the other world next");
        }
        if again {
            self.tells("a failed save is placed again");
        }
        let of = &mut self.owners[who].slots[slot];
        let (build, change) = match of.pending.take() {
            Some((_, build)) => (build, Change::Built),
            None => (of.saved.clone(), Change::None),
        };
        of.standing = Some(Standing {
            place,
            build,
            change,
        });
    }

    /// Whether the plot `plot` of `world` is free.
    fn is_free(&self, world: usize, plot: usize) -> bool {
        !(self.owners.iter()).any(|owner| {
            owner.world == Some(world) && owner.home().is_some_and(|(_, on)| on == plot)
        })
    }

    /// `who`'s build of `slot` stands and it changes.
    fn builds(&mut self, who: usize, slot: usize) -> &mut Build {
        let standing = self.owners[who].slots[slot].standing.as_mut().unwrap();
        standing.change = Change::Built;
        &mut standing.build
    }

    // a step, in the game and in the model

    /// How long until the next step: a few ticks of trvd and a bit, or some seconds.
    fn pause(&mut self) -> Duration {
        let ms = match self.dice.below(3) {
            0 => 1_000 + self.dice.below(3_000),
            _ => 40 * (1 + self.dice.below(6)) + self.dice.below(7),
        };
        Duration::from_millis(ms as u64)
    }

    fn play(&mut self, step: &Step, pause: Duration) {
        self.now += pause;
        let now = self.now;
        let works = match step {
            Step::Leave { works, .. }
            | Step::Claim { works, .. }
            | Step::Switch { works, .. }
            | Step::Clear { works, .. }
            | Step::PickUp { works, .. }
            | Step::Close { works, .. }
            | Step::Wait { works, .. }
            | Step::Flush { works, .. } => *works,
            _ => true,
        };
        if !works {
            self.store_works(false);
        }
        self.happens(step, now);
        if !works {
            self.store_works(true);
        }
        // Not after every step, so that several changes come to one call.
        if !matches!(step, Step::Wait { .. }) && self.dice.below(3) != 0 {
            self.tend(true);
        }
    }

    fn happens(&mut self, step: &Step, now: Instant) {
        match *step {
            Step::Join {
                who,
                world,
                portals,
            } => self.join(who, world, portals),
            Step::Leave { who, works } => self.leave(who, works),
            Step::Claim { who, plot, works } => self.claim(who, plot, works),
            Step::Switch { who, slot, works } => self.switch(who, slot, works),
            Step::Clear { who, slot, works } => self.clear(who, slot, works),
            Step::PickUp { who, works } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let session = self.owners[who].session;
                let removed =
                    self.threads[world].remove_cornerstone(&mut self.stores[world], session);
                let stands = self.owners[who].home().is_some();
                let unsaved = (self.owners[who].slots.iter())
                    .filter_map(|slot| slot.standing.as_ref())
                    .any(|standing| standing.change != Change::None);
                assert_eq!(removed.is_ok(), stands && (works || !unsaved));
                if removed.is_ok() {
                    self.taken_up(who, None, true);
                }
            }
            Step::Stand { who, slot } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let account = self.owners[who].account;
                let stood = self.threads[world].stand_pocket(
                    &mut self.stores[world],
                    account,
                    slot as u8,
                    now,
                );
                let may = self.owners[who].home().is_some() && !self.owners[who].stands(slot);
                assert_eq!(stood.is_ok(), may, "{stood:?}");
                if may {
                    self.stood(who, slot, Place::Pocket);
                }
            }
            Step::Close { who, slot, works } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let account = self.owners[who].account;
                let closed =
                    self.threads[world].close_pocket(&mut self.stores[world], account, slot as u8);
                let standing = self.owners[who].slots[slot].standing.as_ref();
                let may = standing.is_some_and(|standing| standing.place == Place::Pocket);
                assert_eq!(closed.is_ok(), may, "{closed:?}");
                if may {
                    self.taken_up(who, Some(slot), works);
                }
            }
            Step::Enter { who, of, slot } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let account = self.owners[of].account;
                let session = self.owners[who].session;
                let entered = self.threads[world].enter_pocket(session, account, slot as u8, now);
                let standing = self.owners[of].slots[slot].standing.as_ref();
                let may = self.owners[of].world == Some(world)
                    && standing.is_some_and(|standing| standing.place == Place::Pocket);
                assert_eq!(entered.is_ok(), may, "{entered:?}");
                if may {
                    self.owners[who].inside = Some((of, slot));
                }
            }
            Step::GoOut { who } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let left = self.threads[world].leave_pocket(self.owners[who].session, now);
                let inside = self.owners[who].inside.take();
                assert_eq!(left.unwrap().is_some(), inside.is_some());
            }
            Step::Edit {
                who,
                of,
                slot,
                at,
                block,
                turns,
            } => {
                self.edit(who, (of, slot), at, (block, turns));
            }
            Step::Put {
                who,
                of,
                slot,
                at,
                thing,
                turns,
            } => {
                self.put(who, (of, slot), at, (thing, turns));
            }
            Step::Take { who, of, slot, at } => self.take(who, (of, slot), at),
            Step::Plant {
                who,
                slot,
                at,
                block,
            } => self.plant(who, slot, at, block),
            Step::Age { who, ms } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let aged = self.threads[world].age_garden(self.owners[who].account, ms);
                assert_eq!(aged.is_ok(), self.owners[who].home().is_some());
                for slot in &mut self.owners[who].slots {
                    let Some(standing) = &mut slot.standing else {
                        continue;
                    };
                    for (_, planted) in standing.build.plants.values_mut() {
                        *planted -= ms;
                    }
                    if !standing.build.plants.is_empty() {
                        standing.change = standing.change.max(Change::Grown);
                    }
                }
            }
            Step::Import {
                who,
                slot,
                at,
                block,
            } => self.import(who, slot, at, block),
            Step::Flush {
                thread,
                stops,
                works,
            } => self.flush(thread, stops, works),
            Step::Crash => self.starts_anew(),
            Step::Restart => {
                for thread in 0..3 {
                    self.flush(thread, true, true);
                }
                self.starts_anew();
            }
            Step::Lay {
                who,
                slot,
                spot,
                shape,
                beside,
            } => self.lay(who, slot, spot, (shape, beside)),
            Step::Break { who, slot, nth } => {
                let pane = self.pane();
                let build = self.owners[who].slots[slot].build();
                let panes = build.cells.iter().filter(|(_, (block, _))| *block == pane);
                let cells: Vec<At> = panes.map(|(at, _)| *at).collect();
                if let Some(&at) = cells.get(nth % cells.len().max(1)) {
                    self.edit(who, (who, slot), at, (Block::Air, 0));
                }
            }
            Step::Turn {
                who,
                of,
                slot,
                nth,
                turns,
            } => {
                let pane = self.pane();
                let build = self.owners[of].slots[slot].build();
                let panes = build.cells.iter().filter(|(_, (block, _))| *block == pane);
                let cells: Vec<At> = panes.map(|(at, _)| *at).collect();
                if let Some(&at) = cells.get(nth % cells.len().max(1)) {
                    self.edit(who, (of, slot), at, (pane, turns));
                }
            }
            Step::TurnRound { who, of, slot, nth } => self.turn_round(who, (of, slot), nth),
            Step::Walk { who, to } => self.walk(who, to),
            Step::Cross { who, nth, beside } => self.cross(who, nth, beside),
            Step::Twin { who, slot } => self.twin(who, slot, now),
            Step::Wait { seconds, works } => {
                self.now += Duration::from_secs(seconds);
                self.tend(works);
            }
        }
    }

    // linked slots

    fn pane(&self) -> Block {
        Block::Palette(self.content.blocks.pane().unwrap())
    }

    fn instance(&self, world: usize) -> &Instance {
        self.threads[world].instance(self.worlds[world]).unwrap()
    }

    fn lay(&mut self, who: usize, slot: usize, spot: usize, (laid, beside): (Option<Laid>, bool)) {
        let Some((_, spec)) = self.lot(who, slot) else {
            return;
        };
        let cells = laid.map_or_else(BTreeMap::new, shape);
        let pane = self.pane();
        let air = (Block::Air, 0);
        for n in 0..27 {
            let local = [n % 3, n / 3 % 3, n / 9];
            let at = [0, 1, 2].map(|axis| SPOTS[spot][axis] + local[axis]);
            let build = self.owners[who].slots[slot].build();
            let lies = build.cells.get(&at).filter(|(block, _)| *block == pane);
            let lies = lies.map(|(_, turns)| *turns);
            let wanted = cells.get(&local).copied();
            if lies == wanted || (beside && wanted.is_none()) {
                continue;
            }
            if let (Some(lies), Some(wanted)) = (lies, wanted)
                && lies % 2 != wanted % 2
                && self.owners[who].world.is_some()
            {
                self.tells("a pane is turned the other way in its cell");
            }
            // One that faces otherwise is turned where it lies, now and then; else it goes first.
            let turns = lies.zip(wanted).is_some_and(|(a, b)| a != b);
            if lies.is_some() && !(turns && n % 2 == 0) {
                self.edit(who, (who, slot), at, air);
            }
            if let Some(turns) = wanted {
                // As the world sees it.
                let turns = (turns + spec.facing) % 4;
                self.edit(who, (who, slot), at, (pane, turns));
            }
        }
    }

    fn turn_round(&mut self, who: usize, (of, slot): (usize, usize), nth: usize) {
        let Some((world, spec)) = self.lot(of, slot) else {
            return;
        };
        if self.owners[who].world != Some(world) {
            return;
        }
        let pane = self.pane();
        let build = self.owners[of].slots[slot].build();
        let panes = build.cells.iter().filter(|(_, (block, _))| *block == pane);
        let panes: Vec<(At, u8)> = panes.map(|(at, (_, turns))| (*at, *turns)).collect();
        // Past them all a cell with none.
        let (at, turns) = (panes.get(nth).copied()).unwrap_or(([8, FLOOR - 1, 8], 0));
        let held = self.stocked(who);
        let session = self.owners[who].session;
        let pos = Self::cell(&spec, at);
        let turned = self.threads[world].turn_shape(session, pos);
        assert_eq!(self.threads[world].held_count(session, PANE_ITEM), held);
        assert_eq!(turned.is_ok(), of == who && nth < panes.len());
        if turned.is_ok() {
            self.builds(who, slot).lay_pane(at, (turns + 2) % 4, pane);
            self.tells("a shape is turned round");
        }
    }

    fn walk(&mut self, who: usize, to: Goal) {
        let owner = &self.owners[who];
        let (Some(world), None) = (owner.world, owner.inside) else {
            return;
        };
        let instance = self.instance(world);
        let to = match to {
            Goal::Away => instance.spawn(),
            Goal::Home(of) => {
                let Some(home) = instance.plots.home(self.owners[of].account) else {
                    return;
                };
                instance.beside(&home.spec)
            }
        };
        let session = owner.session;
        let moved = self.threads[world].move_player(session, to, Default::default(), [0.0; 3]);
        moved.unwrap();
    }

    /// The space the player of `who` is in.
    fn space(&self, who: usize) -> Option<(usize, Space, [f32; 3])> {
        let world = self.owners[who].world?;
        let at = self.threads[world]
            .place_of(self.owners[who].session)?
            .to_array();
        Some((world, self.instance(world).sim.space_at(at), at))
    }

    fn cross(&mut self, who: usize, nth: usize, beside: bool) {
        let Some((world, space, _)) = self.space(who) else {
            return;
        };
        // The doors of the space it is in first, then all the others.
        let instance = self.instance(world);
        let mut doors: Vec<(usize, Space, Door)> = Vec::new();
        for (of, owner) in self.owners.iter().enumerate() {
            for plot in instance.plots.owned(owner.account) {
                let [x, z] = plot.spec.origin;
                let its = instance.space_of(BlockPos::new(x, 0, z));
                let own = instance.doors_on(plot.spec.origin).iter();
                doors.extend(own.map(|door| (of, its, door.clone())));
            }
        }
        doors.sort_by_key(|(_, its, door)| {
            let open = matches!(door.state, DoorState::Open { .. });
            (*its != space, !open)
        });
        // Mostly one that is open and in the space it is in.
        let there = doors
            .iter()
            .filter(|(_, its, door)| *its == space && matches!(door.state, DoorState::Open { .. }));
        let there = there.count();
        let nth = if there > 0 && !nth.is_multiple_of(7) {
            nth % there
        } else {
            nth
        };
        let Some((of, its, door)) = doors.get(nth % doors.len().max(1)).cloned() else {
            return;
        };
        let (session, account) = (self.owners[who].session, self.owners[of].account);
        // Its feet a little beyond the middle of the door's lowest cell, on either side.
        let (across, along) = door.opening.axis().across();
        let mut at = door.opening.corner.map(|v| v as f32 + 0.5);
        at[1] = door.opening.corner[1] as f32;
        at[along] += door.opening.mask.0[0].trailing_zeros() as f32;
        at[across] += if nth.is_multiple_of(2) { 0.1 } else { -0.1 };
        if beside {
            // Clear of the whole shape, not of its lowest cell alone.
            at[along] = door.opening.corner[along] as f32 - 1.0;
        }
        let (to, stands) = match door.state {
            DoorState::Open { to, leads, lot } => {
                let plot = instance.plots.of(account, to);
                let [x, y, z] = leads.place(at);
                let stands = plot.is_some_and(|plot| plot.spec.origin == lot);
                (Some((usize::from(to), Position::new(x, y, z))), stands)
            }
            _ => (None, false),
        };
        let place = to.map_or(Position::new(at[0], at[1], at[2]), |(_, place)| place);
        let how = (place, Default::default(), [0.0; 3]);
        let crossed = self.threads[world].cross(session, door.id, how, self.now);
        let may = self.owners[who].portals && its == space && stands && !beside;
        assert_eq!(
            crossed.is_ok(),
            may,
            "{door:?} from {space:?}: {:?}",
            crossed.err()
        );
        if beside && self.owners[who].portals && its == space && stands {
            self.tells("nobody goes through beside a door");
        }
        let Some((to, _)) = to.filter(|_| may) else {
            return;
        };
        self.tells("somebody goes through a door");
        if of != who {
            self.tells("a stranger goes through a door");
        }
        let home = self.owners[of].home().map(|(slot, _)| slot);
        self.owners[who].inside = (Some(to) != home).then_some((of, to));
    }

    fn twin(&mut self, who: usize, slot: usize, now: Instant) {
        let Some((world, ..)) = self.space(who) else {
            return;
        };
        let owner = &self.owners[who];
        let home = owner.home().map(|(slot, _)| slot);
        let near = self
            .instance(world)
            .own_lot_near(owner.session, owner.account, 64.0);
        let here = near.map(|_| match owner.inside {
            Some((_, slot)) => slot,
            None => home.unwrap(),
        });
        let may = owner.portals && here.is_some_and(|here| here != slot);
        let last = self.twins[world][who];
        let soon = last.is_some_and(|last| now - last < Duration::from_secs(1));
        let may = may && !soon;
        let session = owner.session;
        let store = &mut self.stores[world];
        let taken = self.threads[world].lay_twin(store, session, slot as u8, now);
        assert_eq!(taken.is_ok(), may, "{:?}", taken.err());
        if !may {
            return;
        }
        self.twins[world][who] = Some(now);
        self.tells("an owner is taken to lay a twin");
        if !self.owners[who].stands(slot) {
            self.stood(who, slot, Place::Pocket);
        }
        self.owners[who].slots[slot].idle = None;
        self.owners[who].inside = (Some(slot) != home).then_some((who, slot));
    }

    /// Every shape of `who`'s, by slot, read anew from what each holds, wherever that is.
    fn shapes(&self, who: usize) -> Vec<(usize, Opening)> {
        let slots = self.owners[who].slots.iter().enumerate();
        let shapes = slots.flat_map(|(slot, of)| {
            let shapes = of.build().shapes(self.pane()).into_iter();
            shapes.map(move |opening| (slot, opening))
        });
        shapes.collect()
    }

    /// The pairs among `shapes`: those of which there are exactly two alike.
    fn pairs(shapes: &[(usize, Opening)]) -> Vec<[(usize, Opening); 2]> {
        let mut pairs = Vec::new();
        for (n, one) in shapes.iter().enumerate() {
            let alike = |(_, other): &&(usize, Opening)| other.outline() == one.1.outline();
            let alike: Vec<_> = shapes.iter().filter(alike).collect();
            if let [a, b] = alike[..]
                && std::ptr::eq(a, &raw const shapes[n])
            {
                pairs.push([*a, *b]);
            }
        }
        pairs
    }

    /// The slots one gets to from `from` by `pairs`, going into those `passes` alone.
    fn reached(
        pairs: &[[(usize, Opening); 2]],
        from: usize,
        passes: impl Fn(usize) -> bool,
    ) -> BTreeSet<usize> {
        let mut reached = BTreeSet::from([from]);
        for _ in 0..SLOTS {
            for [(a, _), (b, _)] in pairs {
                for (from, to) in [(a, b), (b, a)] {
                    if reached.contains(from) && passes(*to) {
                        reached.insert(*to);
                    }
                }
            }
        }
        reached
    }

    /// What is linked is brought up to date in both worlds. What the game made stand and go is held
    /// against the rules and taken into the model.
    fn tend(&mut self, works: bool) {
        for world in 0..2 {
            let turns = self.tend_world(world, works);
            self.check_doors(&turns);
            self.check_looks(world);
        }
    }

    /// One call of `tend_links` in `world`; whose turn it was.
    fn tend_world(&mut self, world: usize, works: bool) -> Vec<usize> {
        // Who was where before, and on which lots the builds stood.
        let mut before = Vec::new();
        for who in 0..2 {
            if let Some((_, space, at)) = self.space(who).filter(|(is_in, ..)| *is_in == world) {
                let of = self.owners[who].inside.map(|(of, _)| of);
                before.push((who, space, at, of));
            }
        }
        let mut owners: Vec<usize> = (0..2)
            .filter(|&who| {
                self.owners[who].world == Some(world) && self.owners[who].home().is_some()
            })
            .collect();
        for who in (0..2).filter(|who| !owners.contains(who)) {
            (self.seen[world][who], self.twins[world][who]) = (None, None);
        }
        // Whoever waited longest first.
        owners.sort_by_key(|&who| self.seen[world][who]);
        let mut turns = Vec::new();
        for &who in &owners {
            let seen = &mut self.seen[world][who];
            let due = seen.is_none_or(|seen| self.now - seen >= LOOKS);
            if due {
                *seen = Some(self.now);
            }
            // What a call can't do in one go it goes on with in the next.
            if due || self.threads[world].is_unfinished(self.owners[who].account) {
                turns.push(who);
            }
        }
        let mut lots = BTreeMap::new();
        for &who in &owners {
            for slot in 0..SLOTS {
                lots.extend(self.lot(who, slot).map(|(_, spec)| ((who, slot), spec)));
            }
        }

        let store = &mut self.stores[world];
        self.threads[world].tend_links(store, self.now);

        for &who in owners.iter().filter(|who| !turns.contains(who)) {
            self.tells("an owner waits for its turn");
            for slot in 0..SLOTS {
                let account = self.owners[who].account;
                let stands = self.instance(world).plots.of(account, slot as u8);
                let stood = self.owners[who].stands(slot);
                assert_eq!(stands.is_some(), stood, "{who}'s {slot}, out of turn");
            }
        }
        for (turn, &who) in turns.iter().enumerate() {
            // One owner after the other has its turn: a guest that the one before put out of its
            // pocket is outside by now.
            let people: Vec<(usize, Space, [f32; 3])> = (before.iter())
                .map(|&(player, space, at, of)| match self.space(player) {
                    Some((_, now, there)) if of.is_some_and(|of| turns[..turn].contains(&of)) => {
                        (player, now, there)
                    }
                    _ => (player, space, at),
                })
                .collect();
            let (due, used, leads) = self.expected(who, &people, &lots);
            self.tended(who, world, (&due, &used, &leads), works);
        }
        turns
    }

    /// Everybody in `world` looks into the pockets that open doors near it lead into, a moment after
    /// they do, and into no others for long.
    fn check_looks(&mut self, world: usize) {
        let instance = self.instance(world);
        let mut open: Vec<OpenDoor> = Vec::new();
        for owner in &self.owners {
            for plot in instance.plots.owned(owner.account) {
                let [x, z] = plot.spec.origin;
                let space = instance.space_of(BlockPos::new(x, 0, z));
                for door in instance.doors_on(plot.spec.origin) {
                    let DoorState::Open {
                        lot: [x, z], leads, ..
                    } = door.state
                    else {
                        continue;
                    };
                    let there = BlockPos::new(x, 0, z);
                    let into = instance.space_of(there);
                    let plot = instance.plots.at(there);
                    let plot = plot.expect("an open door leads to a build that stands");
                    // One that leads back into its own slot shows nothing new.
                    if into != space {
                        open.push((space, door.opening, into, leads, plot.id));
                    }
                }
            }
        }
        let now = self.now;
        let was_open = std::mem::replace(&mut self.open[world], open.clone());
        let closed = &mut self.closed[world];
        let gone = was_open.into_iter().filter(|door| !open.contains(door));
        closed.extend(gone.map(|door| (door, now)));
        // Who looked through one goes on for two seconds, and until the next look.
        closed.retain(|(_, at)| now - *at < Duration::from_secs(2) + LOOKS);
        let lately = closed.iter().map(|(door, _)| door);
        let lately: Vec<OpenDoor> = open.iter().chain(lately).copied().collect();
        for who in 0..2 {
            let Some((_, space, at)) = self.space(who).filter(|(is_in, ..)| *is_in == world) else {
                if self.owners[who].world.is_none_or(|is_in| is_in == world) {
                    self.owed.retain(|(player, _), _| *player != who);
                    self.stray.retain(|(player, _), _| *player != who);
                }
                continue;
            };
            let instance = self.instance(world);
            let corner = instance.sim.corner.unwrap();
            let player = instance.player_state(self.owners[who].session).unwrap();
            let portals = player.portals;
            let its = player.looks.iter().map(|place| {
                let [x, z] = corner.lot(*place);
                instance.plots.at(BlockPos::new(x, 0, z)).unwrap().id
            });
            let looks: BTreeSet<EntityId> = its.collect();
            // The pockets behind `doors` as near as that.
            let within = |doors: &[OpenDoor], blocks: f32| -> BTreeSet<EntityId> {
                let doors = if portals { doors } else { &[] };
                behind(doors, space, at, blocks)
            };
            let (due, may) = (within(&open, 64.0), within(&lately, 72.0));
            let by_open = within(&open, 72.0);
            self.owed
                .retain(|(of, pocket), _| *of != who || due.contains(pocket));
            for &pocket in &due {
                let since = *self.owed.entry((who, pocket)).or_insert(now);
                let shown = looks.contains(&pocket);
                assert!(shown || now - since < LOOKS, "{who} isn't shown {pocket}");
                if shown && since < now {
                    self.tells("somebody goes on looking through a door");
                } else if !shown {
                    self.tells("somebody is shown in a moment what is behind a door");
                }
            }
            let strays = |pocket: &EntityId| looks.contains(pocket) && !may.contains(pocket);
            self.stray
                .retain(|(of, pocket), _| *of != who || strays(pocket));
            for &pocket in looks.iter().filter(|pocket| !may.contains(*pocket)) {
                let since = *self.stray.entry((who, pocket)).or_insert(now);
                assert!(now - since < LOOKS, "{who} is shown {pocket} still");
            }
            for _ in looks.iter().filter(|pocket| !by_open.contains(*pocket)) {
                self.tells("somebody looks on through a door that closed");
            }
        }
    }

    /// For the owner `who`: the slots that are due to stand, with somebody of `people` before a door
    /// to them, those in use, and those a way of open doors leads home from. Its builds stand on
    /// `lots`.
    fn expected(
        &self,
        who: usize,
        people: &[(usize, Space, [f32; 3])],
        lots: &BTreeMap<(usize, usize), PlotSpec>,
    ) -> (BTreeSet<usize>, BTreeSet<usize>, BTreeSet<usize>) {
        let pairs = Self::pairs(&self.shapes(who));
        let world = self.owners[who].world.unwrap();
        let instance = self.instance(world);
        let mut near = BTreeSet::new();
        for pair in &pairs {
            for (here, there) in [(0, 1), (1, 0)] {
                let (slot, opening) = pair[here];
                let Some(spec) = lots.get(&(who, slot)) else {
                    continue;
                };
                let [x, z] = spec.origin;
                let its = instance.space_of(BlockPos::new(x, 0, z));
                let opening = opening.carried(spec.carry().unwrap());
                if people.iter().any(|&(of, space, at)| {
                    self.owners[of].portals && space == its && gap(&opening, at) <= 64.0
                }) {
                    near.insert(pair[there].0);
                }
            }
        }
        let (home, _) = self.owners[who].home().unwrap();
        let due = Self::reached(&pairs, home, |_| true);
        let due = due.intersection(&near).copied().collect();
        let leads = Self::reached(&pairs, home, |slot| self.owners[who].stands(slot));
        let inside = self.owners.iter().filter_map(|owner| owner.inside);
        near.extend(inside.filter_map(|(of, slot)| (of == who).then_some(slot)));
        (due, near, leads)
    }

    /// What the turn of the owner `who` did, held against what was [`Row::expected`] of it and
    /// taken into the model.
    fn tended(
        &mut self,
        who: usize,
        world: usize,
        (due, used, leads): (&BTreeSet<usize>, &BTreeSet<usize>, &BTreeSet<usize>),
        works: bool,
    ) {
        let account = self.owners[who].account;
        // Guests first: a pocket goes with nobody in it.
        for guest in 0..2 {
            let Some((of, slot)) = self.owners[guest].inside.filter(|(of, _)| *of == who) else {
                continue;
            };
            let out = self.space(guest).unwrap().1 == Space::World;
            let cut = guest != of && !leads.contains(&slot);
            let since = &mut self.owners[of].slots[slot].cut_off;
            let since = *since.get_or_insert(self.now);
            let late = cut && self.now - since >= Duration::from_secs(30);
            assert_eq!(out, late, "the guest {guest} of {of}'s {slot}");
            if out {
                self.tells("a guest is put out of a pocket that is cut off");
                self.owners[guest].inside = None;
            }
        }
        for slot in 0..SLOTS {
            let guests = (self.owners.iter().enumerate())
                .any(|(guest, owner)| guest != who && owner.inside == Some((who, slot)));
            if !guests || leads.contains(&slot) {
                self.owners[who].slots[slot].cut_off = None;
            }
        }
        for slot in 0..SLOTS {
            let stood = self.owners[who].slots[slot].standing.clone();
            let is_home = stood
                .as_ref()
                .is_some_and(|s| matches!(s.place, Place::Home(_)));
            let stands = self.instance(world).plots.of(account, slot as u8).is_some();
            let now = self.now;
            match (&stood, stands) {
                (None, true) => {
                    assert!(due.contains(&slot), "{who}'s {slot} stands unasked");
                    let failed = self.owners[who].slots[slot].pending.is_some();
                    self.stood(who, slot, Place::Pocket);
                    self.tells("a linked slot stands up by itself");
                    if failed {
                        self.tells("a linked slot stands up out of a failed save");
                    }
                    self.owners[who].slots[slot].due = 0;
                }
                (None, false) => {
                    let waits = &mut self.owners[who].slots[slot].due;
                    *waits = if due.contains(&slot) { *waits + 1 } else { 0 };
                    assert!(*waits < 6, "{who}'s {slot} is due and doesn't stand");
                }
                (Some(_), _) if is_home => assert!(stands),
                (Some(standing), _) => {
                    let of = &mut self.owners[who].slots[slot];
                    of.idle = if used.contains(&slot) {
                        None
                    } else {
                        of.idle.or(Some(now))
                    };
                    let long = of
                        .idle
                        .is_some_and(|since| now - since >= Duration::from_secs(300));
                    assert!(stands || long, "{who}'s {slot} went too soon");
                    if !stands {
                        self.tells("an idle pocket goes by itself");
                        if !works && standing.change != Change::None {
                            self.tells("the save of an idle pocket fails");
                        }
                        self.taken_up(who, Some(slot), works);
                    }
                }
            }
        }
    }

    /// Every door of every build of `owners` that stands, whose turn it just was, is the one the rules
    /// make of the panes there, and leads to the same cells of the other's shape.
    fn check_doors(&mut self, owners: &[usize]) {
        let mut told = Vec::new();
        for &who in owners {
            let Some(world) = self.owners[who].world else {
                continue;
            };
            let Some((home, _)) = self.owners[who].home() else {
                continue;
            };
            let account = self.owners[who].account;
            let (shapes, instance) = (self.shapes(who), self.instance(world));
            let pairs = Self::pairs(&shapes);
            let reached = Self::reached(&pairs, home, |_| true);
            for slot in (0..SLOTS).filter(|&slot| self.owners[who].stands(slot)) {
                let spec = instance.plots.of(account, slot as u8).unwrap().spec;
                let own: Vec<Opening> = (shapes.iter())
                    .filter(|(of, _)| *of == slot)
                    .map(|(_, opening)| *opening)
                    .collect();
                let doors = instance.doors_on(spec.origin);
                assert_eq!(doors.len(), own.len(), "{who}'s {slot}");
                let cells: BTreeSet<[i32; 3]> = own.iter().flat_map(Opening::cells).collect();
                let has_behind = |shape: &Opening| {
                    let (across, _) = shape.axis().across();
                    let behind = shape.cells().filter(|cell| {
                        let mut cell = *cell;
                        cell[across] += 1;
                        cells.contains(&cell)
                    });
                    behind.count() > 1
                };
                if own.iter().any(has_behind) {
                    told.push("shapes stand a layer apart");
                }
                for (door, shape) in doors.iter().zip(own) {
                    let key = (who, slot, shape.corner);
                    let to_world = |spec: &PlotSpec, cell: [i32; 3]| {
                        spec.world_of(cell.map(|v| v as u32)).unwrap().to_array()
                    };
                    let cells: BTreeSet<_> = shape.cells().map(|c| to_world(&spec, c)).collect();
                    assert_eq!(
                        door.opening.cells().collect::<BTreeSet<_>>(),
                        cells,
                        "{key:?}"
                    );
                    let alike = shapes
                        .iter()
                        .filter(|(_, o)| o.outline() == shape.outline());
                    let alike: Vec<u8> = alike.map(|(of, _)| *of as u8).collect();
                    assert_eq!(door.alike, alike, "{key:?}");
                    let me = (slot, shape);
                    let other = pairs.iter().find_map(|&[a, b]| match (a == me, b == me) {
                        (true, _) => Some(b),
                        (_, true) => Some(a),
                        _ => None,
                    });
                    let Some((to, twin)) = other else {
                        let none = if alike.len() > 1 {
                            DoorState::Many
                        } else {
                            DoorState::Waits
                        };
                        assert_eq!(door.state, none, "{key:?}");
                        if alike.len() > 2 {
                            told.push("a third shape keeps a pair closed");
                        }
                        continue;
                    };
                    let far = instance.plots.of(account, to as u8);
                    match (door.state, far) {
                        (
                            DoorState::Open {
                                to: leads_to,
                                leads,
                                lot,
                            },
                            Some(far),
                        ) => {
                            assert_eq!((usize::from(leads_to), lot), (to, far.spec.origin));
                            let there = twin.cells().map(|c| to_world(&far.spec, c));
                            let there: BTreeSet<_> = there.collect();
                            let carried = cells.iter().map(|&cell| leads.cell(cell));
                            assert_eq!(carried.collect::<BTreeSet<_>>(), there, "{key:?}");
                            if to == slot {
                                told.push("a door leads back into its own slot");
                            }
                        }
                        (state, None) if reached.contains(&slot) => {
                            assert_eq!(state, DoorState::Coming { to: to as u8 }, "{key:?}");
                        }
                        (state, None) => {
                            assert_eq!(state, DoorState::Apart { to: to as u8 }, "{key:?}");
                        }
                        (state, Some(_)) => panic!("{key:?} is {state:?}"),
                    }
                }
            }
        }
        told.sort_unstable();
        told.dedup();
        for what in told {
            self.tells(what);
        }
    }

    fn join(&mut self, who: usize, world: usize, portals: bool) {
        let owner = &self.owners[who];
        // Its seat is given back once what its leave could not write is written.
        let waits = self.threads[DESK].holds_unsaved_cornerstones(owner.account);
        assert_eq!(
            waits,
            owner.slots.iter().any(|slot| slot.pending.is_some()) && owner.world.is_none()
        );
        if owner.world.is_some() || waits {
            return;
        }
        self.owners[who].portals = portals;
        let owner = &self.owners[who];
        let seed = PlayerSeed::new(owner.account).with_portals(portals);
        let store = &mut self.stores[world];
        (self.threads[world].join(store, self.worlds[world], owner.session, seed)).unwrap();
        self.owners[who].world = Some(world);
    }

    fn leave(&mut self, who: usize, works: bool) {
        let owner = &self.owners[who];
        let Some(world) = owner.world else {
            return;
        };
        let (session, account) = (owner.session, owner.account);
        let standing = owner.slots.iter().filter(|slot| slot.standing.is_some());
        let (standing, inside) = (standing.count(), owner.inside);
        if standing > 1 {
            self.tells("an owner leaves with pockets standing");
        }
        if inside.is_some() {
            self.tells("a line breaks in a pocket");
        }
        let left = self.threads[world].leave(&mut self.stores[world], session);
        left.unwrap();
        self.taken_up(who, None, works);
        // As trvd hands it over (`world_threads::leave_job`).
        if let Some(unsaved) = self.threads[world].take_unsaved_cornerstones(account) {
            let store = &mut self.stores[DESK];
            self.threads[DESK].carry_unsaved_cornerstones(store, account, unsaved);
        }
        let owner = &mut self.owners[who];
        (owner.world, owner.inside, owner.switched) = (None, None, None);
        let mut carried = false;
        for (at, _) in (owner.slots.iter_mut()).filter_map(|slot| slot.pending.as_mut()) {
            (*at, carried) = (DESK, true);
        }
        if carried && works {
            self.written(DESK);
        }
    }

    /// What waits on `thread` is written.
    fn written(&mut self, thread: usize) {
        for slot in self.owners.iter_mut().flat_map(|owner| &mut owner.slots) {
            if let Some((_, build)) = slot.pending.take_if(|(at, _)| *at == thread) {
                slot.saved = build;
            }
        }
    }

    fn plot_id(&self, world: usize, plot: usize) -> EntityId {
        let instance = self.threads[world].instance(self.worlds[world]).unwrap();
        let mut plots = instance.plots();
        let at = |view: &crate::PlotView| view.spec.origin == PLOTS[world][plot].0;
        plots.find(at).unwrap().id
    }

    /// Time enough for a claim's build to rise.
    fn rise(&mut self) {
        self.now += Duration::from_secs(30);
        for thread in &mut self.threads {
            thread.tick(self.now);
        }
    }

    fn claim(&mut self, who: usize, plot: usize, works: bool) {
        let Some(world) = self.owners[who].world else {
            return;
        };
        let (id, session) = (self.plot_id(world, plot), self.owners[who].session);
        let store = &mut self.stores[world];
        let claimed = self.threads[world].claim_plot(store, session, id, self.now);
        let free = self.is_free(world, plot);
        assert_eq!(claimed.is_ok(), free, "{:?}", claimed.err());
        if free {
            self.claimed(who, plot, works);
            self.rise();
        }
    }

    fn switch(&mut self, who: usize, slot: usize, works: bool) {
        let owner = &self.owners[who];
        let Some(world) = owner.world else {
            return;
        };
        let settings = CornerstoneSettings {
            slot: slot as u8,
            damageable: false,
        };
        let store = &mut self.stores[world];
        let set =
            self.threads[world].set_cornerstone_settings(store, owner.session, settings, self.now);
        let home = owner.home().filter(|&(stands, _)| stands != slot);
        let soon = owner
            .switched
            .is_some_and(|last| self.now - last < Duration::from_secs(5));
        let soon = home.is_some() && soon;
        let known = owner.portals || slot < crate::CLIENT_SLOTS;
        assert_eq!(set.is_ok(), known && !soon, "{:?}", set.err());
        if !known || soon {
            return;
        }
        self.owners[who].selected = slot;
        if let Some((_, plot)) = home {
            self.owners[who].switched = Some(self.now);
            self.taken_up(who, None, works);
            self.stood(who, slot, Place::Home(plot));
            self.rise();
        }
    }

    fn clear(&mut self, who: usize, slot: usize, works: bool) {
        let owner = &self.owners[who];
        let Some(world) = owner.world else {
            return;
        };
        let store = &mut self.stores[world];
        let cleared =
            self.threads[world].clear_cornerstone_slot(store, owner.session, slot as u8, self.now);
        let (stands, home) = (owner.stands(slot), owner.home());
        let unsaved = (owner.slots[slot].standing.as_ref())
            .is_some_and(|standing| standing.change != Change::None);
        let known = owner.portals || slot < crate::CLIENT_SLOTS;
        assert_eq!(cleared.is_ok(), known && (works || stands && !unsaved));
        if cleared.is_err() {
            return;
        }
        if stands {
            self.taken_up(who, None, works);
        }
        if works {
            let of = &mut self.owners[who].slots[slot];
            (of.saved, of.pending) = (Build::default(), None);
        }
        if let Some((_, plot)) = home.filter(|_| stands) {
            let selected = self.owners[who].selected;
            self.stood(who, selected, Place::Home(plot));
            self.rise();
        }
    }

    /// The cell `at` of the frame of the lot of `spec`, in the world.
    fn cell(spec: &PlotSpec, at: At) -> BlockPos {
        spec.world_of(at).unwrap()
    }

    fn edit(
        &mut self,
        who: usize,
        (of, slot): (usize, usize),
        at: At,
        (block, turns): (Block, u8),
    ) {
        let Some((world, spec)) = self.lot(of, slot) else {
            return;
        };
        if self.owners[who].world != Some(world) {
            return;
        }
        let session = self.owners[who].session;
        let blocks = &self.content.blocks;
        let own = crate::columns::block_cell(blocks, block);
        let word = own.filter(|_| turns > 0 && !block.is_air());
        let word = word.map(|cell| cell.data | u32::from(turns) << 27);
        let (pos, is_pane) = (Self::cell(&spec, at), block == self.pane());
        let held = self.stocked(who);
        let edited = if is_pane {
            self.threads[world].place_held_block(session, pos, block, PANE_ITEM, word)
        } else {
            let instance = self.threads[world].instance_mut(self.worlds[world]);
            instance
                .unwrap()
                .edit_worded(session, pos, block, word, EditCause::Place)
        };
        // Bag and build together hold as many panes as before, whatever came of it.
        let laid = edited.as_ref().is_ok_and(|edited| edited.change.is_some());
        let now_held = self.threads[world].held_count(session, PANE_ITEM);
        assert_eq!(now_held + u64::from(is_pane && laid), held);
        if of != who {
            assert!(edited.is_err(), "a stranger built");
            return;
        }
        let build = &self.owners[who].slots[slot]
            .standing
            .as_ref()
            .unwrap()
            .build;
        let taken = !block.is_air() && build.things.contains_key(&at);
        assert_eq!(edited.is_ok(), !taken, "{:?}", edited.err());
        let same = build.block(at) == block;
        let turns = if block.is_air() {
            0
        } else {
            (turns + 4 - spec.facing) % 4
        };
        let turned = is_pane && same && build.cells[&at].1 != turns;
        if taken || same {
            assert!(edited.is_err() || edited.unwrap().change.is_none());
        }
        if turned && !taken {
            self.tells("a pane is turned where it lies, for nothing");
        } else if taken || same {
            return;
        }
        let pane = self.pane();
        let build = self.builds(who, slot);
        let joins = if is_pane {
            build.lay_pane(at, turns, pane)
        } else {
            build.cells.insert(at, (block, turns));
            false
        };
        build.plants.remove(&at);
        if joins {
            self.tells("panes take one front");
        }
    }

    /// How many panes `who`, who is in a world, has in its bag, some always.
    fn stocked(&mut self, who: usize) -> u64 {
        let owner = &self.owners[who];
        let world = owner.world.unwrap();
        let registry = &mut self.threads[world];
        if registry.held_count(owner.session, PANE_ITEM) == 0 {
            let panes = [crate::ItemStack::new(PANE_ITEM, 200)];
            (registry.grant_items(&mut self.stores[world], owner.account, &panes, &[])).unwrap();
        }
        registry.held_count(owner.session, PANE_ITEM)
    }

    fn put(&mut self, who: usize, (of, slot): (usize, usize), at: At, (thing, turns): (usize, u8)) {
        let Some((world, spec)) = self.lot(of, slot) else {
            return;
        };
        if self.owners[who].world != Some(world) {
            return;
        }
        let session = self.owners[who].session;
        let (store, pos) = (&mut self.stores[world], Self::cell(&spec, at));
        let path = THINGS[thing];
        let put = self.threads[world].place_object(store, session, path, pos, turns);
        if of != who {
            assert!(put.is_err(), "a stranger placed a thing");
            return;
        }
        let build = &self.owners[who].slots[slot]
            .standing
            .as_ref()
            .unwrap()
            .build;
        let free = build.block(at).is_air() && !build.things.contains_key(&at);
        assert_eq!(put.is_ok(), free, "{:?}", put.err());
        if free {
            let turn = (turns + spec.facing) % 4;
            let build = self.builds(who, slot);
            build.things.insert(at, (path.to_owned(), turn));
            build.cells.entry(at).or_insert((Block::Air, 0));
        }
    }

    fn take(&mut self, who: usize, (of, slot): (usize, usize), at: At) {
        let Some((world, spec)) = self.lot(of, slot) else {
            return;
        };
        if self.owners[who].world != Some(world) {
            return;
        }
        let session = self.owners[who].session;
        let (store, pos) = (&mut self.stores[world], Self::cell(&spec, at));
        let taken = self.threads[world].remove_object(store, session, pos, self.now);
        let build = &self.owners[of].slots[slot].standing.as_ref().unwrap().build;
        let there = of == who && build.things.contains_key(&at);
        assert_eq!(taken.is_ok(), there, "{:?}", taken.err());
        if there {
            self.builds(who, slot).things.remove(&at);
        }
    }

    fn plant(&mut self, who: usize, slot: usize, at: At, block: Block) {
        let Some((world, spec)) = self.lot(who, slot) else {
            return;
        };
        self.planted += 1;
        let (session, pos) = (self.owners[who].session, Self::cell(&spec, at));
        let instance = self.threads[world]
            .instance_mut(self.worlds[world])
            .unwrap();
        let planted = instance.plant(session, pos, block, ("zq_seed", 0), self.planted);
        let build = &self.owners[who].slots[slot]
            .standing
            .as_ref()
            .unwrap()
            .build;
        let taken = build.things.contains_key(&at);
        assert_eq!(planted.is_ok(), !taken, "{:?}", planted.err());
        if !taken && build.block(at) != block {
            let entry = ("zq_seed".to_owned(), self.planted);
            let build = self.builds(who, slot);
            build.cells.insert(at, (block, 0));
            build.plants.insert(at, entry);
        }
    }

    fn import(&mut self, who: usize, slot: usize, at: At, block: Block) {
        let owner = &self.owners[who];
        let thread = owner.world.unwrap_or(DESK);
        let index = crate::geom::linear_index(at, crate::LOT_DIMS);
        let own = crate::columns::block_cell(&self.content.blocks, block).unwrap();
        let build = LotBuild {
            voxels: BTreeMap::from([(index, block)]),
            words: BTreeMap::from([(index, own.data)]),
            ..LotBuild::default()
        };
        let imported = self.threads[thread].import_cornerstone(
            &mut self.stores[thread],
            Actor::Admin { uid: 1000, pid: 1 },
            owner.account,
            Some(slot as u8),
            &build,
            "zq",
        );
        let may = !owner.stands(slot) && owner.slots[slot].pending.is_none();
        assert_eq!(imported.is_ok(), may, "{:?}", imported.err());
        if may {
            self.owners[who].slots[slot].saved = Build {
                cells: BTreeMap::from([(at, (block, 0))]),
                ..Build::default()
            };
        }
    }

    fn flush(&mut self, thread: usize, stops: bool, works: bool) {
        let (store, registry) = (&mut self.stores[thread], &mut self.threads[thread]);
        let saves = (self.owners.iter())
            .flat_map(|owner| owner.slots.iter().map(move |slot| (owner.world, slot)))
            .any(|(world, slot)| {
                let changed = |standing: &Standing| standing.change != Change::None;
                slot.pending.as_ref().is_some_and(|(at, _)| *at == thread)
                    || world == Some(thread) && slot.standing.as_ref().is_some_and(changed)
            });
        let flushed = if stops {
            registry.flush_all(store)
        } else {
            // Seen changed now, due five seconds on.
            let _ = registry.flush_due(store, self.now);
            self.now += Duration::from_secs(6);
            registry.flush_due(store, self.now)
        };
        assert_eq!(flushed.is_ok(), works || !saves, "{flushed:?}");
        if !works {
            return;
        }
        for owner in &mut self.owners {
            for slot in &mut owner.slots {
                if let Some(standing) = &mut slot.standing
                    && owner.world == Some(thread)
                    && standing.change != Change::None
                {
                    slot.saved = standing.build.clone();
                    standing.change = Change::None;
                }
            }
        }
        self.written(thread);
    }

    /// The server is gone without a word, and another starts over the same database.
    fn starts_anew(&mut self) {
        (self.stores, self.threads, self.worlds) = threads(&self.path, &self.content);
        (self.seen, self.twins) = Default::default();
        (self.open, self.closed) = Default::default();
        for owner in &mut self.owners {
            (owner.world, owner.inside, owner.switched) = (None, None, None);
            for slot in &mut owner.slots {
                (slot.pending, slot.standing) = (None, None);
            }
        }
    }

    // the comparison

    /// Every slot of both owners against the model: what stands, where and once; what the world
    /// shows of it; what waits; what the store holds.
    fn check(&mut self) {
        self.tell_alike();
        let blocks = &self.content.blocks;
        let mut standing = BTreeSet::new();
        for (thread, registry) in self.threads.iter().enumerate() {
            for instance in registry.instances() {
                let mut things = 0;
                for plot in instance.plots.standing() {
                    let build = plot.cornerstone.as_deref().unwrap();
                    let owner = (self.owners.iter())
                        .position(|owner| owner.account == build.owner())
                        .unwrap();
                    let slot = usize::from(build.slot());
                    let key = (owner, slot);
                    assert!(standing.insert(key), "{key:?} stands twice");
                    let owner = &self.owners[owner];
                    assert_eq!(
                        owner.world,
                        Some(thread),
                        "{key:?} stands without its owner"
                    );
                    let model = (owner.slots[slot].standing.as_ref())
                        .unwrap_or_else(|| panic!("{key:?} stands"));
                    assert_eq!(plot.pocket, model.place == Place::Pocket, "{key:?}");
                    if let Place::Home(on) = model.place {
                        assert_eq!(plot.spec, spec(PLOTS[thread][on]), "{key:?}");
                    }
                    let saving = build.saving(blocks).unwrap();
                    assert_eq!(usize::from(saving.slot), slot);
                    let read = Build::read(&saving.blob, saving.fixtures.as_ref(), blocks);
                    assert_eq!(read, model.build, "{key:?} standing");
                    assert_eq!(build.change(), model.change, "{key:?}");
                    Self::check_shown(instance, &plot.spec, &model.build, key);
                    things += model.build.things.len();
                }
                assert_eq!(instance.object_count(), things, "things of no build");
                self.check_players(thread, instance);
            }
        }
        for (who, owner) in self.owners.iter().enumerate() {
            for (slot, of) in owner.slots.iter().enumerate() {
                let key = (who, slot);
                assert_eq!(of.standing.is_some(), standing.contains(&key), "{key:?}");
                for (thread, registry) in self.threads.iter().enumerate() {
                    let waits = registry.pending_save(owner.account, slot as u8);
                    let waits = waits.map(|(blob, fixtures)| Build::read(blob, fixtures, blocks));
                    let model = of.pending.as_ref().filter(|(at, _)| *at == thread);
                    assert_eq!(
                        waits.as_ref(),
                        model.map(|(_, build)| build),
                        "{key:?} waits"
                    );
                }
                let row = self.stores[DESK].cornerstones();
                let listed = row.shapes(owner.account).unwrap().remove(&(slot as u8));
                let listed = listed.and_then(|(_, list)| crate::links::read(&list?));
                if let Some(listed) = listed {
                    let pane = Block::Palette(blocks.pane().unwrap());
                    assert_eq!(listed, of.saved.shapes(pane), "{key:?}'s list");
                }
                let row = self.stores[DESK].cornerstones();
                let row = row.latest(owner.account, slot as u8).unwrap();
                let row =
                    row.map(|row| Build::read(&row.voxel_blob, row.fixtures.as_ref(), blocks));
                assert_eq!(row.unwrap_or_default(), of.saved, "{key:?} saved");
            }
            let settings = CornerstoneSettings::load(&mut self.stores[DESK], owner.account);
            assert_eq!(usize::from(settings.unwrap().slot), owner.selected);
        }
    }

    /// Counts what two standing builds of one owner hold on the same cell.
    fn tell_alike(&mut self) {
        let mut alike = [false; 3];
        for owner in &self.owners {
            let builds = owner.slots.iter().filter_map(|slot| slot.standing.as_ref());
            let builds: Vec<&Build> = builds.map(|standing| &standing.build).collect();
            for (n, a) in builds.iter().enumerate() {
                for b in &builds[n + 1..] {
                    let solid = |(at, (block, _)): (&At, &(Block, u8))| {
                        !block.is_air() && b.cells.get(at).is_some_and(|(b, _)| !b.is_air())
                    };
                    alike[0] |= a.cells.iter().any(solid);
                    alike[1] |= a.things.keys().any(|at| b.things.contains_key(at));
                    alike[2] |= a.plants.keys().any(|at| b.plants.contains_key(at));
                }
            }
        }
        for (what, alike) in ["blocks", "things", "plants"].into_iter().zip(alike) {
            if alike {
                self.tells(&format!("{what} on one cell of two standing builds"));
            }
        }
    }

    /// The world shows `build` on the lot of `spec`, cell by cell.
    fn check_shown(instance: &Instance, spec: &PlotSpec, build: &Build, key: (usize, usize)) {
        let [xs, ys, zs] = WINDOW.map(|[low, high]| low..=high);
        let cells = xs.flat_map(|x| {
            let zs = zs.clone();
            ys.clone()
                .flat_map(move |y| zs.clone().map(move |z| [x, y, z]))
        });
        for at in cells {
            let pos = Self::cell(spec, at);
            assert_eq!(instance.block_at(pos), build.block(at), "{key:?} at {at:?}");
            if let Some((block, turns)) = build.cells.get(&at)
                && !block.is_air()
                && !build.plants.contains_key(&at)
            {
                let shown = instance.cell_at(pos, false).unwrap().data >> 27 & 3;
                let turned = u32::from((turns + spec.facing) % 4);
                assert_eq!(shown, turned, "{key:?} at {at:?}");
            }
            let thing = instance
                .object_at(pos)
                .map(|object| (object.path.clone(), (object.rotation + spec.facing) % 4));
            assert_eq!(thing.as_ref(), build.things.get(&at), "{key:?} at {at:?}");
        }
    }

    /// Who is in a pocket is in one that stands.
    fn check_players(&self, thread: usize, instance: &Instance) {
        for owner in self
            .owners
            .iter()
            .filter(|owner| owner.world == Some(thread))
        {
            let player = instance.player_state(owner.session).unwrap();
            let space = instance.sim.space_at(player.position.to_array());
            let lot = owner.inside.map(|(of, slot)| {
                let account = self.owners[of].account;
                instance.pocket_of(account, slot as u8).unwrap().0
            });
            assert_eq!(space, lot.map_or(Space::World, Space::Pocket));
            assert_eq!(player.entered_from.is_some(), lot.is_some());
            let refused = instance.stays(player, instance.spawn());
            assert_eq!(refused, lot.is_none());
        }
        let pockets = instance.plots().filter(|plot| plot.pocket).count();
        assert_eq!(instance.sim.homes.len(), pockets);
    }
}

/// Plays `steps` steps of the row `seed`, how often each of [`TOLD`] came about; what happened is
/// told when a step fails.
fn play(seed: u64, steps: usize) -> [usize; TOLD.len()] {
    let mut row = Row::new(seed);
    let mut played: Vec<(Duration, Step)> = Vec::new();
    for at in 0..steps {
        let (pause, step) = (row.pause(), row.draw());
        played.push((pause, step.clone()));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            row.play(&step, pause);
            row.check();
        }));
        if let Err(panic) = result {
            let last = played.len().saturating_sub(24);
            let lines = played[last..].iter().map(|step| format!("  {step:?}\n"));
            let lines: String = lines.collect();
            eprintln!("POCKETS_SEED={seed} fails at step {at}, the last of these:\n{lines}");
            std::panic::resume_unwind(panic);
        }
    }
    row.told
}

/// Five builds of two owners each through a long row of all that can happen to them: none is ever
/// lost, mixed up or doubled.
#[test]
fn five_builds_through_a_long_row() {
    if let Some(seed) = std::env::var_os("POCKETS_SEED") {
        let seed = seed.to_str().and_then(|seed| seed.parse().ok());
        let told = play(seed.expect("POCKETS_SEED is a number"), 4000);
        return eprintln!("{:#?}", TOLD.iter().zip(told).collect::<Vec<_>>());
    }
    let fresh = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64;
    if let Some(rows) = std::env::var_os("POCKETS_ROWS") {
        let rows = rows.to_str().and_then(|rows| rows.parse().ok());
        let rows: u64 = rows.expect("POCKETS_ROWS is a number");
        let next = std::sync::atomic::AtomicU64::new(0);
        let more = || Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        return std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    while let Some(n) = more().filter(|n| *n < rows) {
                        play(fresh + n, 4000);
                    }
                });
            }
        });
    }
    eprintln!("a new row: POCKETS_SEED={fresh}");
    let seeds = [1, 2, 3, 4, 5, fresh];
    let told = std::thread::scope(|scope| {
        let rows = seeds.map(|seed| scope.spawn(move || play(seed, 3500)));
        rows.map(|row| {
            row.join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    });
    for (at, what) in TOLD.iter().enumerate() {
        let known = told[..seeds.len() - 1].iter().map(|row| row[at]);
        let times: usize = known.sum();
        eprintln!("{times:5} times {what}");
        assert!(times >= 5, "{what}: {times} times");
    }
}
