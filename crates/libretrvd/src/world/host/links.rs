//! Linked cornerstone slots on the server's side of the wire (`libretrv_world::links`): what a
//! client that knows portals is told of doorways, and what it asks: to have gone through one, to be
//! taken into another of its slots, to leave a pocket. Every other client is told none of it.

use std::time::Instant;

use libretrv_admin::results::CornerstoneDoor;
use libretrv_codec::{RawMessage, portals};
use libretrv_store::{AccountId, Store};
use libretrv_world::doors::{CrossRefusal, Door, DoorState};
use libretrv_world::links::{OwnShapes, Stands};
use libretrv_world::{Position, Rotation, SessionId, WorldEvent};
use tracing::debug;

use super::WorldHost;
use crate::world::build;

/// Why a player's crossing of a doorway was refused (`crate::telemetry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepRefusal {
    /// The world has no such doorway open, or the player isn't beyond it.
    Door(CrossRefusal),
    /// The doorway is farther than its player can have come since its last move, or the shape to be
    /// turned round is out of its reach.
    Afar,
    /// It goes to and fro, or turns shapes round, more often than anybody can.
    TooOften,
}

/// The crossings or turns of shapes a player has left: so many a second, saved up for a while, as a
/// line that stalled brings them all at once.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Allowance {
    /// How many there were left at the last one, and when that was; `None` before the first.
    last: Option<(f64, Instant)>,
}

impl Allowance {
    /// Takes one at `now`, of `rate` a second and `most` saved up; whether there was one.
    fn take(&mut self, (rate, most): (f64, f64), now: Instant) -> bool {
        let left = self.last.map_or(most, |(left, at)| {
            let passed = now.saturating_duration_since(at).as_secs_f64();
            (left + passed * rate).min(most)
        });
        let taken = left >= 1.0;
        self.last = Some((if taken { left - 1.0 } else { left }, now));
        taken
    }
}

impl WorldHost {
    /// At a think, what is linked between the players' slots is brought up to date.
    pub(super) fn follow_links(&mut self, store: &mut Store, now: Instant) {
        let events = self.registry.tend_links(store, now);
        if !events.is_empty() {
            self.route_joined(events);
        }
    }

    /// `session`'s client says its player went through a doorway, `arrived` then, its moves
    /// `excused` or not: it is beyond, and those who see it are told, or it is sent back to where
    /// it was. While a client that was sent back hasn't said it is there, nothing of it counts.
    pub(crate) fn cross(
        &mut self,
        session: SessionId,
        cross: portals::Cross,
        arrived: Instant,
        excused: bool,
    ) {
        if self.waits_for_client(session, arrived) {
            return;
        }
        let [x, y, z] = cross.place;
        let to = Position::new(x, y, z);
        let rotation = Rotation {
            yaw: cross.yaw,
            pitch: cross.pitch,
        };
        if let Err(refusal) = self.may_cross(session, cross.door, to, arrived, excused) {
            debug!(%session, door = cross.door, ?refusal, "a crossing refused; sent back");
            self.count_refused(&refusal);
            self.refuse_place(session, arrived);
            return;
        }
        // What the others did before it goes out before it.
        self.send_relays();
        let how = (to, rotation, cross.velocity);
        match self.registry.cross(session, cross.door, how, arrived) {
            Ok(events) => {
                self.put_beyond(session, cross.place, arrived);
                self.route(events, None);
            }
            Err(refusal) => {
                // `may_cross` asked the same a moment ago.
                self.count_refused(&StepRefusal::Door(refusal));
                self.refuse_place(session, arrived);
            }
        }
    }

    fn may_cross(
        &mut self,
        session: SessionId,
        door: u32,
        to: Position,
        arrived: Instant,
        excused: bool,
    ) -> Result<(), StepRefusal> {
        let links = &self.registry.content().data.tuning().links;
        let rate = (links.crossings_per_s, links.crossings_saved);
        let way = self.registry.way_through(session, door, to, arrived);
        let way = way.map_err(StepRefusal::Door)?;
        if !excused && !self.within_reach_of(session, way.before, arrived) {
            return Err(StepRefusal::Afar);
        }
        let member = self.members.get_mut(&session);
        let taken = member.is_some_and(|member| member.crossings.take(rate, arrived));
        if taken {
            Ok(())
        } else {
            Err(StepRefusal::TooOften)
        }
    }

    /// `session`'s player asks to be taken into its own `slot` to lay the twin of a shape
    /// (`Registry::lay_twin`); a refusal is not answered.
    pub(crate) fn lay_twin(&mut self, store: &mut Store, session: SessionId, slot: u8) {
        match self.registry.lay_twin(store, session, slot, Instant::now()) {
            Ok((to, events)) => {
                self.bring(session, to, events);
                self.follow_links(store, Instant::now());
            }
            Err(error) => {
                debug!(%session, slot, %error, "not taken to lay a twin");
                self.count_refused(&error);
            }
        }
    }

    /// `session`'s player wants the shape of its panes that has one at `cell` turned round
    /// (`Registry::turn_shape`), within reach of a block it could lay there. Where it may not, or
    /// asks too often, it gets the cell as it is.
    pub(crate) fn turn_shape(&mut self, session: SessionId, cell: [i32; 3], arrived: Instant) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let links = &self.registry.content().data.tuning().links;
        let rate = (links.turns_per_s, links.turns_saved);
        let feet = self.registry.place_of(session).map(Position::to_array);
        let near = feet.is_some_and(|feet| build::within_reach(feet, cell));
        let member = self.members.get_mut(&session);
        let turned = if !near {
            Err(StepRefusal::Afar)
        } else if member.is_some_and(|member| member.shape_turns.take(rate, arrived)) {
            Ok(self.registry.turn_shape(session, build::block_pos(cell)))
        } else {
            Err(StepRefusal::TooOften)
        };
        match turned {
            Ok(turned) => self.edited(world, session, cell, turned),
            Err(refusal) => {
                debug!(%session, ?refusal, "a shape is not turned round");
                self.count_refused(&refusal);
                self.show_cells(&[session], world, &[cell]);
            }
        }
    }

    /// `session`'s player leaves the pocket it is in, by the key or by its plot: to where it went
    /// in. Whether it was in one.
    pub(crate) fn go_outside(&mut self, session: SessionId) -> bool {
        match self.registry.leave_pocket(session, Instant::now()) {
            Ok(Some((to, events))) => {
                self.bring(session, to, events);
                true
            }
            Ok(None) | Err(_) => false,
        }
    }
}

impl WorldHost {
    /// The doorways between `owner`'s slots, each end of a build that stands.
    pub(crate) fn doors_shown(&self, owner: AccountId) -> Vec<CornerstoneDoor> {
        let ends = self.registry.doors_of(owner).into_iter();
        let shown = ends.map(|(slot, door)| {
            let (wide, high) = door.opening.mask.size();
            let (state, to) = match door.state {
                DoorState::Waits => ("waits", None),
                DoorState::Many => ("many", None),
                DoorState::Apart { to } => ("apart", Some(to)),
                DoorState::Coming { to } => ("coming", Some(to)),
                DoorState::Full { to } => ("full", Some(to)),
                DoorState::Open { to, .. } => ("open", Some(to)),
            };
            CornerstoneDoor {
                id: door.id,
                slot,
                at: door.opening.corner,
                size: [wide, high],
                front: ["+z", "+x", "-z", "-x"][usize::from(door.opening.front.turns())].to_owned(),
                state: state.to_owned(),
                to,
            }
        });
        shown.collect()
    }

    /// An admin's word has `session`'s player go through the open doorway `door`: it is put before
    /// it, on whichever side it can stand, and goes through. Its own client, if it has one, is sent
    /// where it comes out. `None` where there is no such doorway, or its client knows no portals.
    pub(super) fn walk_through(&mut self, session: SessionId, door: u32) -> Option<()> {
        let now = Instant::now();
        let knows = self.registry.knows_portals(session);
        let (before, beyond) = (self.registry.steps_through(session, door)).filter(|_| knows)?;
        // Into the doorway's space first, where it isn't there yet.
        let events = self.registry.stand_before(session, before, now).ok()?;
        self.bring(session, before, events);
        let how = (beyond, Rotation::default(), [0.0; 3]);
        let events = self.registry.cross(session, door, how, now).ok()?;
        self.put_beyond(session, beyond.to_array(), now);
        self.bring(session, beyond, events);
        Some(())
    }
}

/// The message that tells a client that knows portals `event`, for the four events of linked slots.
pub(super) fn message(event: &WorldEvent) -> Option<RawMessage> {
    Some(match event {
        WorldEvent::Doors { lot, doors } => portals::Doors {
            lot: *lot,
            doors: doors.iter().map(told).collect(),
        }
        .to_raw(),
        WorldEvent::Shapes(shapes) => own_shapes(shapes).to_raw(),
        WorldEvent::LooksInto { lots } => portals::Looks { lots: lots.clone() }.to_raw(),
        WorldEvent::PlayerCrossed {
            entity,
            door,
            position,
            velocity,
        } => portals::Crossed {
            entity: entity.0,
            door: *door,
            place: position.to_array(),
            velocity: *velocity,
        }
        .to_raw(),
        _ => return None,
    })
}

fn told(door: &Door) -> portals::Door {
    use portals::State;
    portals::Door {
        id: door.id,
        opening: door.opening,
        state: match door.state {
            DoorState::Waits => State::Waits,
            DoorState::Many => State::Many,
            DoorState::Apart { to } => State::Apart { to },
            DoorState::Coming { to } => State::Coming { to },
            DoorState::Full { to } => State::Full { to },
            DoorState::Open { to, leads, lot } => State::Open { to, leads, lot },
        },
        alike: door.alike.clone(),
    }
}

fn own_shapes(own: &OwnShapes) -> portals::Shapes {
    let stands = own.stands.iter().map(|stands| match stands {
        Stands::Away => 0,
        Stands::Home => 1,
        Stands::Pocket => 2,
    });
    let shapes = own.shapes.iter().map(|shape| portals::OwnShape {
        slot: shape.slot,
        opening: shape.opening,
        // At most 80.
        alike: shape.alike as u32,
    });
    portals::Shapes {
        stands: stands.collect(),
        shapes: shapes.collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn crossings_are_saved_up_for_a_stalled_line() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let rate = (16.0, 48.0);
        let mut left = Allowance::default();
        let lump = (0..60).filter(|_| left.take(rate, start)).count();
        assert_eq!(lump, 48);
        assert!(!left.take(rate, at(50)) && left.take(rate, at(70)));
        // Never more than are saved up, however long nobody crossed.
        let later = (0..60).filter(|_| left.take(rate, at(100_000))).count();
        assert_eq!(later, 48);
    }
}
