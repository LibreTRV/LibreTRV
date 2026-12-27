//! LibreTRV's own messages about linked cornerstone slots (libretrv-world's `links`), which the
//! game's exe knows nothing of. A client says at its login that it knows portals, beside the class
//! revamps it knows ([`crate::revamp::known`]; `libretrv_content::portals::Portals::name`), and only
//! such a client is ever sent one of them. The type ids start at `0x5256_0101`.
//!
//! What a message holds of several things goes as bytes, number after number, each a varint, those
//! that may be below 0 zigzag.

use bytes::Bytes;
use libretrv_doors::{Carry, Front, Mask, Opening};

use crate::raw::{RawField, RawMessage};
use crate::revamp::Held;
use crate::wire::{Reader, put_varint, zigzag_decode, zigzag_encode};

/// The most doors and shapes one message is read for: what sixteen shapes in each of five slots
/// come to.
const MOST: usize = 80;

/// Writes numbers one after the other.
#[derive(Default)]
struct Numbers(Vec<u8>);

impl Numbers {
    fn put(&mut self, number: u64) -> &mut Self {
        put_varint(&mut self.0, number);
        self
    }

    fn signed(&mut self, number: i32) -> &mut Self {
        self.put(zigzag_encode(number.into()))
    }

    /// An opening: its corner, how many rows it has and each from the lowest up. Its front goes before
    /// it.
    fn opening(&mut self, opening: &Opening) -> &mut Self {
        for at in opening.corner {
            self.signed(at);
        }
        let (_, high) = opening.mask.size();
        self.put(high.unsigned_abs().into());
        for row in &opening.mask.0[..high as usize] {
            self.put((*row).into());
        }
        self
    }
}

/// Reads them again, `None` past the end or for one out of its range.
struct Read<'a>(Reader<'a>);

impl Read<'_> {
    fn number<T: TryFrom<u64>>(&mut self) -> Option<T> {
        T::try_from(self.0.read_varint().ok()?).ok()
    }

    fn signed(&mut self) -> Option<i32> {
        i32::try_from(zigzag_decode(self.0.read_varint().ok()?)).ok()
    }

    fn opening(&mut self, front: Front) -> Option<Opening> {
        let corner = [self.signed()?, self.signed()?, self.signed()?];
        let mut mask = Mask([0; Mask::EDGE as usize]);
        let high = self.number()?;
        for row in mask.0.get_mut(..high)? {
            *row = self.number()?;
        }
        Some(Opening {
            corner,
            front,
            mask,
        })
    }

    fn all<T>(mut self, mut one: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let mut all = Vec::new();
        while !self.0.is_empty() {
            if all.len() == MOST {
                return None;
            }
            all.push(one(&mut self)?);
        }
        Some(all)
    }
}

/// Reads the numbers of field `num`.
fn numbers<'a>(held: &Held<'a>, num: u32) -> Option<Read<'a>> {
    Some(Read(Reader::new(held.0.field(num)?.value.as_bytes()?)))
}

/// The front that `turns` quarters are; none for 4 and more.
fn front_of(turns: u64) -> Option<Front> {
    let turns = u8::try_from(turns).ok().filter(|turns| *turns < 4)?;
    Some(Front::of_turn(turns))
}

/// `N` floats as little-endian bytes, and back.
fn floats<const N: usize>(all: [f32; N]) -> Bytes {
    all.iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<u8>>()
        .into()
}

fn read_floats<const N: usize>(held: &Held<'_>, num: u32) -> Option<[f32; N]> {
    let bytes = held.value(num)?.as_bytes()?;
    let (all, []) = bytes.as_chunks::<4>() else {
        return None;
    };
    let all: Vec<f32> = all.iter().map(|v| f32::from_le_bytes(*v)).collect();
    all.try_into().ok()
}

/// What a doorway is, seen from one of its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// 0: there is no other of its shape.
    Waits,
    /// 1: there are three of its shape or more, and none of them leads anywhere.
    Many,
    /// 2: its other end is in the slot `to`, which nothing leads to from the home.
    Apart { to: u8 },
    /// 3: its other end is in the slot `to`, which is to stand soon.
    Coming { to: u8 },
    /// 4: its other end is in the slot `to`, which can't stand in this world now.
    Full { to: u8 },
    /// 5: it leads into the slot `to`, by `leads` to the lot whose column is at `lot`.
    Open { to: u8, leads: Carry, lot: [i32; 2] },
}

/// One end of a doorway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Door {
    /// Its number, for [`Cross`]: another once it opens anew.
    pub id: u32,
    /// Its cells in the world.
    pub opening: Opening,
    pub state: State,
    /// The slots, 0 to 4, of all the owner's shapes like this one, its own among them, once for
    /// each.
    pub alike: Vec<u8>,
}

/// The doorways of the build on the lot whose column is at `lot`, all of them, in the place of those
/// told before: `{0: x, 1: z, 2: the doors}`. A door is its id, its state and 8 for each quarter turn
/// of its front ([`Front`]), its corner's x, y and z, its rows' count and each row, a bit a cell from
/// the lowest x or z, from the lowest row up, then the count of `alike` and each slot, then for the
/// states from 2 on the slot `to`, and for 5 the quarter turns, the x, y and z of the shift and the x
/// and z of the lot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doors {
    pub lot: [i32; 2],
    pub doors: Vec<Door>,
}

impl Doors {
    pub const TYPE_ID: u32 = 0x5256_0101;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let mut out = Numbers::default();
        for door in &self.doors {
            let (state, to) = match door.state {
                State::Waits => (0, None),
                State::Many => (1, None),
                State::Apart { to } => (2, Some(to)),
                State::Coming { to } => (3, Some(to)),
                State::Full { to } => (4, Some(to)),
                State::Open { to, .. } => (5, Some(to)),
            };
            out.put(door.id.into());
            out.put(state | u64::from(door.opening.front.turns()) << 3);
            out.opening(&door.opening).put(door.alike.len() as u64);
            for slot in door.alike.iter().chain(&to) {
                out.put((*slot).into());
            }
            if let State::Open { leads, lot, .. } = door.state {
                let [x, y, z] = leads.cell([0; 3]);
                out.put(leads.turns().into());
                for number in [x, y, z, lot[0], lot[1]] {
                    out.signed(number);
                }
            }
        }
        let [x, z] = self.lot.map(i64::from);
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![
                RawField::int(0, x),
                RawField::int(1, z),
                RawField::bytes(2, out.0),
            ],
        }
    }

    /// Reads one; `None` for another message or one that doesn't read.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        let doors = numbers(&held, 2)?.all(|read| {
            let id = read.number()?;
            let what: u64 = read.number()?;
            let opening = read.opening(front_of(what >> 3)?)?;
            let alike = (0..read.number::<usize>()?.min(MOST)).map(|_| read.number());
            let alike = alike.collect::<Option<Vec<u8>>>()?;
            let state = match what & 7 {
                0 => State::Waits,
                1 => State::Many,
                2 => State::Apart { to: read.number()? },
                3 => State::Coming { to: read.number()? },
                4 => State::Full { to: read.number()? },
                5 => {
                    let (to, turns) = (read.number()?, read.number::<u8>()?);
                    let by = [read.signed()?, read.signed()?, read.signed()?];
                    State::Open {
                        to,
                        leads: Carry::new(turns.into(), by),
                        lot: [read.signed()?, read.signed()?],
                    }
                }
                _ => return None,
            };
            Some(Door {
                id,
                opening,
                state,
                alike,
            })
        });
        Some(Self {
            lot: [held.uint(0)?, held.uint(1)?],
            doors: doors?,
        })
    }
}

/// A shape of the player's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnShape {
    /// 0 to 4.
    pub slot: u8,
    /// Where it is in the lot's own frame.
    pub opening: Opening,
    /// How many there are of it in all the slots, this one among them.
    pub alike: u32,
}

/// Where the player's slots are, and the shapes in them all: `{0: a byte a slot, 0 away, 1 the one
/// that stands on its plot, 2 in a pocket, 1: the shapes}`. A shape is its slot, the quarter turns of
/// its front, its corner, rows' count and rows as a door's, and how many there are
/// of it. Empty while the player's cornerstone stands nowhere; the first one, at every entry of a
/// world, says that linked slots are in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shapes {
    pub stands: Vec<u8>,
    pub shapes: Vec<OwnShape>,
}

impl Shapes {
    pub const TYPE_ID: u32 = 0x5256_0102;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let mut out = Numbers::default();
        for shape in &self.shapes {
            let front = shape.opening.front.turns();
            out.put(shape.slot.into()).put(front.into());
            out.opening(&shape.opening).put(shape.alike.into());
        }
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![
                RawField::bytes(0, self.stands.clone()),
                RawField::bytes(1, out.0),
            ],
        }
    }

    /// Reads one; `None` for another message or one that doesn't read.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        let shapes = numbers(&held, 1)?.all(|read| {
            let (slot, front) = (read.number()?, read.number()?);
            Some(OwnShape {
                slot,
                opening: read.opening(front_of(front)?)?,
                alike: read.number()?,
            })
        });
        Some(Self {
            stands: held.value(0)?.as_bytes()?.to_vec(),
            shapes: shapes?,
        })
    }
}

/// The lots of pockets whose columns the player holds apart from its circle, all of them: `{0: each
/// lot's x and z}`. The one it is in is the first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Looks {
    pub lots: Vec<[i32; 2]>,
}

impl Looks {
    pub const TYPE_ID: u32 = 0x5256_0103;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let mut out = Numbers::default();
        for &[x, z] in &self.lots {
            out.signed(x).signed(z);
        }
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![RawField::bytes(0, out.0)],
        }
    }

    /// Reads one; `None` for another message or one that doesn't read.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        let lots = numbers(&held, 0)?.all(|read| Some([read.signed()?, read.signed()?]));
        Some(Self { lots: lots? })
    }
}

/// Another player went through a doorway: `{0: its entity, 1: the end it went in at, 2: six f32,
/// where it is now and its velocity}`.
#[derive(Clone, Debug, PartialEq)]
pub struct Crossed {
    pub entity: u64,
    pub door: u32,
    pub place: [f32; 3],
    pub velocity: [f32; 3],
}

impl Crossed {
    pub const TYPE_ID: u32 = 0x5256_0104;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let ([x, y, z], [a, b, c]) = (self.place, self.velocity);
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![
                RawField::uint(0, self.entity),
                RawField::uint(1, self.door.into()),
                RawField::bytes(2, floats([x, y, z, a, b, c])),
            ],
        }
    }

    /// Reads one; `None` for another message or one that doesn't read.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        let [x, y, z, a, b, c] = read_floats(&held, 2)?;
        Some(Self {
            entity: held.uint(0)?,
            door: held.uint(1)?,
            place: [x, y, z],
            velocity: [a, b, c],
        })
    }
}

/// The player went through the doorway end `door`, sent by its client: `{0: door, 1: eight f32, where
/// its feet are beyond, its velocity there, its yaw and its pitch}`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cross {
    pub door: u32,
    pub place: [f32; 3],
    pub velocity: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

impl Cross {
    pub const TYPE_ID: u32 = 0x5256_0111;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let ([x, y, z], [a, b, c]) = (self.place, self.velocity);
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![
                RawField::uint(0, self.door.into()),
                RawField::bytes(1, floats([x, y, z, a, b, c, self.yaw, self.pitch])),
            ],
        }
    }

    /// Reads one; `None` for another message or one that doesn't read.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        let [x, y, z, a, b, c, yaw, pitch] = read_floats(&held, 1)?;
        Some(Self {
            door: held.uint(0)?,
            place: [x, y, z],
            velocity: [a, b, c],
            yaw,
            pitch,
        })
    }
}

/// The player wants to be taken into its slot `slot`, 0 to 4, to lay a shape's twin there, sent by
/// its client: `{0: slot}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TwinHere {
    pub slot: u8,
}

impl TwinHere {
    pub const TYPE_ID: u32 = 0x5256_0112;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![RawField::uint(0, self.slot.into())],
        }
    }

    /// Reads one; `None` for another message or one that doesn't read.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        Some(Self {
            slot: held.uint(0)?,
        })
    }
}

/// The player wants the shape of panes that has one in the cell `cell` of the world turned round, its
/// front to the other side, sent by its client: `{0: x, 1: y, 2: z}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnShape {
    pub cell: [i32; 3],
}

impl TurnShape {
    pub const TYPE_ID: u32 = 0x5256_0114;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let [x, y, z] = self.cell.map(i64::from);
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![
                RawField::int(0, x),
                RawField::int(1, y),
                RawField::int(2, z),
            ],
        }
    }

    /// Reads one; `None` for another message or one that doesn't read.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        Some(Self {
            cell: [held.uint(0)?, held.uint(1)?, held.uint(2)?],
        })
    }
}

/// The player wants out of the pocket it is in, sent by its client: no fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeavePocket;

impl LeavePocket {
    pub const TYPE_ID: u32 = 0x5256_0113;

    #[must_use]
    pub fn to_raw(self) -> RawMessage {
        RawMessage::empty(Self::TYPE_ID)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn again(message: RawMessage) -> RawMessage {
        RawMessage::parse(message.encode().unwrap()).unwrap()
    }

    fn boot(front: u8) -> Opening {
        let mut mask = Mask::rectangle(2, 3).unwrap();
        mask.0[2] = 0b10;
        Opening {
            corner: [2572, 79, -9],
            front: Front::of_turn(front),
            mask,
        }
    }

    fn door(state: State) -> Door {
        Door {
            id: 300,
            opening: boot(3),
            state,
            alike: vec![0, 3],
        }
    }

    /// Each message byte for byte as the client contract has it.
    #[test]
    fn messages_go_as_the_contract_says() {
        let bytes = |message: RawMessage| message.encode().unwrap()[8..].to_vec();
        let open = State::Open {
            to: 3,
            leads: Carry::new(1, [2000, 0, -5]),
            lot: [2112, 2112],
        };
        let doors = Doors {
            lot: [512, -16],
            doors: vec![
                door(open),
                Door {
                    id: 7,
                    opening: boot(2),
                    state: State::Waits,
                    alike: vec![0],
                },
            ],
        };
        let mut expected = vec![0x03, 0x80, 0x04, 0x0A, 0x1F, 0x16, 0x26];
        // The first door.
        expected.extend([
            0xAC, 0x02, 0x1D, 0x98, 0x28, 0x9E, 0x01, 0x11, 0x03, 0x03, 0x03, 0x02,
        ]);
        expected.extend([
            0x02, 0x00, 0x03, 0x03, 0x01, 0xA0, 0x1F, 0x00, 0x09, 0x80, 0x21, 0x80, 0x21,
        ]);
        // The second.
        expected.extend([
            0x07, 0x10, 0x98, 0x28, 0x9E, 0x01, 0x11, 0x03, 0x03, 0x03, 0x02, 0x01, 0x00,
        ]);
        expected.push(0x0F);
        assert_eq!(
            bytes(doors.to_raw()),
            expected,
            "{:02x?}",
            bytes(doors.to_raw())
        );
        let shapes = Shapes {
            stands: vec![1, 2, 0, 0, 0],
            shapes: vec![OwnShape {
                slot: 1,
                opening: Opening {
                    corner: [4, 50, 11],
                    ..boot(1)
                },
                alike: 2,
            }],
        };
        assert_eq!(
            bytes(shapes.to_raw()),
            [
                0x06, 0x05, 1, 2, 0, 0, 0, 0x0E, 0x0A, 0x01, 0x01, 0x08, 0x64, 0x16, 0x03, 0x03,
                0x03, 0x02, 0x02, 0x0F
            ]
        );
        let looks = Looks {
            lots: vec![[2112, 2112]],
        };
        assert_eq!(
            bytes(looks.to_raw()),
            [0x06, 0x04, 0x80, 0x21, 0x80, 0x21, 0x0F]
        );
        let cross = Cross {
            door: 300,
            place: [1.0, 2.0, 3.0],
            velocity: [0.0, 0.0, -4.0],
            yaw: 0.5,
            pitch: 0.0,
        };
        let mut expected = vec![0x03, 0xAC, 0x02, 0x0E, 0x20];
        for v in [1.0_f32, 2.0, 3.0, 0.0, 0.0, -4.0, 0.5, 0.0] {
            expected.extend(v.to_le_bytes());
        }
        expected.push(0x0F);
        assert_eq!(bytes(cross.to_raw()), expected);
        assert_eq!(bytes(TwinHere { slot: 4 }.to_raw()), [0x03, 0x04, 0x0F]);
        let turn = TurnShape {
            cell: [2572, 79, -9],
        };
        assert_eq!(
            bytes(turn.to_raw()),
            [0x03, 0x8C, 0x14, 0x0B, 0x4F, 0x12, 0x11, 0x0F]
        );
        assert_eq!(bytes(LeavePocket.to_raw()), [0x0F]);
        let id = LeavePocket.to_raw().encode().unwrap()[4..8].to_vec();
        assert_eq!(id, [0x13, 0x01, 0x56, 0x52]);
    }

    #[test]
    fn messages_read_as_written() {
        let states = [
            State::Waits,
            State::Many,
            State::Apart { to: 4 },
            State::Coming { to: 0 },
            State::Full { to: 2 },
            State::Open {
                to: 1,
                leads: Carry::new(3, [-2100, 7, 2090]),
                lot: [-16, 32],
            },
        ];
        let doors = Doors {
            lot: [-512, 4080],
            doors: states.map(door).to_vec(),
        };
        assert_eq!(Doors::from_raw(&again(doors.to_raw())), Some(doors.clone()));
        let none = Doors {
            lot: [0, 0],
            doors: Vec::new(),
        };
        assert_eq!(Doors::from_raw(&again(none.to_raw())), Some(none));
        let shape = OwnShape {
            slot: 4,
            opening: boot(2),
            alike: 3,
        };
        for shapes in [
            Shapes::default(),
            Shapes {
                stands: vec![0, 1],
                shapes: vec![shape; 3],
            },
        ] {
            assert_eq!(Shapes::from_raw(&again(shapes.to_raw())), Some(shapes));
        }
        let looks = Looks {
            lots: vec![[2112, -7], [0, 1]],
        };
        assert_eq!(Looks::from_raw(&again(looks.to_raw())), Some(looks));
        let crossed = Crossed {
            entity: 1 << 40,
            door: 9,
            place: [0.5, 80.0, -3.25],
            velocity: [4.0, -1.0, 0.0],
        };
        assert_eq!(Crossed::from_raw(&again(crossed.to_raw())), Some(crossed));
        let cross = Cross {
            door: 1,
            place: [1.5; 3],
            velocity: [0.0; 3],
            yaw: -3.0,
            pitch: 0.25,
        };
        assert_eq!(Cross::from_raw(&again(cross.to_raw())), Some(cross));
        let twin = TwinHere { slot: 3 };
        assert_eq!(TwinHere::from_raw(&again(twin.to_raw())), Some(twin));
        let turn = TurnShape {
            cell: [-4096, 0, 8191],
        };
        assert_eq!(TurnShape::from_raw(&again(turn.to_raw())), Some(turn));
        // Another message, and one cut short anywhere.
        assert_eq!(Cross::from_raw(&twin.to_raw()), None);
        let whole = doors.to_raw();
        let held = whole.fields[2].value.as_bytes().unwrap().clone();
        let ends: Vec<usize> = (0..doors.doors.len())
            .map(|n| {
                let some = Doors {
                    doors: doors.doors[..n].to_vec(),
                    ..doors
                };
                some.to_raw().fields[2].value.as_bytes().unwrap().len()
            })
            .collect();
        for cut in (0..held.len()).filter(|cut| !ends.contains(cut)) {
            let mut short = whole.clone();
            short.fields[2] = RawField::bytes(2, held.slice(..cut));
            assert_eq!(Doors::from_raw(&short), None, "{cut}");
        }
    }
}
