use super::*;
use crate::{Carry, Place};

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

/// Every outline of up to 4 by 4 cells, on both axes, against the slow way; and which of them are
/// alike, told by laying what one sees from the fixed side out by hand.
#[test]
fn every_small_outline_is_read_as_the_rules_say() {
    let mut shapes = 0;
    for bits in 1_u32..1 << 16 {
        let flat: Flat = (0..16)
            .filter(|at| bits >> at & 1 == 1)
            .map(|at| (at % 4, at / 4))
            .collect();
        let slow = slowly(&flat);
        for (axis, at) in [(Axis::Z, [-3, 60, 7]), (Axis::X, [5, 0, -9])] {
            let cells = laid(&flat, axis, at).into_iter();
            let panes: Panes = cells.map(|cell| (cell, axis)).collect();
            assert_eq!(panes.groups.len(), slow.len(), "{flat:?}");
            for (group, expected) in &slow {
                let cells = laid(group, axis, at);
                let read = panes.at(*cells.first().unwrap()).unwrap();
                assert_eq!(read.map(|_| ()), *expected, "{group:?} {axis:?}");
                let Ok(opening) = read else { continue };
                shapes += 1;
                assert_eq!(opening.axis, axis);
                assert_eq!(opening.cells().collect::<BTreeSet<_>>(), cells);
                // To the right are larger x, or smaller z.
                let right = |&(along, up): &(i32, i32)| match axis {
                    Axis::Z => (along, up),
                    Axis::X => (-along, up),
                };
                let seen = at_corner(&group.iter().map(right).collect());
                let outline = opening.outline().0;
                let bits = (0..16).flat_map(|up| (0..16).map(move |along| (along, up)));
                let bits = bits.filter(|&(a, u)| outline[u as usize] >> a & 1 == 1);
                assert_eq!(bits.collect::<Flat>(), seen, "{axis:?}");
            }
        }
    }
    assert!(shapes > 50_000, "{shapes}");
}

fn shape(rows: &[&str], axis: Axis, at: Cell) -> Opening {
    let flat: Flat = rows
        .iter()
        .rev()
        .enumerate()
        .flat_map(|(up, row)| {
            let row = row.char_indices().filter(|(_, c)| *c == '#');
            row.map(move |(along, _)| (along as i32, up as i32))
        })
        .collect();
    read(&laid(&flat, axis, at), axis).unwrap()
}

const FLAG: [&str; 4] = ["###", "## ", "#  ", "#  "];
const GALF: [&str; 4] = ["###", " ##", "  #", "  #"];

/// Mirrored and turned shapes are others; the same one is itself wherever it is laid, along the
/// other axis as one sees it from there.
#[test]
fn a_mirror_image_is_another_shape() {
    let flag = shape(&FLAG, Axis::Z, [0, 0, 0]);
    let same = [
        shape(&FLAG, Axis::Z, [9, 140, 3]),
        // Seen looking along +x, the right is -z: laid by z, it is the other way round.
        shape(&GALF, Axis::X, [4, 7, 2]),
    ];
    assert!(same.iter().all(|other| other.outline() == flag.outline()));
    let others = [
        shape(&GALF, Axis::Z, [0, 0, 0]),
        shape(&FLAG, Axis::X, [0, 0, 0]),
        // Upside down, and on its side.
        shape(&["#  ", "#  ", "## ", "###"], Axis::Z, [0, 0, 0]),
        shape(&["####", "##  ", "#   "], Axis::Z, [0, 0, 0]),
        shape(&["  ##", "####"], Axis::Z, [0, 0, 0]),
    ];
    for other in others {
        assert_ne!(other.outline(), flag.outline(), "{other:?}");
        assert_eq!(flag.leads_to(&other), None);
    }
    // One that is the same seen from behind is alike either way round.
    let arch = ["###", "# #"];
    let arches = [Axis::Z, Axis::X].map(|axis| shape(&arch, axis, [1, 2, 3]).outline());
    assert_eq!(arches[0], arches[1]);
}

/// Straight on: who goes in at the fixed side comes out going away from the other's fixed side, at
/// the cell of the same place in the shape, and back the same way.
#[test]
fn a_doorway_leads_straight_on() {
    let ends = [
        shape(&FLAG, Axis::Z, [2, 5, 9]),
        shape(&FLAG, Axis::Z, [90, 60, -31]),
        shape(&GALF, Axis::X, [-14, 5, 3]),
        shape(&GALF, Axis::X, [3, 90, 40]),
    ];
    // Which way one looks from the fixed side, and which way the right is.
    let looks = |axis: Axis| -> (Place, Cell) {
        match axis {
            Axis::Z => ([0.0, 0.0, 1.0], [1, 0, 0]),
            Axis::X => ([1.0, 0.0, 0.0], [0, 0, -1]),
        }
    };
    for one in &ends {
        for other in &ends {
            let end = one.leads_to(other).unwrap();
            assert_eq!(end.back().opening, *other);
            assert_eq!(other.leads_to(one).unwrap(), end.back());
            let ((into, right), (on, its_right)) = (looks(one.axis), looks(other.axis));
            assert_eq!(end.leads.way(into), on);
            let turn = Carry::new(end.leads.turns().into(), [0; 3]);
            assert_eq!(turn.cell(right), its_right);
            let cells: BTreeSet<Cell> = one.cells().map(|cell| end.leads.cell(cell)).collect();
            assert_eq!(cells, other.cells().collect());
        }
    }
    // Two parallel ones differ by a shift alone, two at a right angle by the one quarter turn.
    let turns = |a: usize, b: usize| ends[a].leads_to(&ends[b]).unwrap().leads.turns();
    assert_eq!(
        [turns(0, 1), turns(2, 3), turns(0, 2), turns(2, 0)],
        [0, 0, 1, 3]
    );
}

#[test]
fn each_fault_has_its_name() {
    let fault = |cells: &[Cell], axis| read(&cells.iter().copied().collect(), axis).unwrap_err();
    let sheet = |wide, high, axis| {
        let flat = (0..wide).flat_map(|along| (0..high).map(move |up| (along, up)));
        laid(&flat.collect(), axis, [3, 7, -5])
    };
    for axis in [Axis::X, Axis::Z] {
        let of = |wide, high| read(&sheet(wide, high, axis), axis).map(|_| ());
        assert_eq!([of(1, 1), of(5, 1), of(1, 5)], [Err(Fault::Small); 3]);
        assert_eq!([of(17, 2), of(2, 17)], [Err(Fault::Large); 2]);
        assert_eq!([of(2, 2), of(16, 16)], [Ok(()); 2]);
    }
    let layer = sheet(3, 3, Axis::Z);
    let ring: Vec<Cell> = (layer.iter().copied())
        .filter(|cell| *cell != [4, 8, -5])
        .collect();
    assert_eq!(fault(&ring, Axis::Z), Fault::Hole);
    // Shut in but for a corner, past which one can't get side by side.
    let leaky: Vec<Cell> = (ring.iter().copied())
        .filter(|cell| *cell != [3, 7, -5])
        .collect();
    assert_eq!(fault(&leaky, Axis::Z), Fault::Hole);
    // A bay open to the top.
    let bay = ring.iter().copied().filter(|cell| *cell != [4, 9, -5]);
    assert!(read(&bay.collect(), Axis::Z).is_ok());
}

/// Panes that touch side by side in their layer are one group. Those that meet at an edge or a
/// corner are two, and so are those of the next layer or of the other axis.
#[test]
fn touching_shapes_are_one() {
    let door = |[x, y, z]: Cell, axis| {
        let flat = Flat::from([(0, 0), (1, 0), (0, 1), (1, 1)]);
        let cells = laid(&flat, axis, [x, y, z]).into_iter();
        cells.map(move |cell| (cell, axis))
    };
    let sizes = |other: Cell, axis| {
        let both = door([0, 0, 0], Axis::Z).chain(door(other, axis));
        let panes: Panes = both.collect();
        let shapes = panes.shapes().into_iter();
        shapes.map(|shape| shape.mask.size()).collect::<Vec<_>>()
    };
    let two = [(2, 2); 2];
    assert_eq!(sizes([3, 0, 0], Axis::Z), two, "a cell between");
    assert_eq!(sizes([2, 0, 0], Axis::Z), [(4, 2)]);
    assert_eq!(sizes([0, 2, 0], Axis::Z), [(2, 4)]);
    assert_eq!(sizes([2, 2, 0], Axis::Z), two, "at a corner");
    for layer in [-1, 1, 2] {
        assert_eq!(sizes([0, 0, layer], Axis::Z), two, "in layer {layer}");
    }
    // Round a corner, and both sides of one.
    assert_eq!(sizes([2, 0, 0], Axis::X), two);
    assert_eq!(sizes([0, 0, 1], Axis::X), two);
    // A layer of panes that all face along it is so many columns, each too narrow.
    let mut panes: Panes = door([0, 0, 0], Axis::Z).collect();
    for (cell, _) in door([0, 0, 0], Axis::Z) {
        assert!(panes.lay(cell, Axis::X), "turned");
    }
    assert_eq!((panes.len(), panes.shapes()), (4, Vec::new()));
    assert_eq!(panes.at([1, 1, 0]), Some(Err(Fault::Small)));
}

/// A build has sixteen shapes at most, the lowest; one more counts when one of them goes.
#[test]
fn a_build_has_so_many_shapes() {
    let doors = (0..20).map(|n| [n % 5 * 3, n / 5 * 3, 0]);
    let door = |[x, y, z]: Cell| (0..2).flat_map(move |a| (0..2).map(move |u| [x + a, y + u, z]));
    let cells = doors.flat_map(door).map(|cell| (cell, Axis::Z));
    let mut panes: Panes = cells.collect();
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
/// anew, and those the slow way finds in each layer of each axis.
#[test]
fn a_change_reads_what_reading_anew_does() {
    let mut seed = 7_u64;
    let mut dice = |sides: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % sides
    };
    let (mut turned, mut shapes) = (0, 0);
    for _ in 0..40 {
        let (mut panes, mut cells) = (Panes::default(), BTreeMap::new());
        for _ in 0..400 {
            let cell = [dice(4), dice(4), dice(4)].map(|at| at as i32 - 1);
            if dice(5) < 3 {
                let axis = Axis::of_turn(dice(4) as u8);
                let before = cells.insert(cell, axis);
                turned += usize::from(before.is_some_and(|before| before != axis));
                assert_eq!(panes.lay(cell, axis), before != Some(axis));
            } else {
                assert_eq!(panes.take(cell), cells.remove(&cell).is_some());
            }
            assert!(
                panes
                    .iter()
                    .eq(cells.iter().map(|(&cell, &axis)| (cell, axis)))
            );
            let anew: Panes = cells.iter().map(|(&cell, &axis)| (cell, axis)).collect();
            assert_eq!(panes.shapes(), anew.shapes());
            for (axis, layer) in [Axis::Z, Axis::X]
                .into_iter()
                .flat_map(|axis| (-1..3).map(move |at| (axis, at)))
            {
                let (across, along) = axis.across();
                let flat = cells
                    .iter()
                    .filter(|(cell, lies)| **lies == axis && cell[across] == layer);
                let flat: Flat = flat.map(|(cell, _)| (cell[along], cell[1])).collect();
                for (group, expected) in slowly(&flat) {
                    for (at, up) in group {
                        let mut cell = [layer, up, layer];
                        cell[along] = at;
                        assert_eq!(panes.at(cell).unwrap().map(|_| ()), expected, "{cell:?}");
                        shapes += usize::from(expected.is_ok());
                    }
                }
            }
        }
    }
    assert!(turned > 500 && shapes > 5_000, "{turned} {shapes}");
}
