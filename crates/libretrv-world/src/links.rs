//! Linked cornerstone slots (`world.linked_slots`): two builds of one owner that hold the same shape
//! of portal panes are joined by a doorway there. A pane is a thin sheet across its cell, and its
//! quarter turn says which way: panes side by side that face alike make a shape.
//!
//! What is linked follows from the panes alone and is saved nowhere: exactly two of a shape over all
//! the owner's slots make a pair, of one or of three none leads anywhere. Every saved build carries
//! the list of its shapes beside its blocks (`written`), so that the five slots' are known
//! without reading the builds; what stands keeps its own as its panes change
//! (`crate::cornerstone::PlacedCornerstone::shapes`).
//!
//! The registry stands the build behind a doorway in a pocket ([`crate::pockets`]) once somebody
//! whose client knows portals comes near, and takes it up when nobody was for a while
//! ([`Registry::tend_links`]). The doorways themselves are the instance's ([`crate::doors`]).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use libretrv_doors::shapes::{MOST_SHAPES, Outline};
use libretrv_doors::{Front, Mask, Opening};
use libretrv_store::{AccountId, Store, WorldId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::{debug, info, warn};

use crate::cornerstone::{CornerstoneSettings, LOT_DIMS, SLOTS};
use crate::data::Links as Rules;
use crate::doors::{CrossRefusal, Door, Way};
use crate::error::{CornerstoneRejection, WorldError};
use crate::events::{Outgoing, SessionId, WorldEvent};
use crate::geom::{BlockPos, Position, Rotation};
use crate::instance::EditApplied;
use crate::registry::Registry;

/// The form of the lists written, and the rules they were read by: one of another is read anew from
/// its build.
const FORM: u32 = 3;

/// How many pockets a call of [`Registry::tend_links`] stands and how many it takes up at most: a
/// build of the largest takes some 5 ms.
const AT_ONCE: usize = 1;

/// How many owners' changed panes a call works out at least, and before how many owners' doors it
/// looks for people: with more owners a quarter of them, so that a full world's come in turn and
/// all of them within `look_every`.
const IN_TURN: usize = 8;

/// The shapes of one build, as its row holds them.
#[derive(Serialize, Deserialize)]
struct List {
    v: u32,
    shapes: Vec<Shape>,
}

#[derive(Serialize, Deserialize)]
struct Shape {
    /// The cell of the first bit of its rows, in the lot's frame.
    at: [i32; 3],
    /// The quarter turns of its front.
    front: u8,
    /// Its rows from the lowest up, a bit a cell, up to the highest that has one.
    rows: Vec<u16>,
}

/// `shapes`, in the lot's frame, as a build's row holds them.
pub(crate) fn written(shapes: &[Opening]) -> Value {
    let shape = |opening: &Opening| {
        let (_, high) = opening.mask.size();
        Shape {
            at: opening.corner,
            front: opening.front.turns(),
            // At most 16.
            rows: opening.mask.0[..high as usize].to_vec(),
        }
    };
    let list = List {
        v: FORM,
        shapes: shapes.iter().map(shape).collect(),
    };
    serde_json::to_value(list).expect("plain numbers serialize")
}

/// The shapes a build's row holds as `value`; `None` for a list of another form, or one no build
/// can have.
pub(crate) fn read(value: &Value) -> Option<Vec<Opening>> {
    let list = List::deserialize(value)
        .ok()
        .filter(|list| list.v == FORM)?;
    let opening = |shape: &Shape| {
        let mut mask = Mask([0; Mask::EDGE as usize]);
        (mask.0.get_mut(..shape.rows.len())?).copy_from_slice(&shape.rows);
        let front = Front::of_turn(shape.front);
        let (wide, high) = mask.size();
        let (across, along) = front.axis().across();
        let mut size = [1; 3];
        (size[along], size[1], size[across]) = (wide, high, 1);
        let inside = (0..3).all(|axis| {
            let most = LOT_DIMS[axis] as i32;
            shape.at[axis] >= 0 && shape.at[axis] <= most - size[axis]
        });
        (inside && shape.front < 4).then_some(Opening {
            corner: shape.at,
            front,
            mask,
        })
    };
    let shapes: Option<Vec<Opening>> = list.shapes.iter().map(opening).collect();
    shapes.filter(|shapes| shapes.len() <= MOST_SHAPES)
}

/// A shape of an owner's: its slot, and its place among that slot's.
pub(crate) type Of = (u8, usize);

/// The shapes in all of an owner's slots, and which are alike.
#[derive(Debug, Default)]
pub(crate) struct Links {
    /// By slot, in the lot's frame.
    shapes: [Vec<Opening>; SLOTS],
    alike: BTreeMap<Outline, Vec<Of>>,
}

impl Links {
    /// The shapes of `slot` are `shapes` from now on; whether they were others.
    pub(crate) fn set(&mut self, slot: u8, shapes: Vec<Opening>) -> bool {
        let Some(held) = self.shapes.get_mut(usize::from(slot)) else {
            return false;
        };
        if *held == shapes {
            return false;
        }
        *held = shapes;
        self.alike.clear();
        for (slot, shapes) in (0..).zip(&self.shapes) {
            for (at, opening) in shapes.iter().enumerate() {
                let alike = self.alike.entry(opening.outline()).or_default();
                alike.push((slot, at));
            }
        }
        true
    }

    pub(crate) fn of(&self, slot: u8) -> &[Opening] {
        (self.shapes.get(usize::from(slot))).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn get(&self, (slot, at): Of) -> Option<&Opening> {
        self.of(slot).get(at)
    }

    /// Every shape like `one`, itself among them, by slot.
    pub(crate) fn alike(&self, one: Of) -> &[Of] {
        let outline = self.get(one).map(Opening::outline);
        let alike = outline.and_then(|outline| self.alike.get(&outline));
        alike.map_or(&[], Vec::as_slice)
    }

    /// The other of a pair: where `one` leads. `None` where there is one of its shape alone, or
    /// more than two.
    pub(crate) fn twin(&self, one: Of) -> Option<Of> {
        match *self.alike(one) {
            [a, b] => Some(if a == one { b } else { a }),
            _ => None,
        }
    }

    /// The slots a chain of pairs leads to from `slot`, itself among them.
    pub(crate) fn reached(&self, slot: u8) -> BTreeSet<u8> {
        self.reached_by(slot, |_| true)
    }

    /// [`Links::reached`] going into slots that `passes` alone.
    pub(crate) fn reached_by(&self, slot: u8, passes: impl Fn(u8) -> bool) -> BTreeSet<u8> {
        let (mut reached, mut next) = (BTreeSet::from([slot]), vec![slot]);
        while let Some(slot) = next.pop() {
            for at in 0..self.of(slot).len() {
                if let Some((to, _)) = self.twin((slot, at))
                    && passes(to)
                    && reached.insert(to)
                {
                    next.push(to);
                }
            }
        }
        reached
    }
}

/// A shape of an owner's as it is told it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnShape {
    pub slot: u8,
    /// Where it is, in the frame every lot has whichever way it faces
    /// ([`crate::PlotSpec::local_of`]).
    pub opening: Opening,
    /// How many there are of it in all the slots, this one among them.
    pub alike: usize,
}

/// Where one of an owner's slots is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stands {
    /// Nowhere.
    #[default]
    Away,
    /// On the plot the owner claimed.
    Home,
    /// In a pocket.
    Pocket,
}

/// What an owner is told of its slots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnShapes {
    pub stands: [Stands; SLOTS],
    pub shapes: Vec<OwnShape>,
}

/// What the registry keeps of an owner whose cornerstone stands.
#[derive(Debug, Default)]
pub(crate) struct Owner {
    pub(crate) links: Links,
    /// Whether every slot's shapes are read.
    known: bool,
    /// Whether what follows from them is still to be worked out.
    stale: bool,
    /// Whether the last call left a pocket to be stood or taken up to the next.
    unfinished: bool,
    /// When who is near its doors was last looked at, and when its panes last changed anything.
    seen: Option<Instant>,
    turned: Option<Instant>,
    /// Since when nobody is in a pocket or near a door to it, by slot.
    idle: BTreeMap<u8, Instant>,
    /// Since when no way of open doors leads home from a pocket, by slot.
    cut_off: BTreeMap<u8, Instant>,
    /// When a slot last couldn't be stood in a pocket.
    failed: BTreeMap<u8, Instant>,
    /// When it last asked to be taken into a slot to lay a twin there.
    pub(crate) twin_at: Option<Instant>,
    /// What it was last told.
    told: OwnShapes,
}

impl Owner {
    /// The shapes of `slot` are `shapes`, as its build that stands says.
    fn set(&mut self, slot: u8, shapes: Vec<Opening>) {
        self.stale |= self.links.set(slot, shapes);
    }

    /// The build of `slot`, whose shapes are `shapes`, was taken up: where it stands next, its time
    /// begins anew. Its other ends learn of it with the next call, however lately a pane changed.
    pub(crate) fn took_up(&mut self, slot: u8, shapes: Vec<Opening>) {
        self.set(slot, shapes);
        self.stale = true;
        self.turned = None;
        self.idle.remove(&slot);
        self.cut_off.remove(&slot);
    }
}

impl Registry {
    /// Brings the doorways between owners' slots up to date at `now`: reads what is linked where
    /// panes changed, stands the builds in pockets that somebody is near the doors of and takes
    /// those up that nobody needs, puts out who is in one that no way leads out of any more, and
    /// tells whoever is concerned. trvd calls it with every think. What a pane changes goes with the
    /// next one, what an owner changes again and again and what hangs on who is near every
    /// `look_every` of tuning.yaml's `links`.
    pub fn tend_links(&mut self, store: &mut Store, now: Instant) -> Vec<Outgoing> {
        if !self.content().linked_slots {
            return Vec::new();
        }
        let rules = self.content().data.tuning().links.clone();
        let since = |at: Option<Instant>| {
            at.is_none_or(|at| now.saturating_duration_since(at) >= rules.look_every)
        };
        let all_look = since(self.links_seen);
        if all_look {
            self.links_seen = Some(now);
        }
        let mut events = Vec::new();
        let owners = self.owners_placed();
        let placed = |owner: &AccountId| owners.iter().any(|(placed, _)| placed == owner);
        let gone: Vec<AccountId> = (self.linked.keys().copied())
            .filter(|owner| !placed(owner))
            .collect();
        for owner in gone {
            let told = self.linked.remove(&owner).map(|linked| linked.told);
            if told.is_some_and(|told| told != OwnShapes::default()) {
                events.extend(self.tell_owner(owner, OwnShapes::default()));
            }
        }
        // How many more this call stands and takes up.
        let (mut stands, mut takes) = (AT_ONCE, AT_ONCE);
        let most = IN_TURN.max(owners.len().div_ceil(4));
        let (mut looks, mut reads) = (most, most);
        let hosts: BTreeSet<WorldId> = owners.iter().map(|(_, world)| *world).collect();
        // Who wasn't looked at the longest is first, or on a slow server, where all are due with
        // every call, the last would never have their turn.
        let mut owners = owners;
        owners.sort_by_key(|(owner, _)| self.linked.get(owner).and_then(|linked| linked.seen));
        let mut changed = BTreeSet::new();
        for (owner, world) in owners {
            let mut linked = self.linked.remove(&owner).unwrap_or_default();
            let due = looks > 0 && since(linked.seen);
            if !(due || linked.unfinished || (reads > 0 && since(linked.turned))) {
                self.linked.insert(owner, linked);
                continue;
            }
            self.read_shapes(store, (owner, world), &mut linked);
            let stale = std::mem::take(&mut linked.stale);
            if stale {
                linked.turned = Some(now);
                reads = reads.saturating_sub(1);
            }
            if due {
                linked.seen = Some(now);
                looks -= 1;
            }
            let look = std::mem::take(&mut linked.unfinished) || due;
            if stale || look {
                let turn = Turn {
                    owner,
                    world,
                    look,
                    now,
                    rules: &rules,
                };
                let left = (&mut stands, &mut takes);
                let (told, moved) = self.tend_owner(store, &turn, &mut linked, left);
                events.extend(told);
                if stale || moved {
                    changed.insert(world);
                }
            }
            self.linked.insert(owner, linked);
        }
        // What somebody sees hangs on where it is and on which doors are open, not on whose turn
        // it was above.
        for world in hosts {
            if let Some(instance) = self.instance_mut(world)
                && (all_look || changed.contains(&world) || instance.looks_wait())
            {
                events.extend(instance.look_through(now));
            }
        }
        events
    }

    /// Reads the shapes of `owner`'s slots into `linked`: at first all of them, in one query, a
    /// build whose row has no list read once and noted; from then on those of the builds that
    /// stand where a pane was laid or taken.
    fn read_shapes(
        &mut self,
        store: &mut Store,
        (owner, world): (AccountId, WorldId),
        linked: &mut Owner,
    ) {
        let mut standing = Vec::new();
        let known = linked.known;
        if let Some(instance) = self.instance_mut(world) {
            instance.plots.each_owned(owner, |build| {
                if build.shapes_changed() || !known {
                    standing.push((build.slot(), build.shapes()));
                }
            });
        }
        if !known {
            let rows = match store.cornerstones().shapes(owner) {
                Ok(rows) => rows,
                Err(error) => {
                    warn!(account = %owner, %error, "an owner's shapes could not be read; tried again");
                    return;
                }
            };
            let away = (0..SLOTS as u8)
                .filter(|slot| !standing.iter().any(|(standing, _)| standing == slot))
                .collect::<Vec<_>>();
            for slot in away {
                let row = rows.get(&slot);
                let shapes = self.shapes_away(store, (owner, slot), row);
                linked.links.set(slot, shapes);
            }
            linked.known = true;
            linked.stale = true;
        }
        for (slot, shapes) in standing {
            linked.set(slot, shapes);
        }
    }

    /// The shapes of `owner`'s `slot`, which stands nowhere: those of its save that waits, else of
    /// its newest revision, whose number and list `row` gives.
    fn shapes_away(
        &self,
        store: &mut Store,
        (owner, slot): (AccountId, u8),
        row: Option<&(u32, Option<Value>)>,
    ) -> Vec<Opening> {
        let waits = self.save_waits(owner, slot);
        let listed = match (waits, row) {
            (Some(shapes), _) => shapes.and_then(read),
            (None, Some((_, shapes))) => shapes.as_ref().and_then(read),
            (None, None) => return Vec::new(),
        };
        if let Some(shapes) = listed {
            return shapes;
        }
        let settings = CornerstoneSettings {
            slot,
            ..CornerstoneSettings::default()
        };
        let content = match self.saved_content(store, owner, settings) {
            Ok(content) => content,
            Err(error) => {
                warn!(account = %owner, slot, %error, "a build's shapes could not be read");
                return Vec::new();
            }
        };
        let shapes = content
            .panes
            .map(|panes| panes.shapes())
            .unwrap_or_default();
        if let (None, Some((revision, was))) = (waits, row) {
            let list = (was.as_ref(), &written(&shapes));
            let noted = (store.cornerstones()).set_shapes(owner, slot, *revision, list);
            if let Err(error) = noted {
                debug!(account = %owner, slot, %error, "a build's shapes could not be noted");
            }
        }
        shapes
    }

    /// [`Registry::tend_links`] for one owner; and whether a pocket of its came or went.
    fn tend_owner(
        &mut self,
        store: &mut Store,
        turn: &Turn<'_>,
        linked: &mut Owner,
        (stands, takes): (&mut usize, &mut usize),
    ) -> (Vec<Outgoing>, bool) {
        let &Turn {
            owner,
            world,
            look,
            now,
            rules,
        } = turn;
        let mut events = self.set_doors(turn, linked);
        let mut changed = false;
        let Some(instance) = self.instance(world) else {
            return (events, changed);
        };
        let Some((_, home)) = instance.home(owner) else {
            return (events, changed);
        };
        if look {
            let standing = instance.slots_standing(owner);
            // The slots with somebody before a door to them.
            let near = instance.doors_near(owner, rules.near);
            let reached = linked.links.reached(home);
            let again = |at: &Instant| now.saturating_duration_since(*at) >= rules.retry;
            let wanted = (near.iter().copied()).filter(|slot| {
                !standing.contains(slot)
                    && reached.contains(slot)
                    && linked.failed.get(slot).is_none_or(again)
            });
            let wanted: Vec<u8> = wanted.collect();
            let inside = |slot: u8| instance.who_is_in(owner, slot);
            let pockets = || standing.iter().copied().filter(|&slot| slot != home);
            let used: BTreeSet<u8> = pockets()
                .filter(|&slot| near.contains(&slot) || !inside(slot).is_empty())
                .collect();
            let open = linked
                .links
                .reached_by(home, |slot| standing.contains(&slot));
            let guests: Vec<(u8, bool)> = pockets()
                .map(|slot| {
                    (
                        slot,
                        inside(slot).iter().any(|&(_, account)| account != owner),
                    )
                })
                .collect();
            for slot in wanted {
                if *stands == 0 {
                    linked.unfinished = true;
                    break;
                }
                *stands -= 1;
                changed = true;
                match self.stand_pocket(store, owner, slot, now) {
                    Ok(_) => _ = linked.failed.remove(&slot),
                    Err(error) => {
                        debug!(account = %owner, slot, %error, "a linked slot does not stand");
                        linked.failed.insert(slot, now);
                    }
                }
            }
            for (slot, guests) in guests {
                if open.contains(&slot) || !guests {
                    linked.cut_off.remove(&slot);
                    continue;
                }
                let since = *linked.cut_off.entry(slot).or_insert(now);
                if now.saturating_duration_since(since) >= rules.cut_off
                    && let Some(instance) = self.instance_mut(world)
                {
                    info!(%world, account = %owner, slot, "guests are put out of a pocket no door leads out of");
                    events.extend(instance.put_guests_out(owner, slot, now));
                    linked.cut_off.remove(&slot);
                }
            }
            linked
                .idle
                .retain(|slot, _| standing.contains(slot) && !used.contains(slot));
            for slot in standing {
                if slot == home || used.contains(&slot) {
                    continue;
                }
                let since = *linked.idle.entry(slot).or_insert(now);
                if now.saturating_duration_since(since) >= rules.idle {
                    if *takes == 0 {
                        linked.unfinished = true;
                        break;
                    }
                    *takes -= 1;
                    changed = true;
                    linked.idle.remove(&slot);
                    match self.close_pocket(store, owner, slot) {
                        Ok(gone) => events.extend(gone),
                        Err(error) => {
                            warn!(account = %owner, slot, %error, "an idle pocket could not be closed");
                        }
                    }
                }
            }
            if changed {
                events.extend(self.set_doors(turn, linked));
            }
        }
        let told = self.own_shapes(owner, world, linked);
        if told != linked.told {
            linked.told = told.clone();
            events.extend(self.tell_owner(owner, told));
        }
        (events, changed)
    }

    /// The doors of every build of the owner that stands, as `linked` has them now.
    fn set_doors(&mut self, turn: &Turn<'_>, linked: &Owner) -> Vec<Outgoing> {
        let failed = |slot: u8| linked.failed.contains_key(&slot);
        let instance = self.instance_mut(turn.world);
        instance.map_or_else(Vec::new, |instance| {
            instance.set_doors(turn.owner, &linked.links, failed, turn.now)
        })
    }

    fn own_shapes(&self, owner: AccountId, world: WorldId, linked: &Owner) -> OwnShapes {
        let mut told = OwnShapes::default();
        if let Some(instance) = self.instance(world) {
            let home = instance.home(owner).map(|(_, slot)| slot);
            for slot in instance.slots_standing(owner) {
                let pocket = Some(slot) != home;
                told.stands[usize::from(slot)] = if pocket { Stands::Pocket } else { Stands::Home };
            }
        }
        for slot in 0..SLOTS as u8 {
            let own = linked.links.of(slot).iter().enumerate();
            told.shapes.extend(own.map(|(at, opening)| OwnShape {
                slot,
                opening: *opening,
                alike: linked.links.alike((slot, at)).len(),
            }));
        }
        told
    }

    /// `told` for `owner`'s player, where it is in a world and its client knows portals.
    fn tell_owner(&self, owner: AccountId, told: OwnShapes) -> Option<Outgoing> {
        let session = self
            .session_of(owner)
            .filter(|&session| self.knows_portals(session))?;
        Some(Outgoing::new(session, WorldEvent::Shapes(Box::new(told))))
    }

    /// The player of `session` turns the shape of panes at `pos` round (`Instance::turn_shape`).
    pub fn turn_shape(
        &mut self,
        session: SessionId,
        pos: BlockPos,
    ) -> Result<EditApplied, WorldError> {
        self.located_mut(session)?.turn_shape(session, pos)
    }

    /// Whether the client of `session`'s player knows portals ([`crate::PlayerSeed::portals`]).
    #[must_use]
    pub fn knows_portals(&self, session: SessionId) -> bool {
        self.player_portals(session)
    }

    /// Whether the last call left something of `owner`'s to the next.
    #[cfg(test)]
    pub(crate) fn is_unfinished(&self, owner: AccountId) -> bool {
        self.linked
            .get(&owner)
            .is_some_and(|linked| linked.unfinished)
    }

    /// Forgets what is known of `owner`'s shapes, one slot's of which changed where it doesn't
    /// stand: the next [`Registry::tend_links`] reads them again.
    pub(crate) fn forget_shapes(&mut self, owner: AccountId) {
        if let Some(linked) = self.linked.get_mut(&owner) {
            linked.known = false;
        }
    }

    /// Takes the player of `session` into its own build of `slot`, to lay there the twin of a shape
    /// it has before it: to the place in that build it is at in the one where it stands, or the
    /// nearest free one. The slot is stood in a pocket if it stands nowhere, with the starter build
    /// if it was never used ([`Registry::start_slot`]). Where it is now, as
    /// [`Registry::enter_pocket`].
    ///
    /// It has to be in one of its own builds or within `near` of its home, and may ask once a
    /// `twin_every` of tuning.yaml's `links`.
    pub fn lay_twin(
        &mut self,
        store: &mut Store,
        session: SessionId,
        slot: u8,
        now: Instant,
    ) -> Result<(Position, Vec<Outgoing>), WorldError> {
        if !self.content().linked_slots || !self.player_portals(session) {
            return Err(CornerstoneRejection::NoSlot(slot).into());
        }
        if usize::from(slot) >= SLOTS {
            return Err(CornerstoneRejection::NoSlot(slot).into());
        }
        let rules = self.content().data.tuning().links.clone();
        let (world, owner) = self.account_in(session)?;
        let instance = self
            .instance(world)
            .ok_or(WorldError::UnknownWorld(world))?;
        let here = instance.own_lot_near(session, owner, rules.near);
        let here = here.ok_or(CornerstoneRejection::NotPlaced)?;
        if instance
            .plots
            .of(owner, slot)
            .is_some_and(|plot| plot.spec == here)
        {
            return Err(CornerstoneRejection::Standing(slot).into());
        }
        let stands = instance.slots_standing(owner).contains(&slot);
        let linked = self.linked.entry(owner).or_default();
        if linked
            .twin_at
            .is_some_and(|at| now.saturating_duration_since(at) < rules.twin_every)
        {
            return Err(CornerstoneRejection::TooSoon.into());
        }
        linked.twin_at = Some(now);
        if !stands {
            self.start_slot(store, owner, slot)?;
            self.stand_pocket(store, owner, slot, now)?;
        }
        let linked = self.linked.entry(owner).or_default();
        linked.stale = true;
        linked.turned = None;
        linked.idle.remove(&slot);
        let instance = self
            .instance_mut(world)
            .ok_or(WorldError::UnknownWorld(world))?;
        let there = instance.plots.of(owner, slot).map(|plot| plot.spec);
        let there = there.ok_or(CornerstoneRejection::NotPlaced)?;
        let to = instance.same_place(session, &here, &there);
        Ok((to, instance.take_across(session, to, now)))
    }

    /// The doorway ends of `owner`'s builds that stand, each with its slot.
    #[must_use]
    pub fn doors_of(&self, owner: AccountId) -> Vec<(u8, Door)> {
        let mut hosts = self.owners_placed().into_iter();
        let host = hosts.find(|(placed, _)| *placed == owner);
        let instance = host.and_then(|(_, world)| self.instance(world));
        instance.map_or_else(Vec::new, |instance| instance.doors_of(owner))
    }

    /// Two places for the feet of the player of `session` that goes through the open doorway end
    /// `door`: one before it that has room, and the one it comes out at.
    #[must_use]
    pub fn steps_through(&self, session: SessionId, door: u32) -> Option<(Position, Position)> {
        let (_, instance) = self.located(session).ok()?;
        instance.steps_through(door)
    }

    /// Takes the player of `session` to `to`, whatever space that is in (`Instance::take_across`),
    /// at an admin's word.
    pub fn stand_before(
        &mut self,
        session: SessionId,
        to: Position,
        now: Instant,
    ) -> Result<Vec<Outgoing>, WorldError> {
        Ok(self.located_mut(session)?.take_across(session, to, now))
    }

    /// The doorway end `door` as the player of `session` goes through it to `to`, its feet, at
    /// `now`: whether it may, but for how it got there ([`Way::before`]).
    pub fn way_through(
        &self,
        session: SessionId,
        door: u32,
        to: Position,
        now: Instant,
    ) -> Result<Way, CrossRefusal> {
        let (_, instance) = self.located(session).map_err(|_| CrossRefusal::Nobody)?;
        instance.way(session, door, to.to_array(), now)
    }

    /// The player of `session` went through the doorway end `door` and is at `to` now, turned and
    /// going as given: everybody concerned is told, its own client knows.
    pub fn cross(
        &mut self,
        session: SessionId,
        door: u32,
        (to, rotation, velocity): (Position, Rotation, [f32; 3]),
        now: Instant,
    ) -> Result<Vec<Outgoing>, CrossRefusal> {
        self.way_through(session, door, to, now)?;
        let instance = self
            .located_mut(session)
            .map_err(|_| CrossRefusal::Nobody)?;
        let finite = |v: [f32; 3]| {
            if v.iter().all(|v| v.is_finite()) {
                v
            } else {
                [0.0; 3]
            }
        };
        let rotation = if rotation.is_finite() {
            rotation
        } else {
            Rotation::default()
        };
        Ok(instance.cross(session, door, (to, rotation, finite(velocity)), now))
    }
}

/// One owner's turn of [`Registry::tend_links`].
struct Turn<'a> {
    owner: AccountId,
    world: WorldId,
    /// Whether who is near is looked at too.
    look: bool,
    now: Instant,
    rules: &'a Rules,
}

#[cfg(test)]
mod tests;
