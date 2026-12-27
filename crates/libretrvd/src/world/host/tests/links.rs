//! Linked cornerstone slots through the world host (`libretrv_world::links`): what clients that know
//! portals are told and others are not, how a crossing is held against the way there, and what
//! comes of a client that was sent back.

use super::hub_dressing::teleport_of;
use super::*;
use libretrv_codec::portals::{self, State};
use libretrv_content::portals::{PANE, PANE_ITEM, Portals};
use libretrv_content::tables::{ItemCatalog, ItemDef, PlaceableItem, PlaceableItems};
use libretrv_world::{ItemStack, PlotSpec};

use crate::world::content::CapturedPlot;

const ORIGIN: [i32; 2] = [96, 64];
const FLOOR: i32 = 41;
const ALICE: u64 = 1;
const BOB: u64 = 2;
/// One of the original client.
const CAROL: u64 = 3;

/// Content whose bag holds portal panes.
pub(super) fn content() -> Arc<libretrv_world::WorldContent> {
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    let pane = PlaceableItem {
        path: PANE_ITEM.into(),
        material: PANE,
        places: None,
        record: Vec::new(),
    };
    let blocks = std::mem::take(&mut content.blocks);
    content.blocks = blocks
        .with_items(&PlaceableItems { items: vec![pane] })
        .unwrap();
    let item = ItemDef {
        category: "Blocks".into(),
        stackable: true,
        placement_rules: libretrv_world::placement_rules::CORNERSTONE_ONLY,
        places_instead: Some(PANE),
        ..ItemDef::new(PANE_ITEM)
    };
    content.items = ItemCatalog::from_items(vec![item]).into();
    content.linked_slots = true;
    Arc::new(content)
}

struct Linked {
    f: Fixture,
    alice: AccountId,
    out: HashMap<u64, OutboxReader>,
    now: Instant,
}

impl Linked {
    /// A streamed hub of one lot, Alice's cornerstone on it; she and Bob have clients that know
    /// portals, Carol has the original.
    fn new() -> Self {
        let plot = CapturedPlot {
            spec: PlotSpec {
                origin: ORIGIN,
                floor: FLOOR,
                facing: 0,
            },
            sign: None,
            claimed: false,
        };
        let content = content();
        let (entry, _) = synthetic().with_plots(&[plot]);
        let model = columns::HubModel::from_entry(&columns::tests::sample_entry()).unwrap();
        let block_entities = model.block_entities();
        let terrain = model.terrain(&content.blocks).unwrap();
        let map = Some(MapStream {
            terrain,
            block_entities,
            settings: Some(MapStreamSettings::default()),
            objects: Vec::new(),
        });
        let mut f = Fixture::start_with_content(map, Arc::new(entry), None, FIRST_ID, content);
        let knows = vec![Portals::builtin().name()];
        f.known = HashMap::from([(ALICE, knows.clone()), (BOB, knows)]);
        let mut linked = Self {
            alice: f.account("Alice"),
            f,
            out: HashMap::new(),
            now: Instant::now(),
        };
        let others = ["Bob", "Carol"].map(|name| linked.f.account(name));
        linked.join(ALICE, linked.alice);
        linked.join(BOB, others[0]);
        linked.join(CAROL, others[1]);
        let hub = linked.f.host.registry().instance(linked.f.hub).unwrap();
        let id = hub.plots().next().unwrap().id;
        linked
            .f
            .host
            .claim_plot(&mut linked.f.store, SessionId(ALICE), id)
            .unwrap();
        linked.now += Duration::from_secs(30);
        linked.think(0);
        let panes = [ItemStack::new(PANE_ITEM, 200)];
        let by = (Actor::server(), "inventory.grant");
        let alice = linked.alice;
        (linked.f.host)
            .grant_items(&mut linked.f.store, by.0, by.1, alice, &panes, "test")
            .unwrap();
        linked
    }

    fn join(&mut self, session: u64, account: AccountId) {
        let (out, _) = self.f.join(session, account, 40 + session);
        self.out.insert(session, out);
        let at = [
            ORIGIN[0] as f32 - 4.0 - session as f32,
            FLOOR as f32,
            ORIGIN[1] as f32 + 8.5,
        ];
        self.f.moved(session, at);
    }

    /// `ms` on, the host thinks.
    fn think(&mut self, ms: u64) {
        self.now += Duration::from_millis(ms);
        self.f.host.think(&mut self.f.store, self.now);
    }

    fn told(&mut self, session: u64) -> Vec<RawMessage> {
        drain(self.out.get_mut(&session).unwrap())
    }

    /// The doors `messages` tell last of each lot.
    fn doors(messages: &[RawMessage]) -> BTreeMap<[i32; 2], Vec<portals::Door>> {
        let doors = messages.iter().filter_map(portals::Doors::from_raw);
        doors.map(|told| (told.lot, told.doors)).collect()
    }

    fn place(&self, session: u64) -> [f32; 3] {
        let at = self.f.host.registry().place_of(SessionId(session));
        at.unwrap().to_array()
    }

    /// Alice lays a door of 2 by 2 on the lot whose column is at `lot`, its floor at `floor`.
    fn lay(&mut self, lot: [i32; 2], floor: i32) {
        for (along, up) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let pos = [lot[0] + 6 + along, floor + up, lot[1] + 6];
            let request = BuildRequest::Place {
                pos,
                item: bytes::Bytes::from_static(PANE_ITEM.as_bytes()),
                to: None,
                // Turned about: one goes through along z as unturned.
                tool: build::tool_bits(0, 2),
            };
            let session = SessionId(ALICE);
            self.f
                .host
                .build(&mut self.f.store, session, request, self.now);
        }
    }

    fn held(&self) -> u64 {
        let inventory = self.f.host.registry.inventory(SessionId(ALICE));
        inventory.unwrap().count_of(PANE_ITEM)
    }

    /// Alice's home and her slot 1 linked by a door, everybody outside: the door's end at home, the
    /// one in the pocket, and the pocket's lot.
    fn open() -> (Self, portals::Door, portals::Door, [i32; 2]) {
        let mut l = Self::new();
        l.f.moved(
            ALICE,
            [ORIGIN[0] as f32 + 7.0, FLOOR as f32, ORIGIN[1] as f32 + 9.5],
        );
        l.lay(ORIGIN, FLOOR);
        l.f.host.lay_twin(&mut l.f.store, SessionId(ALICE), 1);
        l.finish(ALICE);
        let stands = l.f.host.registry().instance(l.f.hub).unwrap();
        let pocket = stands.plots().find(|plot| plot.pocket).unwrap().spec;
        l.lay(pocket.origin, pocket.floor);
        for _ in 0..4 {
            l.think(200);
        }
        let told = Self::doors(&l.told(ALICE));
        let [home, there] = [ORIGIN, pocket.origin].map(|lot| told[&lot][0].clone());
        l.f.host
            .cross(SessionId(ALICE), Self::through(&there, 0.1), l.now, false);
        l.think(200);
        assert!(ours(&l.told(CAROL)).is_empty(), "doors laid beside her");
        for session in [ALICE, BOB, CAROL] {
            l.told(session);
            drain_frames(l.f.maps.get_mut(&session).unwrap());
        }
        (l, home, there, pocket.origin)
    }

    /// What a client says that went through `door` at its lowest cell and is `beyond` its middle.
    fn through(door: &portals::Door, beyond: f32) -> portals::Cross {
        let State::Open { leads, .. } = door.state else {
            panic!("{door:?}")
        };
        let [x, y, z] = door.opening.corner.map(|v| v as f32);
        portals::Cross {
            door: door.id,
            place: leads.place([x + 0.5, y, z + 0.5 + beyond]),
            velocity: [0.0, 0.0, 4.0],
            yaw: 0.0,
            pitch: 0.0,
        }
    }

    fn cross(&mut self, session: u64, cross: portals::Cross) {
        self.f
            .host
            .cross(SessionId(session), cross, self.now, false);
    }

    /// `session`'s client says it is where it was sent.
    fn finish(&mut self, session: u64) {
        let at = self.place(session);
        self.f.host.teleport_finished(SessionId(session), Some(at));
    }

    /// `session` walks to `to`, in steps its speed allows.
    fn moves(&mut self, session: u64, to: [f32; 3]) {
        let gate = TickGate::default();
        let mut tick = gate.tick(SessionId(session), &update(to)).unwrap();
        tick.arrived = self.now;
        self.f.host.tick(tick);
    }

    /// Before the door at home, on its far side from its fixed one or not.
    fn before(&self, by: f32) -> [f32; 3] {
        let [x, z] = ORIGIN.map(|v| v as f32 + 6.5);
        [x, FLOOR as f32, z + by]
    }

    fn strikes(&self, session: u64) -> u32 {
        self.f.host.move_strikes(SessionId(session))
    }
}

fn teleports(messages: &[RawMessage]) -> Vec<[f32; 3]> {
    let each = messages.iter().map(std::slice::from_ref);
    each.filter_map(teleport_of).collect()
}

/// Every message of ours among `messages`, by its type.
fn ours(messages: &[RawMessage]) -> Vec<u32> {
    let types = messages.iter().map(|message| message.type_id);
    types.filter(|id| id >> 16 == 0x5256).collect()
}

/// The owner lays a shape, is taken into another slot to lay its twin, and walks back through: the
/// panes leave its bag, and the clients that know portals are told of the doors.
#[test]
fn an_owner_links_two_slots() {
    let (mut l, home, there, lot) = Linked::open();
    assert_eq!(l.held(), 200 - 8);
    assert_eq!(
        (home.alike.as_slice(), there.alike.as_slice()),
        (&[0, 1][..], &[0, 1][..])
    );
    let State::Open {
        to,
        leads,
        lot: far,
    } = home.state
    else {
        panic!("{home:?}")
    };
    assert_eq!((to, far, leads.turns()), (1, lot, 0));
    assert_eq!(
        leads.back(),
        match there.state {
            State::Open { leads, .. } => leads,
            other => panic!("{other:?}"),
        }
    );
    assert!(l.place(ALICE)[0] < 1000.0, "she is home");
    assert_eq!(l.strikes(ALICE), 0);
    // In another cornerstone's place or on open ground no pane is laid: the cell comes back.
    let laid = l.held();
    l.moves(
        ALICE,
        [ORIGIN[0] as f32 - 3.0, FLOOR as f32, ORIGIN[1] as f32 + 9.5],
    );
    l.lay([ORIGIN[0] - 16, ORIGIN[1]], FLOOR);
    assert_eq!(l.held(), laid);
    let back = drain_frames(l.f.maps.get_mut(&ALICE).unwrap());
    assert!(!back.is_empty());
}

/// Who holds a lot's column is told of its doors and looks through them, who has the original
/// client is told nothing of any of it: to her Bob is gone as he steps in, and back as he steps out.
#[test]
fn only_clients_that_know_portals_are_told() {
    let (mut l, home, there, lot) = Linked::open();
    // Somebody new enters: linked slots are in use, and the doors about.
    let dave = l.f.account("Dave");
    l.f.known.insert(4, vec![Portals::builtin().name()]);
    let (out, entered) = l.f.join(4, dave, 44);
    l.out.insert(4, out);
    let shapes: Vec<_> = entered
        .iter()
        .filter_map(portals::Shapes::from_raw)
        .collect();
    assert_eq!(
        shapes,
        [portals::Shapes {
            stands: vec![0; 5],
            shapes: vec![]
        }]
    );
    l.f.moved(4, l.before(-3.0));
    l.think(200);
    l.think(200);
    let told = l.told(4);
    let doors = Linked::doors(&[entered, told.clone()].concat());
    assert_eq!(doors[&ORIGIN], std::slice::from_ref(&home));
    assert_eq!(
        doors[&lot],
        std::slice::from_ref(&there),
        "with the pocket's column"
    );
    let looks: Vec<_> = told.iter().filter_map(portals::Looks::from_raw).collect();
    assert_eq!(looks, [portals::Looks { lots: vec![lot] }]);

    l.moves(BOB, l.before(-1.0));
    for session in [ALICE, BOB, CAROL, 4] {
        l.told(session);
    }
    l.cross(BOB, Linked::through(&home, 0.1));
    let bob = 40 + BOB;
    let crossed = |messages: &[RawMessage]| -> Vec<u64> {
        let crossed = messages.iter().filter_map(portals::Crossed::from_raw);
        crossed.map(|crossed| crossed.entity).collect()
    };
    let gone = |messages: &[RawMessage]| -> Vec<u64> {
        messages
            .iter()
            .filter_map(reading::parse_player_removed)
            .collect()
    };
    // Those before the door see him go on inside.
    for session in [ALICE, 4] {
        let told = l.told(session);
        assert_eq!(
            (crossed(&told), gone(&told)),
            (vec![bob], vec![]),
            "{session}"
        );
    }
    let told = l.told(CAROL);
    assert_eq!((ours(&told), gone(&told)), (vec![], vec![bob]));
    assert!(
        teleports(&l.told(BOB)).is_empty(),
        "his client is there already"
    );
    let inside = l.place(BOB);
    l.now += Duration::from_millis(200);
    l.moves(BOB, [inside[0] + 0.5, inside[1], inside[2] + 0.5]);
    assert!(!l.told(ALICE).is_empty() && l.told(CAROL).is_empty());
    l.cross(BOB, Linked::through(&there, 0.1));
    let told = l.told(CAROL);
    let full = |message: &&RawMessage| message.type_id == wire::WorldPlayerFullData::TYPE_ID;
    assert_eq!((ours(&told), told.iter().filter(full).count()), (vec![], 1));
    assert_eq!(l.strikes(BOB), 0);
}

/// A crossing from where nobody can have come from in the time is refused, as is one beside the
/// shape or through a door that is no more: the player is sent back, and until its client says it
/// is there, nothing it does counts, for or against it.
#[test]
fn a_crossing_that_cannot_be_is_sent_back() {
    let (mut l, home, there, _) = Linked::open();
    let start = [
        ORIGIN[0] as f32 - 60.0,
        FLOOR as f32,
        ORIGIN[1] as f32 + 8.5,
    ];
    // Off at some distance, as a client that moves itself there says.
    l.f.host
        .teleport(l.f.host.members[&SessionId(BOB)].account, start);
    l.now += Duration::from_secs(10);
    l.moves(BOB, start);
    l.told(BOB);
    l.now += Duration::from_millis(200);
    l.cross(BOB, Linked::through(&home, 0.1));
    assert_eq!(l.place(BOB), start);
    assert_eq!(teleports(&l.told(BOB)), [start]);
    // Its client goes on from beyond the door, then on this side: neither counts, nor is a strike.
    let State::Open { leads, .. } = home.state else {
        panic!()
    };
    for (n, at) in [leads.place(l.before(2.0)), l.before(3.0), l.before(-4.0)]
        .into_iter()
        .enumerate()
    {
        l.now += Duration::from_millis(200);
        l.moves(BOB, at);
        l.cross(BOB, Linked::through(&home, 0.1));
        assert_eq!((l.place(BOB), l.strikes(BOB)), (start, 0), "{n}");
        assert!(teleports(&l.told(BOB)).is_empty());
    }
    // It says that another teleport ended: still nothing. It is told again after two seconds.
    l.f.host.teleport_finished(SessionId(BOB), Some([0.0; 3]));
    l.now += Duration::from_secs(2);
    l.moves(BOB, l.before(-4.0));
    assert_eq!(
        (l.place(BOB), teleports(&l.told(BOB))),
        (start, vec![start])
    );
    l.finish(BOB);
    l.now += Duration::from_millis(200);
    l.moves(BOB, [start[0] + 1.0, start[1], start[2]]);
    assert_eq!((l.place(BOB)[0], l.strikes(BOB)), (start[0] + 1.0, 0));

    // Before the door, but beside the shape, through one there is not, and from the wrong space.
    let near = l.before(-1.0);
    l.f.host
        .teleport(l.f.host.members[&SessionId(BOB)].account, near);
    l.now += Duration::from_secs(10);
    l.moves(BOB, near);
    l.told(BOB);
    let mut beside = Linked::through(&home, 0.1);
    beside.place[0] += 3.0;
    let mut none = Linked::through(&home, 0.1);
    none.door += 1000;
    for cross in [beside, none, Linked::through(&there, 0.1)] {
        l.cross(BOB, cross);
        assert_eq!(
            (l.place(BOB), teleports(&l.told(BOB))),
            (near, vec![near]),
            "{cross:?}"
        );
        l.finish(BOB);
    }
    l.cross(BOB, Linked::through(&home, 0.1));
    assert!(l.place(BOB)[0] > 1000.0);
    assert_eq!(l.strikes(BOB), 0);
}

/// A line that stalled brings its crossings in one lump: as many as are saved up go through, and
/// where the rest is refused the player stays on the side it is on.
#[test]
fn a_stalled_line_brings_a_lump() {
    let (mut l, home, there, _) = Linked::open();
    l.moves(BOB, l.before(-1.0));
    l.now += Duration::from_secs(5);
    l.told(BOB);
    for n in 0..60 {
        let door = if n % 2 == 0 { &home } else { &there };
        // To and fro: in from the one side, out by the same.
        let beyond = if n % 2 == 0 { 0.1 } else { -0.1 };
        l.cross(BOB, Linked::through(door, beyond));
    }
    assert!(l.place(BOB)[0] < 1000.0, "48 is an even number");
    assert_eq!(teleports(&l.told(BOB)).len(), 1);
    assert_eq!(l.strikes(BOB), 0);
    l.finish(BOB);
    l.now += Duration::from_secs(1);
    l.cross(BOB, Linked::through(&home, 0.1));
    assert!(l.place(BOB)[0] > 1000.0);
}

/// Two people on slow lines, 100 and 200 ms one way: each goes through in its own time and is seen
/// to; a pane broken while a step is on its way lets that step count, one a second later not.
#[test]
fn slow_lines_go_through_all_the_same() {
    for delay in [100, 200] {
        let (mut l, home, there, lot) = Linked::open();
        // Both walk to the door, 4 blocks a second, a move each 200 ms, and arrive a line's way
        // later.
        for n in 0..5 {
            let at = |by: f32| l.before(-4.0 + 0.8 * n as f32 + by);
            let (alice, bob) = (at(0.0), at(-0.8));
            l.now += Duration::from_millis(200);
            l.moves(ALICE, alice);
            l.moves(BOB, bob);
        }
        for session in [ALICE, BOB, CAROL] {
            l.told(session);
        }
        l.cross(ALICE, Linked::through(&home, 0.05));
        l.think(200);
        let inside = l.place(ALICE);
        l.moves(ALICE, [inside[0], inside[1], inside[2] + 0.8]);
        // He is still on this side as the pane goes, and steps through before he hears.
        let pane = BuildRequest::Destroy {
            pos: home.opening.corner,
        };
        let pane2 = BuildRequest::Destroy {
            pos: there.opening.corner,
        };
        for pane in [pane, pane2] {
            let alice = SessionId(ALICE);
            l.f.host.build(&mut l.f.store, alice, pane, l.now);
        }
        l.think(40);
        let told = Linked::doors(&l.told(BOB));
        assert!(
            told.values()
                .flatten()
                .all(|door| !matches!(door.state, State::Open { .. }))
        );
        l.now += Duration::from_millis(2 * delay);
        l.cross(BOB, Linked::through(&home, 0.05));
        assert!(l.place(BOB)[0] > 1000.0, "{delay}");
        assert!(teleports(&l.told(BOB)).is_empty());
        assert_eq!((l.strikes(ALICE), l.strikes(BOB)), (0, 0));
        // Back out: that door closed too long ago.
        l.now += Duration::from_millis(1100);
        let there_now = l.place(BOB);
        l.cross(BOB, Linked::through(&there, 0.05));
        assert_eq!(l.place(BOB), there_now);
        assert_eq!(teleports(&l.told(BOB)), [there_now]);
        assert!(
            l.f.host.registry().sees(SessionId(ALICE), SessionId(BOB)),
            "{lot:?}"
        );
    }
}

/// The key leads out of a pocket from anywhere in it, and so does the lot's plot; both to where
/// one went in, and nowhere for who is in none.
#[test]
fn a_pocket_has_ways_out() {
    let (mut l, home, _, lot) = Linked::open();
    let before = l.before(-1.0);
    l.moves(BOB, before);
    l.cross(BOB, Linked::through(&home, 0.1));
    l.told(BOB);
    assert!(l.f.host.go_outside(SessionId(BOB)));
    assert_eq!(l.place(BOB), before);
    assert_eq!(teleports(&l.told(BOB)), [before]);
    assert!(!l.f.host.go_outside(SessionId(BOB)));
    // One of the original client that an admin took in there uses the plot.
    let entered =
        l.f.host
            .registry
            .enter_pocket(SessionId(CAROL), l.alice, 1, l.now);
    let (to, events) = entered.unwrap();
    l.f.host.route(events, None);
    l.f.host.send_burst(SessionId(CAROL), to.to_array());
    let hub = l.f.host.registry().instance(l.f.hub).unwrap();
    let plots: Vec<_> = hub.plots().collect();
    let pocket = plots
        .iter()
        .find(|plot| plot.spec.origin == lot)
        .unwrap()
        .id;
    let subject = i64::try_from(pocket.0).unwrap();
    assert!(
        l.f.host
            .claim_on_wire(&mut l.f.store, SessionId(CAROL), subject)
    );
    assert!(l.place(CAROL)[0] < 1000.0);
    // From outside it is no plot to claim.
    assert!(
        !l.f.host
            .claim_on_wire(&mut l.f.store, SessionId(CAROL), subject)
    );
}

/// A client that moves into the corner without a word of a door is sent back from there, always.
#[test]
fn nobody_moves_into_a_pocket() {
    let (mut l, home, _, _) = Linked::open();
    l.moves(BOB, l.before(-1.0));
    let stood = l.place(BOB);
    let beyond = Linked::through(&home, 1.0).place;
    l.f.host
        .members
        .get_mut(&SessionId(BOB))
        .unwrap()
        .moves
        .sent = None;
    l.told(BOB);
    l.now += Duration::from_millis(200);
    l.moves(BOB, beyond);
    assert_eq!(
        (l.place(BOB), teleports(&l.told(BOB))),
        (stood, vec![stood])
    );
    assert_eq!(l.strikes(BOB), 0);
}

/// The item's own rule lets it lie in a club's world too; the server doesn't: the cell goes back to
/// who placed it, as after any refused placement, and the pane stays in the bag.
#[test]
fn a_club_world_takes_no_panes() {
    use super::clubs::{MEMBER, beside_spawn, clubs_fixture_over, join_in};

    let (mut f, [_, member, _], _, world, _) = clubs_fixture_over(content());
    let _line = join_in(&mut f, world, MEMBER, member);
    let session = SessionId(MEMBER);
    let panes = [ItemStack::new(PANE_ITEM, 2)];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            member,
            &panes,
            "test",
        )
        .unwrap();
    let (pos, _) = beside_spawn(&f, world, 2);
    let plain = {
        let blocks = &f.host.registry().content().blocks;
        Block::Palette(blocks.ids_of_path(tables::PLACEHOLDER_BLOCKS[2])[0])
    };
    drain_frames(f.maps.get_mut(&MEMBER).unwrap());
    let place = BuildRequest::Place {
        pos: pos.to_array(),
        item: bytes::Bytes::from_static(PANE_ITEM.as_bytes()),
        to: None,
        tool: 0,
    };
    f.host.build(&mut f.store, session, place, Instant::now());
    let back: Vec<_> = (changed(&mut f, MEMBER).iter())
        .map(|(at, cell)| (*at, cell.kind))
        .collect();
    assert_eq!(back, [(pos.to_array(), 0)]);
    let bag = f.host.registry.inventory(session).unwrap();
    assert_eq!(bag.count_of(PANE_ITEM), 2);
    // Any other glass lies there.
    f.host.registry.edit_block(session, pos, plain).unwrap();
}

/// `cornerstone.pocket` has a puppet, which has no client, go through a door, and says so where it
/// can't: no such door, or a client that knows none.
#[test]
fn an_admin_has_a_puppet_go_through() {
    use libretrv_admin::PocketAction;

    let (mut l, home, _, lot) = Linked::open();
    let dev = l.f.account("Dev");
    let seat = Seat::Puppet { visible: true };
    let (out, _) = l.f.join_seat(5, dev, 45, seat);
    l.out.insert(5, out);
    let carol = l.f.account("Carol");
    let cross = |l: &mut Linked, account, door| {
        let how = (None, Some(door));
        let host = &mut l.f.host;
        host.pocket(&mut l.f.store, (account, l.alice), PocketAction::Cross, how)
    };
    assert!(cross(&mut l, dev, home.id + 100).is_err() && cross(&mut l, carol, home.id).is_err());
    cross(&mut l, dev, home.id).unwrap();
    let there = l.place(5).map(|v| v.floor() as i32);
    assert_eq!(libretrv_world::column_origin(there[0], there[2]), lot);
}

/// Panes laid onto panes turn them, for nothing: of a dragged line only what was empty costs any,
/// and everybody sees the new faces. One that comes beside others takes their front, one turned
/// round takes them along; laid the same way once more nothing happens. A stranger turns none, and
/// with a key an owner turns a few shapes a second and no more.
#[test]
fn a_pane_is_turned_where_it_lies() {
    let mut l = Linked::new();
    let home = [ORIGIN[0] as f32 + 7.0, FLOOR as f32, ORIGIN[1] as f32 + 9.5];
    l.f.moved(ALICE, home);
    l.lay(ORIGIN, FLOOR);
    let held = l.held();
    let [x, z] = [ORIGIN[0] + 6, ORIGIN[1] + 6];
    let drag = |l: &mut Linked, who, turn| {
        let request = BuildRequest::Place {
            pos: [x, FLOOR, z],
            item: bytes::Bytes::from_static(PANE_ITEM.as_bytes()),
            to: Some([x + 2, FLOOR, z]),
            tool: build::tool_bits(0, turn),
        };
        for session in [ALICE, BOB] {
            drain_frames(l.f.maps.get_mut(&session).unwrap());
        }
        l.f.host
            .build(&mut l.f.store, SessionId(who), request, l.now);
    };
    let seen = |l: &mut Linked, who| -> Vec<([i32; 3], u32)> {
        let cells = changed(&mut l.f, who).into_iter();
        let mut cells: Vec<_> = cells.map(|(at, cell)| (at, cell.data >> 27 & 3)).collect();
        cells.sort_unstable();
        cells
    };
    let row = |turn| [0, 1, 2].map(|along| ([x + along, FLOOR, z], turn));
    drag(&mut l, ALICE, 1);
    assert_eq!(seen(&mut l, BOB), row(1));
    assert_eq!(seen(&mut l, ALICE), row(1));
    assert_eq!(l.held(), held - 1, "for the third cell alone");
    drag(&mut l, ALICE, 3);
    assert_eq!(seen(&mut l, BOB), row(3), "each for itself");
    // Side by side under the two that still have their front to 2.
    drag(&mut l, ALICE, 0);
    assert_eq!(seen(&mut l, BOB), row(2));
    let all = |turn| -> Vec<([i32; 3], u32)> {
        let above = [0, 1].map(|along| ([x + along, FLOOR + 1, z], turn));
        let mut all = [&row(turn)[..], &above].concat();
        all.sort_unstable();
        all
    };
    drag(&mut l, ALICE, 0);
    assert_eq!((seen(&mut l, BOB), seen(&mut l, ALICE).len()), (all(0), 7));
    drag(&mut l, ALICE, 0);
    assert_eq!((seen(&mut l, BOB), l.held()), (vec![], held - 1));

    let bob = l.f.account("Bob");
    let panes = [ItemStack::new(PANE_ITEM, 5)];
    (l.f.host)
        .grant_items(&mut l.f.store, Actor::server(), "test", bob, &panes, "test")
        .unwrap();
    drag(&mut l, BOB, 1);
    assert_eq!(seen(&mut l, ALICE), []);
    let bag = l.f.host.registry.inventory(SessionId(BOB)).unwrap();
    assert_eq!(bag.count_of(PANE_ITEM), 5);
}

/// The key that turns a shape round: all of it, from any of its cells, for its owner alone and
/// within reach, some at once and a few a second.
#[test]
fn a_shape_is_turned_round_with_one_key() {
    let mut l = Linked::new();
    l.f.moved(
        ALICE,
        [ORIGIN[0] as f32 + 7.0, FLOOR as f32, ORIGIN[1] as f32 + 9.5],
    );
    l.lay(ORIGIN, FLOOR);
    let held = l.held();
    let cell = [ORIGIN[0] + 7, FLOOR + 1, ORIGIN[1] + 6];
    let turn = |l: &mut Linked, who, cell| {
        drain_frames(l.f.maps.get_mut(&BOB).unwrap());
        l.f.host.turn_shape(SessionId(who), cell, l.now);
        let seen = changed(&mut l.f, BOB).into_iter();
        let turns: Vec<u32> = seen.map(|(_, cell)| cell.data >> 27 & 3).collect();
        turns
    };
    assert_eq!(turn(&mut l, ALICE, cell), [0; 4]);
    assert_eq!(turn(&mut l, ALICE, cell), [2; 4]);
    // Not by Bob, who gets the one cell back; nor from afar, nor where no pane is.
    assert_eq!(turn(&mut l, BOB, cell), [2]);
    let far = [cell[0], FLOOR + 40, cell[2]];
    assert_eq!(turn(&mut l, ALICE, far), [0_u32; 0]);
    let ground = [cell[0], FLOOR - 1, cell[2] + 2];
    let solid = |l: &Linked| {
        let hub = l.f.host.registry().instance(l.f.hub).unwrap();
        !hub.block_at(build::block_pos(ground)).is_air()
    };
    assert!(solid(&l));
    assert_eq!(turn(&mut l, ALICE, ground), [0_u32; 0]);
    assert!(solid(&l));
    // Eight are saved up, three of them used.
    let at_once = (0..20).filter(|_| turn(&mut l, ALICE, cell).len() == 4);
    assert_eq!(at_once.count(), 5);
    l.now += Duration::from_millis(1_010);
    let in_a_second = (0..20).filter(|_| turn(&mut l, ALICE, cell).len() == 4);
    assert_eq!(in_a_second.count(), 4);
    assert_eq!(l.held(), held);
}
