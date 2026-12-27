//! Doorways that lead elsewhere: which cells they open, where they lead, who goes through, and
//! which panes make one ([`shapes`]).
//!
//! Only numbers, for the client and the server to reckon alike: nothing here knows of drawing,
//! of a connection or of a map. Yaws are the game's: 0 looks along +z, a quarter turn along +x.

use std::f32::consts::FRAC_PI_2;

pub mod shapes;

/// A place or a way in the world, in blocks.
pub type Place = [f32; 3];
pub type Cell = [i32; 3];

/// Who comes out of a doorway is at least this far beyond its middle, in blocks: more than a float
/// is off by at the far end of a world, or it might be taken for not having come through.
pub const OUT: f32 = 0.001;

/// Where a doorway leads: a turn by quarters about the vertical, and a way of whole blocks. Cells
/// come to lie on cells.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Carry {
    turns: u8,
    by: Cell,
}

impl Carry {
    /// Leaves everything where it is.
    pub const STAY: Self = Self {
        turns: 0,
        by: [0; 3],
    };

    /// Turns by so many quarters about the middle of the cell 0, 0, 0 and moves by whole blocks.
    pub fn new(turns: i32, by: Cell) -> Self {
        Self {
            turns: turns.rem_euclid(4) as u8,
            by,
        }
    }

    pub fn turns(self) -> u8 {
        self.turns
    }

    pub fn cell(self, [x, y, z]: Cell) -> Cell {
        let (x, z) = quarters(self.turns, (x, z));
        [x + self.by[0], y + self.by[1], z + self.by[2]]
    }

    pub fn place(self, [x, y, z]: Place) -> Place {
        let (x, z) = quarters(self.turns, (x - 0.5, z - 0.5));
        let [dx, dy, dz] = self.by.map(|by| by as f32);
        [x + 0.5 + dx, y + dy, z + 0.5 + dz]
    }

    /// A direction or a velocity.
    pub fn way(self, [x, y, z]: Place) -> Place {
        let (x, z) = quarters(self.turns, (x, z));
        [x, y, z]
    }

    pub fn yaw(self, yaw: f32) -> f32 {
        yaw + self.angle()
    }

    /// By how much it turns, in radians, the shorter way about.
    pub fn angle(self) -> f32 {
        [0.0, 1.0, 2.0, -1.0][usize::from(self.turns)] * FRAC_PI_2
    }

    /// This one, and then another.
    pub fn then(self, next: Self) -> Self {
        Self {
            turns: (self.turns + next.turns) % 4,
            by: next.cell(self.by),
        }
    }

    /// The way back.
    pub fn back(self) -> Self {
        let turns = (4 - self.turns) % 4;
        let [x, y, z] = self.by;
        let (x, z) = quarters(turns, (x, z));
        Self {
            turns,
            by: [-x, -y, -z],
        }
    }
}

/// Turns x and z by quarters, from +z to +x.
fn quarters<T: std::ops::Neg<Output = T>>(turns: u8, (x, z): (T, T)) -> (T, T) {
    match turns {
        0 => (x, z),
        1 => (z, -x),
        2 => (-x, -z),
        _ => (-z, x),
    }
}

/// The axis along which one goes through a doorway. All of them stand upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Z,
}

impl Axis {
    /// The axis of a pane that is turned by `turns` quarters: a block faces +z unturned, then +x, -z
    /// and -x, and one goes through a pane the way it faces, or the other way.
    pub const fn of_turn(turns: u8) -> Self {
        if turns & 1 == 0 { Self::Z } else { Self::X }
    }

    /// Its place in a [`Place`], and that of the axis along the doorway.
    pub const fn across(self) -> (usize, usize) {
        match self {
            Self::X => (0, 2),
            Self::Z => (2, 0),
        }
    }
}

/// The way a pane faces, in quarters: +z, and turned from there +x, -z and -x, as a block does that is
/// turned so. A doorway has the front of its panes: who goes in at the front of the one end comes
/// out at the back of the other.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Front(u8);

impl Front {
    pub const fn of_turn(turns: u8) -> Self {
        Self(turns & 3)
    }

    /// 0 to 3.
    pub const fn turns(self) -> u8 {
        self.0
    }

    pub const fn axis(self) -> Axis {
        Axis::of_turn(self.0)
    }

    /// This one, turned by so many quarters more.
    pub const fn turned(self, by: u8) -> Self {
        Self(self.0.wrapping_add(by) & 3)
    }

    /// The way its back faces.
    pub const fn back(self) -> Self {
        self.turned(2)
    }
}

/// Which cells of a layer are open: a row of bits for each height from the lowest up, the lowest
/// bit for the cell with the lowest number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mask(pub [u16; Self::EDGE as usize]);

impl Mask {
    /// The most cells either way.
    pub const EDGE: i32 = 16;

    /// None if it is empty or too large.
    pub fn rectangle(wide: i32, high: i32) -> Option<Self> {
        let fits = |edge: i32| (1..=Self::EDGE).contains(&edge);
        let row = (1_u32 << wide.clamp(0, Self::EDGE)) - 1;
        let row = |up| if up < high { row as u16 } else { 0 };
        (fits(wide) && fits(high)).then(|| Self(std::array::from_fn(|up| row(up as i32))))
    }

    pub fn has(&self, along: i32, up: i32) -> bool {
        let edge = 0..Self::EDGE;
        edge.contains(&along) && edge.contains(&up) && self.0[up as usize] >> along & 1 == 1
    }

    /// How many cells it reaches from its corner, along and up.
    pub fn size(&self) -> (i32, i32) {
        let all = self.0.iter().fold(0, |all, row| all | row);
        let high = self.0.iter().rposition(|row| *row != 0);
        let wide = Self::EDGE - all.leading_zeros() as i32;
        (wide, high.map_or(0, |at| at as i32 + 1))
    }

    /// As it is seen from the other side.
    fn mirrored(&self) -> Self {
        let away = Self::EDGE - self.size().0;
        Self(self.0.map(|row| {
            let row = row.reverse_bits();
            row.checked_shr(away as u32).unwrap_or(0)
        }))
    }
}

/// The open cells of a doorway. They are one block thick, and what is on the one side ends in
/// their middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opening {
    /// The cell of the mask's first bit.
    pub corner: Cell,
    pub front: Front,
    pub mask: Mask,
}

impl Opening {
    pub const fn axis(&self) -> Axis {
        self.front.axis()
    }

    /// Where on its axis the one side ends and the other begins.
    pub fn middle(&self) -> f32 {
        self.corner[self.axis().across().0] as f32 + 0.5
    }

    /// Whether a place is on the side of its axis with the larger numbers. Every place is on one.
    pub fn is_past(&self, at: Place) -> bool {
        at[self.axis().across().0] >= self.middle()
    }

    /// Whether a cell is in the same layer as the open ones.
    pub fn is_level(&self, cell: Cell) -> bool {
        let (across, _) = self.axis().across();
        cell[across] == self.corner[across]
    }

    pub fn is_open(&self, cell: Cell) -> bool {
        self.is_level(cell) && self.has(cell)
    }

    /// Whether one of the open cells lies straight across from a place.
    pub fn faces(&self, at: Place) -> bool {
        self.has(at.map(|at| at.floor() as i32))
    }

    fn has(&self, cell: Cell) -> bool {
        let (_, along) = self.axis().across();
        self.mask
            .has(cell[along] - self.corner[along], cell[1] - self.corner[1])
    }

    /// Which part of a straight way is on this side of the doorway's middle, if it goes past that
    /// at all, and whether through an open cell.
    pub fn meets(&self, from: Place, to: Place) -> Option<(f32, bool)> {
        if self.is_past(from) == self.is_past(to) {
            return None;
        }
        let (across, _) = self.axis().across();
        let part = (self.middle() - from[across]) / (to[across] - from[across]);
        let part = part.clamp(0.0, 1.0);
        let at = std::array::from_fn(|axis| from[axis] + (to[axis] - from[axis]) * part);
        Some((part, self.faces(at)))
    }

    /// Whether a straight way goes through.
    pub fn lets_through(&self, from: Place, to: Place) -> bool {
        self.meets(from, to).is_some_and(|(_, open)| open)
    }

    /// The same doorway elsewhere.
    pub fn carried(&self, carry: Carry) -> Self {
        let (wide, _) = self.mask.size();
        let (_, along) = self.axis().across();
        let mut last = self.corner;
        last[along] += wide - 1;
        let (one, other) = (carry.cell(self.corner), carry.cell(last));
        let front = self.front.turned(carry.turns);
        let (_, along) = front.axis().across();
        let (corner, mask) = if one[along] <= other[along] {
            (one, self.mask)
        } else {
            (other, self.mask.mirrored())
        };
        Self {
            corner,
            front,
            mask,
        }
    }
}

/// One end of a doorway: who goes in here on one side comes out of the other end on its opposite
/// side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End {
    pub opening: Opening,
    pub leads: Carry,
}

impl End {
    /// Leads to where the same opening, turned by so many quarters, has its lowest corner at
    /// `corner`.
    pub fn to(opening: Opening, turns: i32, corner: Cell) -> Self {
        let turned = opening.carried(Carry::new(turns, [0; 3])).corner;
        let by = std::array::from_fn(|axis| corner[axis] - turned[axis]);
        let leads = Carry::new(turns, by);
        Self { opening, leads }
    }

    /// The other end.
    pub fn back(&self) -> Self {
        Self {
            opening: self.opening.carried(self.leads),
            leads: self.leads.back(),
        }
    }

    /// On which side of the other end one comes out that goes through this one to the side with the
    /// larger numbers, if it goes `past`, or to the other: as [`Opening::is_past`].
    pub fn side(&self, past: bool) -> bool {
        let mut way = [0; 3];
        way[self.opening.axis().across().0] = if past { 1 } else { -1 };
        let there = Carry::new(self.leads.turns.into(), [0; 3]).cell(way);
        there[self.back().opening.axis().across().0] > 0
    }

    /// Where someone is that has gone past the middle of this end to `at`, on the side of larger
    /// numbers if it is `past`.
    pub fn come_out(&self, at: Place, past: bool) -> Place {
        let mut out = self.leads.place(at);
        let there = self.back().opening;
        let (across, _) = there.axis().across();
        let way = if self.side(past) { 1.0 } else { -1.0 };
        if ((out[across] - there.middle()) * way).abs() < OUT {
            out[across] = there.middle() + way * OUT;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flag: three wide, four high, with a corner out.
    fn flag(front: u8) -> Opening {
        let mut mask = Mask::rectangle(3, 4).unwrap();
        mask.0[3] = 0b011;
        Opening {
            corner: [-20, 7, 5],
            front: Front::of_turn(front),
            mask,
        }
    }

    fn carries() -> impl Iterator<Item = Carry> {
        (0..4)
            .flat_map(|turns| [[0; 3], [4, -3, 9], [-3071, 0, 500]].map(|by| Carry::new(turns, by)))
    }

    fn close(a: Place, b: Place) -> bool {
        (0..3).all(|axis| (a[axis] - b[axis]).abs() < 1e-3)
    }

    #[test]
    fn a_place_goes_with_its_cell_and_a_look_with_its_way() {
        for carry in carries() {
            for place in [[0.3, 4.7, -2.2], [100.9, 0.1, 7.5]] {
                let cell = place.map(|at: f32| at.floor() as i32);
                let there = carry.place(place).map(|at| at.floor() as i32);
                assert_eq!(there, carry.cell(cell), "{carry:?}");
                assert!(close(carry.back().place(carry.place(place)), place));
            }
            for yaw in [0.0, 0.4, 2.0, -3.0_f32] {
                let way = |yaw: f32| [yaw.sin(), 0.0, yaw.cos()];
                assert!(close(carry.way(way(yaw)), way(carry.yaw(yaw))), "{carry:?}");
            }
        }
    }

    #[test]
    fn two_ways_are_as_one() {
        let at = [12.25, 3.0, -7.5];
        for (one, other) in carries().flat_map(|one| carries().map(move |other| (one, other))) {
            let both = one.then(other);
            assert!(close(both.place(at), other.place(one.place(at))));
            assert_eq!(both.cell([1, 2, 3]), other.cell(one.cell([1, 2, 3])));
            assert_eq!(one.then(one.back()), Carry::STAY);
        }
    }

    #[test]
    fn the_other_end_opens_the_same_cells() {
        for near in (0..4).map(flag) {
            for carry in carries() {
                let far = near.carried(carry);
                assert_eq!(far.front, near.front.turned(carry.turns()));
                for (x, y, z) in (0..18 * 18 * 18).map(|i| (i % 18, i / 18 % 18, i / 324)) {
                    let cell = [x - 26, y, z];
                    let there = carry.cell(cell);
                    assert_eq!(near.is_open(cell), far.is_open(there), "{carry:?} {cell:?}");
                    assert_eq!(near.is_level(cell), far.is_level(there));
                }
                let end = End {
                    opening: near,
                    leads: carry,
                };
                assert_eq!(end.back().back(), end);
                assert_eq!(
                    End::to(near, i32::from(carry.turns()), far.corner),
                    end,
                    "by its corner"
                );
            }
        }
    }

    #[test]
    fn one_goes_through_an_open_cell_only_and_once() {
        let door = flag(0);
        let through = |x: f32, y: f32| door.lets_through([x, y, 4.0], [x, y, 7.0]);
        assert!(through(-19.9, 7.1) && through(-17.1, 7.1) && through(-18.5, 10.9));
        assert!(!through(-20.1, 7.1) && !through(-16.9, 7.1), "beside it");
        assert!(!through(-17.5, 10.5), "the corner that is out");
        assert!(!through(-19.0, 6.9) && !through(-19.0, 11.1));
        // However the way is cut, and also with a stop right in the middle.
        for stops in [vec![5.5], vec![5.0, 5.499, 5.5, 5.501], vec![]] {
            let way: Vec<f32> = [vec![4.0], stops, vec![7.0]].concat();
            let count = |way: &[f32]| {
                (way.windows(2))
                    .filter(|it| door.lets_through([-19.0, 8.0, it[0]], [-19.0, 8.0, it[1]]))
                    .count()
            };
            assert_eq!(count(&way), 1, "{way:?}");
            let back: Vec<f32> = way.into_iter().rev().collect();
            assert_eq!(count(&back), 1, "{back:?}");
        }
        let (part, open) = door.meets([-19.0, 8.0, 4.0], [-19.0, 8.0, 7.0]).unwrap();
        assert!(open && (part - 0.5).abs() < 1e-6);
    }

    #[test]
    fn who_has_come_out_is_out() {
        for front in 0..4 {
            let (across, _) = Axis::of_turn(front).across();
            for carry in carries() {
                let end = End {
                    opening: flag(front),
                    leads: carry,
                };
                let far = end.back();
                for past in [true, false] {
                    // It got just as far as the middle, or a little on.
                    for beyond in [0.0, 1e-6, 0.2] {
                        let mut at = [-19.0, 8.0, 5.5];
                        at[across] = end.opening.middle() + if past { beyond } else { -beyond };
                        let out = end.come_out(at, past);
                        // Whoever goes on isn't taken back, and whoever turns round is.
                        let mut on = at;
                        on[across] += if past { 1.0 } else { -1.0 };
                        let on = carry.place(on);
                        let mut back = at;
                        back[across] -= if past { 1.0 } else { -1.0 };
                        let back = carry.place(back);
                        assert_eq!(far.opening.meets(out, on), None, "{carry:?} {past}");
                        assert!(far.opening.meets(out, back).is_some(), "{carry:?} {past}");
                        assert!(close(out, carry.place(at)) || beyond < OUT);
                    }
                }
            }
        }
    }

    #[test]
    fn a_mask_has_an_edge() {
        assert!(Mask::rectangle(0, 3).is_none() && Mask::rectangle(3, 17).is_none());
        let whole = Mask::rectangle(16, 16).unwrap();
        assert_eq!(whole, Mask([u16::MAX; 16]));
        assert_eq!((whole.size(), flag(1).mask.size()), ((16, 16), (3, 4)));
        assert!(!whole.has(16, 0) && !whole.has(-1, 0) && !whole.has(0, 16));
    }
}
