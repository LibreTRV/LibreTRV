//! Which panes make a doorway: the shapes laid of them in a build, and which of them are alike.
//!
//! Panes that touch by their faces are one group. A group is a shape when it stands upright in one
//! layer, is one pane thick, at least [`LEAST`] cells wide and high and at most [`Mask::EDGE`],
//! and has no hole. All the cells here are of the build's own frame, whichever way it stands in
//! the world, or what is alike in two builds would hang on how their lots face.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::{Axis, Cell, End, Mask, Opening};

/// The fewest cells a shape reaches, along and up.
pub const LEAST: i32 = 2;

/// The most shapes of one build that count, by their place ([`Panes::shapes`]).
pub const MOST_SHAPES: usize = 16;

/// The most panes of one build: that many shapes of the largest size.
pub const MOST_PANES: usize = MOST_SHAPES * (Mask::EDGE * Mask::EDGE) as usize;

/// Why a group of panes is no shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Fault {
    /// Less than two wide or two high.
    Small,
    /// More than sixteen wide or high.
    Large,
    /// It lies on its side: no pane stands on another.
    Lying,
    /// It is two or more panes thick somewhere.
    Thick,
    /// It goes round a corner, or two of its layers cross.
    Bent,
    /// Some of its layer is shut in by panes.
    Hole,
    /// It is one more than a build may have ([`MOST_SHAPES`]).
    Many,
}

/// The faces of a cell.
const FACES: [Cell; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

fn beside([x, y, z]: Cell) -> impl Iterator<Item = Cell> {
    FACES
        .into_iter()
        .map(move |[dx, dy, dz]| [x + dx, y + dy, z + dz])
}

impl Axis {
    /// By how many quarters the direction is turned from +z in which one looks at a doorway of
    /// this axis to read its shape: +z itself, or +x. Seen so, cells further along the doorway to
    /// the right have larger numbers of x, or smaller ones of z.
    pub const fn looks(self) -> i32 {
        match self {
            Self::Z => 0,
            Self::X => 1,
        }
    }
}

/// What a shape is known by: its cells from left to right and from the bottom up, as one sees them
/// that looks at it from the fixed side ([`Axis::looks`]). A mirror image is another, and so is the
/// shape turned in its layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Outline(pub [u16; Mask::EDGE as usize]);

impl Opening {
    /// What its shape is known by.
    pub fn outline(&self) -> Outline {
        match self.axis {
            Axis::Z => Outline(self.mask.0),
            Axis::X => Outline(self.mask.mirrored().0),
        }
    }

    /// The end that leads from this opening to another of the same shape: whoever goes in at the
    /// fixed side of the one comes out at the side of the other that is away from its fixed one,
    /// straight on. `None` for one of another shape.
    pub fn leads_to(&self, other: &Self) -> Option<End> {
        let turns = other.axis.looks() - self.axis.looks();
        let alike = self.outline() == other.outline();
        alike.then(|| End::to(*self, turns, other.corner))
    }

    /// Its cells, in no order that counts.
    pub fn cells(&self) -> impl Iterator<Item = Cell> + '_ {
        let (_, along) = self.axis.across();
        let all = (0..Mask::EDGE).flat_map(|up| (0..Mask::EDGE).map(move |at| (at, up)));
        all.filter(|&(at, up)| self.mask.has(at, up))
            .map(move |(at, up)| {
                let mut cell = self.corner;
                cell[along] += at;
                cell[1] += up;
                cell
            })
    }
}

/// The opening the group `cells` makes, or why it makes none. It is to be one group.
pub fn read(cells: &BTreeSet<Cell>) -> Result<Opening, Fault> {
    let least = |axis: usize| {
        cells
            .iter()
            .map(|cell| cell[axis])
            .min()
            .unwrap_or_default()
    };
    let most = |axis: usize| {
        cells
            .iter()
            .map(|cell| cell[axis])
            .max()
            .unwrap_or_default()
    };
    let low = [0, 1, 2].map(least);
    let size = [0, 1, 2].map(|axis| most(axis) - low[axis] + 1);
    let axis = match size {
        [_, _, 1] => Axis::Z,
        [1, _, _] => Axis::X,
        [_, 1, _] => return Err(Fault::Lying),
        _ => {
            let square = |&[x, y, z]: &Cell| {
                let others = [[x + 1, y, z], [x, y, z + 1], [x + 1, y, z + 1]];
                others.iter().all(|cell| cells.contains(cell))
            };
            let thick = cells.iter().any(square);
            return Err(if thick { Fault::Thick } else { Fault::Bent });
        }
    };
    let (_, along) = axis.across();
    let (wide, high) = (size[along], size[1]);
    if wide > Mask::EDGE || high > Mask::EDGE {
        return Err(Fault::Large);
    }
    if wide < LEAST || high < LEAST {
        return Err(Fault::Small);
    }
    let mut mask = Mask([0; Mask::EDGE as usize]);
    for cell in cells {
        mask.0[(cell[1] - low[1]) as usize] |= 1 << (cell[along] - low[along]);
    }
    if has_hole(&mask) {
        return Err(Fault::Hole);
    }
    Ok(Opening {
        corner: low,
        axis,
        mask,
    })
}

/// Whether some cell without a pane is shut in: from it one can't get out, from cell to cell by
/// their sides, past the panes.
fn has_hole(mask: &Mask) -> bool {
    // A row and a column of open cells all about it, so that whatever is outside hangs together.
    let edge = Mask::EDGE as usize + 2;
    let around: Vec<u32> = (0..edge)
        .map(|up| match up.checked_sub(1).and_then(|up| mask.0.get(up)) {
            Some(row) => u32::from(*row) << 1,
            None => 0,
        })
        .collect();
    let all = (1_u32 << edge) - 1;
    let mut out = vec![0_u32; edge];
    out[0] = all;
    // What is open and beside a cell that is outside is outside as well.
    loop {
        let before = out.clone();
        for up in 0..edge {
            let below = up.checked_sub(1).map_or(0, |up| out[up]);
            let above = out.get(up + 1).copied().unwrap_or(0);
            let row = out[up];
            out[up] |= (below | above | row << 1 | row >> 1) & all & !around[up];
        }
        if out == before {
            break;
        }
    }
    (out.iter().zip(&around)).any(|(out, panes)| out | panes != all)
}

/// A group's number.
type Group = u32;

/// The panes of one build in their groups, kept as they are laid and taken: a change reads the
/// groups it touches again and no other.
#[derive(Debug, Default, Clone)]
pub struct Panes {
    group_of: BTreeMap<Cell, Group>,
    groups: BTreeMap<Group, (BTreeSet<Cell>, Result<Opening, Fault>)>,
    /// The number of the next group.
    next: Group,
}

impl FromIterator<Cell> for Panes {
    fn from_iter<I: IntoIterator<Item = Cell>>(cells: I) -> Self {
        let mut panes = Self::default();
        let mut left: BTreeSet<Cell> = cells.into_iter().collect();
        while let Some(first) = left.first().copied() {
            let group = grown(first, |cell| left.contains(&cell));
            for cell in &group {
                left.remove(cell);
            }
            panes.add(group);
        }
        panes
    }
}

/// The group of `first` among the cells that `is_pane`.
fn grown(first: Cell, is_pane: impl Fn(Cell) -> bool) -> BTreeSet<Cell> {
    let mut group = BTreeSet::from([first]);
    let mut next = VecDeque::from([first]);
    while let Some(cell) = next.pop_front() {
        for cell in beside(cell).filter(|&cell| is_pane(cell)) {
            if group.insert(cell) {
                next.push_back(cell);
            }
        }
    }
    group
}

impl Panes {
    pub fn is_empty(&self) -> bool {
        self.group_of.is_empty()
    }

    /// How many panes there are.
    pub fn len(&self) -> usize {
        self.group_of.len()
    }

    pub fn has(&self, cell: Cell) -> bool {
        self.group_of.contains_key(&cell)
    }

    fn add(&mut self, group: BTreeSet<Cell>) {
        let number = self.next;
        self.next += 1;
        self.group_of
            .extend(group.iter().map(|&cell| (cell, number)));
        let read = read(&group);
        self.groups.insert(number, (group, read));
    }

    fn drop_group(&mut self, number: Group) -> BTreeSet<Cell> {
        let (cells, _) = self
            .groups
            .remove(&number)
            .unwrap_or((BTreeSet::new(), Err(Fault::Small)));
        for cell in &cells {
            self.group_of.remove(cell);
        }
        cells
    }

    /// A pane is laid at `cell`; whether there was none.
    pub fn lay(&mut self, cell: Cell) -> bool {
        if self.has(cell) {
            return false;
        }
        let touched: BTreeSet<Group> = beside(cell)
            .filter_map(|cell| self.group_of.get(&cell).copied())
            .collect();
        let mut group = BTreeSet::from([cell]);
        for number in touched {
            group.append(&mut self.drop_group(number));
        }
        self.add(group);
        true
    }

    /// The pane at `cell` is taken; whether there was one.
    pub fn take(&mut self, cell: Cell) -> bool {
        let Some(&number) = self.group_of.get(&cell) else {
            return false;
        };
        let mut left = self.drop_group(number);
        left.remove(&cell);
        for cell in beside(cell) {
            if left.contains(&cell) {
                let group = grown(cell, |cell| left.contains(&cell));
                for cell in &group {
                    left.remove(cell);
                }
                self.add(group);
            }
        }
        true
    }

    /// The shapes, by their lowest cells: by y, then x, then z. Those past [`MOST_SHAPES`] are
    /// none ([`Fault::Many`]).
    pub fn shapes(&self) -> Vec<Opening> {
        let mut shapes: Vec<Opening> = (self.groups.values())
            .filter_map(|(_, read)| read.ok())
            .collect();
        shapes.sort_unstable_by_key(place);
        shapes.truncate(MOST_SHAPES);
        shapes
    }

    /// What the group of the pane at `cell` is: a shape, or why it is none. `None` without a pane.
    pub fn at(&self, cell: Cell) -> Option<Result<Opening, Fault>> {
        let (_, read) = self.groups.get(self.group_of.get(&cell)?)?;
        Some(read.and_then(|opening| {
            let counts = (self.groups.len() <= MOST_SHAPES) || self.shapes().contains(&opening);
            if counts {
                Ok(opening)
            } else {
                Err(Fault::Many)
            }
        }))
    }
}

/// The order shapes count in.
fn place(opening: &Opening) -> (i32, i32, i32, bool) {
    let [x, y, z] = opening.corner;
    (y, x, z, opening.axis == Axis::X)
}

#[cfg(test)]
mod tests;
