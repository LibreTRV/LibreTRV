use std::sync::Arc;
use std::time::Duration;

use libretrv_content::portals::{PANE, PANE_ITEM};
use libretrv_content::tables::{PlaceableItem, PlaceableItems, PlacementMaterial};
use libretrv_doors::{Front, Place};
use libretrv_store::{Aabb, Actor};

use super::*;
use crate::block::{Block, BlockCatalog, BlockId};
use crate::class::ClassCatalog;
use crate::cornerstone::PlotSpec;
use crate::doors::{Door, DoorState};
use crate::geom::BlockPos;
use crate::guard::EditCause;
use crate::pockets::Space;
use crate::test_rig::{account, class, flat_hub, palette, registry};
use crate::{PlayerSeed, RejectReason, WorldContent};

const ALICE: SessionId = SessionId(1);
const BOB: SessionId = SessionId(2);
/// Bob's own cornerstone, out of sight of Alice's.
const FAR: [i32; 2] = [1024, 1024];
const HOME: [i32; 2] = [512, 512];
/// Plots for more owners than a call looks at.
const CROWD: i32 = 36;
/// The lot's floor in its own frame.
const FLOOR: i32 = crate::BAND_BELOW;

/// Content with portal panes, linked slots in use.
pub(crate) fn content() -> Arc<WorldContent> {
    let pane = PlaceableItem {
        path: PANE_ITEM.into(),
        material: PANE,
        places: None,
        record: Vec::new(),
    };
    let blocks = BlockCatalog::from_palette(&palette()).unwrap();
    let blocks = blocks.with_items(&PlaceableItems { items: vec![pane] });
    let classes = ClassCatalog::from_classes(&[class("knight")]).unwrap();
    let mut content = WorldContent::new(blocks.unwrap(), classes);
    content.linked_slots = true;
    Arc::new(content)
}

/// A hub with Alice before her cornerstone and Bob beside, both of clients that know portals.
struct Rig {
    store: Store,
    registry: Registry,
    world: WorldId,
    alice: AccountId,
    bob: AccountId,
    /// Who lays the panes in the builds of `alice`.
    builder: SessionId,
    now: Instant,
}

/// A door of 2 by 3 for one goes along the lot's z, its lowest corner at `at`.
fn door([x, y, z]: [i32; 3]) -> Vec<[i32; 3]> {
    let cells = (0..2).flat_map(|along| (0..3).map(move |up| (along, up)));
    cells.map(|(along, up)| [x + along, y + up, z]).collect()
}

/// The same shape as one sees it from its fixed side, for one goes along the lot's x.
fn side_door([x, y, z]: [i32; 3]) -> Vec<[i32; 3]> {
    door([z, y, x])
        .into_iter()
        .map(|[z, y, x]| [x, y, z])
        .collect()
}

/// An L, which is no mirror image of itself.
fn boot([x, y, z]: [i32; 3]) -> Vec<[i32; 3]> {
    vec![[x, y, z], [x + 1, y, z], [x, y + 1, z]]
}

impl Rig {
    fn new() -> Self {
        Self::facing(0)
    }

    fn facing(facing: u8) -> Self {
        Self::of(content(), facing)
    }

    fn of(content: Arc<WorldContent>, facing: u8) -> Self {
        let mut store = Store::open_in_memory().unwrap();
        let mut flat = flat_hub(&content.blocks);
        flat.hub.config.bounds = Aabb::from_corners([-4096, 0, -4096], [4095, 255, 4095]);
        let plot = |origin, facing| PlotSpec {
            origin,
            floor: crate::provisional::FLAT_SURFACE_Y + 1,
            facing,
        };
        // Each beside the first faces a quarter further.
        let row = (0..4).map(|n| plot([HOME[0] + 32 * n, HOME[1]], (facing + n as u8) % 4));
        let crowd = (0..CROWD).map(|n| plot([-1024 + 32 * (n % 8), 32 * (n / 8)], facing));
        flat.hub.config.plots = row.chain([plot(FAR, facing)]).chain(crowd).collect();
        let mut registry = registry(content, flat);
        let world = registry.ensure_hub(&mut store).unwrap();
        let [alice, bob] = [1, 2].map(|session| account(&mut store, session));
        let mut rig = Self {
            store,
            registry,
            world,
            alice,
            bob,
            builder: ALICE,
            now: Instant::now(),
        };
        rig.join(ALICE, alice, true);
        rig.join(BOB, bob, true);
        rig.claim(ALICE, HOME);
        rig
    }

    fn join(&mut self, session: SessionId, account: AccountId, portals: bool) -> Vec<Outgoing> {
        let seed = PlayerSeed::new(account).with_portals(portals);
        let joined = self
            .registry
            .join(&mut self.store, self.world, session, seed);
        let mut events = joined.unwrap();
        events.extend(self.registry.show_objects(session).unwrap());
        self.go(session, self.before_home());
        events
    }

    /// A place in the world eight blocks from Alice's lot.
    fn before_home(&self) -> Position {
        let floor = (crate::provisional::FLAT_SURFACE_Y + 1) as f32;
        Position::new(HOME[0] as f32 - 8.0, floor, HOME[1] as f32 + 8.0)
    }

    fn go(&mut self, session: SessionId, to: Position) {
        let still = (Rotation::default(), [0.0; 3]);
        (self.registry.move_player(session, to, still.0, still.1)).unwrap();
    }

    fn claim(&mut self, session: SessionId, origin: [i32; 2]) -> Vec<Outgoing> {
        let plots = self.instance().plots();
        let plot = plots
            .filter(|plot| plot.spec.origin == origin)
            .last()
            .unwrap()
            .id;
        let claimed = (self.registry).claim_plot(&mut self.store, session, plot, self.now);
        let mut events = claimed.unwrap().events;
        self.now += Duration::from_secs(30);
        events.extend(self.registry.tick(self.now));
        events
    }

    fn instance(&self) -> &crate::Instance {
        self.registry.instance(self.world).unwrap()
    }

    /// `ms` pass, and what is linked is brought up to date.
    fn wait(&mut self, ms: u64) -> Vec<Outgoing> {
        self.now += Duration::from_millis(ms);
        self.registry.tend_links(&mut self.store, self.now)
    }

    /// Time enough for all that is due to stand.
    fn settle(&mut self) -> Vec<Outgoing> {
        (0..12).flat_map(|_| self.wait(100)).collect()
    }

    /// Alice's slot `slot` holds `cells` of panes more, or less, each facing as the row they make;
    /// one that stands nowhere is stood for that.
    fn turn(&mut self, slot: u8, cells: &[[i32; 3]], lays: bool) {
        let along_z = cells.iter().any(|cell| cell[2] != cells[0][2]);
        self.turn_to(slot, cells, lays.then_some(u8::from(along_z)));
    }

    /// [`Rig::turn`], the panes laid turned by `turn` quarters in the lot's frame.
    fn turn_to(&mut self, slot: u8, cells: &[[i32; 3]], turn: Option<u8>) {
        let stands = self.instance().slots_standing(self.alice).contains(&slot);
        if !stands {
            let account = self.alice;
            (self.registry)
                .stand_pocket(&mut self.store, account, slot, self.now)
                .unwrap();
        }
        let blocks = &self.instance().content().blocks;
        let pane = Block::Palette(blocks.pane().unwrap());
        let own = crate::columns::block_cell(blocks, pane).unwrap().data;
        let facing = self
            .instance()
            .plots
            .of(self.alice, slot)
            .unwrap()
            .spec
            .facing;
        // As the world shows it.
        let word = turn.map(|turn| own | u32::from((turn + facing) % 4) << 27);
        let block = if turn.is_some() { pane } else { Block::Air };
        for &cell in cells {
            let pos = self.cell(slot, cell);
            let instance = self.registry.instance_mut(self.world).unwrap();
            let edited = instance.edit_worded(self.builder, pos, block, word, EditCause::Place);
            edited.unwrap();
        }
        if !stands {
            (self.registry)
                .close_pocket(&mut self.store, self.alice, slot)
                .unwrap();
        }
    }

    fn lay(&mut self, slot: u8, cells: &[[i32; 3]]) {
        self.turn(slot, cells, true);
    }

    /// The cell of the frame of Alice's build of `slot`, in the world.
    fn cell(&self, slot: u8, cell: [i32; 3]) -> BlockPos {
        let plot = self.instance().plots.of(self.alice, slot).unwrap();
        plot.spec.world_of(cell.map(|v| v as u32)).unwrap()
    }

    fn doors(&self, slot: u8) -> Vec<Door> {
        let lot = self
            .instance()
            .plots
            .of(self.alice, slot)
            .unwrap()
            .spec
            .origin;
        self.instance().doors_on(lot).to_vec()
    }

    fn states(&self, slot: u8) -> Vec<DoorState> {
        self.doors(slot).iter().map(|door| door.state).collect()
    }

    /// The slots in pockets.
    fn pockets(&self) -> Vec<u8> {
        let (standing, home) = self.registry.standing_slots(self.alice);
        standing
            .into_iter()
            .filter(|slot| Some(*slot) != home)
            .collect()
    }

    fn space(&self, session: SessionId) -> Space {
        let at = self.registry.place_of(session).unwrap();
        self.instance().sim.space_at(at.to_array())
    }

    /// The open door of the build of `slot` that is its `nth`, and a place for the feet of somebody
    /// who went through its lowest cell, a little beyond.
    fn through(&self, slot: u8, nth: usize) -> (u32, Position) {
        let door = &self.doors(slot)[nth];
        let DoorState::Open { leads, .. } = door.state else {
            panic!("{door:?}")
        };
        let (across, _) = door.opening.axis().across();
        let mut at = door.opening.corner.map(|v| v as f32 + 0.5);
        at[1] = door.opening.corner[1] as f32;
        at[across] += 0.1;
        let [x, y, z] = leads.place(at);
        (door.id, Position::new(x, y, z))
    }

    fn cross(
        &mut self,
        session: SessionId,
        (door, to): (u32, Position),
    ) -> Result<Vec<Outgoing>, CrossRefusal> {
        let how = (to, Rotation::default(), [0.0, 0.0, 4.0]);
        self.registry.cross(session, door, how, self.now)
    }
}

fn is_open(state: DoorState) -> bool {
    matches!(state, DoorState::Open { .. })
}

/// What a row holds is what was read; a list of another form, or one no build can have, counts as
/// none.
#[test]
fn a_list_reads_as_it_was_written() {
    let panes = [
        (door([0, 0, 0]), 0),
        (side_door([15, 197, 13]), 3),
        (boot([4, 60, 9]), 2),
    ];
    let panes = (panes.into_iter()).flat_map(|(cells, turn)| {
        cells
            .into_iter()
            .map(move |cell| (cell, Front::of_turn(turn)))
    });
    let some = panes.collect::<libretrv_doors::shapes::Panes>().shapes();
    assert_eq!(some.len(), 3);
    let list = written(&some);
    assert_eq!(read(&list), Some(some));
    assert_eq!(read(&written(&[])), Some(Vec::new()));
    let with = |key: &str, value: Value| {
        let mut list = list.clone();
        *list.pointer_mut(key).unwrap() = value;
        read(&list)
    };
    use serde_json::json;
    assert_eq!(with("/v", json!(2)), None, "of before panes had a front");
    assert_eq!(with("/shapes/0/front", json!(4)), None);
    assert_eq!(with("/shapes/0/at/0", json!(15)), None, "out of the lot");
    assert_eq!(with("/shapes/0/at/1", json!(-1)), None);
    assert_eq!(with("/shapes/0/rows", json!(vec![3; 17])), None);
    assert_eq!(read(&json!({"v": 3, "shapes": 7})), None);
}

/// Each row of the plan's table: one waits, two lead, three lead nowhere, whichever slots they are
/// in and whether those stand; and each says where the others are.
#[test]
fn exactly_two_of_a_shape_are_linked() {
    let mut rig = Rig::new();
    let (one, other) = ([4, FLOOR, 4], [9, FLOOR + 3, 12]);
    rig.lay(0, &door(one));
    rig.wait(40);
    assert_eq!(rig.states(0), [DoorState::Waits]);
    assert_eq!(rig.doors(0)[0].alike, [0]);

    // Its twin in a slot that stands nowhere: that one comes, and leads back.
    rig.lay(1, &door(other));
    rig.settle();
    assert_eq!(rig.pockets(), [1]);
    assert!(is_open(rig.states(0)[0]) && is_open(rig.states(1)[0]));
    assert_eq!(rig.doors(1)[0].alike, [0, 1]);

    // A third, in a slot that stands nowhere: none of them leads anywhere.
    rig.lay(3, &door(one));
    rig.wait(40);
    for slot in [0, 1] {
        assert_eq!(rig.states(slot), [DoorState::Many]);
        assert_eq!(rig.doors(slot)[0].alike, [0, 1, 3]);
    }
    // It goes again, and the pair is one again.
    rig.turn(3, &door(one)[..2], false);
    rig.wait(40);
    assert!(is_open(rig.states(0)[0]));
    // What changes so soon after that in a build that stands waits a moment.
    rig.turn(0, &door(one)[..1], false);
    rig.wait(40);
    assert!(is_open(rig.states(0)[0]));
    rig.wait(160);
    assert_eq!(rig.states(0), [DoorState::Waits]);
    rig.lay(0, &door(one)[..1]);
    rig.wait(200);
    assert!(is_open(rig.states(0)[0]));

    // Two in one slot lead to each other, in the home and in a pocket.
    rig.lay(0, &boot([2, FLOOR, 1]));
    rig.lay(0, &boot([10, FLOOR, 1]));
    rig.wait(200);
    let loops: Vec<DoorState> = rig.states(0);
    let to = |state: &DoorState| match state {
        DoorState::Open { to, .. } => *to,
        other => panic!("{other:?}"),
    };
    let mut leads: Vec<u8> = loops.iter().map(to).collect();
    leads.sort_unstable();
    assert_eq!(leads, [0, 0, 1]);
}

/// A shape in a build that no door leads to from the home waits for that, unless its other end
/// stands as well.
#[test]
fn what_nothing_leads_to_says_so() {
    let mut rig = Rig::new();
    rig.lay(2, &door([4, FLOOR, 4]));
    rig.lay(3, &door([4, FLOOR, 4]));
    let account = rig.alice;
    (rig.registry)
        .stand_pocket(&mut rig.store, account, 2, rig.now)
        .unwrap();
    rig.settle();
    assert_eq!(rig.states(2), [DoorState::Apart { to: 3 }]);
    assert_eq!(rig.pockets(), [2]);
    // A door from the home to the one leads on to the other.
    rig.lay(0, &boot([4, FLOOR, 4]));
    rig.lay(2, &boot([9, FLOOR, 9]));
    rig.settle();
    assert!(
        rig.states(0)
            .iter()
            .chain(&rig.states(2))
            .all(|&state| is_open(state) || state == DoorState::Coming { to: 3 })
    );
    // Whoever is in it is before the next door.
    let through = rig.through(0, 0);
    rig.cross(ALICE, through).unwrap();
    rig.settle();
    assert_eq!(rig.pockets(), [2, 3]);
    assert!(rig.states(2).iter().all(|&state| is_open(state)));
}

/// On lots of every facing and for doors along either axis: the cell of a shape leads to the same
/// cell of the other, and who goes in at the fixed side comes out going away from the other's.
#[test]
fn a_pair_leads_straight_on_whichever_way_the_lot_faces() {
    for facing in 0..4 {
        let mut rig = Rig::facing(facing);
        let (one, other) = ([3, FLOOR, 5], [11, FLOOR + 20, 2]);
        // An L seen from the fixed side; along z its long side has the larger z.
        let turned = |[x, y, z]: [i32; 3]| vec![[x, y, z + 1], [x, y, z], [x, y + 1, z + 1]];
        rig.lay(0, &boot(one));
        rig.lay(1, &turned(other));
        rig.settle();
        let DoorState::Open { leads, .. } = rig.states(0)[0] else {
            panic!("{facing}: {:?}", rig.states(0));
        };
        for (near, far) in boot(one).into_iter().zip(turned(other)) {
            let (near, far) = (rig.cell(0, near), rig.cell(1, far));
            assert_eq!(leads.cell(near.to_array()), far.to_array(), "{facing}");
        }
        // Along +z of the one frame is along +x of the other's.
        let way = |slot, to: [i32; 3]| -> Place {
            let [a, b] = [[8, FLOOR, 8], [8 + to[0], FLOOR, 8 + to[2]]].map(|c| rig.cell(slot, c));
            let [ax, _, az] = a.to_array();
            let [bx, _, bz] = b.to_array();
            [(bx - ax) as f32, 0.0, (bz - az) as f32]
        };
        assert_eq!(leads.way(way(0, [0, 0, 1])), way(1, [1, 0, 0]), "{facing}");
        assert_eq!(leads.turns(), 1, "{facing}");
    }
}

/// Which way a pane faces is part of it: only those that face alike, side by side, make a shape. It
/// stays with the build through saves and on lots that face otherwise, and a pane broken and laid
/// again the other way is another.
#[test]
fn a_pane_faces_as_it_was_laid() {
    for facing in 0..4 {
        let mut rig = Rig::facing(facing);
        let (one, other) = ([3, FLOOR, 5], [11, FLOOR + 20, 2]);
        // There and back is the same way, and a turn across makes a row of sheets edge to edge.
        rig.turn_to(0, &door(one)[..3], Some(0));
        rig.turn_to(0, &door(one)[3..], Some(2));
        rig.turn_to(1, &side_door(other), Some(3));
        rig.settle();
        let open = |rig: &Rig| is_open(rig.states(0)[0]) && is_open(rig.states(1)[0]);
        assert!(open(&rig), "{facing}: {:?}", rig.states(0));
        let shapes = |rig: &Rig| rig.registry.linked[&rig.alice].links.of(0).to_vec();
        let laid = shapes(&rig);

        // On every other plot, each a quarter further, saved and read in between.
        for n in [1, 2, 3, 0] {
            rig.claim(ALICE, [HOME[0] + 32 * n, HOME[1]]);
            rig.now += Duration::from_secs(30);
            rig.registry.tick(rig.now);
            rig.go(
                ALICE,
                Position::new(HOME[0] as f32 + 32.0 * n as f32 - 4.0, 32.0, 520.0),
            );
            rig.registry.forget_shapes(rig.alice);
            rig.settle();
            assert!(open(&rig), "{facing} on {n}: {:?}", rig.states(0));
            assert_eq!(shapes(&rig), laid, "{facing} on {n}");
        }

        let cells = door(one);
        let cell = &cells[..1];
        rig.turn_to(0, cell, None);
        rig.turn_to(0, cell, Some(1));
        rig.wait(200);
        let [left] = &rig.doors(0)[..] else {
            panic!("{:?}", rig.doors(0));
        };
        assert_eq!(
            (left.opening.cells().count(), left.state),
            (5, DoorState::Waits)
        );
        rig.turn_to(0, cell, None);
        rig.turn_to(0, cell, Some(2));
        rig.wait(200);
        assert!(open(&rig), "{facing}");
        for &cell in &cells {
            rig.turn_to(0, &[cell], None);
            rig.turn_to(0, &[cell], Some(1));
        }
        rig.wait(200);
        assert!(rig.states(0).is_empty(), "{facing}");
    }
}

/// An uneven shape is known as it looks from its front, on lots of every facing: two that look the
/// same from there are a pair, and one goes in at the front of the one and out at the back of the
/// other. Turned round it is its mirror image, and laid as that image from the other side it leads
/// back the way one came.
#[test]
fn an_uneven_shape_is_known_from_its_front() {
    // As `boot`, but seen from behind.
    let mirrored = |[x, y, z]: [i32; 3]| vec![[x, y, z], [x + 1, y, z], [x + 1, y + 1, z]];
    for facing in 0..4 {
        let mut rig = Rig::facing(facing);
        let (one, other) = ([3, FLOOR, 5], [9, FLOOR, 8]);
        rig.lay(0, &boot(one));
        rig.lay(1, &boot(other));
        rig.settle();
        assert!(is_open(rig.states(0)[0]));

        // One key turns the whole of it.
        let held = |rig: &Rig| {
            rig.instance()
                .plots
                .of(rig.alice, 0)
                .unwrap()
                .cornerstone
                .as_deref()
                .unwrap()
                .pane_count()
        };
        let cell = rig.cell(0, boot(one)[1]);
        assert!(rig.registry.turn_shape(BOB, cell).is_err(), "hers");
        let turned = rig.registry.turn_shape(ALICE, cell).unwrap();
        assert_eq!((turned.change, held(&rig)), (None, 3));
        let mut told: Vec<BlockPos> = Vec::new();
        for out in turned.events.iter().filter(|out| out.to == BOB) {
            if let WorldEvent::BlocksChanged(changes) = &out.event {
                told.extend(changes.iter().map(|change| change.pos));
            }
        }
        told.sort_unstable();
        let mut all: Vec<BlockPos> = boot(one).iter().map(|at| rig.cell(0, *at)).collect();
        all.sort_unstable();
        assert_eq!(told, all);
        rig.wait(200);
        assert_eq!(
            rig.states(0),
            [DoorState::Waits],
            "{facing}: its mirror image"
        );
        let ground = rig.cell(0, [8, FLOOR - 1, 8]);
        let before = rig.instance().block_at(ground);
        assert!(rig.registry.turn_shape(ALICE, ground).is_err(), "no pane");
        assert_eq!(rig.instance().block_at(ground), before);

        // The image laid from the other side looks from its front as the other does.
        rig.turn(0, &boot(one), false);
        rig.turn_to(0, &mirrored(one), Some(2));
        rig.wait(200);
        let DoorState::Open { leads, .. } = rig.states(0)[0] else {
            panic!("{facing}: {:?}", rig.states(0));
        };
        assert_eq!(leads.turns(), 2, "{facing}");
        // In at either side, out at the opposite one; beside it nobody gets through.
        let step = |rig: &Rig, slot, at: [i32; 3], by: i32| {
            // The middles of two cells of the lot, from which the way across the pane follows.
            let [a, b] = [at, [at[0], at[1], at[2] + by]].map(|at| rig.cell(slot, at));
            let mid = |a: i32, b: i32| (a as f32).mul_add(0.8, b as f32 * 0.2) + 0.5;
            Position::new(mid(a.x, b.x), a.y as f32, mid(a.z, b.z))
        };
        let door = rig.doors(0)[0].id;
        for by in [1, -1] {
            // Its front is to -z here and to +z there: behind it here is behind it there.
            let out = step(&rig, 1, other, by);
            let beside = step(&rig, 1, [other[0] - 3, other[1], other[2]], by);
            assert_eq!(rig.cross(ALICE, (door, beside)), Err(CrossRefusal::Beside));
            rig.cross(ALICE, (door, out)).unwrap();
            let back = rig.doors(1)[0].id;
            let home = step(&rig, 0, [one[0] + 1, one[1], one[2]], by);
            rig.cross(ALICE, (back, home)).unwrap();
        }
    }
}

/// The oldest saves say of no block how it was turned, and none how its lot faced: their panes face as
/// the world shows them, along its z, and go on so once an edit has turned the build into the
/// lot's frame.
#[test]
fn panes_of_an_older_save_face_as_they_are_shown() {
    for facing in 0..4 {
        let mut rig = Rig::facing(facing);
        let along = if facing % 2 == 0 { door } else { side_door };
        let cells = along([4, FLOOR, 4]);
        let pane = Block::Palette(rig.instance().content().blocks.pane().unwrap());
        let index = |cell: &[i32; 3]| crate::geom::linear_index(cell.map(|v| v as u32), LOT_DIMS);
        let voxels = cells.iter().map(|cell| (index(cell), pane)).collect();
        let blob = crate::voxels::encode(LOT_DIMS, &voxels, &rig.instance().content().blocks);
        let mut cornerstones = rig.store.cornerstones();
        cornerstones
            .save(rig.alice, 1, None, &blob.unwrap(), None)
            .unwrap();
        rig.registry.forget_shapes(rig.alice);
        rig.lay(0, &door([4, FLOOR, 4]));
        rig.registry
            .stand_pocket(&mut rig.store, rig.alice, 1, rig.now)
            .unwrap();
        for _ in 0..2 {
            rig.settle();
            assert!(is_open(rig.states(1)[0]), "{facing}: {:?}", rig.states(1));
            // An edit elsewhere in it.
            rig.turn(1, &[[12, FLOOR, 12]], true);
        }
    }
}

/// Two shapes in neighbouring layers are two doorways, also face to face or back to back. Each leads
/// into its own slot, from both sides, and who came through one is not beyond the other.
#[test]
fn doors_one_layer_apart_are_two() {
    for turns in [(0, 0), (2, 0), (0, 2), (2, 2)] {
        goes_through_both(turns);
    }
}

/// Alice goes through two doors of her home one layer apart, their fronts turned by `turns`.
fn goes_through_both((front_turn, behind_turn): (u8, u8)) {
    let mut rig = Rig::new();
    // Both are three high; the one behind is wider, so that no other is like it.
    let front = door([4, FLOOR, 4]);
    let behind = |[x, y, z]: [i32; 3]| {
        let cells = (0..3).flat_map(|along| (0..3).map(move |up| [x + along, y + up, z]));
        cells.collect::<Vec<_>>()
    };
    rig.turn_to(0, &front, Some(front_turn));
    rig.turn_to(0, &behind([4, FLOOR, 5]), Some(behind_turn));
    rig.lay(1, &door([8, FLOOR, 8]));
    rig.lay(2, &behind([2, FLOOR, 9]));
    rig.settle();
    assert_eq!(rig.pockets(), [1, 2]);
    let doors = rig.doors(0);
    let to = |door: &Door| match door.state {
        DoorState::Open { to, .. } => to,
        other => panic!("{other:?}"),
    };
    assert_eq!(doors.iter().map(to).collect::<Vec<_>>(), [1, 2]);
    let slot_of = |rig: &Rig| {
        let at = rig.registry.place_of(ALICE).unwrap().block().unwrap();
        let build = rig.instance().plots.at(at).unwrap().cornerstone.as_deref();
        build.unwrap().slot()
    };
    for (nth, slot) in [(0, 1), (1, 2)] {
        // From before both and from behind both: 0.1 beyond this one's own middle on either side.
        let DoorState::Open { leads, .. } = doors[nth].state else {
            unreachable!()
        };
        for side in [0.1, -0.1] {
            let [x, y, z] = doors[nth].opening.corner.map(|v| v as f32);
            let [x, y, z] = leads.place([x + 0.5, y, z + 0.5 + side]);
            let beyond = Position::new(x, y, z);
            // By the other's number it is nowhere.
            let wrong = rig.cross(ALICE, (doors[1 - nth].id, beyond));
            assert_eq!(wrong, Err(CrossRefusal::Beside), "{nth} {side}");
            rig.cross(ALICE, (doors[nth].id, beyond)).unwrap();
            assert_eq!(slot_of(&rig), slot, "{nth} {side}");
            // In there, neither of the home's is before her.
            for door in &doors {
                let again = rig.cross(ALICE, (door.id, beyond));
                assert_eq!(again, Err(CrossRefusal::Elsewhere));
            }
            let back = rig.through(slot, 0);
            rig.cross(ALICE, back).unwrap();
            assert_eq!(rig.space(ALICE), Space::World);
        }
    }
    // One broken leaves the other as it is, number and all.
    rig.turn(0, &front, false);
    rig.wait(200);
    assert_eq!(rig.doors(0), doors[1..]);
}

/// A row without a list is read once and noted, one with a list never; what is laid or broken in a
/// pocket and in the home is written with the blocks.
#[test]
fn a_build_is_read_for_its_shapes_once() {
    let mut rig = Rig::new();
    rig.lay(1, &door([4, FLOOR, 4]));
    let known = |rig: &mut Rig| rig.store.cornerstones().shapes(rig.alice).unwrap();
    let of = |known: &BTreeMap<u8, (u32, Option<Value>)>, slot: u8| {
        known
            .get(&slot)
            .and_then(|(_, list)| read(list.as_ref()?))
            .map(|shapes| shapes.len())
    };
    assert_eq!(of(&known(&mut rig), 1), Some(1), "written with its blocks");
    // As an older server wrote it.
    let row = rig
        .store
        .cornerstones()
        .latest(rig.alice, 1)
        .unwrap()
        .unwrap();
    // And with a list of the rules before.
    let before = serde_json::json!({"v": 2, "shapes": []});
    for list in [Some(&before), None] {
        let mut cornerstones = rig.store.cornerstones();
        let saved = cornerstones.save_read(rig.alice, 1, None, &row.voxel_blob, (None, list));
        let revision = saved.unwrap();
        assert_eq!(known(&mut rig)[&1], (revision, list.cloned()));
        rig.registry.forget_shapes(rig.alice);
        rig.wait(200);
        assert_eq!(of(&known(&mut rig), 1), Some(1), "read and noted");
    }
    rig.lay(0, &door([4, FLOOR, 4]));
    rig.settle();
    assert!(is_open(rig.states(0)[0]));
    // A list there is taken at its word, without a look at the blocks.
    let none = written(&[]);
    let saved = rig.store.cornerstones().save_read(
        rig.alice,
        2,
        None,
        &row.voxel_blob,
        (None, Some(&none)),
    );
    saved.unwrap();
    rig.registry.forget_shapes(rig.alice);
    rig.settle();
    assert!(is_open(rig.states(0)[0]), "the third isn't seen");
}

/// Only panes that change have anything read again.
#[test]
fn another_block_changes_nothing() {
    let mut rig = Rig::new();
    rig.lay(0, &door([4, FLOOR, 4]));
    rig.wait(40);
    let changed = |rig: &mut Rig| {
        let mut changed = false;
        let instance = rig.registry.instance_mut(rig.world).unwrap();
        instance
            .plots
            .each_owned(rig.alice, |build| changed |= build.shapes_changed());
        changed
    };
    let stone = Block::Palette(BlockId(3));
    let put = |rig: &mut Rig, cell, block| {
        let pos = rig.cell(0, cell);
        let instance = rig.registry.instance_mut(rig.world).unwrap();
        instance.edit(ALICE, pos, block, EditCause::Place).unwrap();
    };
    put(&mut rig, [4, FLOOR, 5], stone);
    put(&mut rig, [4, FLOOR, 5], Block::Air);
    assert!(!changed(&mut rig));
    put(&mut rig, [4, FLOOR, 4], stone);
    assert!(changed(&mut rig) && !changed(&mut rig));
}

/// A pocket stands up for somebody whose client knows portals and who is near a door to it, and
/// goes five minutes after the last one left.
#[test]
fn pockets_come_and_go_by_who_is_near() {
    let mut rig = Rig::new();
    rig.lay(0, &door([4, FLOOR, 4]));
    rig.lay(1, &door([4, FLOOR, 4]));
    let away = Position::new(0.0, crate::provisional::FLAT_SURFACE_Y as f32 + 1.0, 0.0);
    rig.go(ALICE, away);
    rig.go(BOB, away);
    rig.settle();
    assert_eq!(
        (rig.states(0), rig.pockets()),
        (vec![DoorState::Coming { to: 1 }], vec![])
    );
    // One of the original client stands before it: nothing.
    rig.registry.leave(&mut rig.store, BOB).unwrap();
    let bob = rig.bob;
    rig.join(BOB, bob, false);
    rig.settle();
    assert!(rig.pockets().is_empty());
    // Within 64 blocks of the door, not farther.
    let near = |away: f32| {
        let x = HOME[0] as f32 + 4.0 - away;
        Position::new(
            x,
            crate::provisional::FLAT_SURFACE_Y as f32 + 1.0,
            HOME[1] as f32 + 4.5,
        )
    };
    rig.go(ALICE, near(66.0));
    rig.settle();
    assert!(rig.pockets().is_empty());
    rig.go(ALICE, near(63.0));
    rig.settle();
    assert_eq!(rig.pockets(), [1]);
    // Someone in it keeps it, whatever client.
    rig.go(ALICE, away);
    rig.wait(200);
    let alice = rig.alice;
    let (_, events) = rig.registry.enter_pocket(BOB, alice, 1, rig.now).unwrap();
    assert!(!events.is_empty());
    rig.wait(299_000);
    rig.wait(299_000);
    assert_eq!(rig.pockets(), [1]);
    rig.registry.leave_pocket(BOB, rig.now).unwrap().unwrap();
    rig.wait(200);
    rig.wait(299_000);
    assert_eq!(rig.pockets(), [1]);
    rig.wait(2_000);
    assert!(rig.pockets().is_empty());
    assert_eq!(rig.states(0), [DoorState::Coming { to: 1 }]);
    // One taken up and stood anew has its whole time again.
    let stand = |rig: &mut Rig| {
        let stood = (rig.registry).stand_pocket(&mut rig.store, alice, 1, rig.now);
        stood.unwrap();
    };
    stand(&mut rig);
    rig.wait(200);
    rig.wait(299_000);
    (rig.registry)
        .close_pocket(&mut rig.store, alice, 1)
        .unwrap();
    stand(&mut rig);
    rig.wait(299_000);
    assert_eq!(rig.pockets(), [1]);
}

/// With the last way home broken off, guests are put out after 30 seconds; the owner stays, and
/// so does its build, to lay the door anew.
#[test]
fn guests_are_put_out_of_a_pocket_that_is_cut_off() {
    let mut rig = Rig::new();
    let cells = door([4, FLOOR, 4]);
    rig.lay(0, &cells);
    rig.lay(1, &cells);
    rig.settle();
    let through = rig.through(0, 0);
    rig.cross(ALICE, through).unwrap();
    rig.cross(BOB, through).unwrap();
    rig.turn(1, &cells[..1], false);
    rig.turn(1, &cells[4..5], false);
    rig.wait(200);
    assert_eq!(rig.states(0), [DoorState::Waits]);
    rig.wait(29_000);
    assert!(rig.space(BOB) != Space::World && rig.space(ALICE) != Space::World);
    let events = rig.wait(1_500);
    assert_eq!(rig.space(BOB), Space::World);
    assert!(rig.space(ALICE) != Space::World);
    let taken = |out: &Outgoing| matches!(out.event, WorldEvent::PlayerTaken { .. });
    assert_eq!(
        events
            .iter()
            .filter(|out| taken(out))
            .map(|out| out.to)
            .collect::<Vec<_>>(),
        [BOB]
    );
    rig.wait(600_000);
    assert_eq!(rig.pockets(), [1], "she is in it");
    rig.lay(1, &cells[..1]);
    rig.lay(1, &cells[4..5]);
    rig.settle();
    assert!(is_open(rig.states(1)[0]));
}

/// The owner moves, switches, clears or leaves with doors open: they are gone at once with their
/// builds, each saved into its own slot, and what is due stands anew.
#[test]
fn doors_go_with_their_builds() {
    let cells = door([4, FLOOR, 4]);
    let linked = || {
        let mut rig = Rig::new();
        rig.lay(0, &cells);
        rig.lay(1, &cells);
        rig.settle();
        let through = rig.through(0, 0);
        rig.cross(BOB, through).unwrap();
        (rig, through)
    };
    let gone = |events: &[Outgoing], rig: &Rig| {
        // Who holds the lot's column is told of no doors; Bob is put out.
        let none = |out: &&Outgoing| matches!(&out.event, WorldEvent::Doors { lot, doors } if *lot == HOME && doors.is_empty());
        assert!(events.iter().any(|out| none(&out) && out.to == ALICE));
        assert_eq!(rig.space(BOB), Space::World);
    };

    let (mut rig, through) = linked();
    let events = rig.claim(ALICE, [HOME[0] + 32, HOME[1]]);
    gone(&events, &rig);
    assert_eq!(rig.cross(ALICE, through), Err(CrossRefusal::Closed));
    rig.settle();
    assert_eq!(rig.pockets(), [1]);
    assert!(is_open(rig.states(0)[0]) && is_open(rig.states(1)[0]));

    let (mut rig, through) = linked();
    let settings = CornerstoneSettings {
        slot: 1,
        ..CornerstoneSettings::default()
    };
    let set = rig
        .registry
        .set_cornerstone_settings(&mut rig.store, ALICE, settings, rig.now);
    gone(&set.unwrap(), &rig);
    assert_eq!(rig.cross(ALICE, through), Err(CrossRefusal::Closed));
    rig.now += Duration::from_secs(30);
    rig.registry.tick(rig.now);
    rig.settle();
    assert_eq!(
        rig.registry.standing_slots(rig.alice),
        (vec![0, 1], Some(1))
    );
    assert!(is_open(rig.states(0)[0]) && is_open(rig.states(1)[0]));

    // A slot that is cleared has no shape any more, whether it stood in a pocket or nowhere.
    let (mut rig, _) = linked();
    let cleared = rig
        .registry
        .clear_cornerstone_slot(&mut rig.store, ALICE, 1, rig.now);
    gone(&cleared.unwrap(), &rig);
    rig.now += Duration::from_secs(30);
    rig.registry.tick(rig.now);
    rig.settle();
    assert_eq!(
        (rig.states(0), rig.pockets()),
        (vec![DoorState::Waits], vec![])
    );

    // Another build on the pocket's lot, before anybody looked at what is linked again: the door at
    // home still says where it led, and leads nowhere.
    let (mut rig, _) = linked();
    let (alice, now) = (rig.alice, rig.now);
    let lot = |rig: &Rig, slot| rig.instance().plots.of(alice, slot).unwrap().spec.origin;
    let (through, was) = (rig.through(0, 0), lot(&rig, 1));
    let events = rig.registry.close_pocket(&mut rig.store, alice, 1).unwrap();
    // Who looked in is told of no doors on the lot any more.
    let none = |out: &Outgoing| matches!(&out.event, WorldEvent::Doors { lot, doors } if *lot == was && doors.is_empty());
    assert!(events.iter().any(|out| none(out) && out.to == ALICE));
    (rig.registry)
        .stand_pocket(&mut rig.store, alice, 2, now)
        .unwrap();
    assert_eq!(lot(&rig, 2), was);
    assert_eq!(rig.cross(ALICE, through), Err(CrossRefusal::Closed));

    let (mut rig, through) = linked();
    let left = rig.registry.leave(&mut rig.store, ALICE).unwrap();
    let to_bob = left.events.iter().filter(|out| out.to == BOB);
    let none = to_bob
        .filter(|out| matches!(&out.event, WorldEvent::Doors { doors, .. } if doors.is_empty()));
    assert!(none.count() >= 1);
    assert_eq!(rig.space(BOB), Space::World);
    assert_eq!(rig.cross(BOB, through), Err(CrossRefusal::Closed));
    rig.settle();
    let alice = rig.alice;
    rig.join(ALICE, alice, true);
    rig.claim(ALICE, HOME);
    rig.settle();
    assert!(is_open(rig.states(0)[0]));
}

/// A step through a door is one: from the space it is in, by its opening, while it is open or was
/// a second ago.
#[test]
fn a_crossing_is_held_against_the_door() {
    let mut rig = Rig::new();
    let cells = door([4, FLOOR, 4]);
    rig.lay(0, &cells);
    rig.lay(1, &cells);
    rig.settle();
    let (id, to) = rig.through(0, 0);
    let shifted = |x: f32, y: f32, z: f32| Position::new(to.x + x, to.y + y, to.z + z);
    // Beside it, over it, under it, far behind it, nowhere, or in the space one goes from.
    for off in [
        shifted(-1.3, 0.0, 0.0),
        shifted(2.4, 0.0, 0.0),
        shifted(0.0, 3.4, 0.0),
        shifted(0.0, -1.5, 0.0),
        shifted(0.0, 0.0, 9.0),
        shifted(f32::NAN, 0.0, 0.0),
        shifted(30.0, 0.0, 0.0),
        rig.before_home(),
    ] {
        assert_eq!(
            rig.cross(BOB, (id, off)),
            Err(CrossRefusal::Beside),
            "{off:?}"
        );
    }
    assert_eq!(rig.cross(BOB, (id + 100, to)), Err(CrossRefusal::Closed));
    let (back, home) = rig.through(1, 0);
    assert_eq!(rig.cross(BOB, (back, home)), Err(CrossRefusal::Elsewhere));
    // A client that doesn't know portals, and a dead player.
    rig.registry.leave(&mut rig.store, BOB).unwrap();
    let bob = rig.bob;
    rig.join(BOB, bob, false);
    assert_eq!(rig.cross(BOB, (id, to)), Err(CrossRefusal::Nobody));
    let now = rig.now;
    let player = |rig: &mut Rig, death| {
        let instance = rig.registry.instance_mut(rig.world).unwrap();
        instance.sim.players.get_mut(&ALICE).unwrap().death = death;
    };
    player(&mut rig, Some(crate::instance::Death::at(now)));
    assert_eq!(rig.cross(ALICE, (id, to)), Err(CrossRefusal::Nobody));
    player(&mut rig, None);

    // From either side, slantwise, with her middle up in the shape's highest cell.
    let through = rig.cross(ALICE, (id, shifted(0.9, 1.6, 0.4))).unwrap();
    assert!(!through.is_empty());
    assert!(rig.space(ALICE) != Space::World);
    let outside = rig.registry.outside_of(ALICE).unwrap();
    assert_eq!(
        outside,
        rig.before_home(),
        "she counts as standing where she went in"
    );
    rig.cross(ALICE, (back, home)).unwrap();
    assert_eq!(
        (rig.space(ALICE), rig.registry.outside_of(ALICE)),
        (Space::World, Some(home))
    );

    // The door closes: a second later nobody goes through any more.
    rig.turn(0, &cells[..2], false);
    rig.wait(40);
    assert_eq!(rig.states(1), [DoorState::Waits]);
    rig.now += Duration::from_millis(900);
    rig.cross(ALICE, (id, to)).unwrap();
    rig.now += Duration::from_millis(200);
    assert_eq!(rig.cross(ALICE, (back, home)), Err(CrossRefusal::Closed));
}

/// Who is before a door sees the pocket's lot, its people and what they do; who isn't does not; who
/// goes through is told of as going through, and is gone for those who see the one end alone.
#[test]
fn one_looks_through_an_open_door() {
    let mut rig = Rig::new();
    let cells = door([4, FLOOR, 4]);
    rig.lay(0, &cells);
    rig.lay(1, &cells);
    let away = Position::new(0.0, crate::provisional::FLAT_SURFACE_Y as f32 + 1.0, 0.0);
    rig.go(BOB, away);
    let events = rig.settle();
    let lot = rig.instance().plots.of(rig.alice, 1).unwrap().spec.origin;
    let looks = |events: &[Outgoing], who: SessionId| -> Vec<Vec<[i32; 2]>> {
        let to = events.iter().filter(|out| out.to == who);
        to.filter_map(|out| match &out.event {
            WorldEvent::LooksInto { lots } => Some(lots.clone()),
            _ => None,
        })
        .collect()
    };
    assert_eq!(
        (looks(&events, ALICE), looks(&events, BOB)),
        (vec![vec![lot]], vec![])
    );

    let entity = |rig: &Rig, session| rig.registry.player(session).unwrap().entity;
    let (alice, bob) = (entity(&rig, ALICE), entity(&rig, BOB));
    // What of `whom` those events tell `to`, in order.
    let told = |events: &[Outgoing], to: SessionId, whom| -> Vec<&'static str> {
        let to = events.iter().filter(|out| out.to == to);
        to.filter_map(|out| match &out.event {
            WorldEvent::PlayerDespawned { entity } if *entity == whom => Some("gone"),
            WorldEvent::PlayerSpawned(view) if view.entity == whom => Some("there"),
            WorldEvent::PlayerCrossed { entity, .. } if *entity == whom => Some("crosses"),
            _ => None,
        })
        .collect()
    };
    // Bob is far off: Alice is gone for him.
    let through = rig.through(0, 0);
    let events = rig.cross(ALICE, through).unwrap();
    assert_eq!(told(&events, BOB, alice), ["crosses", "gone"]);
    assert!(told(&events, ALICE, alice).is_empty());
    assert!(!rig.registry.sees(BOB, ALICE) && rig.registry.sees(ALICE, BOB));
    // He comes before the door, and sees her in there.
    rig.go(BOB, rig.before_home());
    let events = rig.wait(200);
    assert_eq!(
        (told(&events, BOB, alice), looks(&events, BOB)),
        (vec!["there"], vec![vec![lot]])
    );
    assert!(rig.registry.sees(BOB, ALICE));
    // She comes out: he saw her there and sees her here.
    let out = rig.through(1, 0);
    let events = rig.cross(ALICE, out).unwrap();
    assert_eq!(told(&events, BOB, alice), ["crosses"]);
    // He goes in, and is seen from outside.
    let events = rig.cross(BOB, through).unwrap();
    assert_eq!(told(&events, ALICE, bob), ["crosses"]);
    assert!(rig.registry.sees(ALICE, BOB));
    // She walks away: he is gone for her, the lot as well.
    rig.go(ALICE, away);
    let events = rig.wait(200);
    assert_eq!(
        (told(&events, ALICE, bob), looks(&events, ALICE)),
        (vec!["gone"], vec![vec![]])
    );
    // He comes out while she is off: she is shown him, and that he came through.
    let events = rig.cross(BOB, out).unwrap();
    assert_eq!(told(&events, ALICE, bob), ["there", "crosses"]);

    // A pane broken and laid again sends her nothing anew; with it gone she looks in for two
    // seconds more, but nobody who comes only now.
    rig.go(BOB, away);
    rig.go(ALICE, rig.before_home());
    let events = rig.wait(200);
    assert_eq!(looks(&events, ALICE), [vec![lot]]);
    for lays in [false, true, false] {
        rig.turn(0, &cells[..1], lays);
        let events = rig.wait(200);
        assert_eq!(is_open(rig.states(1)[0]), lays);
        assert!(looks(&events, ALICE).is_empty());
    }
    rig.go(BOB, rig.before_home());
    let events = rig.wait(200);
    assert!(looks(&events, BOB).iter().all(Vec::is_empty));
    rig.wait(1_400);
    assert_eq!(rig.instance().player_state(ALICE).unwrap().looks.len(), 1);
    let events = rig.wait(400);
    assert_eq!(looks(&events, ALICE), [Vec::<[i32; 2]>::new()]);
}

/// Her pet goes after her through a door: whoever sees only the end she went in at is told it is
/// gone, and at the next tick it stands beside her in the pocket for those who see that.
#[test]
fn a_pet_comes_along() {
    let mut rig = Rig::new();
    let cells = door([4, FLOOR, 4]);
    rig.lay(0, &cells);
    rig.lay(1, &cells);
    rig.settle();
    let carol = SessionId(3);
    let account = account(&mut rig.store, 3);
    rig.join(carol, account, false);
    let npc = Some("collections/pet/zq_npc".to_owned());
    let (pet, _) = rig.registry.set_ally(ALICE, npc, rig.now).unwrap();
    // Those told of a pet that goes, comes or moves, each with where it is then.
    let told = |events: &[Outgoing]| -> Vec<(SessionId, &'static str, [f32; 3])> {
        let told = events.iter().filter_map(|out| match &out.event {
            WorldEvent::AllyGone { position, .. } => Some((out.to, "gone", *position)),
            WorldEvent::AllySpawned(view) => Some((out.to, "there", view.position)),
            WorldEvent::AllyMoved { position, .. } => Some((out.to, "moves", *position)),
            _ => None,
        });
        told.collect()
    };
    let through = rig.through(0, 0);
    let events = rig.cross(ALICE, through).unwrap();
    let gone = told(&events);
    assert_eq!(
        gone.iter()
            .map(|&(to, what, _)| (to, what))
            .collect::<Vec<_>>(),
        [(carol, "gone")]
    );
    let mut events = rig.registry.tick(rig.now);
    // As trvd routes them.
    events.retain(|out| rig.registry.tells(out.to, &out.event));
    let mut follows = told(&events);
    follows.retain(|&(_, what, _)| what != "gone");
    assert!(!follows.is_empty());
    for (to, _, at) in follows {
        let there = rig.instance().sim.space_at(at);
        assert!(to != carol && there == rig.space(ALICE), "{to}: {at:?}");
    }
    let stands = rig.registry.ally_of(ALICE, rig.now).unwrap();
    assert!(pet.is_some() && (stands.position[0] - through.1.x).abs() < 4.0);
}

/// A cornerstone file that an admin imports keeps its panes, each with its front, and they link as if
/// laid. Glass a shade off is glass, and all of it is in a server without linked slots and in the
/// build everybody starts with.
#[test]
fn a_file_keeps_its_panes_and_no_other_glass() {
    use crate::cornerstone_file::{CornerstoneFile, LotCell};

    let glass = |path: &str, value| PlaceableItem {
        path: path.into(),
        material: PlacementMaterial { value, ..PANE },
        places: None,
        record: Vec::new(),
    };
    let items = vec![
        glass(PANE_ITEM, PANE.value),
        glass("placeable/block/glass/zq_violet", PANE.value + 1),
    ];
    let mut content = Arc::unwrap_or_clone(content());
    let blocks = BlockCatalog::from_palette(&palette()).unwrap();
    content.blocks = blocks.with_items(&PlaceableItems { items }).unwrap();
    let unlinked = {
        let mut content = content.clone();
        content.linked_slots = false;
        content
    };
    let mut rig = Rig::of(Arc::new(content), 0);
    // Seen from behind an L is another: the file's has its front to the other side.
    let mirrored = |[x, y, z]: [i32; 3]| vec![[x, y, z], [x + 1, y, z], [x + 1, y + 1, z]];
    rig.lay(0, &boot([4, FLOOR, 4]));
    let file = |shade: u32| {
        let cell = |cell: &[i32; 3]| LotCell {
            cell: cell.map(|v| v as u32),
            kind: 18,
            data: 2 << 27 | 3 << 24 | (PANE.value as u32 + shade),
        };
        CornerstoneFile {
            cells: mirrored([7, FLOOR, 9]).iter().map(cell).collect(),
            ..CornerstoneFile::default()
        }
    };
    let panes = |build: &crate::cornerstone_file::LotBuild, content: &WorldContent| {
        let blocks = build.voxels.values();
        blocks
            .filter(|block| content.blocks.is_pane(**block))
            .count()
    };
    let content: &WorldContent = rig.instance().content();
    let kept = file(0).build(content, true).unwrap();
    assert_eq!((panes(&kept, content), kept.stand_ins), (3, 0));
    for (build, content) in [
        (file(1).build(content, true), content),
        (file(0).build(content, false), content),
        (file(0).build(&unlinked, true), &unlinked),
    ] {
        let build = build.unwrap();
        assert_eq!((build.voxels.len(), panes(&build, content)), (3, 0));
    }

    let glass = file(1).build(rig.instance().content(), true).unwrap();
    for (build, linked) in [(&glass, false), (&kept, true)] {
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let (alice, slot) = (rig.alice, Some(2));
        (rig.registry)
            .import_cornerstone(&mut rig.store, admin, alice, slot, build, "test")
            .unwrap();
        rig.settle();
        assert_eq!(is_open(rig.states(0)[0]), linked, "{:?}", rig.states(0));
    }
}

/// The pockets `who` is told it looks into while `ticks` ticks of trvd pass, one list after the other.
fn told_looks(rig: &mut Rig, who: SessionId, ticks: usize) -> Vec<Vec<[i32; 2]>> {
    let tick = |_| {
        let events = rig.wait(40);
        // A home rises with the world's ticks.
        rig.registry.tick(rig.now);
        events
    };
    let events: Vec<Outgoing> = (0..ticks).flat_map(tick).collect();
    let to = events.into_iter().filter(|out| out.to == who);
    let looks = to.filter_map(|out| match out.event {
        WorldEvent::LooksInto { lots } => Some(lots),
        _ => None,
    });
    looks.collect()
}

/// Whenever between two looks at everybody an owner claims, and whenever somebody walks up to a door
/// that has long been open: a moment later they are shown what is behind it, by nothing but time.
#[test]
fn whoever_comes_whenever_is_shown_what_is_behind() {
    let cells = door([4, FLOOR, 4]);
    let away = Position::new(0.0, crate::provisional::FLAT_SURFACE_Y as f32 + 1.0, 0.0);
    for ms in [0, 1, 40, 77, 80, 120, 160, 199, 200, 240] {
        let mut rig = Rig::new();
        rig.lay(0, &cells);
        rig.lay(1, &cells);
        rig.go(BOB, away);
        rig.registry.leave(&mut rig.store, ALICE).unwrap();
        rig.settle();
        rig.now += Duration::from_millis(ms);
        let alice = rig.alice;
        rig.join(ALICE, alice, true);
        rig.go(ALICE, rig.before_home());
        let home = rig
            .instance()
            .plots
            .iter()
            .find(|plot| plot.spec.origin == HOME);
        let home = home.unwrap().id;
        (rig.registry)
            .claim_plot(&mut rig.store, ALICE, home, rig.now)
            .unwrap();
        // It rises for some seconds.
        let shown = told_looks(&mut rig, ALICE, 300);
        assert!(
            shown.last().is_some_and(|lots| lots.len() == 1),
            "{ms}: {shown:?}"
        );

        rig.now += Duration::from_millis(60_000 + ms);
        rig.wait(0);
        rig.now += Duration::from_millis(ms);
        rig.go(BOB, rig.before_home());
        let shown = told_looks(&mut rig, BOB, 6);
        assert!(
            shown.last().is_some_and(|lots| lots.len() == 1),
            "{ms}: {shown:?}"
        );
        // And away again: shown no more.
        rig.now += Duration::from_millis(ms);
        rig.go(BOB, away);
        let shown = told_looks(&mut rig, BOB, 6);
        assert_eq!(shown.last(), Some(&vec![]), "{ms}");
    }
}

/// With four doorways side by side, whoever steps in and out of one of them goes on seeing what is
/// behind the others, and who is there: its eyes are still outside when its feet are not. A door
/// that closes meanwhile counts as it does for those outside.
#[test]
fn the_doors_beside_stay_as_one_steps_through() {
    let mut rig = Rig::new();
    let sizes = [(0, 2, 2), (3, 2, 3), (6, 3, 2), (10, 3, 3)];
    let shape = |(x, wide, high): (i32, i32, i32), z| {
        let cells = (0..wide).flat_map(move |a| (0..high).map(move |up| [x + a, FLOOR + up, z]));
        cells.collect::<Vec<[i32; 3]>>()
    };
    for (slot, size) in (1..).zip(sizes) {
        rig.lay(0, &shape(size, 6));
        // Each twin somewhere else in its lot.
        let twin = shape(size, 2 + 3 * i32::from(slot));
        rig.lay(slot, &twin);
    }
    rig.settle();
    assert_eq!(rig.pockets(), [1, 2, 3, 4]);
    let lot = |rig: &Rig, slot| {
        rig.instance()
            .plots
            .of(rig.alice, slot)
            .unwrap()
            .spec
            .origin
    };
    let four: BTreeSet<[i32; 2]> = (1..5).map(|slot| lot(&rig, slot)).collect();
    let bob = rig.registry.player(BOB).unwrap().entity;
    let through = rig.through(0, 2);
    rig.cross(BOB, through).unwrap();
    rig.settle();

    // What Alice is told of the pockets she is to keep, and of Bob in one of them.
    let told = |events: &[Outgoing]| {
        let mut looks = Vec::new();
        for out in events.iter().filter(|out| out.to == ALICE) {
            match &out.event {
                WorldEvent::LooksInto { lots } => looks.push(lots.clone()),
                WorldEvent::PlayerSpawned(view) if view.entity == bob => panic!("anew"),
                WorldEvent::PlayerDespawned { entity } if *entity == bob => panic!("gone"),
                _ => {}
            }
        }
        looks
    };
    for (nth, slot) in (1..5).enumerate() {
        for (at, way) in [(0, nth), (slot, 0)] {
            let through = rig.through(at, way);
            let mut events = rig.cross(ALICE, through).unwrap();
            events.extend(rig.settle());
            for lots in told(&events) {
                assert_eq!(
                    lots.iter().copied().collect::<BTreeSet<_>>(),
                    four,
                    "{slot}"
                );
                let first = (at == 0).then_some(lot(&rig, slot));
                assert!(first.is_none_or(|own| lots[0] == own), "her own first");
            }
        }
        assert_eq!(rig.space(ALICE), Space::World);
        assert_eq!(rig.instance().player_state(ALICE).unwrap().looks.len(), 4);
    }

    // The door beside closes with her inside.
    let through = rig.through(0, 0);
    rig.cross(ALICE, through).unwrap();
    rig.turn(0, &shape(sizes[3], 6)[..1], false);
    let looks = |rig: &Rig| rig.instance().player_state(ALICE).unwrap().looks.len();
    rig.wait(200);
    assert_eq!(looks(&rig), 3);
    rig.wait(2_200);
    assert_eq!(looks(&rig), 2);
}

/// With more pockets about than one is shown, a step in and out changes none of them: the one that is
/// stepped into is one of the eight, and of the others as far as each other the ones shown stay.
#[test]
fn eight_stay_the_same_eight_from_step_to_step() {
    let mut rig = Rig::new();
    let wide = |wide: i32, z| {
        let cells = (0..wide).flat_map(move |x| (0..2).map(move |up| [x, FLOOR + up, z]));
        cells.collect::<Vec<[i32; 3]>>()
    };
    // The same four doors in the homes of three owners in a row, Alice's in the middle.
    let alice = rig.alice;
    let mut owners = vec![(ALICE, alice, 32)];
    for (session, x) in [(SessionId(20), 0), (SessionId(21), 64)] {
        let owner = account(&mut rig.store, session.0);
        rig.join(session, owner, true);
        owners.push((session, owner, x));
    }
    for (session, owner, x) in owners {
        rig.claim(session, [HOME[0] + x, HOME[1]]);
        (rig.alice, rig.builder) = (owner, session);
        for slot in 1..5_u8 {
            let n = i32::from(slot);
            rig.lay(0, &wide(1 + n, 3 * n));
            rig.lay(slot, &wide(1 + n, 8));
        }
    }
    (rig.alice, rig.builder) = (alice, ALICE);
    let at = rig
        .cell(0, [8, FLOOR, 8])
        .to_array()
        .map(|v| v as f32 + 0.5);
    rig.go(ALICE, Position::new(at[0], at[1], at[2]));
    for _ in 0..4 {
        rig.settle();
    }
    let stand = rig.instance().plots().filter(|plot| plot.pocket).count();
    assert_eq!(stand, 12);
    let told = |events: &[Outgoing]| -> Vec<BTreeSet<[i32; 2]>> {
        let to = events.iter().filter(|out| out.to == ALICE);
        let looks = to.filter_map(|out| match &out.event {
            WorldEvent::LooksInto { lots } => Some(lots.iter().copied().collect()),
            _ => None,
        });
        looks.collect()
    };
    let through = rig.through(0, 0);
    let first = told(&rig.cross(ALICE, through).unwrap());
    assert_eq!(first[0].len(), 8);
    for _ in 0..3 {
        for slot in [1, 0] {
            let mut events = rig.wait(200);
            let through = rig.through(slot, 0);
            events.extend(rig.cross(ALICE, through).unwrap());
            for lots in told(&events) {
                assert_eq!(lots, first[0]);
            }
        }
    }
}

/// Every owner of a full world has its turn, also where the calls come so seldom that all of them are
/// due each time.
#[test]
fn every_owner_has_its_turn() {
    let mut rig = Rig::new();
    let plots: Vec<_> = rig
        .instance()
        .plots()
        .filter(|plot| plot.spec.origin[0] < 0)
        .collect();
    let owners: Vec<AccountId> = (10..)
        .zip(&plots)
        .map(|(session, plot)| {
            let owner = account(&mut rig.store, session);
            rig.join(SessionId(session), owner, false);
            (rig.registry)
                .claim_plot(&mut rig.store, SessionId(session), plot.id, rig.now)
                .unwrap();
            owner
        })
        .collect();
    assert_eq!(owners.len(), CROWD as usize);
    for ms in [40, 250, 1_000] {
        // A second, and for the slow ones as many calls as it takes to have all of them once.
        for _ in 0..(1_000 / ms).max(5) {
            rig.wait(ms);
        }
        let longest = owners
            .iter()
            .map(|owner| rig.now - rig.registry.linked[owner].seen.unwrap());
        let longest = longest.max().unwrap();
        assert!(
            longest <= Duration::from_millis(5 * ms.max(80)),
            "{ms}: {longest:?}"
        );
    }
}

/// Who comes before the doors to several builds full of things is shown them one after the other,
/// some with each call.
#[test]
fn full_builds_are_shown_in_turn() {
    let mut rig = Rig::new();
    let away = Position::new(0.0, crate::provisional::FLAT_SURFACE_Y as f32 + 1.0, 0.0);
    rig.go(ALICE, away);
    let wide = |wide: i32, z| {
        let cells = (0..wide).flat_map(move |x| (0..2).map(move |up| [x, FLOOR + up, z]));
        cells.collect::<Vec<[i32; 3]>>()
    };
    for slot in 1..4_u8 {
        let n = i32::from(slot);
        rig.lay(0, &wide(1 + n, 3 * n));
        rig.lay(slot, &wide(1 + n, 8));
        let mut cornerstones = rig.store.cornerstones();
        let row = cornerstones.latest(rig.alice, slot).unwrap().unwrap();
        let thing = |n: u32| {
            let cell = [n % 16, 10 + n / 256, n / 16 % 16];
            serde_json::json!({"path": "placeable/zq/interactive_thing", "cell": cell, "turn": 0,
                "item": "placeable/zq/thing"})
        };
        let things = (0..400).map(thing).collect();
        let over = Some(row.revision);
        let saved = cornerstones.save(rig.alice, slot, over, &row.voxel_blob, Some(&things));
        saved.unwrap();
    }
    rig.registry.forget_shapes(rig.alice);
    rig.settle();
    assert_eq!(rig.pockets(), [1, 2, 3], "for Bob");
    rig.go(ALICE, rig.before_home());
    let looks = |rig: &Rig| rig.instance().player_state(ALICE).unwrap().looks.len();
    let shown: Vec<usize> = [200, 40, 40]
        .map(|ms| {
            rig.wait(ms);
            looks(&rig)
        })
        .into();
    assert_eq!(shown, [2, 3, 3]);

    // A crowd that looks from afar comes, and Bob with it, last of all but right behind the last
    // of the three doors: that build is the first shown.
    rig.go(ALICE, away);
    rig.wait(200);
    assert_eq!(looks(&rig), 0);
    let crowd: Vec<SessionId> = (10..40).map(SessionId).collect();
    for &session in &crowd {
        let account = account(&mut rig.store, session.0);
        rig.join(session, account, true);
        rig.go(session, rig.before_home());
    }
    let alice = rig.alice;
    rig.registry.leave(&mut rig.store, BOB).unwrap();
    let (bob, late) = (rig.bob, SessionId(90));
    rig.join(late, bob, true);
    let door = &rig.doors(0)[2];
    let [x, y, z] = door.opening.corner.map(|v| v as f32);
    rig.go(late, Position::new(x + 0.5, y, z + 1.5));
    let events = rig.wait(200);
    let lot = rig.instance().plots.of(alice, 3).unwrap().spec.origin;
    let first = events.iter().find_map(|out| match &out.event {
        WorldEvent::LooksInto { lots } if out.to == late => Some(lots.clone()),
        _ => None,
    });
    assert!(first.is_some_and(|lots| lots.contains(&lot)));
    let told = |session: &SessionId| {
        let player = rig.instance().player_state(*session).unwrap();
        player.looks.len()
    };
    assert!(crowd.iter().map(told).sum::<usize>() < 3, "the crowd waits");
}

/// Panes go into the owner's own builds alone, so many and no more, and no hit of a stranger's
/// takes one.
#[test]
fn panes_are_the_owners() {
    let mut rig = Rig::new();
    let pane = Block::Palette(rig.instance().content().blocks.pane().unwrap());
    let edit = |rig: &mut Rig, who, pos, block, cause| {
        let instance = rig.registry.instance_mut(rig.world).unwrap();
        instance
            .edit(who, pos, block, cause)
            .map_err(|error| match error {
                WorldError::EditRejected(refused) => refused.reason,
                other => panic!("{other}"),
            })
    };
    let open = rig.before_home().block().unwrap();
    let refused = edit(&mut rig, ALICE, open, pane, EditCause::Place);
    assert_eq!(refused.unwrap_err(), RejectReason::PaneElsewhere);
    rig.lay(0, &door([4, FLOOR, 4]));
    let laid = rig.cell(0, [4, FLOOR, 4]);
    // A hit of type 31 passes on any lot, but not on a pane; its owner's does.
    let any = EditCause::Damage(31);
    assert!(matches!(
        edit(&mut rig, BOB, laid, Block::Air, any),
        Err(RejectReason::Lot(_))
    ));
    let stone = rig.cell(0, [4, FLOOR - 1, 4]);
    assert!(edit(&mut rig, BOB, stone, Block::Air, any).is_ok());
    assert!(edit(&mut rig, ALICE, laid, Block::Air, any).is_ok());

    // The largest number of panes.
    let most = libretrv_doors::shapes::MOST_PANES as i32;
    let cells = (0..most).map(|n| [n % 16, FLOOR + n / 256, n / 16 % 16]);
    rig.turn_to(0, &cells.collect::<Vec<_>>(), Some(0));
    let more = rig.cell(0, [0, FLOOR + 20, 0]);
    let refused = edit(&mut rig, ALICE, more, pane, EditCause::Place);
    assert_eq!(refused.unwrap_err(), RejectReason::TooManyPanes);
    rig.wait(40);
    // Sixteen sheets of the largest size, one behind the other.
    assert_eq!(rig.states(0), [DoorState::Many; 16]);
}

/// The owner is taken to lay the twin, to the place in the other build she is at in this one; the
/// pocket stays while she is in it.
#[test]
fn an_owner_is_taken_to_lay_the_twin() {
    let mut rig = Rig::new();
    rig.lay(0, &door([4, FLOOR, 4]));
    rig.settle();
    let at = |rig: &Rig, slot, cell| {
        let cell = rig.cell(slot, cell);
        Position::new(cell.x as f32 + 0.5, cell.y as f32, cell.z as f32 + 0.5)
    };
    rig.go(ALICE, at(&rig, 0, [6, FLOOR, 9]));
    let twin = |rig: &mut Rig, who, slot| rig.registry.lay_twin(&mut rig.store, who, slot, rig.now);
    // Only she, only another slot.
    assert!(twin(&mut rig, BOB, 2).is_err() && twin(&mut rig, ALICE, 0).is_err());
    assert!(twin(&mut rig, ALICE, 5).is_err());
    let (to, _) = twin(&mut rig, ALICE, 2).unwrap();
    assert_eq!(to, at(&rig, 2, [6, FLOOR, 9]));
    assert_eq!(rig.registry.place_of(ALICE), Some(to));
    assert!(matches!(
        twin(&mut rig, ALICE, 3),
        Err(WorldError::Cornerstone(CornerstoneRejection::TooSoon))
    ));
    rig.wait(400_000);
    assert_eq!(rig.pockets(), [2], "without any door to it");
    rig.lay(2, &door([4, FLOOR, 4]));
    rig.wait(200);
    let back = rig.through(2, 0);
    rig.cross(ALICE, back).unwrap();
    assert_eq!(rig.space(ALICE), Space::World);
    // From the pocket to the home, by the same way.
    let through = rig.through(0, 0);
    rig.cross(ALICE, through).unwrap();
    let (to, _) = twin(&mut rig, ALICE, 0).unwrap();
    assert_eq!(rig.instance().sim.space_at(to.to_array()), Space::World);
}

/// A slot she never used has the starter build in it as she is taken there, once: one she emptied,
/// or cleared, stays as she left it, and without a starter build it is an empty lot.
#[test]
fn a_slot_never_used_has_the_starter_build() {
    let hut = [3, FLOOR, 12];
    let stone = Block::Palette(BlockId(3));
    let index = crate::geom::linear_index(hut.map(|v| v as u32), LOT_DIMS);
    let build = crate::cornerstone_file::LotBuild {
        voxels: [(index, stone)].into(),
        ..Default::default()
    };
    let mut rig = Rig::new();
    rig.lay(0, &door([4, FLOOR, 4]));
    rig.settle();
    let twin = |rig: &mut Rig, slot| {
        rig.now += Duration::from_secs(2);
        let now = rig.now;
        rig.registry
            .lay_twin(&mut rig.store, ALICE, slot, now)
            .unwrap();
        rig.instance().block_at(rig.cell(slot, hut))
    };
    assert_eq!(twin(&mut rig, 1), Block::Air);
    let start = crate::new_start::NewStart {
        cornerstone: Some(build),
        ..crate::new_start::NewStart::builtin().clone()
    };
    rig.registry.set_new_start(Some(start));
    assert_eq!(twin(&mut rig, 2), stone);

    // She breaks it, and it stays broken; the one cleared stays cleared.
    let at = rig.cell(2, hut);
    let instance = rig.registry.instance_mut(rig.world).unwrap();
    instance
        .edit(ALICE, at, Block::Air, EditCause::Place)
        .unwrap();
    assert_eq!(twin(&mut rig, 3), stone);
    let now = rig.now;
    (rig.registry)
        .clear_cornerstone_slot(&mut rig.store, ALICE, 3, now)
        .unwrap();
    rig.now += Duration::from_secs(30);
    rig.registry.tick(rig.now);
    for slot in rig.pockets() {
        (rig.registry)
            .close_pocket(&mut rig.store, rig.alice, slot)
            .unwrap();
    }
    rig.go(ALICE, rig.before_home());
    for slot in [2, 3] {
        assert_eq!(twin(&mut rig, slot), Block::Air, "{slot}");
    }
}

/// The owner is told the shapes in all its slots, how many there are of each and where the slots
/// are; whoever enters is told that linked slots are in use, and of the doors about it.
#[test]
fn the_owner_is_told_its_shapes() {
    let mut rig = Rig::new();
    rig.lay(0, &door([4, FLOOR, 4]));
    rig.lay(1, &door([9, FLOOR + 1, 9]));
    rig.lay(4, &boot([1, FLOOR, 1]));
    let events = rig.settle();
    let shapes = |events: &[Outgoing], who: SessionId| -> Vec<OwnShapes> {
        let to = events.iter().filter(|out| out.to == who);
        to.filter_map(|out| match &out.event {
            WorldEvent::Shapes(shapes) => Some((**shapes).clone()),
            _ => None,
        })
        .collect()
    };
    let told = shapes(&events, ALICE).pop().unwrap();
    use Stands::{Away, Home, Pocket};
    assert_eq!(told.stands, [Home, Pocket, Away, Away, Away]);
    let alike: Vec<(u8, usize)> = told
        .shapes
        .iter()
        .map(|own| (own.slot, own.alike))
        .collect();
    assert_eq!(alike, [(0, 2), (1, 2), (4, 1)]);
    assert_eq!(told.shapes[1].opening.corner, [9, FLOOR + 1, 9]);
    assert!(shapes(&events, BOB).is_empty());
    // Bob comes back: that they are in use, and the doors.
    rig.registry.leave(&mut rig.store, BOB).unwrap();
    let bob = rig.bob;
    let entered = rig.join(BOB, bob, true);
    assert_eq!(shapes(&entered, BOB), [OwnShapes::default()]);
    let doors = |out: &&Outgoing| matches!(&out.event, WorldEvent::Doors { lot, doors } if *lot == HOME && doors.len() == 1);
    assert_eq!(entered.iter().filter(doors).count(), 1);
    // One of the original client is told nothing of it all.
    rig.registry.leave(&mut rig.store, BOB).unwrap();
    let mut entered = rig.join(BOB, bob, false);
    rig.turn(0, &door([4, FLOOR, 4])[..2], false);
    entered.extend(rig.settle());
    assert!(
        entered
            .iter()
            .all(|out| out.to != BOB || !is_ours(&out.event))
    );
}

/// Without linked slots nothing of all this is there: no build stands behind another, and nobody
/// is told anything, whatever its client knows.
#[test]
fn without_linked_slots_nothing_is_told_or_done() {
    let mut content = (*content()).clone();
    content.linked_slots = false;
    let mut rig = Rig::of(Arc::new(content), 0);
    rig.lay(0, &door([4, FLOOR, 4]));
    rig.lay(1, &door([4, FLOOR, 4]));
    let mut events = rig.settle();
    rig.registry.leave(&mut rig.store, BOB).unwrap();
    let bob = rig.bob;
    events.extend(rig.join(BOB, bob, true));
    events.extend(rig.settle());
    events.extend(rig.claim(ALICE, [HOME[0] + 32, HOME[1]]));
    assert!(!events.is_empty() && events.iter().all(|out| !is_ours(&out.event)));
    assert!(rig.pockets().is_empty() && rig.doors(0).is_empty());
    let twin = rig.registry.lay_twin(&mut rig.store, ALICE, 1, rig.now);
    assert!(twin.is_err());
}

/// Whether `event` is one of those only clients that know portals are told.
fn is_ours(event: &WorldEvent) -> bool {
    use WorldEvent as E;
    matches!(
        event,
        E::Doors { .. } | E::Shapes(_) | E::LooksInto { .. } | E::PlayerCrossed { .. }
    )
}
