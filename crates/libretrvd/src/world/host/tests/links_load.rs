//! What linked cornerstone slots cost the world's thread and the players' lines: a full hub whose
//! 64 owners have all five slots linked, and somebody before each home. A measurement, printed as
//! a table beside the same hub with the setting off, so it runs only when asked for:
//!
//! ```text
//! cargo test --release -p libretrvd --lib links_load -- --ignored --nocapture
//! ```

use libretrv_codec::portals;
use libretrv_content::portals::{PANE, PANE_ITEM, Portals};
use libretrv_world::{BAND_BELOW, Block, LOT_DIMS, PlotSpec};
use serde_json::json;

use super::links::content;
use super::*;
use crate::world::content::CapturedPlot;

/// The hub's owners, as trvd takes them.
const OWNERS: u64 = 64;
const FLOOR: i32 = 41;
/// The think of a world's thread.
const TICK: Duration = libretrv_world::mobs::TICK;

/// The four doors of a home, width and height; slot `n + 1` holds the twin of the `n`th.
const DOORS: [[u32; 2]; 4] = [[2, 2], [2, 3], [3, 2], [3, 3]];

/// A build of `cells` blocks in every colour and `things` stations.
#[derive(Clone, Copy)]
struct Size {
    name: &'static str,
    cells: u32,
    things: u32,
}

const SIZES: [Size; 3] = [
    Size {
        name: "a hut",
        cells: 1_500,
        things: 20,
    },
    Size {
        name: "a large build",
        cells: 15_000,
        things: 200,
    },
    Size {
        name: "a full lot",
        cells: 51_200,
        things: 1_024,
    },
];

struct Load {
    /// The doors each player was told of last, by lot.
    doors: HashMap<(u64, [i32; 2]), Vec<portals::Door>>,
    /// The lot of the pocket each is in.
    inside: HashMap<u64, [i32; 2]>,
    f: Fixture,
    out: HashMap<u64, OutboxReader>,
    now: Instant,
}

/// What some thinks took and sent.
#[derive(Default)]
struct Spent {
    thinks: Vec<Duration>,
    /// Bytes on the world and the map-data connections, all players'.
    bytes: [usize; 2],
    /// Of the first, those of the messages of linked slots.
    portals: usize,
    columns: usize,
    /// Of the columns, those made anew.
    made: u64,
    /// How many thinks went by from a door told as open to its pocket shown: for who stands within
    /// 8 blocks of it, and for the others.
    waits: [Vec<u32>; 2],
}

impl Load {
    fn new(size: Size, linked: bool) -> Self {
        let mut content = Arc::unwrap_or_clone(content());
        content.linked_slots = linked;
        let pane = Block::Palette(content.blocks.pane().unwrap());
        let plots: Vec<CapturedPlot> = (0..OWNERS as i32)
            .map(|n| CapturedPlot {
                spec: PlotSpec {
                    origin: [112 + 32 * (n % 8), 112 + 32 * (n / 8)],
                    floor: FLOOR,
                    facing: 0,
                },
                sign: None,
                claimed: false,
            })
            .collect();
        let (entry, _) = synthetic().with_plots(&plots);
        let model = columns::HubModel::from_entry(&columns::tests::sample_entry()).unwrap();
        let block_entities = model.block_entities();
        let terrain = model.terrain(&content.blocks).unwrap();
        let map = Some(MapStream {
            terrain,
            block_entities,
            settings: Some(MapStreamSettings::default()),
            objects: Vec::new(),
        });
        let builds: Vec<_> = (0..5)
            .map(|slot| build(size, slot, pane, &content))
            .collect();
        let content = Arc::new(content);
        let mut f = Fixture::start_with_content(map, Arc::new(entry), None, FIRST_ID, content);
        let knows = vec![Portals::builtin().name()];
        f.known = (1..=OWNERS).map(|owner| (owner, knows.clone())).collect();
        let mut load = Self {
            doors: HashMap::new(),
            inside: HashMap::new(),
            f,
            out: HashMap::new(),
            now: Instant::now(),
        };
        for n in 1..=OWNERS {
            let owner = load.f.account(&format!("Owner{n}"));
            for (slot, (blob, things)) in (0..).zip(&builds) {
                let mut saved = load.f.store.cornerstones();
                saved.save(owner, slot, None, blob, Some(things)).unwrap();
            }
            let (out, _) = load.f.join(n, owner, 1_000 + n);
            load.out.insert(n, out);
            load.f.moved(n, Load::at_home(n));
            let panes = [libretrv_world::ItemStack::new(PANE_ITEM, 2_000)];
            let (host, store) = (&mut load.f.host, &mut load.f.store);
            let granted = host.grant_items(
                store,
                Actor::server(),
                "inventory.grant",
                owner,
                &panes,
                "test",
            );
            granted.unwrap();
        }
        let hub = load.f.host.registry().instance(load.f.hub).unwrap();
        let ids: HashMap<[i32; 2], EntityId> = (hub.plots())
            .map(|plot| (plot.spec.origin, plot.id))
            .collect();
        for n in 1..=OWNERS {
            let (host, id) = (&mut load.f.host, ids[&Self::lot(n)]);
            let claimed = host.claim_plot(&mut load.f.store, SessionId(n), id);
            claimed.unwrap();
        }
        load.now = Instant::now();
        load
    }

    fn lot(n: u64) -> [i32; 2] {
        let n = n as i32 - 1;
        [112 + 32 * (n % 8), 112 + 32 * (n / 8)]
    }

    /// In the home of owner `n`, all four doors in reach.
    fn at_home(n: u64) -> [f32; 3] {
        let [x, z] = Self::lot(n);
        [x as f32 + 2.5, FLOOR as f32, z as f32 + 6.5]
    }

    /// Thinks `count` times, `act` before each, everybody's lines read dry after it.
    fn thinks(&mut self, count: u32, mut act: impl FnMut(&mut Self, u32)) -> Spent {
        let mut spent = Spent::default();
        let before = self.made();
        // Since when each knows of an open door to a lot it isn't shown.
        let mut open: HashMap<(u64, [i32; 2]), (u32, bool)> = HashMap::new();
        for n in 0..count {
            self.now += TICK;
            let began = Instant::now();
            act(self, n);
            self.f.host.think(&mut self.f.store, self.now);
            spent.thinks.push(began.elapsed());
            for (&who, reader) in &mut self.out {
                for message in drain(reader) {
                    if let Some(told) = portals::Doors::from_raw(&message) {
                        let near = told.lot == Self::lot(who);
                        self.doors.insert((who, told.lot), told.doors.clone());
                        for door in told.doors {
                            if let portals::State::Open { lot, .. } = door.state {
                                let since = open.entry((who, lot)).or_insert((n, near));
                                since.1 |= near;
                            }
                        }
                    } else if let Some(looks) = portals::Looks::from_raw(&message) {
                        for lot in looks.lots {
                            if let Some((since, near)) = open.remove(&(who, lot)) {
                                spent.waits[usize::from(!near)].push(n - since);
                            }
                        }
                    }
                    let bytes = message.encode().unwrap().len();
                    spent.bytes[0] += bytes;
                    if message.type_id >> 16 == 0x5256 {
                        spent.portals += bytes;
                    }
                }
            }
            for reader in self.f.maps.values_mut() {
                for message in drain_frames(reader).into_iter().flatten() {
                    spent.columns += usize::from(message.type_id == wire::WorldMapData::TYPE_ID);
                    spent.bytes[1] += message.encode().unwrap().len();
                }
            }
        }
        spent.made = self.made() - before;
        spent
    }

    fn made(&self) -> u64 {
        let hub = self.f.host.registry().instance(self.f.hub).unwrap();
        hub.column_terrain().unwrap().memo_counts().made
    }

    fn pockets(&self) -> usize {
        let hub = self.f.host.registry().instance(self.f.hub).unwrap();
        hub.plots().filter(|plot| plot.pocket).count()
    }

    /// Owner `n` lays the lowest pane of its home's door `door`, or breaks it.
    fn flip(&mut self, n: u64, door: usize, lay: bool) {
        let [x, z] = Self::lot(n);
        let pos = [x + 6, FLOOR, z + 2 + 3 * door as i32];
        let request = if lay {
            BuildRequest::Place {
                pos,
                item: bytes::Bytes::from_static(PANE_ITEM.as_bytes()),
                to: None,
                tool: 0,
            }
        } else {
            BuildRequest::Destroy { pos }
        };
        let (host, store) = (&mut self.f.host, &mut self.f.store);
        host.build(store, SessionId(n), request, self.now);
    }

    /// Owner `n` goes through its home's door `door`, or back out of the pocket it is in.
    fn step(&mut self, n: u64, door: usize) {
        let (lot, nth) = match self.inside.remove(&n) {
            Some(lot) => (lot, 0),
            None => (Self::lot(n), door),
        };
        let door = &self.doors[&(n, lot)][nth];
        let portals::State::Open { leads, lot: to, .. } = door.state else {
            panic!("{door:?}");
        };
        let [x, y, z] = door.opening.corner.map(|v| v as f32);
        let cross = portals::Cross {
            door: door.id,
            place: leads.place([x + 0.5, y, z + 0.6]),
            velocity: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
        };
        if to != Self::lot(n) {
            self.inside.insert(n, to);
        }
        let place = cross.place;
        let session = SessionId(n);
        self.f.host.cross(session, cross, self.now, false);
        let at = self.f.host.registry().place_of(session).unwrap();
        assert_eq!(at.to_array(), place, "{n} went through");
    }

    fn pane_lies(&self, n: u64) -> bool {
        let [x, z] = Self::lot(n);
        let hub = self.f.host.registry().instance(self.f.hub).unwrap();
        let block = hub.block_at(libretrv_world::BlockPos::new(x + 6, FLOOR, z + 2));
        self.f.host.registry().content().blocks.is_pane(block)
    }
}

/// `slot` of an owner, a home's with its four doors, another's with the twin of one, as a save
/// holds its blocks and its things.
fn build(
    size: Size,
    slot: usize,
    pane: Block,
    content: &libretrv_world::WorldContent,
) -> (Vec<u8>, serde_json::Value) {
    let index = |[x, y, z]: [u32; 3]| x + 16 * z + 256 * y;
    let floor = BAND_BELOW as u32;
    // From the floor up, the fullest from the lot's lowest layer.
    let all = LOT_DIMS.iter().product::<u32>();
    let first = (256 * floor).min(all - size.cells);
    let ids: Vec<Block> = (tables::PLACEHOLDER_BLOCKS.iter())
        .map(|path| Block::Palette(content.blocks.ids_of_path(path)[0]))
        .collect();
    // A colour that repeats nowhere near.
    let mix = |n: u32| (n.wrapping_mul(2_654_435_761) >> 16) as usize;
    let mut voxels: BTreeMap<u32, Block> = (0..size.cells)
        .map(|n| (first + n, ids[mix(n) % ids.len()]))
        .collect();
    let mut things = Vec::new();
    let mut keep = std::collections::BTreeSet::new();
    let doors = DOORS.iter().enumerate();
    for (at, &[wide, high]) in doors.filter(|&(at, _)| slot == 0 || slot == at + 1) {
        let z = if slot == 0 { 2 + 3 * at as u32 } else { 8 };
        let cell = |x, y, z| index([6 + x, floor + y, z]);
        for (x, y) in (0..wide).flat_map(|x| (0..high).map(move |y| (x, y))) {
            for beside in [z - 1, z + 1] {
                voxels.remove(&cell(x, y, beside));
                keep.insert(cell(x, y, beside));
            }
            voxels.insert(cell(x, y, z), pane);
            if slot == 0 && (x, y) == (0, 0) {
                voxels.remove(&cell(0, 0, z));
            }
            keep.insert(cell(x, y, z));
        }
    }
    let (item, spawn) = tables::PLACEHOLDER_OBJECTS[0];
    for n in (0..size.things)
        .map(|n| first + 7 * n + 5)
        .filter(|n| !keep.contains(n))
    {
        voxels.remove(&n);
        let cell = [n % 16, n / 256, n / 16 % 16];
        things.push(json!({"path": spawn, "cell": cell, "turn": n % 4, "item": item}));
    }
    // Every pane faces along the lot's z.
    let own = u32::try_from(PANE.flags << 24 | PANE.value).unwrap();
    let panes = voxels.iter().filter(|(_, block)| **block == pane);
    let words = panes.map(|(&index, _)| (index, own)).collect();
    let blob = libretrv_world::voxels::encode_lot(LOT_DIMS, &voxels, &words, &content.blocks);
    (blob.unwrap(), serde_json::Value::Array(things))
}

fn row(what: &str, spent: &mut Spent) {
    spent.thinks.sort_unstable();
    let ms = |at: usize| spent.thinks[at].as_secs_f64() * 1e3;
    let count = spent.thinks.len();
    let second = |bytes: usize| {
        let seconds = count as f64 * TICK.as_secs_f64();
        bytes as f64 / 1024.0 / seconds / OWNERS as f64
    };
    let waited = spent.waits.each_mut().map(|waits| {
        waits.sort_unstable();
        let ms = |waits: u32| waits * TICK.as_millis() as u32;
        waits.last().map_or("-".to_owned(), |most| {
            format!("{}, {}", ms(waits[waits.len() / 2]), ms(*most))
        })
    });
    println!(
        "| {what} | {:.2} | {:.2} | {:.2} | {:.1} | {:.2} | {:.1} | {} | {} | {} | {} |",
        ms(count / 2),
        ms(count * 99 / 100),
        ms(count - 1),
        second(spent.bytes[0]),
        second(spent.portals),
        second(spent.bytes[1]),
        spent.columns,
        spent.made,
        waited[0],
        waited[1],
    );
}

#[test]
#[ignore = "a measurement, run by hand in a release build"]
fn numbers_of_linked_slots() {
    let second = 25;
    for size in SIZES {
        println!(
            "\n{}: {} cells, {} things\n",
            size.name, size.cells, size.things
        );
        println!(
            "| | median ms | 99 % | most | KiB/s a player, world | of it portals | map | columns | made | near waits ms | far |"
        );
        println!("|---|---|---|---|---|---|---|---|---|---|---|");
        for linked in [false, true] {
            let on = if linked { "on" } else { "off" };
            let mut load = Load::new(size, linked);
            let row = |what: &str, mut spent: Spent| row(&format!("{on}: {what}"), &mut spent);
            // Everybody has the columns about it first, and the homes have risen. Each home's doors
            // lack a pane.
            load.thinks(30 * second, |_, _| {});
            while load.thinks(second, |_, _| {}).columns > 0 {}
            assert_eq!(load.pockets(), 0);
            // All owners finish their four doors at once.
            let finish = |load: &mut Load, n: u32| {
                for owner in (1..=OWNERS).filter(|_| n == 0) {
                    (0..DOORS.len()).for_each(|door| load.flip(owner, door, true));
                }
            };
            row(
                "every door finished at once",
                load.thinks(30 * second, finish),
            );
            assert!((1..=OWNERS).all(|n| load.pane_lies(n)));
            println!("| ({} pockets stand) | | | | | | | | |", load.pockets());
            row("standing there", load.thinks(20 * second, |_, _| {}));
            if linked {
                // Everybody in and out of its four doors, a step each fifth of a second.
                let steps = |load: &mut Load, n: u32| {
                    let turn = |owner: &u64| (owner + u64::from(n)).is_multiple_of(5);
                    for owner in (1..=OWNERS).filter(turn) {
                        load.step(owner, (n / 10) as usize % DOORS.len());
                    }
                };
                row(
                    "everybody steps to and fro",
                    load.thinks(20 * second, steps),
                );
                assert!(load.inside.len() < OWNERS as usize);
                for owner in 1..=OWNERS {
                    if load.inside.contains_key(&owner) {
                        load.step(owner, 0);
                    }
                }
                load.thinks(second, |_, _| {});
            }
            let walk = |load: &mut Load, n: u32| {
                // To and fro along the homes, a step a think, five thinks a move.
                for owner in (1..=OWNERS).filter(|owner| (owner + u64::from(n)) % 5 == 0) {
                    let mut at = Load::at_home(owner);
                    let along = f64::from(n) * TICK.as_secs_f64() * 8.0 + owner as f64;
                    at[2] += (along % 160.0 - 80.0).abs() as f32 - 40.0;
                    load.f.moved(owner, at);
                }
            };
            row("everybody walks to and fro", load.thinks(40 * second, walk));
            for n in 1..=OWNERS {
                load.f.moved(n, Load::at_home(n));
            }
            load.thinks(10 * second, |_, _| {});
            // Twenty a second: every other think, one lays and one breaks.
            assert!(load.pane_lies(1));
            let one = |load: &mut Load, n: u32| {
                if n % 5 != 4 {
                    load.flip(1, 0, n % 5 % 2 == 1);
                }
            };
            row(
                "one owner's pane, 20 a second",
                load.thinks(20 * second, one),
            );
            assert!(load.pane_lies(1));
            let all = |load: &mut Load, n: u32| {
                if n % 5 != 4 {
                    for owner in 1..=OWNERS {
                        load.flip(owner, 0, n % 5 % 2 == 1);
                    }
                }
            };
            row(
                "every owner's pane, 20 a second",
                load.thinks(20 * second, all),
            );
        }
    }
}
