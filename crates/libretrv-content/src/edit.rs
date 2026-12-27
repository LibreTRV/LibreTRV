//! Changes to the fields of the install's files: what a class's revamp ([`crate::revamp`]) and the
//! linked cornerstone slots ([`crate::portals`]) say in their files of data/.
//!
//! A field is `component.section.field`, then the place in a list or the field of an object, and on
//! (`0xAE.0.3.12`); in a file that is no entity, a recipe's, it begins at the section (`0.5`). It
//! must be one the file holds, and the value takes its wire type: a number with a decimal point is
//! written as a float, one without as a whole number.

use std::collections::BTreeMap;

use serde_norway::Value as Yaml;

use crate::binfab::{self, Element, Object, Value};
use crate::varint::zigzag;

/// Values by the field they are for.
pub(crate) type Edits = BTreeMap<String, Yaml>;

/// A field of a file: its component, `None` in a file that is no entity, its section, and the
/// fields and places from there.
type FieldPath = (Option<u64>, usize, Vec<u64>);

pub(crate) fn field_path(path: &str) -> Option<FieldPath> {
    let mut parts = path.split('.').peekable();
    let component = parts.next_if(|part| part.starts_with("0x"));
    let component = match component {
        Some(part) => Some(u64::from_str_radix(&part[2..], 16).ok()?),
        None => None,
    };
    let section = parts.next()?.parse().ok()?;
    let steps: Option<Vec<u64>> = parts.map(|part| part.parse().ok()).collect();
    let steps = steps.filter(|steps| !steps.is_empty())?;
    Some((component, section, steps))
}

/// The file of the bytes `data` with each field of `set` set to its value and the values of `add`
/// put at the end of its lists, or what does not fit.
pub(crate) fn apply(data: &[u8], set: &Edits, add: &Edits) -> Result<Vec<u8>, String> {
    let entity = binfab::parse_entity(data).map(binfab::Entity::into_owned);
    let mut file = match entity {
        Ok(entity) => File::Entity(entity),
        Err(_) if binfab::parse_sections(data).is_complete() => File::Sections(data.to_vec()),
        Err(failure) => return Err(format!("is no entity: {failure}")),
    };
    let set = set.iter().map(|(path, value)| (path, value, false));
    let add = add.iter().map(|(path, value)| (path, value, true));
    for (path, value, more) in set.chain(add) {
        field_path(path)
            .and_then(|path| file.change(path, value, more))
            .ok_or_else(|| format!("holds no {path} that takes {value:?}"))?;
    }
    Ok(match file {
        File::Entity(entity) => binfab::assemble_entity(&entity),
        File::Sections(data) => data,
    })
}

/// A file as it is changed.
enum File {
    Entity(binfab::Entity),
    Sections(Vec<u8>),
}

impl File {
    /// Sets the field `path` to `value`, or puts the values of `value` at its end when it is to
    /// hold `more`; `None` when there is none that takes it.
    fn change(
        &mut self,
        (component, section, steps): FieldPath,
        value: &Yaml,
        more: bool,
    ) -> Option<()> {
        let held = match (&*self, component) {
            (Self::Entity(entity), Some(kind)) => entity.component(kind)?.to_vec(),
            (Self::Sections(data), None) => data.clone(),
            _ => return None,
        };
        let mut document = binfab::parse_sections(&held);
        if !document.is_complete() {
            return None;
        }
        let slot = field_in(document.sections.get_mut(section)?, &steps)?;
        if more {
            put(slot, value)?
        } else {
            set(slot, value)?
        }
        let made = binfab::encode_document(&document);
        match self {
            Self::Entity(entity) => {
                let mut components = entity.components.iter_mut();
                let body = components.find(|(kind, _)| Some(*kind) == component);
                body?.1 = made.into();
            }
            Self::Sections(data) => *data = made,
        }
        Some(())
    }
}

/// The value `steps` lead to from the fields of `object`.
fn field_in<'t, 'a>(object: &'t mut Object<'a>, steps: &[u64]) -> Option<&'t mut Value<'a>> {
    let (number, rest) = steps.split_first()?;
    let mut fields = object.fields.iter_mut();
    let value = &mut fields.find(|field| field.number == *number)?.value;
    if rest.is_empty() {
        return Some(value);
    }
    let (place, further) = rest.split_first()?;
    match value {
        Value::Object(object) => field_in(object, rest),
        Value::Vector { items, .. } | Value::FixedArray { items, .. } => {
            let item = items.get_mut(usize::try_from(*place).ok()?)?;
            if further.is_empty() {
                return Some(item);
            }
            match item {
                Value::Object(object) => field_in(object, further),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Puts `new` in `slot`, in its wire type; `None` when it has no form there.
fn set<'a>(slot: &mut Value<'a>, new: &'a Yaml) -> Option<()> {
    let int = || new.as_i64().or_else(|| new.as_bool().map(i64::from));
    let float = || new.as_f64().filter(|_| new.is_f64());
    match slot {
        Value::Varint(held) => *held = zigzag(int()?),
        Value::Uint(held) => *held = u64::try_from(int()?).ok()?,
        Value::Fixed32(held) => {
            *held = match float() {
                Some(number) => (number as f32).to_bits(),
                None => u32::from_le_bytes(i32::try_from(int()?).ok()?.to_le_bytes()),
            }
        }
        Value::Fixed64(held) => {
            *held = match float() {
                Some(number) => number.to_bits(),
                None => u64::from_le_bytes(int()?.to_le_bytes()),
            }
        }
        Value::Bytes(held) => *held = new.as_str()?.as_bytes(),
        Value::Vector { items, element, .. } => *items = items_of(*element, new)?,
        _ => return None,
    }
    Some(())
}

/// Puts the values `new` at the end of the list in `slot`; `None` when it is none that takes them.
fn put<'a>(slot: &mut Value<'a>, new: &'a Yaml) -> Option<()> {
    let Value::Vector { items, element, .. } = slot else {
        return None;
    };
    items.extend(items_of(*element, new)?);
    Some(())
}

/// The values of `new` as items of a list of `element`.
fn items_of(element: Element, new: &Yaml) -> Option<Vec<Value<'_>>> {
    let made = new.as_sequence()?.iter().map(|new| {
        let mut item = match element {
            Element::Scalar(0x0) => Value::Varint(0),
            Element::Scalar(0x2) => Value::Uint(0),
            Element::Scalar(0x4) => Value::Fixed32(0),
            Element::Scalar(0x6) => Value::Fixed64(0),
            Element::Scalar(0x8) => Value::Bytes(b""),
            _ => return None,
        };
        set(&mut item, new)?;
        Some(item)
    });
    made.collect()
}
