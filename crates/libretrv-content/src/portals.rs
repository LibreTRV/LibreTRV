//! What linked cornerstone slots change of the game's files (data/portals.yaml): the block that is
//! a portal's pane, and where it is made.
//!
//! [`Install::with_portals`] offers the changed files as if the install held them so, to a server
//! and a client alike. Only the paths the file names differ. The original client knows none of it:
//! a server tells it a pane's cell with each item of it.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use serde::Deserialize;

use crate::kiwi::Cell;
use crate::tables::PlacementMaterial;
use crate::{Error, Install, edit};

const FILE: &str = include_str!("../../../data/portals.yaml");

/// The item a pane is laid from, below `prefabs/`.
pub const PANE_ITEM: &str = "placeable/block/gameplay/greenscreen";

/// What a pane's item places: a block of glass in a violet of its own, which no other item places.
/// Whatever has this cell is a pane.
pub const PANE: PlacementMaterial = PlacementMaterial {
    block_type: 18,
    flags: 3,
    value: 0x7F_4D_FF,
};

/// Whether `cell` is a pane's: its kind and colour, however it is turned.
#[must_use]
pub fn is_pane(cell: Cell) -> bool {
    is_pane_material(i64::from(cell.kind), i64::from(cell.data & 0xFF_FFFF))
}

/// The quarter turns of `cell`, 0 to 3, from +z over +x: the way a pane in it has its front.
#[must_use]
pub const fn turn(cell: Cell) -> u8 {
    (cell.data >> 27 & 3) as u8
}

/// `cell` turned by half, so that a pane in it has its front to the other side.
#[must_use]
pub const fn turned_round(cell: Cell) -> Cell {
    Cell {
        data: cell.data ^ 2 << 27,
        ..cell
    }
}

/// Whether a block of the type `kind` and the value `value` is a pane.
#[must_use]
pub const fn is_pane_material(kind: i64, value: i64) -> bool {
    kind == PANE.block_type && value == PANE.value
}

/// data/portals.yaml, whose comments say what each key holds.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Portals {
    version: u32,
    change: BTreeMap<String, Change>,
    files: BTreeMap<String, Copied>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    #[serde(default)]
    set: edit::Edits,
    #[serde(default)]
    add: edit::Edits,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Copied {
    copy: String,
    #[serde(default)]
    set: edit::Edits,
}

impl Portals {
    /// The file built in.
    pub fn builtin() -> &'static Arc<Self> {
        static BUILTIN: LazyLock<Arc<Portals>> =
            LazyLock::new(|| Arc::new(Portals::parse(FILE).expect("the built-in portals.yaml")));
        &BUILTIN
    }

    /// Reads a file of data/portals.yaml's form.
    pub fn parse(text: &str) -> Result<Self, Error> {
        serde_norway::from_str(text).map_err(|error| Error::Portals(error.to_string()))
    }

    /// What a client that knows portals says at its login beside the revamps it knows
    /// (`libretrv_codec::revamp::known`): `portals:<version>`.
    #[must_use]
    pub fn name(&self) -> String {
        format!("portals:{}", self.version)
    }

    /// Whether a client that said it knows `names` knows these portals.
    #[must_use]
    pub fn known_to(&self, names: &[String]) -> bool {
        let name = self.name();
        names.contains(&name)
    }

    /// Whether the prefab at `path` differs from the install's.
    #[must_use]
    pub fn changes(&self, path: &str) -> bool {
        self.change.contains_key(path)
    }

    /// The files it changes of `install`'s and those it adds, path and bytes.
    pub(crate) fn files(&self, install: &Install) -> Result<Offered, Error> {
        let file = |path: &str| format!("prefabs/{path}.binfab");
        let bad = |path: &str, why: String| Error::Portals(format!("{path}: {why}"));
        let none = edit::Edits::new();
        let (mut changed, mut added) = (Vec::new(), Vec::new());
        for (path, change) in &self.change {
            let data = install.read(&file(path))?;
            let made = edit::apply(&data, &change.set, &change.add);
            changed.push((file(path), made.map_err(|why| bad(path, why))?));
        }
        for (path, copied) in &self.files {
            let data = install.read(&file(&copied.copy))?;
            let made = edit::apply(&data, &copied.set, &none);
            added.push((file(path), made.map_err(|why| bad(path, why))?));
        }
        Ok(Offered { changed, added })
    }
}

/// Files by their paths in the install.
pub(crate) struct Offered {
    /// In the place of the install's own.
    pub(crate) changed: Vec<(String, Vec<u8>)>,
    pub(crate) added: Vec<(String, Vec<u8>)>,
}

#[cfg(test)]
mod tests;
