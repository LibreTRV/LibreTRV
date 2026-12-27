use super::*;
use crate::InstallOptions;
use crate::archive::tests::write_install;
use crate::binfab::testing::{field, int, list, object, string};
use crate::binfab::{
    self, Element, Entity, Value, assemble_entity, encode_sections, parse_sections,
};

const STATION: &str = "prefabs/zq/station.binfab";
const RECIPE: &str = "prefabs/zq/recipe.binfab";

fn station() -> Vec<u8> {
    let names = list(vec![Value::Bytes(b"one")], Element::Scalar(8));
    let body = encode_sections(&[object(vec![int(0, 7), field(1, names)])]);
    assemble_entity(&Entity {
        kind: 0x36,
        id: 0,
        components: vec![(0x7A, body)],
    })
}

fn recipe() -> Vec<u8> {
    encode_sections(&[object(vec![string(0, "old"), int(5, 1)])])
}

fn install(file: &str) -> (tempfile::TempDir, Install, Result<Install, Error>) {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        (STATION, station()),
        (RECIPE, recipe()),
        ("prefabs/zq/station_2.binfab", station()),
    ];
    write_install(dir.path(), &files);
    let open = || Install::open_with(dir.path(), InstallOptions::default()).unwrap();
    let portals = Arc::new(Portals::parse(&format!("version: 2\n{file}")).unwrap());
    let changed = open().with_portals(&portals);
    let plain = open();
    (dir, plain, changed)
}

const FITS: &str = "\
change:
  zq/station: {set: {0x7A.0.0: 9}, add: {0x7A.0.1: [two, three]}}
files:
  zq/ours: {copy: zq/recipe, set: {0.0: new, 0.5: false}}
";

/// The paths named are changed in their places and every other file stays as it was, byte for byte.
#[test]
fn only_the_paths_named_differ() {
    let (dir, plain, changed) = install(FITS);
    let changed = changed.unwrap();
    assert_eq!((plain.len(), changed.len()), (3, 4));
    assert!(changed.portals().is_some() && plain.portals().is_none());
    let paths: Vec<&str> = changed.iter().map(crate::Entry::path).collect();
    assert!(paths.is_sorted(), "{paths:?}");
    for (entry, bytes) in plain.scan(&plain) {
        let now = changed.read(entry.path()).unwrap();
        let same = bytes.unwrap() == now;
        assert_eq!(same, entry.path() != STATION, "{}", entry.path());
    }
    let made = changed.read(STATION).unwrap();
    let entity = binfab::parse_entity(&made).unwrap();
    let body = parse_sections(entity.component(0x7A).unwrap());
    let root = body.root().unwrap();
    let names: Vec<_> = root.items(1).unwrap().iter().map(Value::as_str).collect();
    assert_eq!(names, [Some("one"), Some("two"), Some("three")]);
    assert_eq!(root.get(0).unwrap().as_zigzag(), Some(9));
    let ours = changed.read("prefabs/zq/ours.binfab").unwrap();
    let ours = parse_sections(&ours);
    let root = ours.root().unwrap();
    assert_eq!(
        (root.str(0), root.get(5).unwrap().as_zigzag()),
        (Some("new"), Some(0))
    );
    let offered = changed.iter().filter(|entry| changed.is_offered(entry));
    assert_eq!(offered.count(), 2);
    // Nothing of ours gets into a pack of the game's files.
    let out = dir.path().join("pack");
    let pack = crate::pack::write(&changed, |_| Some(crate::pack::Keep::Data), &out);
    assert!(matches!(pack, Err(Error::Portals(_))) && !out.exists());
}

#[test]
fn what_does_not_fit_is_refused() {
    for file in [
        "change: {zq/lost: {}}\nfiles: {}",
        "change: {zq/station: {set: {0x7A.0.7: 1}}}\nfiles: {}",
        "change: {zq/station: {add: {0x7A.0.0: [1]}}}\nfiles: {}",
        "change: {zq/station: {set: {0.0: 1}}}\nfiles: {}",
        "change: {}\nfiles: {zq/ours: {copy: zq/lost}}",
        "change: {}\nfiles: {zq/station: {copy: zq/recipe}}",
    ] {
        let (_dir, _, changed) = install(file);
        assert!(changed.is_err(), "{file}");
    }
}

#[test]
fn a_pane_is_known_by_its_kind_and_colour() {
    let cell = |kind, data| Cell {
        kind,
        data,
        light: 0,
    };
    assert!(is_pane(cell(18, 0x037F_4DFF)) && is_pane(cell(18, 0x1B7F_4DFF)));
    assert!(!is_pane(cell(18, 0x03AA_1BFD)) && !is_pane(cell(56, 0x037F_4DFF)));
    assert!(Portals::builtin().changes(PANE_ITEM));
    assert!(Portals::builtin().known_to(&["x".to_owned(), Portals::builtin().name()]));
}
