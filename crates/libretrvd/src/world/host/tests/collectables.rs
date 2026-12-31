//! Collectables on the bar and the start after migration 18.

use super::*;

#[test]
fn chosen_collectable_is_stored() {
    use crate::world::content::SYNTHETIC_MARK;
    use libretrv_entity::{Change, ComponentView, Val};

    let mut f = Fixture::new();
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let mount = format!("collections/mount/{SYNTHETIC_MARK}_2");
    f.collect(alice, &[(2, mount.clone())]);
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    drain(&mut to_alice);
    drain(&mut to_bob);
    // Bob has not earned it: refused.
    assert!(matches!(
        f.host.equip(&mut f.store, SessionId(2), 2, &mount),
        Err(EquipRefusal::Unknown)
    ));
    // An unknown key, or a key under another kind, is refused and changes nothing.
    assert!(matches!(
        f.host
            .equip(&mut f.store, SessionId(1), 2, "collections/mount/nope"),
        Err(EquipRefusal::Unknown)
    ));
    assert!(matches!(
        f.host.equip(&mut f.store, SessionId(1), 7, &mount),
        Err(EquipRefusal::Unknown)
    ));
    assert!(drain(&mut to_alice).is_empty());
    let before = f.host.own_ids(EntityId(41)).embedded;
    f.host.equip(&mut f.store, SessionId(1), 2, &mount).unwrap();
    // The mount takes a fresh id; every other item keeps its own.
    let after = f.host.own_ids(EntityId(41)).embedded;
    let role = f.host.entry.collectable_role(12).unwrap();
    let renewed: Vec<usize> = (0..before.len())
        .filter(|i| before[*i] != after[*i])
        .collect();
    assert_eq!(renewed, [role]);
    // Alice gets one update: the mount's bar slot, its binding and her collections.
    let update = format!("0x{:08X}", wire::WorldEntityUpdate::TYPE_ID);
    let own = drain_frames(&mut to_alice);
    assert_eq!(own.len(), 1);
    assert_eq!(names(&own[0]), [update.as_str()]);
    let components = update_components(&own[0][0]);
    let wires: Vec<u64> = components.iter().map(|(wire, _)| *wire).collect();
    assert_eq!(wires, [0x194, 0x84, 0x1bc]);
    let bar = ComponentView::parse_delta(0x194, &components[0].1).unwrap();
    let patch = bar.patch(0, 0).unwrap();
    assert_eq!(patch.count, 60);
    let [(slot, Change::Update(Val::Obj(held)))] = &patch.entries[..] else {
        panic!("one slot changes: {:?}", patch.entries);
    };
    let Some(Val::Prefab { path, id, .. }) = held.get(0, 0) else {
        panic!("the slot holds an item: {held:?}");
    };
    assert_eq!(
        (path.as_str(), *id),
        (mount.as_str(), i64::try_from(after[role]).unwrap())
    );
    // The mount's slot type (12) is bound to that slot again.
    let equipment = ComponentView::parse_delta(0x84, &components[1].1).unwrap();
    let global = 400 + i64::try_from(*slot).unwrap();
    assert_eq!(
        equipment.patch(0, 0).unwrap().entries,
        [(12, Change::Update(Val::Int(global)))]
    );
    // Bob gets the slot and the binding, not her collections, which only she gets.
    let seen = drain_frames(&mut to_bob);
    assert_eq!(seen.len(), 1);
    let seen = update_components(&seen[0][0]);
    assert_eq!(seen, components[..2]);
    // The same choice again changes nothing.
    f.host.equip(&mut f.store, SessionId(1), 2, &mount).unwrap();
    assert!(drain(&mut to_alice).is_empty());
    assert!(drain(&mut to_bob).is_empty());
    // The store keeps it in the player's class, and the profile carries it from then on.
    let profile = f.host.player_profile(&mut f.store, SessionId(1)).unwrap();
    let class = profile.active_class;
    assert_eq!(
        profile
            .class_selected
            .get(&class)
            .and_then(|chosen| chosen.get(&2)),
        Some(&mount)
    );
    assert_eq!(profile.selected_in(2, class), Some(&mount));
}

/// A collectable taken away empties its bar slot in place, under a fresh id, and is stored, in a
/// world or not; a default cannot be taken away.
#[test]
fn removed_collectable_empties_slot() {
    use crate::world::content::SYNTHETIC_MARK;
    use libretrv_entity::{Change, ComponentView, Val};

    let mut f = Fixture::new();
    let (alice, bob, carol) = (f.account("Alice"), f.account("Bob"), f.account("Carol"));
    let first = format!("collections/mount/{SYNTHETIC_MARK}_1");
    let second = format!("collections/mount/{SYNTHETIC_MARK}_2");
    f.collect(alice, &[(2, second.clone())]);
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    f.host
        .equip(&mut f.store, SessionId(1), 2, &second)
        .unwrap();
    drain(&mut to_alice);
    drain(&mut to_bob);
    // Unknown names, both of a kind, and a removal of a kind without its default.
    let named =
        |f: &Fixture, key: Option<&str>, kind, grant| f.host.collectables_named(key, kind, grant);
    assert!(named(&f, Some("collections/mount/nope"), None, true).is_err());
    assert!(named(&f, Some(&first), Some(5), true).is_err());
    assert_eq!(
        named(&f, None, Some(2), true),
        Ok(vec![(2, first.clone()), (2, second.clone())])
    );
    assert_eq!(
        named(&f, None, Some(2), false),
        Ok(vec![(2, second.clone())])
    );
    assert!(named(&f, Some(&first), None, false).is_err(), "a default");
    let taken = [(2, second.clone())];
    let before = f.host.own_ids(EntityId(41)).embedded;
    let made = (f.host)
        .change_collections(&mut f.store, Actor::server(), alice, &taken, false)
        .unwrap();
    assert_eq!(
        (made.changed.clone(), made.online),
        (vec![second.clone()], true)
    );
    // The mount's slot empties under a fresh id and its slot type is unbound, for both players;
    // Alice's collections no longer list it.
    let after = f.host.own_ids(EntityId(41)).embedded;
    let role = f.host.entry.collectable_role(12).unwrap();
    let renewed: Vec<usize> = (0..before.len())
        .filter(|i| before[*i] != after[*i])
        .collect();
    assert_eq!(renewed, [role]);
    let own = drain_frames(&mut to_alice);
    let components = update_components(&own[0][0]);
    let wires: Vec<u64> = components.iter().map(|(wire, _)| *wire).collect();
    assert_eq!(wires, [0x194, 0x84, 0x1bc]);
    let bar = ComponentView::parse_delta(0x194, &components[0].1).unwrap();
    let [(_, Change::Update(emptied))] = &bar.patch(0, 0).unwrap().entries[..] else {
        panic!("one slot: {:?}", bar.patch(0, 0));
    };
    assert_eq!(emptied, &protocol::empty_slot());
    let equipment = ComponentView::parse_delta(0x84, &components[1].1).unwrap();
    assert_eq!(
        equipment.patch(0, 0).unwrap().entries,
        [(12, Change::Update(Val::Int(-1)))]
    );
    let seen = drain_frames(&mut to_bob);
    assert_eq!(update_components(&seen[0][0]), components[..2]);
    // Taking it away again changes nothing; choosing it is refused; the default is chosen.
    let again = (f.host)
        .change_collections(&mut f.store, Actor::server(), alice, &taken, false)
        .unwrap();
    assert!(again.changed.is_empty());
    assert!(matches!(
        f.host.equip(&mut f.store, SessionId(1), 2, &second),
        Err(EquipRefusal::Unknown)
    ));
    f.host.equip(&mut f.store, SessionId(1), 2, &first).unwrap();
    // A grant gives it back to her collections.
    drain(&mut to_alice);
    let back = (f.host)
        .change_collections(&mut f.store, Actor::server(), alice, &taken, true)
        .unwrap();
    assert_eq!(back.changed, std::slice::from_ref(&second));
    let held = f.host.collections_of(&mut f.store, alice, Some(2)).unwrap();
    let [mounts] = &held.kinds[..] else {
        panic!("one kind: {held:?}");
    };
    let earned = vec![(first.clone(), true), (second.clone(), false)];
    assert_eq!(
        (mounts.owned, mounts.total, &mounts.earned),
        (2, 2, &earned)
    );
    // An account in no world: stored, and its player joins with it.
    let offline = (f.host)
        .change_collections(&mut f.store, Actor::server(), carol, &taken, true)
        .unwrap();
    assert!(!offline.online);
    f.join(3, carol, 43);
    let profile = f.host.player_profile(&mut f.store, SessionId(3)).unwrap();
    assert!(profile.collected.holds(2, &second));
}

/// A first earned collectable fills its kind's empty slot under a fresh id, every other id kept.
/// A ridden mount stays on the bar, owned, until the ride ends. Then the slot shows what she owns
/// under a fresh id. A glide from the mount holds its wings so too.
#[test]
fn earned_collectable_gets_fresh_id() {
    use crate::world::content::SYNTHETIC_MARK;

    let mut f = Fixture::new();
    let alice = f.account("Alice");
    let first = format!("collections/mount/{SYNTHETIC_MARK}_1");
    let second = format!("collections/mount/{SYNTHETIC_MARK}_2");
    let wings = format!("collections/wings/{SYNTHETIC_MARK}_1");
    f.collect(alice, &[(2, second.clone())]);
    let (mut to_alice, _) = f.join(1, alice, 41);
    f.host
        .equip(&mut f.store, SessionId(1), 2, &second)
        .unwrap();
    drain(&mut to_alice);
    let renewed = |was: &[u64], now: &[u64]| -> Vec<usize> {
        (0..was.len()).filter(|i| was[*i] != now[*i]).collect()
    };
    let on_bar = |f: &mut Fixture| -> Vec<String> {
        let profile = f.host.player_profile(&mut f.store, SessionId(1)).unwrap();
        let players = f.host.entry.players();
        let shown = players.chosen_on_bar(&profile).into_iter();
        shown.map(|(path, _)| path.to_owned()).collect()
    };
    let before = f.host.own_ids(EntityId(41)).embedded;
    f.collect(alice, &[(7, wings.clone())]);
    let after = f.host.own_ids(EntityId(41)).embedded;
    let role = |slot_type| HubEntry::collectable_role(&f.host.entry, slot_type).unwrap();
    let (mount_role, wings_role) = (role(12), role(13));
    assert_eq!(renewed(&before, &after), [wings_role]);
    assert!(on_bar(&mut f).contains(&wings));
    assert!(!drain(&mut to_alice).is_empty(), "her bar and collections");

    // Riding the mount: taken away, it stays, its id kept; at the ride's end its slot empties,
    // as a removal empties it on foot, the id renewed.
    let riding = |slot| crate::world::actions::Riding {
        slot,
        kind: 0,
        shown: slot,
        joins: true,
    };
    assert!(
        f.host
            .ride(&mut f.store, SessionId(1), riding(Some(12)))
            .is_none()
    );
    let taken = [(2, second.clone())];
    (f.host)
        .change_collections(&mut f.store, Actor::server(), alice, &taken, false)
        .unwrap();
    assert_eq!(f.host.own_ids(EntityId(41)).embedded, after);
    assert!(on_bar(&mut f).contains(&second));
    let dismounted = f.host.ride(&mut f.store, SessionId(1), riding(None));
    assert!(dismounted.is_some(), "the bar's change");
    let done = f.host.own_ids(EntityId(41)).embedded;
    assert_eq!(renewed(&after, &done), [mount_role]);
    let mounts = on_bar(&mut f);
    assert!(
        !mounts
            .iter()
            .any(|path| path.starts_with("collections/mount/"))
    );
    // Her default mount is hers to choose again.
    f.host.equip(&mut f.store, SessionId(1), 2, &first).unwrap();

    // A glide from the mount keeps the mount's slot, and holds the wings it glides on too until
    // it lands.
    f.host.ride(&mut f.store, SessionId(1), riding(Some(12)));
    let glide = crate::world::actions::Riding {
        kind: crate::protocol::WINGS_KIND,
        shown: None,
        ..riding(Some(12))
    };
    f.host.ride(&mut f.store, SessionId(1), glide);
    let taken = [(7, wings.clone())];
    (f.host)
        .change_collections(&mut f.store, Actor::server(), alice, &taken, false)
        .unwrap();
    assert!(on_bar(&mut f).contains(&wings));
    f.host.ride(&mut f.store, SessionId(1), riding(None));
    assert!(!on_bar(&mut f).contains(&wings));
}

/// The first start after store migration 18 makes what the rewards already paid each account's
/// own, and turns the switch on for an admin's account alone, once.
#[test]
fn migration_18_keeps_rewards() {
    use crate::world::content::SYNTHETIC_MARK;
    use libretrv_content::tables::{BadgeGroup, BadgeTable, BadgeTier, Claim, Claims, Collectable};

    let dragon = format!("collections/mount/{SYNTHETIC_MARK}_2");
    let wings = format!("collections/wings/{SYNTHETIC_MARK}_1");
    let claim = |kind, key: &str| Claim {
        collectables: vec![Collectable {
            kind,
            key: key.to_owned(),
        }],
        ..Claim::default()
    };
    let mut content = (*tables::placeholder()).clone();
    content.claims = Claims::from_claims([
        ("badge_zq_dragon".to_owned(), claim(2, &dragon)),
        ("zq_gift".to_owned(), claim(7, &wings)),
    ]);
    let tier = BadgeTier {
        rank: 0,
        rewards: vec!["zq_dragon".into()],
        class: "made-up".into(),
        goal: libretrv_content::tables::Goal::None,
    };
    let group = BadgeGroup {
        id: "zq_dragon_badge".into(),
        tiers: vec![tier],
    };
    let ids = [("zq_dragon".to_owned(), "badge_zq_dragon".to_owned())];
    content.badges = BadgeTable::from_parts(vec![group], ids, []);
    let entry = Arc::new(HubEntry::synthetic(None).unwrap());
    let mut f = Fixture::start_with_content(None, entry, None, FIRST_ID, Arc::new(content));
    let (alice, bob, carol) = (f.account("Alice"), f.account("Bob"), f.account("Carol"));
    // Alice was paid the dragon's tier, Bob holds a claim of the wings; Carol is the admin's.
    let paid = serde_json::json!({"zq_dragon_badge": 0});
    let marks = [(super::super::badges::BADGES_KEY, &paid)];
    f.store.profile().set_extras(alice, &marks).unwrap();
    let row = libretrv_store::ClaimRow {
        template: Some("zq_gift".into()),
        ..super::super::claims::new_row(0)
    };
    f.store.claims().add(bob, &row).unwrap();
    f.host.set_admins([carol]);
    f.host.settle_collections(&mut f.store);
    let collected = |f: &mut Fixture, account| f.host.stored_collected(&mut f.store, account);
    assert!(collected(&mut f, alice).holds(2, &dragon));
    assert!(collected(&mut f, bob).holds(7, &wings));
    let switched = [alice, bob, carol].map(|account| collected(&mut f, account).all);
    assert_eq!(switched, [false, false, true]);
    let audits = f
        .store
        .audit()
        .tail(5, Some("account.collections"))
        .unwrap();
    assert_eq!(audits.len(), 1);
    // Once: the marker is gone, and a later start changes nothing.
    assert!(
        !f.store
            .profile()
            .has_marker(super::super::collections::MIGRATION_MARKER)
            .unwrap()
    );
    f.host.set_admins([alice]);
    f.host.settle_collections(&mut f.store);
    assert!(!collected(&mut f, alice).all);
}

/// Each class keeps its own bar collectables: what one class chooses another keeps not, a class
/// switch shows the class's own bar and ally, and the tome stays the account's one choice.
#[test]
fn collectable_choice_is_per_class() {
    use crate::world::content::{ALLY_KIND, PlayerBuilder, SYNTHETIC_MARK};
    use libretrv_content::tables::{Equip, ItemCatalog, ItemDef};

    let pet = |n: u32| format!("collections/pet/{SYNTHETIC_MARK}_{n}");
    let npc = |n: u32| format!("collections/pet/{SYNTHETIC_MARK}_{n}_npc");
    let ally = |n: u32| ItemDef {
        category: "Collections".into(),
        equip: Some(Equip {
            slot_type: 11,
            modifiers: Vec::new(),
            power_rank_key: 0,
            class: -1,
        }),
        ally_npc: Some(npc(n)),
        ..ItemDef::new(&pet(n))
    };
    let items = ItemCatalog::from_items(vec![ally(1), ally(2)]);
    let content = Arc::unwrap_or_clone(tables::placeholder()).with_items(items);
    let entry = Arc::new(HubEntry::synthetic_with(PlayerBuilder::synthetic(), None).unwrap());
    let mut f = Fixture::start_with_content(None, entry, None, FIRST_ID, Arc::new(content));
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    f.own_all(alice);
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    drain(&mut to_alice);
    drain(&mut to_bob);
    let session = SessionId(1);
    let mount = |n: u32| format!("collections/mount/{SYNTHETIC_MARK}_{n}");
    let wings = |n: u32| format!("collections/wings/{SYNTHETIC_MARK}_{n}");
    let tome = |n: u32| format!("collections/tome/{SYNTHETIC_MARK}_{n}");
    let class_a = f
        .host
        .player_profile(&mut f.store, session)
        .unwrap()
        .active_class;
    let class_b = 6;
    assert_ne!(class_a, class_b, "another class");

    // Class A: mount 2, pet 2, wings 2 and the tome 2.
    for (kind, key) in [
        (2, mount(2)),
        (ALLY_KIND, pet(2)),
        (7, wings(2)),
        (8, tome(2)),
    ] {
        f.host.equip(&mut f.store, session, kind, &key).unwrap();
    }
    drain(&mut to_alice);
    drain(&mut to_bob);
    // Class B: mount 1, pet 1 and wings 1, and no tome of its own.
    f.host.switch_class(&mut f.store, session, class_b).unwrap();
    for (kind, key) in [(2, mount(1)), (ALLY_KIND, pet(1)), (7, wings(1))] {
        f.host.equip(&mut f.store, session, kind, &key).unwrap();
    }
    drain(&mut to_alice);
    drain(&mut to_bob);

    let on_bar = |f: &mut Fixture| -> (i64, Vec<String>) {
        let profile = f.host.player_profile(&mut f.store, session).unwrap();
        let players = f.host.entry.players();
        let bar = players
            .chosen_on_bar(&profile)
            .into_iter()
            .map(|(path, _)| path.to_owned())
            .collect();
        (profile.active_class, bar)
    };
    let (active, bar) = on_bar(&mut f);
    assert_eq!(active, class_b);
    for key in [mount(1), pet(1), wings(1), tome(2)] {
        assert!(bar.contains(&key), "{key} on class B's bar: {bar:?}");
    }
    assert!(
        !bar.contains(&mount(2)) && !bar.contains(&pet(2)),
        "{bar:?}"
    );
    // Class A kept its own, and the tome is the account's one choice for both classes.
    let profile = f.host.player_profile(&mut f.store, session).unwrap();
    let chosen = |kind: i64, class: i64| profile.selected_in(kind, class).cloned();
    assert_eq!(chosen(2, class_a), Some(mount(2)));
    assert_eq!(chosen(ALLY_KIND, class_a), Some(pet(2)));
    assert_eq!(chosen(7, class_a), Some(wings(2)));
    assert_eq!(chosen(8, class_a), Some(tome(2)));
    assert_eq!(chosen(8, class_b), Some(tome(2)));

    // Back in class A: its bar and its ally come back.
    f.host.switch_class(&mut f.store, session, class_a).unwrap();
    let (active, bar) = on_bar(&mut f);
    assert_eq!(active, class_a);
    for key in [mount(2), pet(2), wings(2), tome(2)] {
        assert!(bar.contains(&key), "{key} on class A's bar: {bar:?}");
    }
    assert!(!bar.contains(&mount(1)), "{bar:?}");
    let spawned: Vec<String> = drain(&mut to_bob)
        .iter()
        .filter(|m| m.type_id == wire::WorldSpawnEntity::TYPE_ID)
        .filter_map(|m| m.field(2)?.value.as_bytes().map(|path| path.to_vec()))
        .map(|path| String::from_utf8_lossy(&path).into_owned())
        .collect();
    assert!(spawned.contains(&npc(2)), "{spawned:?}");
    assert!(!spawned.contains(&npc(1)), "{spawned:?}");
}

/// The per-class choices are kept by class in the store, over a rejoin, and an older save's
/// account-wide `collections` still picks the bar of every class.
#[test]
fn per_class_choices_persist_and_fall_back() {
    use super::super::COLLECTIONS_KEY;
    use super::super::collections::CLASS_COLLECTIONS_KEY;
    use crate::world::content::SYNTHETIC_MARK;

    let mut f = Fixture::new();
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    f.own_all(alice);
    f.own_all(bob);
    let mount = |n: u32| format!("collections/mount/{SYNTHETIC_MARK}_{n}");
    // Bob's save is the older one: the account-wide `collections` alone.
    let old: BTreeMap<String, String> = [("2".to_owned(), mount(1))].into();
    f.host
        .store_extra(&mut f.store, bob, COLLECTIONS_KEY, &old)
        .unwrap();
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    drain(&mut to_alice);
    drain(&mut to_bob);
    let session = SessionId(1);
    let class_a = f
        .host
        .player_profile(&mut f.store, session)
        .unwrap()
        .active_class;
    let class_b = 6;
    assert_ne!(class_a, class_b);
    // Alice chooses mount 2 in class A and mount 1 in class B.
    f.host.equip(&mut f.store, session, 2, &mount(2)).unwrap();
    f.host.switch_class(&mut f.store, session, class_b).unwrap();
    f.host.equip(&mut f.store, session, 2, &mount(1)).unwrap();
    // The store keeps them by class, not in the account-wide `collections`.
    let kept: BTreeMap<i64, BTreeMap<i64, String>> =
        f.host
            .stored_extra(&mut f.store, alice, CLASS_COLLECTIONS_KEY);
    assert_eq!(kept[&class_a][&2], mount(2));
    assert_eq!(kept[&class_b][&2], mount(1));
    let account: BTreeMap<String, String> =
        f.host.stored_extra(&mut f.store, alice, COLLECTIONS_KEY);
    assert!(account.is_empty(), "{account:?}");
    // A rejoin finds each class's own, its active class B's on its bar.
    f.host.leave(&mut f.store, session);
    let (mut to_alice, _) = f.join(1, alice, 41);
    drain(&mut to_alice);
    let profile = f.host.player_profile(&mut f.store, session).unwrap();
    assert_eq!(profile.active_class, class_b);
    assert_eq!(profile.class_selected[&class_a][&2], mount(2));
    assert_eq!(profile.class_selected[&class_b][&2], mount(1));
    assert_eq!(profile.selected_in(2, class_b), Some(&mount(1)));
    // Bob's older save has no per-class choices: the account-wide one stands for every class.
    let profile = f.host.player_profile(&mut f.store, SessionId(2)).unwrap();
    assert!(
        profile.class_selected.is_empty(),
        "{:?}",
        profile.class_selected
    );
    assert_eq!(profile.selected_in(2, class_a), Some(&mount(1)));
    assert_eq!(profile.selected_in(2, class_b), Some(&mount(1)));
}
