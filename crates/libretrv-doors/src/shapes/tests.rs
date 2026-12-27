use super::*;
use crate::Place;

/// Cells of a layer, along it and up.
type Flat = BTreeSet<(i32, i32)>;

/// `flat` as panes of the axis `axis`, its corner at `at`.
fn laid(flat: &Flat, axis: Axis, [x, y, z]: Cell) -> BTreeSet<Cell> {
    let cell = |&(along, up): &(i32, i32)| match axis {
        Axis::Z => [x + along, y + up, z],
        Axis::X => [x, y + up, z + along],
    };
    flat.iter().map(cell).collect()
}

/// `flat` moved so that its least numbers are 0.
fn at_corner(flat: &Flat) -> Flat {
    let least = |of: fn(&(i32, i32)) -> i32| flat.iter().map(of).min().unwrap();
    let (along, up) = (least(|c| c.0), least(|c| c.1));
    flat.iter().map(|c| (c.0 - along, c.1 - up)).collect()
}

/// The slow, obvious way: the groups of `flat` one after the other, each held against the rules as
/// they are written.
fn slowly(flat: &Flat) -> Vec<(Flat, Result<(), Fault>)> {
    let sides = |(a, u): (i32, i32)| [(a + 1, u), (a - 1, u), (a, u + 1), (a, u - 1)];
    let mut groups: Vec<Flat> = flat.iter().map(|&cell| Flat::from([cell])).collect();
    // Two groups that touch are one, until none do.
    'again: loop {
        for one in 0..groups.len() {
            for other in one + 1..groups.len() {
                let touch = groups[one].iter().any(|&cell| {
                    sides(cell)
                        .iter()
                        .any(|beside| groups[other].contains(beside))
                });
                if touch {
                    let other = groups.remove(other);
                    groups[one].extend(other);
                    continue 'again;
                }
            }
        }
        break;
    }
    let checked = groups.into_iter().map(|group| {
        let span = |of: fn(&(i32, i32)) -> i32| {
            let all = || group.iter().map(of);
            (all().min().unwrap(), all().max().unwrap())
        };
        let (along, up) = (span(|c| c.0), span(|c| c.1));
        let small = along.1 - along.0 < 1 || up.1 - up.0 < 1;
        // From every cell without a pane: a walk that never leaves the box about the group must
        // reach its edge.
        let is_shut_in = |start: (i32, i32)| {
            let (mut seen, mut next) = (Flat::from([start]), vec![start]);
            while let Some(at) = next.pop() {
                let (a, u) = at;
                if a <= along.0 || a >= along.1 || u <= up.0 || u >= up.1 {
                    return false;
                }
                let open = sides(at).into_iter().filter(|cell| !group.contains(cell));
                for cell in open.collect::<Vec<_>>() {
                    if seen.insert(cell) {
                        next.push(cell);
                    }
                }
            }
            true
        };
        let mut free = (along.0..=along.1)
            .flat_map(|a| (up.0..=up.1).map(move |u| (a, u)))
            .filter(|cell| !group.contains(cell));
        let read = if small {
            Err(Fault::Small)
        } else if free.any(is_shut_in) {
            Err(Fault::Hole)
        } else {
            Ok(())
        };
        (group, read)
    });
    checked.collect()
}

/// How far to the right each cell is for somebody that stands before the front `front` of a layer and
/// looks at it: who looks along +z has +x at the right, and so on round.
fn to_the_right(front: Front, [x, _, z]: Cell) -> i32 {
    let (dx, dz) = [(0, 1), (1, 0), (0, -1), (-1, 0)][usize::from(front.turns())];
    let look = (-dx, -dz);
    let right = (look.1, -look.0);
    x * right.0 + z * right.1
}

/// Every outline of up to 4 by 4 cells, with each of the four fronts, against the slow way; and what
/// each is known by, told by laying out by hand what one sees from its front.
#[test]
fn every_small_outline_is_read_as_the_rules_say() {
    let mut shapes = 0;
    for bits in 1_u32..1 << 16 {
        let flat: Flat = (0..16)
            .filter(|at| bits >> at & 1 == 1)
            .map(|at| (at % 4, at / 4))
            .collect();
        let slow = slowly(&flat);
        for front in (0..4).map(Front::of_turn) {
            let (axis, at) = (front.axis(), [-3, 60, 7]);
            let cells = laid(&flat, axis, at).into_iter();
            let panes: Panes = cells.map(|cell| (cell, front)).collect();
            assert_eq!(panes.groups.len(), slow.len(), "{flat:?}");
            for (group, expected) in &slow {
                let cells = laid(group, axis, at);
                let read = panes.at(*cells.first().unwrap()).unwrap();
                assert_eq!(read.map(|_| ()), *expected, "{group:?} {front:?}");
                let Ok(opening) = read else { continue };
                shapes += 1;
                assert_eq!(opening.front, front);
                assert_eq!(opening.cells().collect::<BTreeSet<_>>(), cells);
                let seen = cells
                    .iter()
                    .map(|&cell| (to_the_right(front, cell), cell[1]));
                let seen = at_corner(&seen.collect());
                let outline = opening.outline().0;
                let bits = (0..16).flat_map(|up| (0..16).map(move |along| (along, up)));
                let bits = bits.filter(|&(a, u)| outline[u as usize] >> a & 1 == 1);
                assert_eq!(bits.collect::<Flat>(), seen, "{front:?}");
            }
        }
    }
    assert!(shapes > 50_000, "{shapes}");
}

/// The shape one sees as `rows` before its front, that at `front`, its corner at `at`.
fn shape(rows: &[&str], front: u8, at: Cell) -> Opening {
    let front = Front::of_turn(front);
    let wide = rows[0].len() as i32;
    let mut cells = BTreeSet::new();
    for (up, row) in rows.iter().rev().enumerate() {
        for (n, _) in row.char_indices().filter(|(_, c)| *c == '#') {
            // Whichever of the layer's cells is so far to the right.
            let cell = |along| laid(&Flat::from([(along, up as i32)]), front.axis(), at);
            let place = |along| to_the_right(front, *cell(along).first().unwrap());
            let least = (0..wide).map(place).min().unwrap();
            let along = (0..wide).find(|along| place(*along) - least == n as i32);
            cells.append(&mut cell(along.unwrap()));
        }
    }
    read(&cells, front).unwrap()
}

const FLAG: [&str; 4] = ["###", "## ", "#  ", "#  "];
const GALF: [&str; 4] = ["###", " ##", "  #", "  #"];

/// Mirrored and turned shapes are others; the same one is itself wherever it is laid and whichever
/// way it faces, as one sees it from its front.
#[test]
fn a_mirror_image_is_another_shape() {
    for front in 0..4 {
        let flag = shape(&FLAG, front, [0, 0, 0]);
        for other in 0..4 {
            let same = shape(&FLAG, other, [9, 140, 3]);
            assert_eq!(same.outline(), flag.outline(), "{front} {other}");
            for rows in [
                &GALF[..],
                // Upside down, and on its side.
                &["#  ", "#  ", "## ", "###"],
                &["####", "##  ", "#   "],
                &["  ##", "####"],
            ] {
                let another = shape(rows, other, [0, 0, 0]);
                assert_ne!(another.outline(), flag.outline(), "{another:?}");
                assert_eq!(flag.leads_to(&another), None);
            }
        }
        // From behind it is its mirror image: laid the other way round it is another.
        let round = flag.turned_round();
        assert_eq!(round.outline(), shape(&GALF, front, [0, 0, 0]).outline());
        // One that is the same seen from behind is alike either way round.
        let arch = shape(&["###", "# #"], front, [1, 2, 3]);
        assert_eq!(arch.turned_round().outline(), arch.outline());
    }
}

/// Who goes in at the front comes out at the back of the other, going the way that faces, at the
/// cell of the same place in the shape; who goes in at the back comes out at the front; and back the
/// same way.
#[test]
fn a_doorway_leads_in_at_the_front_and_out_at_the_back() {
    let places = [[2, 5, 9], [90, 60, -31], [-14, 5, 3], [3, 90, 40]];
    let faces = |front: Front| -> Place {
        let (x, z) = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][usize::from(front.turns())];
        [x, 0.0, z]
    };
    let against = |way: Place| way.map(|v| -v + 0.0);
    for (one, other) in (0..16).map(|n| (n % 4, n / 4)) {
        let a = shape(&FLAG, one, places[usize::from(one)]);
        let b = shape(&FLAG, other, places[usize::from(other)]);
        let end = a.leads_to(&b).unwrap();
        assert_eq!(end.back().opening, b);
        assert_eq!(b.leads_to(&a).unwrap(), end.back());
        assert_eq!(end.leads.turns(), (4 + other - one) % 4);
        // Into the front is against the way it faces, and out of the back is as well.
        let out = end.leads.way(against(faces(a.front))).map(|v| v + 0.0);
        assert_eq!(out, against(faces(b.front)), "{one} {other}");
        // A step before the front of the one is one behind the back of the other.
        let [x, y, z] = a.corner.map(|v| v as f32 + 0.5);
        let [dx, _, dz] = faces(a.front);
        let before = [x + dx, y, z + dz];
        let there = end.leads.place(before);
        let (across, _) = b.axis().across();
        let side = there[across] - b.middle();
        assert!(
            (side - faces(b.front)[across]).abs() < 1e-4,
            "{one} {other}: {side}"
        );
        let cells: BTreeSet<Cell> = a.cells().map(|cell| end.leads.cell(cell)).collect();
        assert_eq!(cells, b.cells().collect());
    }
}

#[test]
fn each_fault_has_its_name() {
    let fault = |cells: &[Cell], front| read(&cells.iter().copied().collect(), front).unwrap_err();
    let sheet = |wide, high, front: Front| {
        let flat = (0..wide).flat_map(|along| (0..high).map(move |up| (along, up)));
        laid(&flat.collect(), front.axis(), [3, 7, -5])
    };
    for front in (0..4).map(Front::of_turn) {
        let of = |wide, high| read(&sheet(wide, high, front), front).map(|_| ());
        assert_eq!([of(1, 1), of(5, 1), of(1, 5)], [Err(Fault::Small); 3]);
        assert_eq!([of(17, 2), of(2, 17)], [Err(Fault::Large); 2]);
        assert_eq!([of(2, 2), of(16, 16)], [Ok(()); 2]);
    }
    let front = Front::of_turn(2);
    let layer = sheet(3, 3, front);
    let ring: Vec<Cell> = (layer.iter().copied())
        .filter(|cell| *cell != [4, 8, -5])
        .collect();
    assert_eq!(fault(&ring, front), Fault::Hole);
    // Shut in but for a corner, past which one can't get side by side.
    let leaky: Vec<Cell> = (ring.iter().copied())
        .filter(|cell| *cell != [3, 7, -5])
        .collect();
    assert_eq!(fault(&leaky, front), Fault::Hole);
    // A bay open to the top.
    let bay = ring.iter().copied().filter(|cell| *cell != [4, 9, -5]);
    assert!(read(&bay.collect(), front).is_ok());
}

/// Two by two panes that face `front`.
fn door(at: Cell, front: u8) -> impl Iterator<Item = (Cell, Front)> {
    let front = Front::of_turn(front);
    let flat = Flat::from([(0, 0), (1, 0), (0, 1), (1, 1)]);
    let cells = laid(&flat, front.axis(), at).into_iter();
    cells.map(move |cell| (cell, front))
}

/// Panes that touch side by side in their layer are one group, also where they were laid from the
/// two sides of it. Those that meet at an edge or a corner are two, and so are those of the next
/// layer, facing alike or back to back, and those round a corner.
#[test]
fn touching_shapes_are_one() {
    let sizes = |other: Cell, front| {
        let panes: Panes = door([0, 0, 0], 0).chain(door(other, front)).collect();
        let shapes = panes.shapes().into_iter();
        shapes.map(|shape| shape.mask.size()).collect::<Vec<_>>()
    };
    let two = [(2, 2); 2];
    for front in [0, 2] {
        assert_eq!(sizes([3, 0, 0], front), two, "a cell between");
        assert_eq!(sizes([2, 0, 0], front), [(4, 2)]);
        assert_eq!(sizes([0, 2, 0], front), [(2, 4)]);
        assert_eq!(sizes([2, 2, 0], front), two, "at a corner");
        for layer in [-1, 1, 2] {
            assert_eq!(sizes([0, 0, layer], front), two, "in layer {layer}");
        }
        // Round a corner, and both sides of one.
        assert_eq!(sizes([2, 0, 0], front + 1), two);
        assert_eq!(sizes([0, 0, 1], front + 1), two);
    }
    // A layer of panes that all face along it is so many columns, each too narrow.
    let mut panes: Panes = door([0, 0, 0], 0).collect();
    for (cell, _) in door([0, 0, 0], 0) {
        assert!(panes.lay(cell, Front::of_turn(3)), "turned");
    }
    assert_eq!((panes.len(), panes.shapes()), (4, Vec::new()));
    assert_eq!(panes.at([1, 1, 0]), Some(Err(Fault::Small)));
}

/// A group has one front: of those that differ in a save the first pane's, of those that a pane
/// joins the first group's, and a pane laid beside takes it. Turned round, all of it is.
#[test]
fn a_group_has_one_front() {
    let fronts =
        |panes: &Panes| -> BTreeSet<u8> { panes.iter().map(|(_, front)| front.turns()).collect() };
    let [ahead, behind] = [0, 2].map(Front::of_turn);
    let of = |low: Front, others: Front| -> Panes {
        let cells = [([0, 0, 0], low), ([1, 0, 0], others), ([0, 1, 0], others)];
        cells.into_iter().collect()
    };
    assert_eq!(fronts(&of(ahead, behind)), [0].into());
    assert_eq!(fronts(&of(behind, ahead)), [2].into());

    let mut panes = of(ahead, ahead);
    assert!(
        panes.lay([1, 1, 0], behind) && !panes.lay([1, 1, 0], ahead),
        "from behind"
    );
    // Also under the first one: it was there before.
    assert!(panes.lay([0, -1, 0], behind));
    assert_eq!(fronts(&panes), [0].into());
    // Another group, joined by a pane between: all take that of the lower.
    assert!(panes.lay([4, 0, 0], behind) && panes.lay([3, 0, 0], behind));
    assert_eq!(fronts(&panes), [0, 2].into());
    assert!(panes.lay([2, 0, 0], behind));
    assert_eq!(fronts(&panes), [0].into());
    assert_eq!(panes.group([4, 0, 0]).count(), 8);
    // One pane turned round turns all, what is broken off keeps its front.
    let before = panes.at([0, 0, 0]).unwrap().unwrap();
    assert!(panes.lay([4, 0, 0], behind));
    assert_eq!(panes.at([0, 0, 0]), Some(Ok(before.turned_round())));
    assert!(panes.take([2, 0, 0]));
    assert_eq!((fronts(&panes), panes.len()), ([2].into(), 7));
}

/// A build has sixteen shapes at most, the lowest; one more counts when one of them goes.
#[test]
fn a_build_has_so_many_shapes() {
    let doors = (0..20).flat_map(|n| door([n % 5 * 3, n / 5 * 3, 0], 2));
    let mut panes: Panes = doors.collect();
    assert_eq!(panes.shapes().len(), MOST_SHAPES);
    let sixteenth = [0, 9, 0];
    assert!(panes.at(sixteenth).unwrap().is_ok());
    assert_eq!(panes.at([3, 9, 0]), Some(Err(Fault::Many)));
    // Three panes are an L, a shape as well, which takes the same room.
    assert!(panes.take([0, 0, 0]));
    assert_eq!(
        panes.at([1, 0, 0]).unwrap().unwrap().mask.0[..2],
        [0b10, 0b11]
    );
    assert_eq!(panes.at([3, 9, 0]), Some(Err(Fault::Many)));
    assert!(panes.take([1, 0, 0]));
    assert_eq!(panes.at([1, 1, 0]), Some(Err(Fault::Small)));
    assert!(panes.at([3, 9, 0]).unwrap().is_ok());
}

/// However panes are laid, turned and taken, the groups are those one finds that looks at them all
/// anew, and those the slow way finds in each layer of each axis, each with one front.
#[test]
fn a_change_reads_what_reading_anew_does() {
    let mut seed = 7_u64;
    let mut dice = |sides: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % sides
    };
    let (mut across, mut round, mut shapes) = (0, 0, 0);
    for _ in 0..40 {
        let mut panes = Panes::default();
        for _ in 0..400 {
            let cell = [dice(4), dice(4), dice(4)].map(|at| at as i32 - 1);
            let (lies, len) = (panes.front(cell), panes.len());
            if dice(5) < 3 {
                let front = Front::of_turn(dice(4) as u8);
                across += usize::from(lies.is_some_and(|lies| lies.axis() != front.axis()));
                round += usize::from(lies == Some(front.back()));
                assert_eq!(panes.lay(cell, front), lies != Some(front));
                assert_eq!(panes.len(), len + usize::from(lies.is_none()));
                let now = panes.front(cell).unwrap();
                assert_eq!(now.axis(), front.axis());
                // Alone, or turned where it lay, it faces as it was told to.
                let told = panes.group(cell).count() == 1 || lies == Some(front.back());
                assert!(now == front || !told);
            } else {
                assert_eq!(panes.take(cell), lies.is_some());
                assert_eq!(panes.len(), len - usize::from(lies.is_some()));
            }
            let cells: BTreeMap<Cell, Front> = panes.iter().collect();
            let anew: Panes = cells.iter().map(|(&cell, &front)| (cell, front)).collect();
            assert!(panes.iter().eq(anew.iter()));
            assert_eq!(panes.shapes(), anew.shapes());
            let layers = [Axis::Z, Axis::X].into_iter();
            for (axis, layer) in layers.flat_map(|axis| (-1..3).map(move |at| (axis, at))) {
                let (over, along) = axis.across();
                let flat = (cells.iter())
                    .filter(|(cell, front)| front.axis() == axis && cell[over] == layer);
                let flat: Flat = flat.map(|(cell, _)| (cell[along], cell[1])).collect();
                for (group, expected) in slowly(&flat) {
                    let mut fronts = BTreeSet::new();
                    for (at, up) in group {
                        let mut cell = [layer, up, layer];
                        cell[along] = at;
                        assert_eq!(panes.at(cell).unwrap().map(|_| ()), expected, "{cell:?}");
                        shapes += usize::from(expected.is_ok());
                        fronts.insert(cells[&cell]);
                    }
                    assert_eq!(fronts.len(), 1);
                }
            }
        }
    }
    assert!(
        across > 500 && round > 200 && shapes > 5_000,
        "{across} {round} {shapes}"
    );
}
