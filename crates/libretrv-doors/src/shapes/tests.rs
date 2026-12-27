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
            let panes: Panes = laid(&flat, axis, at).into_iter().collect();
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
    read(&laid(&flat, axis, at)).unwrap()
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
    let fault = |cells: &[Cell]| read(&cells.iter().copied().collect()).unwrap_err();
    let layer = |wide, high| (0..wide).flat_map(move |x| (0..high).map(move |y| [x, y, 0]));
    let block = |[x, y, z]: Cell| {
        let along = (0..x).flat_map(move |x| (0..y).map(move |y| (x, y)));
        along
            .flat_map(move |(x, y)| (0..z).map(move |z| [x, y, z]))
            .collect::<Vec<_>>()
    };
    assert_eq!(fault(&[[0, 0, 0]]), Fault::Small);
    assert_eq!(fault(&block([5, 1, 1])), Fault::Small);
    assert_eq!(fault(&block([1, 5, 1])), Fault::Small);
    assert_eq!(fault(&block([17, 2, 1])), Fault::Large);
    assert_eq!(fault(&block([1, 17, 2])), Fault::Large);
    assert_eq!(fault(&block([3, 1, 4])), Fault::Lying);
    assert_eq!(fault(&block([3, 3, 2])), Fault::Thick);
    // Round a corner, and one layer through another.
    let corner: Vec<Cell> = layer(3, 3)
        .chain((1..3).flat_map(|z| (0..3).map(move |y| [0, y, z])))
        .collect();
    assert_eq!(fault(&corner), Fault::Bent);
    let cross: Vec<Cell> = layer(3, 3)
        .chain([[1, 1, 1], [1, 1, -1], [1, 0, 1]])
        .collect();
    assert_eq!(fault(&cross), Fault::Bent);
    let ring: Vec<Cell> = layer(3, 3).filter(|cell| *cell != [1, 1, 0]).collect();
    assert_eq!(fault(&ring), Fault::Hole);
    // Shut in but for a corner, past which one can't get side by side.
    let leaky: Vec<Cell> = ring
        .iter()
        .copied()
        .filter(|cell| *cell != [0, 0, 0])
        .collect();
    assert_eq!(fault(&leaky), Fault::Hole);
    // The largest, on both axes, and a bay open to the top.
    assert!(read(&block([16, 16, 1]).into_iter().collect()).is_ok());
    assert!(read(&block([1, 16, 16]).into_iter().collect()).is_ok());
    let bay = ring.iter().copied().filter(|cell| *cell != [1, 2, 0]);
    assert!(read(&bay.collect()).is_ok());
}

/// Panes that touch are one group, those that meet at an edge or a corner two.
#[test]
fn touching_shapes_are_one() {
    let door = |[x, y, z]: Cell| (0..2).flat_map(move |a| (0..2).map(move |u| [x + a, y + u, z]));
    let count = |other: Cell| {
        let panes: Panes = door([0, 0, 0]).chain(door(other)).collect();
        panes.shapes().len()
    };
    assert_eq!(count([3, 0, 0]), 2, "a cell between");
    assert_eq!(count([2, 0, 0]), 1, "one shape, four wide");
    assert_eq!(count([2, 2, 0]), 2, "at a corner");
    assert_eq!(count([2, 0, 1]), 2, "at an edge, in the next layer");
    assert_eq!(count([0, 0, 1]), 0, "two thick");
}

/// A build has sixteen shapes at most, the lowest; one more counts when one of them goes.
#[test]
fn a_build_has_so_many_shapes() {
    let doors = (0..20).map(|n| [n % 5 * 3, n / 5 * 3, 0]);
    let door = |[x, y, z]: Cell| (0..2).flat_map(move |a| (0..2).map(move |u| [x + a, y + u, z]));
    let mut panes: Panes = doors.flat_map(door).collect();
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

/// However panes are laid and taken, the groups are those one finds that looks at them all anew.
#[test]
fn a_change_reads_what_reading_anew_does() {
    let mut seed = 7_u64;
    let mut dice = |sides: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % sides
    };
    for _ in 0..40 {
        let (mut panes, mut cells) = (Panes::default(), BTreeSet::new());
        for _ in 0..400 {
            let cell = [dice(5), dice(5), dice(3)].map(|at| at as i32 - 1);
            if dice(5) < 3 {
                assert_eq!(panes.lay(cell), cells.insert(cell));
            } else {
                assert_eq!(panes.take(cell), cells.remove(&cell));
            }
            let anew: Panes = cells.iter().copied().collect();
            assert_eq!((panes.len(), panes.shapes()), (cells.len(), anew.shapes()));
            for &cell in &cells {
                assert_eq!(panes.at(cell), anew.at(cell), "{cell:?}");
            }
        }
    }
}
