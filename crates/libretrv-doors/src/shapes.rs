//! Which panes make a doorway: the shapes laid of them in a build, and which of them are alike.
//!
//! A pane is a thin upright sheet in the middle of its cell, and has a front ([`Front`]). Panes that
//! touch side by side in one layer, whichever of the layer's two sides their fronts are on, are one
//! group; those that face along the layer, or of the layer before or behind, never join it. A group
//! has one front, which its panes take from whoever was there first. It is a shape when it is at
//! least [`LEAST`] cells wide and high and at most [`Mask::EDGE`], and has no hole. All the cells
//! and fronts here are of the build's own frame, whichever way it stands in the world, or what is
//! alike in two builds would hang on how their lots face.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::{Axis, Cell, End, Front, Mask, Opening};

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
    /// Some of its layer is shut in by panes.
    Hole,
    /// It is one more than a build may have ([`MOST_SHAPES`]).
    Many,
}

/// The four cells beside `cell` in the layer of a pane of the axis `axis`.
fn beside(cell: Cell, axis: Axis) -> impl Iterator<Item = Cell> {
    let (_, along) = axis.across();
    [(along, 1), (along, -1), (1, 1), (1, -1)]
        .into_iter()
        .map(move |(to, by)| {
            let mut cell = cell;
            cell[to] += by;
            cell
        })
}

/// What a shape is known by: its cells from left to right and from the bottom up, as one sees them
/// that stands before its front and looks at it. A mirror image is another, and so is the shape
/// turned in its layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Outline(pub [u16; Mask::EDGE as usize]);

impl Opening {
    /// What its shape is known by.
    pub fn outline(&self) -> Outline {
        // Before a front that faces -z one looks along +z and has the larger x to the right, and
        // so on round: before +x the larger z.
        let is_mirrored = matches!(self.front.turns(), 0 | 3);
        let mask = if is_mirrored {
            self.mask.mirrored()
        } else {
            self.mask
        };
        Outline(mask.0)
    }

    /// The end that leads from this opening to another of the same shape: whoever goes in at the
    /// front of the one comes out at the back of the other, straight on. `None` for one of another
    /// shape.
    pub fn leads_to(&self, other: &Self) -> Option<End> {
        let turns = i32::from(other.front.turns()) - i32::from(self.front.turns());
        let alike = self.outline() == other.outline();
        alike.then(|| End::to(*self, turns, other.corner))
    }

    /// The same doorway with its front on the other side.
    pub fn turned_round(&self) -> Self {
        Self {
            front: self.front.back(),
            ..*self
        }
    }

    /// Its cells, in no order that counts.
    pub fn cells(&self) -> impl Iterator<Item = Cell> + '_ {
        let (_, along) = self.axis().across();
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

/// The opening that the group `cells` of panes with the front `front` makes, or why it makes none.
/// It is to be one group.
pub fn read(cells: &BTreeSet<Cell>, front: Front) -> Result<Opening, Fault> {
    let least = |axis: usize| cells.iter().map(|cell| cell[axis]).min();
    let most = |axis: usize| cells.iter().map(|cell| cell[axis]).max();
    let low = [0, 1, 2].map(|axis| least(axis).unwrap_or_default());
    let (_, along) = front.axis().across();
    let size = [0, 1, 2].map(|axis| most(axis).unwrap_or_default() - low[axis] + 1);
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
        front,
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

/// The panes of one build in their groups, kept as they are laid, turned and taken: a change reads
/// the groups it touches again and no other. All panes of a group have its front.
#[derive(Debug, Default, Clone)]
pub struct Panes {
    group_of: BTreeMap<Cell, Group>,
    groups: BTreeMap<Group, Laid>,
    /// The number of the next group.
    next: Group,
}

#[derive(Debug, Clone)]
struct Laid {
    cells: BTreeSet<Cell>,
    front: Front,
    read: Result<Opening, Fault>,
}

/// The order cells come first in, and shapes count in: by y, then x, then z.
fn first(&[x, y, z]: &Cell) -> (i32, i32, i32) {
    (y, x, z)
}

/// The panes of a build as it was saved. A group that has several fronts there has its first
/// pane's.
impl FromIterator<(Cell, Front)> for Panes {
    fn from_iter<I: IntoIterator<Item = (Cell, Front)>>(cells: I) -> Self {
        let mut panes = Self::default();
        let mut left: BTreeMap<Cell, Front> = cells.into_iter().collect();
        while let Some((&start, &front)) = left.first_key_value() {
            let axis = front.axis();
            let is_like = |cell| left.get(&cell).is_some_and(|front| front.axis() == axis);
            let group = grown(start, axis, is_like);
            let fronts = (group.iter()).filter_map(|cell| Some((*cell, left.remove(cell)?)));
            let front = fronts.min_by_key(|(cell, _)| first(cell));
            panes.add(group, front.map_or(Front::default(), |(_, front)| front));
        }
        panes
    }
}

/// The group of `start`, a pane one goes through along `axis`, among the cells that `is_like` it.
fn grown(start: Cell, axis: Axis, is_like: impl Fn(Cell) -> bool) -> BTreeSet<Cell> {
    let mut group = BTreeSet::from([start]);
    let mut next = VecDeque::from([start]);
    while let Some(cell) = next.pop_front() {
        for cell in beside(cell, axis).filter(|&cell| is_like(cell)) {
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

    fn laid(&self, cell: Cell) -> Option<&Laid> {
        self.groups.get(self.group_of.get(&cell)?)
    }

    /// The front of the pane at `cell`.
    pub fn front(&self, cell: Cell) -> Option<Front> {
        self.laid(cell).map(|laid| laid.front)
    }

    /// The cells of the group of the pane at `cell`, itself among them; none without one.
    pub fn group(&self, cell: Cell) -> impl Iterator<Item = Cell> + '_ {
        self.laid(cell)
            .into_iter()
            .flat_map(|laid| laid.cells.iter().copied())
    }

    /// Every pane with its front, by its cell.
    pub fn iter(&self) -> impl Iterator<Item = (Cell, Front)> + '_ {
        let fronts = self.group_of.iter();
        fronts.filter_map(|(&cell, number)| Some((cell, self.groups.get(number)?.front)))
    }

    fn add(&mut self, cells: BTreeSet<Cell>, front: Front) {
        let number = self.next;
        self.next += 1;
        self.group_of
            .extend(cells.iter().map(|&cell| (cell, number)));
        let read = read(&cells, front);
        self.groups.insert(number, Laid { cells, front, read });
    }

    fn drop_group(&mut self, number: Group) -> BTreeSet<Cell> {
        let cells = self.groups.remove(&number).map(|laid| laid.cells);
        let cells = cells.unwrap_or_default();
        for cell in &cells {
            self.group_of.remove(cell);
        }
        cells
    }

    /// A pane is laid at `cell` with its front to `front`; whether that changed anything.
    ///
    /// Beside panes of its layer it takes their front, whichever side it was laid from; between
    /// groups with different ones, all take that of the first pane there was. On a pane that lies
    /// it turns that one: with the front to the other side the whole group, which has one front.
    pub fn lay(&mut self, cell: Cell, front: Front) -> bool {
        if let Some(lies) = self.front(cell) {
            if lies == front {
                return false;
            }
            if lies == front.back() {
                let number = self.group_of[&cell];
                let cells = self.drop_group(number);
                self.add(cells, front);
                return true;
            }
            self.take(cell);
        }
        let axis = front.axis();
        let beside = beside(cell, axis).filter_map(|cell| {
            let laid = self.laid(cell).filter(|laid| laid.front.axis() == axis)?;
            Some((*self.group_of.get(&cell)?, laid))
        });
        let touched: BTreeMap<Group, &Laid> = beside.collect();
        let there = touched.values().filter_map(|laid| {
            let start = laid.cells.iter().map(first).min()?;
            Some((start, laid.front))
        });
        let front = there.min().map_or(front, |(_, front)| front);
        let touched: Vec<Group> = touched.into_keys().collect();
        let mut group = BTreeSet::from([cell]);
        for number in touched {
            group.append(&mut self.drop_group(number));
        }
        self.add(group, front);
        true
    }

    /// The pane at `cell` is taken; whether there was one. What is left of its group keeps the
    /// front.
    pub fn take(&mut self, cell: Cell) -> bool {
        let Some(front) = self.front(cell) else {
            return false;
        };
        let mut left = self.drop_group(self.group_of[&cell]);
        left.remove(&cell);
        for cell in beside(cell, front.axis()) {
            if left.contains(&cell) {
                let group = grown(cell, front.axis(), |cell| left.contains(&cell));
                for cell in &group {
                    left.remove(cell);
                }
                self.add(group, front);
            }
        }
        true
    }

    /// The shapes, by their lowest cells: by y, then x, then z. Those past [`MOST_SHAPES`] are
    /// none ([`Fault::Many`]).
    pub fn shapes(&self) -> Vec<Opening> {
        let mut shapes: Vec<Opening> = (self.groups.values())
            .filter_map(|laid| laid.read.ok())
            .collect();
        shapes.sort_unstable_by_key(place);
        shapes.truncate(MOST_SHAPES);
        shapes
    }

    /// What the group of the pane at `cell` is: a shape, or why it is none. `None` without a pane.
    pub fn at(&self, cell: Cell) -> Option<Result<Opening, Fault>> {
        let read = self.laid(cell)?.read;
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
fn place(opening: &Opening) -> ((i32, i32, i32), bool) {
    (first(&opening.corner), opening.axis() == Axis::X)
}

#[cfg(test)]
mod tests;
