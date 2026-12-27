//! The doorways of a world: one end for each shape of portal panes in a build that stands
//! ([`crate::links`]), who is told of them, who looks through and who goes through.
//!
//! A doorway is open while its other end stands as well. It leads straight on, by a turn of quarters
//! and a shift of whole blocks, so that nothing but the two openings says where. Its blocks stay
//! panes to the world: a client that knows portals takes them for air while it is open, everybody
//! else, every mob and every shot meets glass.
//!
//! Who stands before one that leads into a pocket looks into that pocket (`Player::looks`): its
//! lot's column goes to it, and so does what happens there.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use libretrv_doors::{Carry, End, Opening};
use libretrv_store::AccountId;
use tracing::debug;

use crate::cornerstone::PlotSpec;
use crate::data::Links as Rules;
use crate::events::{Outgoing, SessionId, WorldEvent};
use crate::geom::{BlockPos, Position, Rotation};
use crate::instance::{Instance, Player};
use crate::links::Links;
use crate::pockets::Space;

/// Half the height of a player's body: its middle, not its feet, goes through a doorway.
const MIDDLE: f32 = 0.55;

/// How far beside the open cells the middle of who goes through may have been, in blocks.
const BESIDE: f32 = 0.5;

/// How long a doorway that closed is remembered: longer than anything asks (`grace` and `linger` of
/// tuning.yaml's `links`).
const KEPT: Duration = Duration::from_secs(5);

/// How many things of the pockets newly looked into one call shows ([`Instance::look_through`]), at
/// some hundredth of a millisecond each, and what a pocket's column counts for itself.
const SHOWN: usize = 600;
const EACH: usize = 50;

/// What a doorway is, seen from one of its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoorState {
    /// There is no other of its shape.
    Waits,
    /// There are three of its shape or more: none of them leads anywhere.
    Many,
    /// It is one of two, the other in the slot `to`, which nothing leads to from the build that
    /// stands on the owner's plot.
    Apart { to: u8 },
    /// It is one of two, and the other's build is to stand.
    Coming { to: u8 },
    /// The other's build can't stand here now.
    Full { to: u8 },
    /// It leads into the slot `to`, on the lot at `lot`.
    Open { to: u8, leads: Carry, lot: [i32; 2] },
}

/// One end of a doorway, as those before it are told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Door {
    /// Its number in its world. One that opens has a number of its own until it closes.
    pub id: u32,
    /// Its cells in the world.
    pub opening: Opening,
    pub state: DoorState,
    /// The slot of every shape like it, its own among them.
    pub alike: Vec<u8>,
}

impl Door {
    fn end(&self) -> Option<End> {
        match self.state {
            DoorState::Open { leads, .. } => Some(End {
                opening: self.opening,
                leads,
            }),
            _ => None,
        }
    }

    /// The slot its other end is in, if it is one of two.
    fn to(&self) -> Option<u8> {
        match self.state {
            DoorState::Waits | DoorState::Many => None,
            DoorState::Apart { to }
            | DoorState::Coming { to }
            | DoorState::Full { to }
            | DoorState::Open { to, .. } => Some(to),
        }
    }
}

/// The doorways of a world.
#[derive(Debug, Default)]
pub(crate) struct Doors {
    /// Those of each build that stands, by its lot.
    lots: BTreeMap<[i32; 2], LotDoors>,
    /// The doorways that closed a moment ago, the oldest first: a step on its way still counts, and
    /// who looked through one goes on for a moment.
    closed: VecDeque<Closed>,
    /// The number of the next.
    next: u32,
    /// Whether somebody is to look into a pocket that isn't shown to it yet.
    behind: bool,
}

#[derive(Debug)]
struct LotDoors {
    owner: AccountId,
    doors: Vec<Door>,
}

#[derive(Debug)]
struct Closed {
    owner: AccountId,
    door: Door,
    at: Instant,
}

/// Why a player doesn't go through a doorway.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CrossRefusal {
    #[error("its client knows no portals, or it is dead or in no world")]
    Nobody,
    #[error("no such doorway is open")]
    Closed,
    #[error("the doorway is in another space")]
    Elsewhere,
    #[error("the place is not beyond the opening")]
    Beside,
}

/// A doorway somebody is about to go through (`Instance::way`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Way {
    pub end: End,
    /// Where its player's feet were as it went in, by where it came out.
    pub before: [f32; 3],
}

impl PlotSpec {
    /// How the lot's own frame lies in the world ([`PlotSpec::world_of`]).
    pub(crate) fn carry(&self) -> Option<Carry> {
        let cell = |local| self.world_of(local).map(BlockPos::to_array);
        let (corner, right, on) = (cell([0, 0, 0])?, cell([1, 0, 0])?, cell([0, 0, 1])?);
        (0..4)
            .map(|turns| Carry::new(turns, corner))
            .find(|carry| (carry.cell([1, 0, 0]), carry.cell([0, 0, 1])) == (right, on))
    }
}

/// The place in the box of the opening's cells that is nearest to `at`.
fn nearest(opening: &Opening, at: [f32; 3]) -> [f32; 3] {
    let (wide, high) = opening.mask.size();
    let (_, along) = opening.axis().across();
    let mut size = [1, high, 1];
    size[along] = wide;
    std::array::from_fn(|axis| {
        let low = opening.corner[axis] as f32;
        at[axis].max(low).min(low + size[axis] as f32)
    })
}

/// How far `at` is from the box of the opening's cells, in blocks.
fn away(opening: &Opening, at: [f32; 3]) -> f32 {
    let nearest = nearest(opening, at);
    let gap = |axis: usize| nearest[axis] - at[axis];
    gap(0).hypot(gap(1)).hypot(gap(2))
}

/// A way out of one space into another: an open doorway, or one that closed a moment ago.
struct Passage {
    /// The space it is in, and the one it leads into.
    space: Space,
    into: Space,
    end: End,
    /// Whether it closed: only who looked through it already goes on.
    late: bool,
}

/// Whether the middle `at` of somebody, counted on as if it had gone straight ahead, is just beyond
/// the opening: within [`BESIDE`] of its cells, and as much more as it went on from there, since
/// nobody has to go through at a right angle.
fn is_in(opening: &Opening, at: [f32; 3]) -> bool {
    let (across, along) = opening.axis().across();
    let on = (at[across] - opening.middle()).abs();
    let near = |cell: [i32; 3]| {
        let gap = |axis: usize| {
            let low = cell[axis] as f32;
            (low - at[axis]).max(at[axis] - low - 1.0)
        };
        gap(along) <= BESIDE + on && gap(1) <= BESIDE + on
    };
    on <= STEP && opening.cells().any(near)
}

/// How far beyond the middle of the panes somebody may be that says it went through: a frame's way
/// of the fastest mount on a slow machine.
const STEP: f32 = 8.0;

impl Instance {
    /// The doors `links` has on each build of `owner` that stands, at `now`; `failed` says of a
    /// slot that it can't stand here. Told to who holds a build's column and knows portals, where
    /// they changed.
    pub(crate) fn set_doors(
        &mut self,
        owner: AccountId,
        links: &Links,
        failed: impl Fn(u8) -> bool,
        now: Instant,
    ) -> Vec<Outgoing> {
        // Each build that stands: its slot, its lot and whether it is whole.
        let builds: Vec<(u8, PlotSpec, bool)> = (self.plots.owned(owner))
            .filter_map(|plot| {
                let whole = plot.state() == crate::PlotState::Ready;
                Some((plot.cornerstone.as_deref()?.slot(), plot.spec, whole))
            })
            .collect();
        let home = self.home(owner).map(|(_, slot)| slot);
        let reached = home.map(|home| links.reached(home)).unwrap_or_default();
        let on = |slot: u8| builds.iter().find(|(stands, ..)| *stands == slot);
        let mut events = Vec::new();
        for &(slot, spec, whole) in &builds {
            let Some(carry) = spec.carry() else {
                continue;
            };
            let doors = links.of(slot).iter().enumerate().map(|(at, local)| {
                let one = (slot, at);
                let opening = local.carried(carry);
                let twin = links
                    .twin(one)
                    .and_then(|twin| Some((twin.0, *links.get(twin)?)));
                let state = match twin {
                    None if links.alike(one).len() > 1 => DoorState::Many,
                    None => DoorState::Waits,
                    Some((to, other)) => match on(to) {
                        Some((_, there, true)) if whole => leads(local, &opening, &other, there)
                            .map_or(DoorState::Full { to }, |leads| DoorState::Open {
                                to,
                                leads,
                                lot: there.origin,
                            }),
                        Some(_) => DoorState::Coming { to },
                        None if !reached.contains(&slot) => DoorState::Apart { to },
                        None if failed(to) => DoorState::Full { to },
                        None => DoorState::Coming { to },
                    },
                };
                let alike = links.alike(one).iter().map(|(slot, _)| *slot).collect();
                (opening, state, alike)
            });
            let doors = doors.collect();
            events.extend(self.set_lot_doors((owner, spec.origin), doors, now));
        }
        events
    }

    fn set_lot_doors(
        &mut self,
        (owner, lot): (AccountId, [i32; 2]),
        doors: Vec<(Opening, DoorState, Vec<u8>)>,
        now: Instant,
    ) -> Vec<Outgoing> {
        let held = self.doors.lots.remove(&lot).map(|held| held.doors);
        let mut held = held.unwrap_or_default();
        let same = held.len() == doors.len()
            && (held.iter().zip(&doors)).all(|(held, (opening, state, alike))| {
                (&held.opening, &held.state, &held.alike) == (opening, state, alike)
            });
        if same {
            if !held.is_empty() {
                let doors = held;
                self.doors.lots.insert(lot, LotDoors { owner, doors });
            }
            return Vec::new();
        }
        let mut next = self.doors.next;
        let doors: Vec<Door> = doors
            .into_iter()
            .map(|(opening, state, alike)| {
                let before = held.iter().position(|held| held.opening == opening);
                let before = before.map(|at| held.swap_remove(at));
                // An open one that leads where it did keeps its number, and so does one that was
                // closed and still is.
                let keeps = before.as_ref().filter(|before| {
                    before.state == state || (before.end().is_none() && !is_open(state))
                });
                let id = keeps.map_or_else(
                    || {
                        next = next.wrapping_add(1);
                        next
                    },
                    |before| before.id,
                );
                if let Some(before) = before.filter(|before| before.id != id) {
                    self.doors.close(owner, before, now);
                }
                Door {
                    id,
                    opening,
                    state,
                    alike,
                }
            })
            .collect();
        for gone in held {
            self.doors.close(owner, gone, now);
        }
        self.doors.next = next;
        let told = WorldEvent::Doors {
            lot,
            doors: doors.clone(),
        };
        if !doors.is_empty() {
            self.doors.lots.insert(lot, LotDoors { owner, doors });
        }
        self.to_knowing(lot, &told)
    }

    /// `event`, about the lot at `lot`, for who holds its column and knows portals.
    fn to_knowing(&self, lot: [i32; 2], event: &WorldEvent) -> Vec<Outgoing> {
        let cell = BlockPos::new(lot[0], 0, lot[1]);
        let knows = |to: &SessionId| self.player_state(*to).is_some_and(|player| player.portals);
        let holders = self
            .sessions()
            .filter(knows)
            .filter(|&to| self.has_column(to, cell));
        Outgoing::each(holders, event).collect()
    }

    /// The doors of the build on the lot at `lot`.
    #[cfg(test)]
    pub(crate) fn doors_on(&self, lot: [i32; 2]) -> &[Door] {
        self.doors.lots.get(&lot).map_or(&[], |lot| &lot.doors)
    }

    /// The build on the lot at `lot` goes, and its doors with it, at `now`: nobody goes through
    /// any of them from now on.
    pub(crate) fn shut_doors(&mut self, lot: [i32; 2]) -> Vec<Outgoing> {
        if self.doors.lots.remove(&lot).is_none() {
            return Vec::new();
        }
        let doors = Vec::new();
        self.to_knowing(lot, &WorldEvent::Doors { lot, doors })
    }

    /// The doors of the lots `origins`, whose columns the player of `session` was just sent: one
    /// with a plot and no doors is told so too, or its client would keep those it had.
    pub(crate) fn show_doors(&self, session: SessionId, origins: &[[i32; 2]]) -> Vec<Outgoing> {
        let knows = self
            .player_state(session)
            .is_some_and(|player| player.portals);
        if !knows || !self.content().linked_slots {
            return Vec::new();
        }
        let lots = origins
            .iter()
            .filter(|&&[x, z]| self.plots.at(BlockPos::new(x, 0, z)).is_some());
        let told = lots.map(|&lot| {
            let doors = self.doors.lots.get(&lot).map(|lot| lot.doors.clone());
            let doors = doors.unwrap_or_default();
            Outgoing::new(session, WorldEvent::Doors { lot, doors })
        });
        told.collect()
    }

    /// What the player of `session`, whose client knows portals, is told as it enters: that linked
    /// slots are in use here, by its own shapes, none yet, and the doors of the builds whose
    /// columns it holds.
    pub(crate) fn show_links(&self, session: SessionId) -> Vec<Outgoing> {
        let knows = self
            .player_state(session)
            .is_some_and(|player| player.portals);
        if !knows || !self.content().linked_slots {
            return Vec::new();
        }
        let none = WorldEvent::Shapes(Box::default());
        let mut events = vec![Outgoing::new(session, none)];
        let held = |[x, z]: [i32; 2]| self.has_column(session, BlockPos::new(x, 0, z));
        let lots = self.doors.lots.iter().filter(|(lot, _)| held(**lot));
        events.extend(lots.map(|(&lot, held)| {
            let doors = held.doors.clone();
            Outgoing::new(session, WorldEvent::Doors { lot, doors })
        }));
        events
    }

    /// The slots of `owner`'s that somebody whose client knows portals is before a door to,
    /// within `near` blocks, whether that is open or not.
    pub(crate) fn doors_near(&self, owner: AccountId, near: f32) -> BTreeSet<u8> {
        let people: Vec<(Space, [f32; 3])> = (self.sim.players.values())
            .filter(|player| player.portals)
            .map(|player| player.position.to_array())
            .map(|at| (self.sim.space_at(at), at))
            .collect();
        let mut slots = BTreeSet::new();
        if people.is_empty() {
            return slots;
        }
        for (&[x, z], lot) in self.doors.lots.iter().filter(|(_, lot)| lot.owner == owner) {
            let space = self.space_of(BlockPos::new(x, 0, z));
            for door in &lot.doors {
                let Some(to) = door.to().filter(|to| !slots.contains(to)) else {
                    continue;
                };
                let before = |&(is_in, at): &(Space, [f32; 3])| {
                    is_in == space && away(&door.opening, at) <= near
                };
                if people.iter().any(before) {
                    slots.insert(to);
                }
            }
        }
        slots
    }

    /// Who is in the pocket of `owner`'s build of `slot`.
    pub(crate) fn who_is_in(&self, owner: AccountId, slot: u8) -> Vec<(SessionId, AccountId)> {
        let Some((place, _)) = self.pocket_of(owner, slot) else {
            return Vec::new();
        };
        let inside =
            |player: &Player| self.sim.space_at(player.position.to_array()) == Space::Pocket(place);
        let players = self.sim.players.iter().filter(|(_, player)| inside(player));
        players
            .map(|(&session, player)| (session, player.account))
            .collect()
    }

    /// The doors of `owner`'s builds that stand here, each with its slot.
    pub(crate) fn doors_of(&self, owner: AccountId) -> Vec<(u8, Door)> {
        let builds = self.plots.owned(owner);
        let doors = builds.filter_map(|plot| {
            let slot = plot.cornerstone.as_deref()?.slot();
            let lot = self.doors.lots.get(&plot.spec.origin)?;
            Some(lot.doors.iter().map(move |door| (slot, door.clone())))
        });
        doors.flatten().collect()
    }

    /// Two places for the feet of somebody that goes through the open door `id`: a step before its
    /// lowest cell, on the side that has room, and a little beyond.
    pub(crate) fn steps_through(&self, id: u32) -> Option<(Position, Position)> {
        let mut doors = self.doors.lots.values().flat_map(|lot| &lot.doors);
        let end = doors.find(|door| door.id == id)?.end()?;
        let (across, along) = end.opening.axis().across();
        let mut foot = end.opening.corner.map(|v| v as f32 + 0.5);
        foot[along] += end.opening.mask.0[0].trailing_zeros() as f32;
        foot[1] = end.opening.corner[1] as f32;
        let at = |by: f32| {
            let mut at = foot;
            at[across] += by;
            at
        };
        let place = |[x, y, z]: [f32; 3]| Position::new(x, y, z);
        let side = [-1.0, 1.0]
            .into_iter()
            .find(|side| self.has_room(place(at(*side))));
        let side = side.unwrap_or(-1.0);
        Some((place(at(side)), place(end.leads.place(at(-0.3 * side)))))
    }

    /// The lot the open door `door` of `owner`'s leads to, while the build it was opened to stands
    /// there.
    fn beyond(&self, owner: AccountId, door: &Door) -> Option<[i32; 2]> {
        let DoorState::Open { to, lot, .. } = door.state else {
            return None;
        };
        let build = self.plots.at(BlockPos::new(lot[0], 0, lot[1]))?;
        let build = build.cornerstone.as_deref()?;
        ((build.owner(), build.slot()) == (owner, to)).then_some(lot)
    }

    /// The doorways one looks through at `now`: those that are open, and those that closed less than
    /// `linger` ago.
    fn passages(&self, rules: &Rules, now: Instant) -> Vec<Passage> {
        let passage = |owner: AccountId, door: &Door, late: bool| {
            let [to_x, to_z] = self.beyond(owner, door)?;
            let [x, _, z] = door.opening.corner;
            Some(Passage {
                space: self.space_of(BlockPos::new(x, 0, z)),
                into: self.space_of(BlockPos::new(to_x, 0, to_z)),
                end: door.end()?,
                late,
            })
        };
        let lots = self.doors.lots.values();
        let open = lots.flat_map(|lot| lot.doors.iter().map(|door| (lot.owner, door)));
        let open = open.filter_map(|(owner, door)| passage(owner, door, false));
        let fresh = |closed: &&Closed| now.saturating_duration_since(closed.at) < rules.linger;
        let closed = self.doors.closed.iter().rev().take_while(fresh);
        let closed = closed.filter_map(|closed| passage(closed.owner, &closed.door, true));
        open.chain(closed).collect()
    }

    /// The pockets the player `player`, at `at`, is to look into through `passages`, each with how
    /// far its nearest door is, the nearest first: those an open door within `near` blocks leads
    /// into, or where it looks into them already within `keeps`, then also through one that closed;
    /// `looks` in all, the one it is in among them.
    ///
    /// For one in a pocket the doors of the space beyond each of its own count too, by the way
    /// there and on: it has just stepped in, and what it saw beside that door outside is still
    /// before its eyes.
    fn looks_from(
        &self,
        player: &Player,
        at: [f32; 3],
        rules: &Rules,
        passages: &[Passage],
    ) -> Vec<(u8, f32)> {
        if !player.portals {
            return Vec::new();
        }
        let own = self.sim.space_at(at);
        let mut found: BTreeMap<u8, f32> = BTreeMap::new();
        let mut finds = |into: Space, away: f32, late: bool| {
            let Space::Pocket(place) = into else {
                return;
            };
            let looks = player.looks.contains(&place);
            let far = if looks { rules.keeps } else { rules.near };
            if into != own && away <= far && (looks || !late) {
                let least = found.entry(place).or_insert(away);
                *least = least.min(away);
            }
        };
        let from = |space: Space| {
            passages
                .iter()
                .filter(move |passage| passage.space == space)
        };
        for passage in from(own) {
            let way = away(&passage.end.opening, at);
            if way > rules.keeps {
                continue;
            }
            finds(passage.into, way, passage.late);
            if own == Space::World {
                continue;
            }
            let there = passage.end.leads.place(nearest(&passage.end.opening, at));
            for next in from(passage.into) {
                let way = way + away(&next.end.opening, there);
                finds(next.into, way, passage.late || next.late);
            }
        }
        let mut found: Vec<(u8, f32)> = found.into_iter().collect();
        // Where there are more, those it looks into already stay unless another is that much
        // nearer, or of two as near as each other one would come and one go with every step.
        let counts = |&(place, away): &(u8, f32)| {
            let looks = player.looks.contains(&place);
            if looks {
                away - (rules.keeps - rules.near)
            } else {
                away
            }
        };
        found.sort_by(|a, b| counts(a).total_cmp(&counts(b)));
        // The one it is in is one of them.
        let others = usize::from(own != Space::World);
        found.truncate(rules.looks.saturating_sub(others));
        found.sort_by(|a, b| a.1.total_cmp(&b.1));
        found
    }

    /// Every player looks through the doors it is before now, at `now`. A pocket newly looked into
    /// brings its player everything in it, so that a call shows [`SHOWN`] things and no more, one
    /// pocket at least; the others follow with the next ([`Doors::behind`]). Of all the players' the
    /// nearest to its door goes first: who is about to step through waits for nobody that only
    /// looks from afar.
    pub(crate) fn look_through(&mut self, now: Instant) -> Vec<Outgoing> {
        let rules = self.content().data.tuning().links.clone();
        let passages = self.passages(&rules, now);
        // Whose looks change, what of them it has already, and what is new to somebody.
        let mut changed: BTreeMap<SessionId, Vec<u8>> = BTreeMap::new();
        let mut new: Vec<(f32, SessionId, u8)> = Vec::new();
        for (&session, player) in self.sim.players.iter().filter(|(_, p)| p.portals) {
            let looks = self.looks_from(player, player.position.to_array(), &rules, &passages);
            let (has, lacks): (Vec<_>, Vec<_>) =
                (looks.into_iter()).partition(|(place, _)| player.looks.contains(place));
            if !lacks.is_empty() || has.len() != player.looks.len() {
                let has = has.into_iter().map(|(place, _)| place);
                changed.insert(session, has.collect());
            }
            new.extend(
                lacks
                    .into_iter()
                    .map(|(place, away)| (away, session, place)),
            );
        }
        new.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut left = Some(SHOWN);
        self.doors.behind = false;
        for (_, session, place) in new {
            let Some(things_left) = left else {
                self.doors.behind = true;
                break;
            };
            let lot = self.sim.corner.map(|corner| corner.lot(place));
            let things = lot.map_or(0, |lot| self.things_in(lot));
            left = things_left.checked_sub(things + EACH);
            changed.entry(session).or_default().push(place);
        }
        let mut events = Vec::new();
        for (session, mut looks) in changed {
            looks.sort_unstable();
            let had = self.player_state(session).map(|player| &player.looks);
            if had != Some(&looks) {
                events.extend(self.moves_sight(session, None, looks, now));
            }
        }
        events
    }

    /// Whether some players' looks wait for the next [`Instance::look_through`].
    pub(crate) fn looks_wait(&self) -> bool {
        self.doors.behind
    }

    /// What the player of `session` would look into at `at`.
    pub(crate) fn looks_at(&self, session: SessionId, at: Position, now: Instant) -> Vec<u8> {
        let rules = &self.content().data.tuning().links;
        let Some(player) = self.player_state(session) else {
            return Vec::new();
        };
        let looks = self.looks_from(player, at.to_array(), rules, &self.passages(rules, now));
        let mut looks: Vec<u8> = looks.into_iter().map(|(place, _)| place).collect();
        looks.sort_unstable();
        looks
    }

    /// The door `id` for the player of `session`, which says it went through and is at `to` now,
    /// its feet: open, or closed less than `grace` ago, in the space it is in, and before it.
    pub(crate) fn way(
        &self,
        session: SessionId,
        id: u32,
        to: [f32; 3],
        now: Instant,
    ) -> Result<Way, CrossRefusal> {
        let player = self
            .player_state(session)
            .filter(|p| p.portals && p.death.is_none());
        let player = player.ok_or(CrossRefusal::Nobody)?;
        let lots = self.doors.lots.values();
        let open = lots.flat_map(|lot| lot.doors.iter().map(|door| (lot.owner, door)));
        let grace = self.content().data.tuning().links.grace;
        let fresh = |closed: &&Closed| now.saturating_duration_since(closed.at) < grace;
        let closed = self.doors.closed.iter().filter(fresh);
        let closed = closed.map(|closed| (closed.owner, &closed.door));
        let (owner, door) =
            (open.chain(closed).find(|(_, door)| door.id == id)).ok_or(CrossRefusal::Closed)?;
        let end = door.end().ok_or(CrossRefusal::Closed)?;
        // Both builds stand as they did, or there is nothing beyond.
        let [x, y, z] = end.opening.corner;
        let near = self
            .plots
            .at(BlockPos::new(x, y, z))
            .and_then(|plot| plot.cornerstone.as_deref());
        if near.is_none_or(|near| near.owner() != owner) || self.beyond(owner, door).is_none() {
            return Err(CrossRefusal::Closed);
        }
        let far = end.back().opening;
        let space = |[x, y, z]: [i32; 3]| self.space_of(BlockPos::new(x, y, z));
        if self.sim.space_at(player.position.to_array()) != space(end.opening.corner) {
            return Err(CrossRefusal::Elsewhere);
        }
        if to.iter().any(|v| !v.is_finite()) || self.sim.space_at(to) != space(far.corner) {
            return Err(CrossRefusal::Beside);
        }
        let back = end.leads.back();
        let [x, y, z] = back.place(to);
        if !is_in(&end.opening, [x, y + MIDDLE, z]) {
            return Err(CrossRefusal::Beside);
        }
        Ok(Way {
            end,
            before: [x, y, z],
        })
    }

    /// The player of `session` went through a doorway and is at `to` now ([`Instance::way`]
    /// passed): who sees it go, come or both is told.
    pub(crate) fn cross(
        &mut self,
        session: SessionId,
        door: u32,
        (to, rotation, velocity): (Position, Rotation, [f32; 3]),
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(player) = self.player_state(session) else {
            return Vec::new();
        };
        let (entity, from) = (player.entity, player.position);
        let into = self.sim.space_at(to.to_array());
        let from = self.sim.space_at(from.to_array());
        let crossed = WorldEvent::PlayerCrossed {
            entity,
            door,
            position: to,
            velocity,
        };
        let sees = |instance: &Self, space| -> Vec<SessionId> {
            let knows = |(&to, player): (&SessionId, &Player)| {
                let sees = to != session && player.portals && instance.sim.sees_into(to, space);
                sees.then_some(to)
            };
            instance.sim.players.iter().filter_map(knows).collect()
        };
        let before = sees(self, from);
        // Who sees where it goes in is told before that it is gone, who only sees where it comes
        // out once it is there.
        let mut events: Vec<Outgoing> = Outgoing::each(before.iter().copied(), &crossed).collect();
        let looks = self.looks_at(session, to, now);
        events.extend(self.moves_sight(session, Some((to, velocity)), looks, now));
        if let Some(player) = self.sim.players.get_mut(&session) {
            player.rotation = rotation;
            player.moved_at = Some(now);
        }
        let after = sees(self, into);
        let after = after.into_iter().filter(|to| !before.contains(to));
        events.extend(Outgoing::each(after, &crossed));
        debug!(world = %self.id(), %session, door, ?from, ?into, "a player goes through a doorway");
        events
    }

    /// The lot of `owner`'s own build the player of `session` is in, or its home's when it is in
    /// the world outside within `near` blocks of that.
    pub(crate) fn own_lot_near(
        &self,
        session: SessionId,
        owner: AccountId,
        near: f32,
    ) -> Option<PlotSpec> {
        let at = self.player_state(session)?.position;
        let plot = match self.sim.space_at(at.to_array()) {
            Space::World => {
                let home = self.plots.home(owner)?;
                let [x, z] = home.spec.origin.map(|v| v as f32 + 8.0);
                ((at.x - x).hypot(at.z - z) <= near + 12.0).then_some(home)?
            }
            Space::Pocket(_) => {
                let pocket = self.plots.at(at.block()?)?;
                let own = pocket.cornerstone.as_deref()?.owner() == owner;
                own.then_some(pocket)?
            }
        };
        Some(plot.spec)
    }

    /// The place on the lot `there` that the player of `session` is at on the lot `here`, both of
    /// one owner and so facing alike; where that isn't on the lot or isn't free, the free place
    /// nearest to its plot.
    pub(crate) fn same_place(
        &self,
        session: SessionId,
        here: &PlotSpec,
        there: &PlotSpec,
    ) -> Position {
        let at = self.player_state(session).map(|player| player.position);
        let same = at.filter(|at| at.block().and_then(|at| here.local_of(at)).is_some());
        let same = same.map(|at| {
            let shift = |axis: usize| (there.origin[axis] - here.origin[axis]) as f32;
            Position::new(
                at.x + shift(0),
                at.y + (there.floor - here.floor) as f32,
                at.z + shift(1),
            )
        });
        let [x, y, z] = there.stand();
        self.landing_by(there, same.unwrap_or(Position::new(x, y, z)))
    }
}

/// Where the end `opening` of the shape `local` leads to: to `other`, the same shape in the frame
/// of the lot of `there`. Both lots face alike, so that the turn is the one between the shapes.
fn leads(local: &Opening, opening: &Opening, other: &Opening, there: &PlotSpec) -> Option<Carry> {
    let turns = local.leads_to(other)?.leads.turns();
    let far = other.carried(there.carry()?);
    let end = End::to(*opening, turns.into(), far.corner);
    (end.back().opening == far).then_some(end.leads)
}

fn is_open(state: DoorState) -> bool {
    matches!(state, DoorState::Open { .. })
}

impl Doors {
    /// `door` is no more: where it was open, a step on its way still counts for a moment.
    fn close(&mut self, owner: AccountId, door: Door, now: Instant) {
        let old = |closed: &Closed| now.saturating_duration_since(closed.at) >= KEPT;
        while self.closed.front().is_some_and(old) {
            self.closed.pop_front();
        }
        if door.end().is_some() {
            let at = now;
            self.closed.push_back(Closed { owner, door, at });
        }
    }
}
