//! What linked cornerstone slots change of the user's own install, skipped when it is absent, as
//! `tests/revamps.rs`.

use libretrv_content::portals::{PANE, PANE_ITEM, Portals};
use libretrv_content::tables::{ItemCatalog, RecipeBook, StationBook, load_placeable_items};
use libretrv_content::{Install, InstallOptions};

const RECIPE: &str = "recipe_libretrv_portal_pane";

#[test]
fn a_pane_is_glass_of_its_own_and_made_where_glass_is() {
    let Some(root) = std::env::var_os("TRV_INSTALL") else {
        eprintln!("TRV_INSTALL is not set: skipping the portals' install test");
        return;
    };
    let open = || Install::open_with(&root, InstallOptions::default()).expect("open");
    let (plain, portals) = (open(), Portals::builtin());
    let install = open().with_portals(portals).expect("they fit the install");
    // Every other file is the game's own, in its place.
    let same = |entry: &libretrv_content::Entry| {
        let now = install.entry(entry.path()).expect("still there");
        now.hash() == entry.hash() && now.size() == entry.size()
    };
    let other: Vec<_> = (plain.iter().filter(|entry| !same(entry)))
        .map(|entry| entry.path().to_owned())
        .collect();
    let named = |path: &String| {
        let path = path
            .strip_prefix("prefabs/")
            .and_then(|p| p.strip_suffix(".binfab"));
        path.is_some_and(|path| portals.changes(path))
    };
    assert!(other.len() == 3 && other.iter().all(named), "{other:?}");
    assert_eq!(install.len(), plain.len() + 1);

    let items = load_placeable_items(&install).unwrap();
    let panes = items.items.iter().filter(|item| item.material == PANE);
    let panes: Vec<_> = panes.map(|item| &item.path[..]).collect();
    assert_eq!(panes, [PANE_ITEM]);
    let theirs = load_placeable_items(&plain).unwrap();
    assert!(
        theirs
            .items
            .iter()
            .all(|item| item.material.value != PANE.value)
    );
    let rules = |install: &Install| {
        let catalog = ItemCatalog::load(install).unwrap();
        catalog.get(PANE_ITEM).unwrap().placement_rules
    };
    assert_eq!((rules(&plain), rules(&install)), (0x01, 0x20));

    let (book, stations) = (
        RecipeBook::load(&install).unwrap(),
        StationBook::load(&install).unwrap(),
    );
    let recipe = book.get(RECIPE).expect("its recipe");
    let of = |items: &[libretrv_content::tables::RecipeItem]| -> Vec<(String, i64)> {
        items
            .iter()
            .map(|item| (item.prefab.clone(), item.count))
            .collect()
    };
    assert_eq!(of(&recipe.results), [(PANE_ITEM.to_owned(), 3)]);
    assert_eq!(
        of(&recipe.inputs),
        [
            ("item/crafting/ore_uncommon".to_owned(), 1),
            ("placeable/block/primal/purple".to_owned(), 3)
        ]
    );
    assert!(recipe.needs_station && !recipe.needs_unlock);
    assert!(!book.defaults().iter().any(|id| id == RECIPE));
    let lists = |station: &str| {
        let station = stations.get(station).expect("the station");
        let at = station
            .categories
            .iter()
            .find(|c| c.recipes.iter().any(|id| id == RECIPE));
        at.map(|category| category.recipes[0].clone())
    };
    let glass = lists("placeable/crafting/colorchanger_interactive");
    assert_eq!(glass.as_deref(), Some("recipe_block_glass_brown_01"));
    assert!(lists("placeable/crafting/portals_interactive").is_some());
    let plain = RecipeBook::load(&plain).unwrap();
    assert!(plain.get(RECIPE).is_none() && plain.len() + 1 == book.len());
}
