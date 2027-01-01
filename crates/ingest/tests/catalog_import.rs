//! Import from Catalog (G39): the work done in an exported catalog comes
//! back; photographs are matched by asset id, else by SHA-256 (never by
//! name); one transaction, nothing applied on failure; the other catalog
//! and every original are never changed.
use rawtonic_catalog::{
    Library, Mode,
    catalog_import::{Choice, Side, Status},
};
use rawtonic_fs::Canonical;
use rawtonic_ingest::{
    catalog_export::{self, export_catalog},
    catalog_import::{NewPhotos, Options, import, open_source, review},
};
use rawtonic_metadata::Metadata;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

fn go() -> AtomicBool {
    AtomicBool::new(false)
}

fn sha(path: &Path) -> String {
    rawtonic_fs::sha256_hex(fs::read(path).unwrap())
}

fn edit(exposure: f64) -> Value {
    json!({"version": 1, "adjustments": {"exposure": exposure}})
}

fn exposure(lib: &Library, id: &str) -> Value {
    lib.editor_state(id).unwrap().unwrap()["adjustments"]["exposure"].clone()
}

fn options(new_photos: NewPhotos) -> Options {
    Options {
        new_photos,
        changed: None,
        overrides: HashMap::new(),
        include_new: true,
        before_snapshot: "Before import".into(),
        kept_snapshot: "Not imported".into(),
    }
}

/// A main catalog with three edited photographs and the catalog exported
/// from it (by reference) with the first two.
struct World {
    root: PathBuf,
    main: Library,
    ids: Vec<String>,
    files: Vec<PathBuf>,
    laptop: Library,
}

fn world() -> (tempfile::TempDir, World) {
    world_with(|_, _| {})
}

/// `world`, with `before_export` run on the main catalog (and its photo ids)
/// just before the export.
fn world_with(before_export: impl FnOnce(&Library, &[String])) -> (tempfile::TempDir, World) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonical().unwrap();
    let main = Library::create(&root.join("Main"), "Main", Mode::Catalog).unwrap();
    let shoot = root.join("Shoot");
    fs::create_dir_all(&shoot).unwrap();
    let mut ids = Vec::new();
    let mut files = Vec::new();
    for (n, name) in ["a.arw", "b.arw", "c.arw"].iter().enumerate() {
        let file = shoot.join(name);
        fs::write(&file, format!("original {n}")).unwrap();
        let id = main.add_asset(&file).unwrap().id;
        main.save_editor_state(&id, &edit(0.1 * n as f64)).unwrap();
        ids.push(id);
        files.push(file);
    }
    let album = main.create_collection("Wedding", None).unwrap();
    main.add_to_collection(&album.id, &ids).unwrap();
    before_export(&main, &ids);
    export_catalog(
        &main.directory,
        &ids[..2],
        &root.join("Laptop"),
        &catalog_export::Options {
            name: "Laptop".into(),
            include_originals: false,
            leave_out_owned_elsewhere: false,
        },
        &go(),
        |_| {},
        |_, _, _| Ok(0),
    )
    .unwrap();
    let laptop = Library::open(&root.join("Laptop")).unwrap();
    (
        tmp,
        World {
            root,
            main,
            ids,
            files,
            laptop,
        },
    )
}

#[test]
fn work_done_in_the_exported_catalog_comes_back() {
    let (_tmp, w) = world();
    // On the laptop: a new edit, rating and keyword on a; b untouched; a
    // new photograph from the laptop's card with an edit, in a new album.
    w.laptop.save_editor_state(&w.ids[0], &edit(1.5)).unwrap();
    let mut meta = w.laptop.metadata(&w.ids[0]).unwrap();
    meta.rating = 5;
    meta.keywords.push("Bride".into());
    w.laptop.set_metadata(&w.ids[0], &meta).unwrap();
    let card = w.root.join("Card");
    fs::create_dir_all(&card).unwrap();
    let extra = card.join("d.arw");
    fs::write(&extra, b"shot on the laptop trip").unwrap();
    let d = w.laptop.add_asset(&extra).unwrap().id;
    w.laptop.save_editor_state(&d, &edit(0.7)).unwrap();
    w.laptop.save_editor_state(&d, &edit(0.8)).unwrap();
    let picks = w.laptop.create_collection("Laptop picks", None).unwrap();
    w.laptop
        .add_to_collection(&picks.id, &[w.ids[0].clone(), d.clone()])
        .unwrap();
    let laptop_db = sha(&w.laptop.directory.join("catalog.sqlite"));
    let originals: Vec<String> = w.files.iter().map(|f| sha(f)).collect();

    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    assert_eq!((seen.new, seen.changed, seen.unchanged), (1, 1, 1));
    let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
    assert_eq!(a.status, Status::Changed);
    assert_eq!(a.matched_by, Some("id"));
    assert_eq!(a.changes, ["edit", "metadata", "albums"]);
    assert_eq!(a.side, Some(Side::There));

    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(receipt.report.added, 1);
    // The receipt names the batch the new photograph forms (Show opens it
    // only while it is the newest).
    assert_eq!(
        receipt.report.batch,
        w.main.previous_import().unwrap().map(|b| b.id)
    );
    assert!(receipt.report.batch.is_some());
    assert_eq!(receipt.report.replaced, 1);
    assert_eq!(receipt.unchanged, 1);
    assert_eq!(receipt.report.albums_created, 1);
    // Merged state = the laptop's.
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(1.5));
    assert_eq!(
        w.main.metadata(&w.ids[0]).unwrap(),
        w.laptop.metadata(&w.ids[0]).unwrap()
    );
    assert_eq!(exposure(&w.main, &w.ids[1]), json!(0.1));
    assert_eq!(exposure(&w.main, &d), json!(0.8));
    assert_eq!(
        w.main.asset(&d).unwrap().path,
        extra,
        "added where it is, same id"
    );
    // Right after, importing again finds nothing to do.
    let same = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        (same.report.added, same.report.replaced, same.unchanged),
        (0, 0, 3)
    );
    assert_eq!(same.report.batch, None);
    // The replaced edit stays in history; the new photo brought its own.
    assert!(
        w.main
            .undo(&w.main.primary_version(&w.ids[0]).unwrap())
            .unwrap()
    );
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(0.0));
    assert!(w.main.undo(&w.main.primary_version(&d).unwrap()).unwrap());
    assert_eq!(exposure(&w.main, &d), json!(0.7));
    let albums = w.main.collections().unwrap();
    let picks_here = albums.iter().find(|c| c.name == "Laptop picks").unwrap();
    assert_eq!(picks_here.count, 2);
    assert_eq!(
        albums.iter().find(|c| c.name == "Wedding").unwrap().count,
        3
    );
    // Nothing else changed: the other catalog and every original.
    assert_eq!(sha(&w.laptop.directory.join("catalog.sqlite")), laptop_db);
    for (file, digest) in w.files.iter().zip(&originals) {
        assert_eq!(&sha(file), digest);
    }
    // Importing again: the two undone here count as changed only here
    // (their incoming edit is a later step of their history) and are kept.
    let again = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        (
            again.report.added,
            again.report.replaced,
            again.report.kept,
            again.unchanged
        ),
        (0, 0, 2, 1)
    );
    // No snapshot is left in the catalog's cache.
    assert_eq!(
        fs::read_dir(w.main.directory.join(".cache"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn stacks_come_with_the_photographs_and_once() {
    use rawtonic_catalog::stacks::Member;
    let (_tmp, w) = world();
    // On the laptop: two new photographs, one with a virtual copy, stacked
    // with the copy (expanded, e on top); a (edited there) stacked under b
    // (the same in both).
    let card = w.root.join("Card");
    fs::create_dir_all(&card).unwrap();
    let new: Vec<String> = ["d.arw", "e.arw"]
        .iter()
        .map(|name| {
            fs::write(card.join(name), format!("laptop {name}")).unwrap();
            w.laptop.add_asset(&card.join(name)).unwrap().id
        })
        .collect();
    w.laptop
        .save_copy_state(&new[0], "c0ffee", &edit(0.3))
        .unwrap();
    let copy = Member {
        asset_id: new[0].clone(),
        copy: "c0ffee".into(),
    };
    let first = vec![
        Member::photo(new[1].clone()),
        Member::photo(new[0].clone()),
        copy.clone(),
    ];
    w.laptop.group_stack(&first).unwrap();
    w.laptop
        .set_stacks_collapsed(&first[..1], Some(false))
        .unwrap();
    w.laptop.save_editor_state(&w.ids[0], &edit(1.5)).unwrap();
    let second = vec![
        Member::photo(w.ids[1].clone()),
        Member::photo(w.ids[0].clone()),
    ];
    w.laptop.group_stack(&second).unwrap();
    let theirs = w.laptop.stacks().unwrap();

    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.added, receipt.report.replaced), (2, 1));
    assert_eq!(receipt.report.stacks, 2);
    // The same stacks, ids, tops, order and collapsed state.
    assert_eq!(w.main.stacks().unwrap(), theirs);
    assert!(!w.main.stack_of(&copy).unwrap().unwrap().collapsed);

    // Imported again (a changed there once more): no second stack, and the
    // photographer's change here (b's stack dissolved) is not undone for a
    // photo already in another stack.
    w.main.unstack(&second[..1]).unwrap();
    w.main
        .group_stack(&[
            Member::photo(w.ids[1].clone()),
            Member::photo(w.ids[2].clone()),
        ])
        .unwrap();
    w.laptop.save_editor_state(&w.ids[0], &edit(1.7)).unwrap();
    let again = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(again.report.replaced, 1);
    assert_eq!(again.report.stacks, 0);
    let here = w.main.stacks().unwrap();
    assert_eq!(here.len(), 2);
    assert_eq!(here[0], theirs[0]);
    assert!(
        w.main.stack_of(&second[1]).unwrap().is_none(),
        "a stays single"
    );
    assert_eq!(
        w.main.stack_of(&second[0]).unwrap().unwrap().members[1],
        Member::photo(w.ids[2].clone())
    );
}

/// What the review offers: the photographs only their stack changed.
fn stack_only(w: &World) -> Vec<String> {
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    seen.photos
        .iter()
        .inspect(|p| {
            assert_eq!(p.changes, ["stacks"], "{p:?}");
            assert_eq!(p.side, Some(Side::There));
        })
        .map(|p| p.id.clone())
        .collect()
}

#[test]
fn a_stack_changed_alone_there_comes_back_and_one_changed_here_stays() {
    use rawtonic_catalog::stacks::Member;
    let (_tmp, w) = world();
    let (a, b) = (
        Member::photo(w.ids[0].clone()),
        Member::photo(w.ids[1].clone()),
    );
    // The photographs are the same in both; the stack is made on the laptop.
    assert!(stack_only(&w).is_empty());
    w.laptop.group_stack(&[a.clone(), b.clone()]).unwrap();
    let mut offered = stack_only(&w);
    offered.sort();
    let mut both = w.ids[..2].to_vec();
    both.sort();
    assert_eq!(offered, both);
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.added, receipt.report.replaced), (0, 0));
    assert_eq!(receipt.report.stacks, 1);
    assert_eq!(w.main.stacks().unwrap(), w.laptop.stacks().unwrap());
    assert!(stack_only(&w).is_empty(), "nothing is offered twice");

    // Only the top changes there: it comes back (the same stack, a new top).
    w.laptop.move_to_stack_top(&b).unwrap();
    assert_eq!(stack_only(&w).len(), 2);
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    let here = w.main.stack_of(&a).unwrap().unwrap();
    assert_eq!(here.members, [b.clone(), a.clone()]);
    assert_eq!(w.main.stacks().unwrap(), w.laptop.stacks().unwrap());

    // One choice for a whole stack: Keep current for one photograph leaves
    // it as it is, however the other is set.
    w.laptop.move_to_stack_top(&a).unwrap();
    let mut mixed = options(NewPhotos::Reference);
    mixed.overrides.insert(w.ids[0].clone(), Choice::Keep);
    import(&w.main, &w.laptop.directory, &mixed, &go(), |_| {}).unwrap();
    assert_eq!(
        w.main.stack_of(&a).unwrap().unwrap().members,
        [b.clone(), a.clone()]
    );
    w.laptop.move_to_stack_top(&b).unwrap();

    // Keep current leaves a change there alone.
    w.laptop.move_to_stack_top(&a).unwrap();
    let mut keep = options(NewPhotos::Reference);
    keep.changed = Some(Choice::Keep);
    let receipt = import(&w.main, &w.laptop.directory, &keep, &go(), |_| {}).unwrap();
    assert_eq!((receipt.report.stacks, receipt.report.kept), (0, 2));
    assert_eq!(
        w.main.stack_of(&a).unwrap().unwrap().members,
        [b.clone(), a.clone()]
    );

    // The photographer changed the stack here since (expanded it): a later
    // change there does not take it back, and nothing is offered.
    w.main
        .set_stacks_collapsed(std::slice::from_ref(&a), Some(false))
        .unwrap();
    assert!(stack_only(&w).is_empty());
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(receipt.report.stacks, 0);
    let here = w.main.stack_of(&a).unwrap().unwrap();
    assert_eq!(
        (here.collapsed, here.members),
        (false, vec![b.clone(), a.clone()])
    );
}

#[test]
fn stacks_of_the_export_and_a_first_keep_are_remembered() {
    use rawtonic_catalog::stacks::Member;
    // Stacked before the export: a change of its top there comes back.
    let (_tmp, w) = world_with(|main, ids| {
        main.group_stack(&[Member::photo(ids[0].clone()), Member::photo(ids[1].clone())])
            .unwrap();
    });
    let (a, b) = (
        Member::photo(w.ids[0].clone()),
        Member::photo(w.ids[1].clone()),
    );
    assert_eq!(
        w.laptop.stacks().unwrap().len(),
        1,
        "the export holds the stack"
    );
    assert!(stack_only(&w).is_empty());
    w.laptop.move_to_stack_top(&b).unwrap();
    assert_eq!(stack_only(&w).len(), 2);
    // Keep current for both: nothing changes, and the offer stays.
    let mut keep = options(NewPhotos::Reference);
    keep.changed = Some(Choice::Keep);
    let receipt = import(&w.main, &w.laptop.directory, &keep, &go(), |_| {}).unwrap();
    assert_eq!((receipt.report.stacks, receipt.report.kept), (0, 2));
    assert_eq!(stack_only(&w).len(), 2);
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        w.main.stack_of(&a).unwrap().unwrap().members,
        [b.clone(), a.clone()]
    );

    // Unstacked here since: a change there does not stack them again.
    w.main.unstack(std::slice::from_ref(&a)).unwrap();
    w.laptop.move_to_stack_top(&a).unwrap();
    assert!(stack_only(&w).is_empty());
    assert!(w.main.stack_of(&a).unwrap().is_none());
}

#[test]
fn a_stack_larger_here_than_exported_keeps_its_other_members() {
    use rawtonic_catalog::stacks::Member;
    // Three stacked, two exported.
    let (_tmp, w) = world_with(|main, ids| {
        let all: Vec<Member> = ids.iter().cloned().map(Member::photo).collect();
        main.group_stack(&all).unwrap();
    });
    let m = |i: usize| Member::photo(w.ids[i].clone());
    assert_eq!(w.laptop.stack_of(&m(0)).unwrap().unwrap().members.len(), 2);
    assert!(stack_only(&w).is_empty());
    w.laptop.move_to_stack_top(&m(1)).unwrap();
    assert_eq!(stack_only(&w).len(), 2);
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    // The new top, the member only here after the others.
    assert_eq!(
        w.main.stack_of(&m(0)).unwrap().unwrap().members,
        [m(1), m(0), m(2)]
    );
}

#[test]
fn a_stack_unstacked_here_stays_so_after_other_imports_and_with_edits_on_a_member() {
    use rawtonic_catalog::stacks::Member;
    let (_tmp, w) = world_with(|main, ids| {
        main.group_stack(&[Member::photo(ids[0].clone()), Member::photo(ids[1].clone())])
            .unwrap();
    });
    let (a, b) = (
        Member::photo(w.ids[0].clone()),
        Member::photo(w.ids[1].clone()),
    );
    let again = || {
        import(
            &w.main,
            &w.laptop.directory,
            &options(NewPhotos::Reference),
            &go(),
            |_| {},
        )
        .unwrap()
    };
    // Keep current for one photograph decides for the stack, also when the
    // other one comes in with an edit.
    w.laptop.move_to_stack_top(&b).unwrap();
    w.laptop.save_editor_state(&w.ids[1], &edit(2.5)).unwrap();
    let mut mixed = options(NewPhotos::Reference);
    mixed.overrides.insert(w.ids[0].clone(), Choice::Keep);
    import(&w.main, &w.laptop.directory, &mixed, &go(), |_| {}).unwrap();
    assert_eq!(exposure(&w.main, &w.ids[1]), json!(2.5));
    assert_eq!(
        w.main.stack_of(&a).unwrap().unwrap().members,
        [a.clone(), b.clone()]
    );

    // Unstacked here, then another import (a new photograph): the stack is
    // not made again when its top changes there.
    again();
    w.main.unstack(std::slice::from_ref(&a)).unwrap();
    let card = w.root.join("Card");
    fs::create_dir_all(&card).unwrap();
    fs::write(card.join("n.arw"), "laptop n").unwrap();
    w.laptop.add_asset(&card.join("n.arw")).unwrap();
    assert_eq!(again().report.added, 1);
    w.laptop.move_to_stack_top(&a).unwrap();
    assert!(stack_only(&w).is_empty());
    assert!(w.main.stack_of(&a).unwrap().is_none());
}

#[test]
fn keep_current_keeps_the_stack_of_a_photograph_changed_in_other_ways_too() {
    use rawtonic_catalog::stacks::Member;
    let (_tmp, w) = world_with(|main, ids| {
        main.group_stack(&[Member::photo(ids[0].clone()), Member::photo(ids[1].clone())])
            .unwrap();
    });
    let (a, b) = (
        Member::photo(w.ids[0].clone()),
        Member::photo(w.ids[1].clone()),
    );
    // There: the top changed and both photographs were edited.
    w.laptop.move_to_stack_top(&b).unwrap();
    w.laptop.save_editor_state(&w.ids[0], &edit(1.5)).unwrap();
    w.laptop.save_editor_state(&w.ids[1], &edit(2.5)).unwrap();
    let mut mixed = options(NewPhotos::Reference);
    mixed.overrides.insert(w.ids[0].clone(), Choice::Keep);
    mixed.overrides.insert(w.ids[1].clone(), Choice::Replace);
    import(&w.main, &w.laptop.directory, &mixed, &go(), |_| {}).unwrap();
    assert_eq!(exposure(&w.main, &w.ids[1]), json!(2.5));
    assert_ne!(exposure(&w.main, &w.ids[0]), json!(1.5));
    assert_eq!(w.main.stack_of(&a).unwrap().unwrap().members, [a, b]);
}

#[test]
fn a_new_stack_there_is_not_made_when_one_of_its_photographs_is_kept() {
    use rawtonic_catalog::stacks::Member;
    let (_tmp, w) = world();
    let (a, b) = (
        Member::photo(w.ids[0].clone()),
        Member::photo(w.ids[1].clone()),
    );
    w.laptop.group_stack(&[a.clone(), b.clone()]).unwrap();
    let mut mixed = options(NewPhotos::Reference);
    mixed.overrides.insert(w.ids[0].clone(), Choice::Keep);
    let receipt = import(&w.main, &w.laptop.directory, &mixed, &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.stacks, 0);
    assert!(w.main.stacks().unwrap().is_empty());
    assert_eq!(stack_only(&w).len(), 2, "still offered");
}

#[test]
fn a_stack_there_does_not_replace_one_the_photographer_made_here() {
    use rawtonic_catalog::stacks::Member;
    let (_tmp, w) = world();
    let m = |i: usize| Member::photo(w.ids[i].clone());
    // Here a, b and c are stacked (c is not on the laptop); there a and b,
    // the other way round. Nothing was imported before: the stack here is
    // the photographer's and stays.
    w.main.group_stack(&[m(0), m(1), m(2)]).unwrap();
    w.laptop.group_stack(&[m(1), m(0)]).unwrap();
    let before = w.main.stacks().unwrap();
    assert!(stack_only(&w).is_empty());
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(receipt.report.stacks, 0);
    assert_eq!(w.main.stacks().unwrap(), before);
}

/// A virtual copy's own flag and its album membership (without its
/// photograph) changed in the exported catalog come back as the copy's
/// (SMR6, schemas 35/36); a snapshot-only change keeps the pick made here.
#[test]
fn a_copys_own_flag_and_album_membership_come_back() {
    let (_tmp, w) = world_with(|main, ids| {
        main.save_copy_state(
            &ids[0],
            "c0ffee",
            &json!({"version": 1, "rating": 1, "tags": [], "adjustments": {"exposure": 0.5}}),
        )
        .unwrap();
    });
    // There: the copy is picked (its photograph stays unflagged) and put
    // alone into a new album.
    w.laptop
        .set_item_flags(&[(w.ids[0].clone(), Some("c0ffee".into()), 1)])
        .unwrap();
    let client = w.laptop.create_collection("Client", None).unwrap();
    w.laptop
        .add_items_to_collection(&client.id, &[(w.ids[0].clone(), Some("c0ffee".into()))])
        .unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
    assert_eq!(a.side, Some(Side::There), "{a:?}");
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(w.main.copy_flag(&w.ids[0], "c0ffee").unwrap(), 1);
    assert_eq!(w.main.metadata(&w.ids[0]).unwrap().flag, 0);
    let here = w
        .main
        .collections()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Client")
        .unwrap();
    let members: Vec<String> = w
        .main
        .collection_item_paths(&here.id)
        .unwrap()
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(members, ["a.arw?vc=c0ffee"]);
}

/// Only the side whose copy flag changed counts as changed: a pick of the
/// copy made here stays when the exported catalog changed only its
/// photograph's flag, or only a snapshot; a copy gone to the Trash there
/// brings no album membership back.
#[test]
fn a_copys_pick_here_stays_through_other_changes_there() {
    let (_tmp, w) = world_with(|main, ids| {
        main.save_copy_state(
            &ids[0],
            "c0ffee",
            &json!({"version": 1, "rating": 1, "tags": [], "adjustments": {"exposure": 0.5}}),
        )
        .unwrap();
    });
    // Here both are picked, there only the photograph.
    w.main
        .set_item_flags(&[
            (w.ids[0].clone(), None, 1),
            (w.ids[0].clone(), Some("c0ffee".into()), 1),
        ])
        .unwrap();
    w.laptop
        .set_item_flags(&[(w.ids[0].clone(), None, 1)])
        .unwrap();
    // There the copy also joins an album and then goes to the Trash.
    let client = w.laptop.create_collection("Client", None).unwrap();
    w.laptop
        .add_items_to_collection(&client.id, &[(w.ids[0].clone(), Some("c0ffee".into()))])
        .unwrap();
    assert!(w.laptop.remove_copy(&w.ids[0], "c0ffee").unwrap());
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(w.main.copy_flag(&w.ids[0], "c0ffee").unwrap(), 1);
    let client = w
        .main
        .collections()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Client");
    assert!(
        client
            .as_ref()
            .is_none_or(|c| w.main.collection_item_paths(&c.id).unwrap().is_empty()),
        "{client:?}"
    );
}

/// The pick of a copy changed only here is the change here, while the
/// incoming copy is still there and both photographs were picked alike.
#[test]
fn a_copys_pick_changed_only_here_is_kept() {
    let (_tmp, w) = world_with(|main, ids| {
        main.save_copy_state(
            &ids[0],
            "c0ffee",
            &json!({"version": 1, "rating": 1, "tags": [], "adjustments": {"exposure": 0.5}}),
        )
        .unwrap();
    });
    w.main
        .set_item_flags(&[
            (w.ids[0].clone(), None, 1),
            (w.ids[0].clone(), Some("c0ffee".into()), 1),
        ])
        .unwrap();
    w.laptop
        .set_item_flags(&[(w.ids[0].clone(), None, 1)])
        .unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
    assert_eq!(
        (a.side, a.changes.clone()),
        (Some(Side::Here), vec!["copyFlags"])
    );
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(w.main.copy_flag(&w.ids[0], "c0ffee").unwrap(), 1);
}

/// A catalog exported before copies had flags of their own: its record has
/// none, so a copy's flag changed on either side afterwards is the
/// photographer's choice (both sides changed), never taken silently.
#[test]
fn a_copys_flag_against_an_export_from_before_copy_flags_is_the_photographers_choice() {
    for here_clears in [true, false] {
        let (_tmp, w) = world_with(|main, ids| {
            main.set_item_flags(&[(ids[0].clone(), None, 1)]).unwrap();
            // Recorded after the pick: the copy takes the photograph's, as
            // the upgrade to schema 35 gave each copy.
            main.save_copy_state(
                &ids[0],
                "c0ffee",
                &json!({"version": 1, "rating": 1, "tags": [], "adjustments": {"exposure": 0.5}}),
            )
            .unwrap();
        });
        // The record as an earlier version wrote it: no copy flags.
        let record = w
            .laptop
            .directory
            .join(rawtonic_catalog::catalog_import::EXPORT_BASELINE);
        let mut baseline: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        for photo in baseline["photos"].as_object_mut().unwrap().values_mut() {
            photo.as_object_mut().unwrap().remove("copyFlags");
        }
        fs::write(&record, serde_json::to_vec(&baseline).unwrap()).unwrap();
        let cleared = if here_clears { &w.main } else { &w.laptop };
        cleared
            .set_item_flags(&[(w.ids[0].clone(), Some("c0ffee".into()), 0)])
            .unwrap();
        let source = open_source(&w.main, &w.laptop.directory).unwrap();
        let seen = review(&w.main, &source).unwrap();
        drop(source);
        let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
        assert_eq!(a.side, Some(Side::Both), "here clears: {here_clears}");
        import(
            &w.main,
            &w.laptop.directory,
            &options(NewPhotos::Reference),
            &go(),
            |_| {},
        )
        .unwrap();
        // Kept as it is here by default.
        assert_eq!(
            w.main.copy_flag(&w.ids[0], "c0ffee").unwrap(),
            if here_clears { 0 } else { 1 }
        );
    }
}

/// A snapshot of a copy made there while its pick changed here: both sides
/// changed, so by default the copy stays as it is here, pick included.
#[test]
fn a_copys_snapshot_there_and_pick_here_keep_the_pick_by_default() {
    let (_tmp, w) = world_with(|main, ids| {
        main.save_copy_state(
            &ids[0],
            "c0ffee",
            &json!({"version": 1, "rating": 1, "tags": [], "adjustments": {"exposure": 0.5}}),
        )
        .unwrap();
    });
    w.main
        .set_item_flags(&[(w.ids[0].clone(), Some("c0ffee".into()), -1)])
        .unwrap();
    let there = w
        .laptop
        .version_for(&w.ids[0], Some("c0ffee"))
        .unwrap()
        .unwrap();
    w.laptop
        .add_snapshot(&there, "There", json!({"exposure": 1.0}))
        .unwrap();
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(w.main.copy_flag(&w.ids[0], "c0ffee").unwrap(), -1);
}

#[test]
fn conflict_choices_keep_virtual_copy_and_changed_here_only() {
    let (_tmp, w) = world();
    // Both sides edited a; only here b.
    w.laptop.save_editor_state(&w.ids[0], &edit(2.0)).unwrap();
    w.main.save_editor_state(&w.ids[0], &edit(-1.0)).unwrap();
    w.main.save_editor_state(&w.ids[1], &edit(3.0)).unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let b = seen.photos.iter().find(|p| p.id == w.ids[1]).unwrap();
    assert_eq!(b.side, Some(Side::Here), "{b:?}");
    let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
    assert_eq!(a.side, Some(Side::Both));

    // One choice for the run: Keep current.
    let mut keep = options(NewPhotos::Reference);
    keep.changed = Some(Choice::Keep);
    let receipt = import(&w.main, &w.laptop.directory, &keep, &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.kept, 2);
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(-1.0));

    // Default: a (changed on both sides) and b (changed only here) are
    // kept; Replace is the photographer's choice for a.
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.replaced, receipt.report.kept), (0, 2));
    let mut replace_a = options(NewPhotos::Reference);
    replace_a
        .overrides
        .insert(w.ids[0].clone(), Choice::Replace);
    let receipt = import(&w.main, &w.laptop.directory, &replace_a, &go(), |_| {}).unwrap();
    assert_eq!((receipt.report.replaced, receipt.report.kept), (1, 1));
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(2.0));
    assert_eq!(exposure(&w.main, &w.ids[1]), json!(3.0));
    assert!(
        w.main
            .undo(&w.main.primary_version(&w.ids[0]).unwrap())
            .unwrap()
    );
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(-1.0));

    // Per photograph: a as a virtual copy, the edit here stays.
    let mut copy = options(NewPhotos::Reference);
    copy.overrides.insert(w.ids[0].clone(), Choice::VirtualCopy);
    copy.changed = Some(Choice::Keep);
    let receipt = import(&w.main, &w.laptop.directory, &copy, &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.virtual_copies, 1);
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(-1.0));
    let copies = w.main.copies(&w.ids[0]).unwrap();
    assert_eq!(copies.len(), 1);
    let state = w.main.copy_state(&w.ids[0], &copies[0]).unwrap().unwrap();
    assert_eq!(state["adjustments"]["exposure"], json!(2.0));
}

#[test]
fn a_failure_or_cancel_applies_nothing_and_takes_copies_back() {
    let (_tmp, w) = world();
    w.laptop.save_editor_state(&w.ids[0], &edit(9.0)).unwrap();
    let card = w.root.join("Card");
    fs::create_dir_all(&card).unwrap();
    fs::write(card.join("d.arw"), b"new").unwrap();
    let d = w.laptop.add_asset(&card.join("d.arw")).unwrap().id;
    let picks = w.laptop.create_collection("Picks", None).unwrap();
    w.laptop
        .add_to_collection(&picks.id, std::slice::from_ref(&d))
        .unwrap();
    let into = w.root.join("Imported");
    fs::create_dir_all(&into).unwrap();
    // The last step of the transaction fails (an album membership).
    let db = rusqlite::Connection::open(w.main.directory.join("catalog.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_import BEFORE INSERT ON collection_assets BEGIN SELECT RAISE(FAIL,'disk full'); END;",
    )
    .unwrap();
    let error = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Copy(into.clone())),
        &go(),
        |_| {},
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("disk full"), "{error:#}");
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(0.0));
    assert!(w.main.asset(&d).is_err());
    assert!(
        w.main
            .collections()
            .unwrap()
            .iter()
            .all(|c| c.name != "Picks")
    );
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0, "copies taken back");
    db.execute_batch("DROP TRIGGER fail_import").unwrap();
    drop(db);
    // Cancelled while copying originals.
    let cancel = go();
    assert!(
        import(
            &w.main,
            &w.laptop.directory,
            &options(NewPhotos::Copy(into.clone())),
            &cancel,
            |_| { cancel.store(true, Ordering::Release) }
        )
        .is_err()
    );
    assert!(w.main.asset(&d).is_err());
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
    // Then it goes through: the copy is verified and registered there.
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Copy(into.clone())),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(receipt.originals_copied, 1);
    let path = w.main.asset(&d).unwrap().path;
    assert_eq!(path, into.join("Card/d.arw"));
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(card.join("d.arw")).unwrap(), b"new");
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(9.0));
}

#[test]
fn photographs_are_matched_by_sha256_never_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonical().unwrap();
    let main = Library::create(&root.join("Main"), "Main", Mode::Catalog).unwrap();
    let here = root.join("Here");
    fs::create_dir_all(&here).unwrap();
    fs::write(here.join("x.arw"), b"same photograph").unwrap();
    fs::write(here.join("y.arw"), b"one photograph").unwrap();
    let x = main.add_asset(&here.join("x.arw")).unwrap().id;
    main.add_asset(&here.join("y.arw")).unwrap();
    // Another catalog made independently: the same file under another
    // name, and another file under the name y.arw.
    let other = Library::create(&root.join("Other"), "Other", Mode::Catalog).unwrap();
    let there = root.join("There");
    fs::create_dir_all(&there).unwrap();
    fs::write(there.join("renamed.arw"), b"same photograph").unwrap();
    fs::write(there.join("y.arw"), b"another photograph").unwrap();
    let renamed = other.add_asset(&there.join("renamed.arw")).unwrap().id;
    other.save_editor_state(&renamed, &edit(0.4)).unwrap();
    let y_there = other.add_asset(&there.join("y.arw")).unwrap().id;
    let source = open_source(&main, &other.directory).unwrap();
    let seen = review(&main, &source).unwrap();
    drop(source);
    let same = seen.photos.iter().find(|p| p.id == renamed).unwrap();
    assert_eq!(same.target.as_deref(), Some(x.as_str()));
    assert_eq!(same.matched_by, Some("sha256"));
    assert_eq!(same.status, Status::Changed);
    let y = seen.photos.iter().find(|p| p.id == y_there).unwrap();
    assert_eq!(y.status, Status::New, "same name, other content");
    // Made independently: nothing records a common state, so the change
    // counts as on both sides and Keep current is the default.
    assert_eq!(same.side, Some(Side::Both));
    let mut replace = options(NewPhotos::Reference);
    replace.changed = Some(Choice::Replace);
    import(&main, &other.directory, &replace, &go(), |_| {}).unwrap();
    assert_eq!(exposure(&main, &x), json!(0.4));
    assert_eq!(main.assets(None).unwrap().len(), 3);

    // A second copy of the same file there is a photograph of its own: x is
    // matched once, the other copy comes in as new, and importing again
    // finds nothing to do (no flipping between the two copies' states).
    fs::write(there.join("again.arw"), b"same photograph").unwrap();
    let again = other.add_asset(&there.join("again.arw")).unwrap().id;
    other.save_editor_state(&again, &edit(-0.4)).unwrap();
    let receipt = import(
        &main,
        &other.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.added, receipt.report.replaced), (1, 0));
    assert_eq!(exposure(&main, &x), json!(0.4));
    assert_eq!(exposure(&main, &again), json!(-0.4));
    let receipt = import(
        &main,
        &other.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        (
            receipt.report.added,
            receipt.report.replaced,
            receipt.unchanged
        ),
        (0, 0, 3)
    );
}

#[test]
fn an_older_catalog_is_read_through_a_migrated_snapshot_and_left_as_it_is() {
    let (_tmp, w) = world();
    w.laptop.save_editor_state(&w.ids[0], &edit(4.0)).unwrap();
    let mut meta: Metadata = w.laptop.metadata(&w.ids[1]).unwrap();
    meta.title = "Older schema".into();
    w.laptop.set_metadata(&w.ids[1], &meta).unwrap();
    let dir = w.laptop.directory.clone();
    w.laptop.checkpoint().unwrap();
    drop(w.laptop);
    // Schema 20: before eye checks.
    let db = rusqlite::Connection::open(dir.join("catalog.sqlite")).unwrap();
    db.execute_batch("DROP TABLE face_eyes; DROP TABLE eye_reads; PRAGMA user_version=20; PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(db);
    let before = sha(&dir.join("catalog.sqlite"));
    let receipt = import(&w.main, &dir, &options(NewPhotos::Reference), &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.replaced, 2);
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(4.0));
    assert_eq!(w.main.metadata(&w.ids[1]).unwrap().title, "Older schema");
    assert_eq!(
        sha(&dir.join("catalog.sqlite")),
        before,
        "the other catalog is not migrated"
    );
    let version: u32 = rusqlite::Connection::open(dir.join("catalog.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 20);
}

#[test]
fn sessions_are_not_import_targets_and_a_catalog_not_its_own_source() {
    let (_tmp, w) = world();
    let session = Library::create(&w.root.join("Session"), "S", Mode::Session).unwrap();
    assert!(open_source(&session, &w.laptop.directory).is_err());
    assert!(open_source(&w.main, &w.main.directory).is_err());
}

#[test]
fn new_photographs_inside_the_other_catalog_are_copied_not_referenced() {
    let (_tmp, w) = world();
    // Taken on the trip into the laptop catalog's own folder.
    let own = w.laptop.directory.join("Photos/Trip/e.arw");
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, b"taken on the trip").unwrap();
    let e = w.laptop.add_asset(&own).unwrap().id;
    w.laptop.save_editor_state(&e, &edit(0.3)).unwrap();
    // And one a session owns, added to the laptop catalog where it is: its
    // latest edit is in that session, so it is left out.
    let session = Library::create(&w.root.join("Session"), "S", Mode::Session).unwrap();
    let theirs = session.directory.join("Capture/f.arw");
    fs::write(&theirs, b"a session's photo").unwrap();
    w.laptop.add_asset(&theirs).unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    assert_eq!((seen.new, seen.left_out), (1, 1));
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        (
            receipt.report.added,
            receipt.originals_copied,
            receipt.left_out
        ),
        (1, 1, 1)
    );
    assert!(w.main.asset_at(&theirs).unwrap().is_none());
    let path = w.main.asset(&e).unwrap().path;
    assert_eq!(path, w.main.directory.join("Photos/Trip/e.arw"));
    assert_eq!(fs::read(&path).unwrap(), b"taken on the trip");
    assert_eq!(fs::read(&own).unwrap(), b"taken on the trip");
    assert_eq!(exposure(&w.main, &e), json!(0.3));
}

#[test]
fn replace_keeps_the_replaced_edit_as_a_snapshot_and_brings_snapshots_and_copies() {
    let (_tmp, w) = world();
    let a = &w.ids[0];
    // Here: a snapshot of the exported edit; there: it is renamed and a new
    // edit made; a virtual copy with a snapshot of its own is added.
    let version = w.main.primary_version(a).unwrap();
    let taken = w
        .main
        .add_snapshot(
            &version,
            "Warm",
            json!({"exposure": 0.0, "temperature": 10}),
        )
        .unwrap();
    let laptop_version = w.laptop.primary_version(a).unwrap();
    // The laptop catalog was exported before the snapshot: give it the same.
    let db = rusqlite::Connection::open(w.laptop.directory.join("catalog.sqlite")).unwrap();
    db.execute(
        "INSERT INTO snapshots(id,version_id,name,created_at,adjustments) VALUES(?,?,?,?,?)",
        rusqlite::params![
            taken.id,
            laptop_version,
            "Warm",
            taken.created_at,
            r#"{"exposure":0.0,"temperature":10}"#
        ],
    )
    .unwrap();
    drop(db);
    w.laptop
        .rename_snapshot(&laptop_version, &taken.id, "Warm (client)")
        .unwrap();
    w.laptop.save_editor_state(a, &edit(1.0)).unwrap();
    // A snapshot using a LUT outside the catalog: copied into this
    // catalog's resources, and the same snapshot after (content compared).
    let lut = w.root.join("look.cube");
    fs::write(&lut, b"LUT").unwrap();
    w.laptop
        .add_snapshot(
            &laptop_version,
            "With LUT",
            json!({"exposure": 0.2, "lutPath": lut}),
        )
        .unwrap();
    let mut copy = json!({"version": 1, "adjustments": {"exposure": 0.6}});
    rawtonic_catalog::snapshots::set_in_state(
        &mut copy,
        &[rawtonic_catalog::Snapshot::new("Copy look", json!({"exposure": 0.6})).unwrap()],
    )
    .unwrap();
    w.laptop.save_copy_state(a, "c0ffee", &copy).unwrap();

    let mut opts = options(NewPhotos::Reference);
    opts.before_snapshot = "Before import from Laptop".into();
    let receipt = import(&w.main, &w.laptop.directory, &opts, &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.replaced, 1);
    assert!(receipt.report.touched.contains(a));
    assert_eq!(exposure(&w.main, a), json!(1.0));
    let names: Vec<String> = w
        .main
        .snapshots(&version)
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(
        names,
        ["Warm (client)", "Before import from Laptop", "With LUT"]
    );
    let before = w.main.snapshots(&version).unwrap().remove(1);
    assert_eq!(before.adjustments["exposure"], json!(0.0));
    assert_eq!(
        w.main.copy_state(a, "c0ffee").unwrap(),
        w.laptop.copy_state(a, "c0ffee").unwrap(),
        "the copy with its snapshot"
    );
    // Nothing left to do.
    let again = import(&w.main, &w.laptop.directory, &opts, &go(), |_| {}).unwrap();
    assert_eq!((again.report.replaced, again.unchanged), (0, 2));
}

#[test]
fn replacing_with_an_unedited_photo_applies_it_and_keeps_the_edit() {
    let (_tmp, w) = world();
    // Exported unedited, edited here afterwards; the untouched exported
    // catalog imported with Replace.
    let file = w.root.join("Shoot/e.arw");
    fs::write(&file, b"never edited").unwrap();
    let e = w.main.add_asset(&file).unwrap().id;
    let plain = w.root.join("Plain");
    export_catalog(
        &w.main.directory,
        std::slice::from_ref(&e),
        &plain,
        &catalog_export::Options {
            name: "Plain".into(),
            include_originals: false,
            leave_out_owned_elsewhere: false,
        },
        &go(),
        |_| {},
        |_, _, _| Ok(0),
    )
    .unwrap();
    w.main.save_editor_state(&e, &edit(2.5)).unwrap();
    let mut replace = options(NewPhotos::Reference);
    replace.changed = Some(Choice::Replace);
    let receipt = import(&w.main, &plain, &replace, &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.replaced, 1);
    let state = w.main.editor_state(&e).unwrap().unwrap();
    assert!(state["adjustments"].is_null(), "{state}");
    let version = w.main.primary_version(&e).unwrap();
    let kept = w.main.snapshots(&version).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].adjustments["exposure"], json!(2.5));
    let again = import(&w.main, &plain, &replace, &go(), |_| {}).unwrap();
    assert_eq!((again.report.replaced, again.unchanged), (0, 1));
}

#[test]
fn copies_never_go_into_another_library() {
    let (_tmp, w) = world();
    let card = w.root.join("Card");
    fs::create_dir_all(&card).unwrap();
    fs::write(card.join("d.arw"), b"new").unwrap();
    w.laptop.add_asset(&card.join("d.arw")).unwrap();
    let session = Library::create(&w.root.join("Session"), "S", Mode::Session).unwrap();
    let error = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Copy(session.directory.join("Capture"))),
        &go(),
        |_| {},
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("choose a folder outside other projects"),
        "{error}"
    );
    assert_eq!(
        fs::read_dir(session.directory.join("Capture"))
            .unwrap()
            .count(),
        0
    );
}

/// UXR3 (notes reference/ux-local-tools-2026-10-31, D2): a rating changed
/// here after Export as Catalog was offered as "changed", Replace by
/// default, which would have put the older rating back. Each photograph is
/// compared with its state at the export: changed there → Replace, changed
/// here → Keep current, changed on both sides → Keep current (the
/// photographer chooses); the replaced metadata can be put back.
#[test]
fn the_side_that_changed_since_the_export_decides_the_default() {
    let (_tmp, w) = world();
    // Here: a's rating. There: b's rating. Both: c is not exported; a's
    // keyword there as well as a's rating here make a "both" for photo 0
    // in the second round below.
    let mut here = w.main.metadata(&w.ids[0]).unwrap();
    here.rating = 4;
    w.main.set_metadata(&w.ids[0], &here).unwrap();
    let mut there = w.laptop.metadata(&w.ids[1]).unwrap();
    there.rating = 2;
    w.laptop.set_metadata(&w.ids[1], &there).unwrap();

    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
    assert_eq!(
        (a.changes.clone(), a.side),
        (vec!["metadata"], Some(Side::Here))
    );
    let b = seen.photos.iter().find(|p| p.id == w.ids[1]).unwrap();
    assert_eq!(
        (b.changes.clone(), b.side),
        (vec!["metadata"], Some(Side::There))
    );

    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.replaced, receipt.report.kept), (1, 1));
    assert_eq!(
        w.main.metadata(&w.ids[0]).unwrap().rating,
        4,
        "the newer rating here stays"
    );
    assert_eq!(
        w.main.metadata(&w.ids[1]).unwrap().rating,
        2,
        "the newer rating there comes"
    );
    // What Replace replaced can be put back (Undo), and done again (Redo).
    assert_eq!(receipt.report.undo.len(), 1);
    w.main.travel_import(&receipt.report.undo, true).unwrap();
    assert_eq!(w.main.metadata(&w.ids[1]).unwrap().rating, 0);
    w.main.travel_import(&receipt.report.undo, false).unwrap();
    assert_eq!(w.main.metadata(&w.ids[1]).unwrap().rating, 2);

    // After the import, its state is the new common ground: a later change
    // there alone is "there" again, not "both".
    let mut there = w.laptop.metadata(&w.ids[1]).unwrap();
    there.rating = 3;
    w.laptop.set_metadata(&w.ids[1], &there).unwrap();
    // And a changed on both sides now.
    let mut there_a = w.laptop.metadata(&w.ids[0]).unwrap();
    there_a.keywords.push("Bride".into());
    w.laptop.set_metadata(&w.ids[0], &there_a).unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let b = seen.photos.iter().find(|p| p.id == w.ids[1]).unwrap();
    assert_eq!(b.side, Some(Side::There));
    let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
    assert_eq!(a.side, Some(Side::Both));
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.replaced, receipt.report.kept), (1, 1));
    assert_eq!(w.main.metadata(&w.ids[0]).unwrap().rating, 4);
}

/// A catalog exported before the export recorded its state (or from
/// another catalog) has nothing to compare with: every changed photograph
/// counts as changed on both sides, and Keep current is the default.
#[test]
fn without_a_record_of_the_export_every_change_is_on_both_sides() {
    let (_tmp, w) = world();
    fs::remove_file(
        w.laptop
            .directory
            .join(rawtonic_catalog::catalog_import::EXPORT_BASELINE),
    )
    .unwrap();
    let mut there = w.laptop.metadata(&w.ids[1]).unwrap();
    there.rating = 2;
    w.laptop.set_metadata(&w.ids[1], &there).unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let b = seen.photos.iter().find(|p| p.id == w.ids[1]).unwrap();
    assert_eq!(b.side, Some(Side::Both));
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.replaced, receipt.report.kept), (0, 1));
}

/// Review round 1: a snapshot the two catalogs had in common, renamed
/// differently on each side, is a change on both sides (Replace would
/// overwrite the name here).
#[test]
fn a_common_snapshot_changed_on_both_sides_is_a_conflict() {
    let (_tmp, w) = world();
    let a = &w.ids[0];
    let there = w.laptop.primary_version(a).unwrap();
    let snap = w
        .laptop
        .add_snapshot(&there, "Warm", json!({"exposure": 0.0}))
        .unwrap();
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    let here = w.main.primary_version(a).unwrap();
    assert!(
        w.main
            .snapshots(&here)
            .unwrap()
            .iter()
            .any(|s| s.name == "Warm")
    );
    w.main
        .rename_snapshot(&here, &snap.id, "Warm (mine)")
        .unwrap();
    w.laptop
        .rename_snapshot(&there, &snap.id, "Warm (client)")
        .unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let photo = seen.photos.iter().find(|p| p.id == *a).unwrap();
    assert_eq!(
        (photo.changes.clone(), photo.side),
        (vec!["snapshots"], Some(Side::Both))
    );
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert!(
        w.main
            .snapshots(&here)
            .unwrap()
            .iter()
            .any(|s| s.name == "Warm (mine)")
    );
}

/// Review round 1: another catalog's id is never used as a path.
#[test]
fn an_id_that_is_a_path_is_never_written_to() {
    let (_tmp, w) = world();
    let manifest = w.laptop.directory.join("catalog.json");
    let mut json: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    json["id"] = json!("../catalog");
    fs::write(&manifest, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
    let ours = fs::read(w.main.directory.join("catalog.json")).unwrap();
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        fs::read(w.main.directory.join("catalog.json")).unwrap(),
        ours
    );
    Library::open(&w.main.directory).unwrap();
}

/// Review round 1: Undo and Redo write the XMP again (pending) and keep
/// the checksum of the sidecar as it is now, so no outside change is told.
#[test]
fn travel_marks_the_xmp_pending_and_keeps_its_checksum() {
    let (_tmp, w) = world();
    let mut there = w.laptop.metadata(&w.ids[1]).unwrap();
    there.rating = 2;
    w.laptop.set_metadata(&w.ids[1], &there).unwrap();
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    let db = rusqlite::Connection::open(w.main.directory.join("catalog.sqlite")).unwrap();
    let row = || -> (Option<String>, String) {
        db.query_row(
            "SELECT xmp_hash,xmp_status FROM metadata WHERE asset_id=?",
            [&w.ids[1]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    db.execute(
        "UPDATE metadata SET xmp_hash='now',xmp_status='synced' WHERE asset_id=?",
        [&w.ids[1]],
    )
    .unwrap();
    w.main.travel_import(&receipt.report.undo, true).unwrap();
    assert_eq!(row(), (Some("now".into()), "pending".into()));
    db.execute(
        "UPDATE metadata SET xmp_status='synced' WHERE asset_id=?",
        [&w.ids[1]],
    )
    .unwrap();
    w.main.travel_import(&receipt.report.undo, false).unwrap();
    assert_eq!(row(), (Some("now".into()), "pending".into()));
}

/// Review round 2: after an import that replaced an edit (keeping it as a
/// snapshot here), the common state still advances, so a snapshot that
/// came in and is then renamed on both sides is a conflict, not "there".
#[test]
fn the_common_state_advances_past_a_replaced_edit() {
    let (_tmp, w) = world();
    let a = &w.ids[0];
    // Review round 3: an album and a virtual copy only here (an import
    // keeps them) do not stop the common state from advancing.
    let local = w.main.create_collection("Only here", None).unwrap();
    w.main
        .add_to_collection(&local.id, std::slice::from_ref(a))
        .unwrap();
    w.main.save_copy_state(a, "c0ffee", &edit(0.9)).unwrap();
    let there = w.laptop.primary_version(a).unwrap();
    w.laptop.save_editor_state(a, &edit(1.2)).unwrap();
    let snap = w
        .laptop
        .add_snapshot(&there, "S", json!({"exposure": 0.3}))
        .unwrap();
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(receipt.report.replaced, 1);
    let here = w.main.primary_version(a).unwrap();
    assert!(
        w.main
            .snapshots(&here)
            .unwrap()
            .iter()
            .any(|s| s.name == "Before import")
    );
    w.main.rename_snapshot(&here, &snap.id, "S (mine)").unwrap();
    w.laptop
        .rename_snapshot(&there, &snap.id, "S (client)")
        .unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let photo = seen.photos.iter().find(|p| p.id == *a).unwrap();
    assert_eq!(photo.side, Some(Side::Both), "{photo:?}");
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert!(
        w.main
            .snapshots(&here)
            .unwrap()
            .iter()
            .any(|s| s.name == "S (mine)")
    );
}

/// UXP use test 2026-11-02 (G51): the round trip A → B (with originals) →
/// C (B's work sent back edits only) → imported into A. C holds no
/// original, and each photograph changed on one side only is told as such,
/// for each kind of change (edit, rating, other metadata); one changed on
/// both sides stays a conflict.
#[test]
fn an_edits_only_return_from_an_exported_catalog_tells_each_side() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonical().unwrap();
    let main = Library::create(&root.join("Main"), "Main", Mode::Catalog).unwrap();
    let shoot = root.join("Shoot");
    fs::create_dir_all(&shoot).unwrap();
    let mut ids = Vec::new();
    let mut files = Vec::new();
    for n in 0..6 {
        let file = shoot.join(format!("c{n}.arw"));
        fs::write(&file, format!("original {n} {}", "x".repeat(4096))).unwrap();
        let id = main.add_asset(&file).unwrap().id;
        main.save_editor_state(&id, &edit(0.1 * n as f64)).unwrap();
        ids.push(id);
        files.push(file);
    }
    let export = |from: &Path, ids: &[String], to: &str, originals: bool| {
        export_catalog(
            from,
            ids,
            &root.join(to),
            &catalog_export::Options {
                name: to.into(),
                include_originals: originals,
                leave_out_owned_elsewhere: false,
            },
            &go(),
            |_| {},
            |_, _, _| Ok(0),
        )
        .unwrap()
    };
    let handed = export(&main.directory, &ids, "Laptop", true);
    assert_eq!(handed.originals_copied, 6);
    let laptop = Library::open(&root.join("Laptop")).unwrap();
    // On the laptop: 0 edit, 1 rating, 2 keyword; 3 rating there and here;
    // 4 changed here only (rating); 5 untouched.
    laptop.save_editor_state(&ids[0], &edit(2.0)).unwrap();
    let set = |lib: &Library, id: &str, change: &dyn Fn(&mut Metadata)| {
        let mut meta = lib.metadata(id).unwrap();
        change(&mut meta);
        lib.set_metadata(id, &meta).unwrap();
    };
    set(&laptop, &ids[1], &|m| m.rating = 5);
    set(&laptop, &ids[2], &|m| m.keywords.push("Bride".into()));
    set(&laptop, &ids[3], &|m| m.rating = 5);
    set(&main, &ids[3], &|m| m.rating = 3);
    set(&main, &ids[4], &|m| m.rating = 2);
    // Sent back edits only: no original travels, though all are inside
    // the laptop's catalog.
    let back = export(&laptop.directory, &ids, "Back", false);
    assert_eq!((back.originals_copied, back.edits_only), (0, 6));
    let package = Library::open(&root.join("Back")).unwrap();
    for id in &ids {
        let asset = package.asset(id).unwrap();
        assert!(asset.path.starts_with(&package.directory));
        assert!(!asset.path.exists(), "no original in an edits-only return");
    }
    assert_eq!(package.offline_assets().unwrap().len(), 6);
    assert_eq!(exposure(&package, &ids[0]), json!(2.0));
    drop(package);
    let mut bytes = 0;
    let mut stack = vec![root.join("Back")];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                stack.push(entry.path());
            } else {
                assert!(
                    !entry.path().extension().is_some_and(|e| e == "arw"),
                    "{}",
                    entry.path().display()
                );
                bytes += entry.metadata().unwrap().len();
            }
        }
    }
    assert!(bytes < 1_000_000, "{bytes}");

    let source = open_source(&main, &root.join("Back")).unwrap();
    let seen = review(&main, &source).unwrap();
    drop(source);
    let side = |n: usize| {
        let p = seen.photos.iter().find(|p| p.id == ids[n]).unwrap();
        (p.changes.clone(), p.side)
    };
    assert_eq!(side(0), (vec!["edit"], Some(Side::There)));
    assert_eq!(side(1), (vec!["metadata"], Some(Side::There)));
    assert_eq!(side(2), (vec!["metadata"], Some(Side::There)));
    assert_eq!(side(3), (vec!["metadata"], Some(Side::Both)));
    assert_eq!(side(4), (vec!["metadata"], Some(Side::Here)));
    assert_eq!((seen.new, seen.changed, seen.unchanged), (0, 5, 1));

    let receipt = import(
        &main,
        &root.join("Back"),
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!((receipt.report.replaced, receipt.report.kept), (3, 2));
    assert_eq!(exposure(&main, &ids[0]), json!(2.0));
    assert_eq!(main.metadata(&ids[1]).unwrap().rating, 5);
    assert_eq!(main.metadata(&ids[3]).unwrap().rating, 3, "kept here");
    assert_eq!(main.metadata(&ids[4]).unwrap().rating, 2, "kept here");
    // Every original as it was, where it was.
    for (n, file) in files.iter().enumerate() {
        assert!(
            fs::read_to_string(file)
                .unwrap()
                .starts_with(&format!("original {n}"))
        );
        assert_eq!(main.asset(&ids[n]).unwrap().path, *file);
    }

    // The next return from the laptop: what came back is common ground
    // with the laptop too, so a change there alone is "there" again.
    set(&laptop, &ids[1], &|m| m.rating = 1);
    let again = export(&laptop.directory, &ids[1..2], "Again", false);
    assert_eq!(again.edits_only, 1);
    let source = open_source(&main, &root.join("Again")).unwrap();
    let seen = review(&main, &source).unwrap();
    assert_eq!(seen.photos[0].side, Some(Side::There));
}

/// Keep current keeps the photograph as it is here, and what the other
/// side did is not lost: its edit as a snapshot, its metadata in the
/// import's report (kept in the catalog). Replace over a change here keeps
/// the replaced metadata in the report the same way.
#[test]
fn the_losing_sides_work_is_kept() {
    let (_tmp, w) = world();
    // The laptop's edit uses a LUT: the kept snapshot names it as this
    // catalog's copy, and a second import still finds it the same edit.
    let lut = w.root.join("Shoot/look.cube");
    fs::write(&lut, b"LUT").unwrap();
    for id in &w.ids[..2] {
        w.laptop
            .save_editor_state(
                id,
                &json!({"version": 1, "adjustments": {"exposure": 1.5, "lutPath": lut}}),
            )
            .unwrap();
        let mut there = w.laptop.metadata(id).unwrap();
        there.rating = 5;
        w.laptop.set_metadata(id, &there).unwrap();
        w.main.save_editor_state(id, &edit(0.9)).unwrap();
        let mut here = w.main.metadata(id).unwrap();
        here.rating = 3;
        w.main.set_metadata(id, &here).unwrap();
    }
    let mut opts = options(NewPhotos::Reference);
    opts.overrides.insert(w.ids[1].clone(), Choice::Replace);
    let receipt = import(&w.main, &w.laptop.directory, &opts, &go(), |_| {}).unwrap();
    assert_eq!((receipt.report.replaced, receipt.report.kept), (1, 1));
    // Kept: the photograph as it was here, the laptop's edit one click away.
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(0.9));
    assert_eq!(w.main.metadata(&w.ids[0]).unwrap().rating, 3);
    let version = w.main.primary_version(&w.ids[0]).unwrap();
    let snapshots = w.main.snapshots(&version).unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].name, "Not imported");
    assert_eq!(snapshots[0].adjustments["exposure"], json!(1.5));
    assert_eq!(receipt.report.snapshots_kept, 1);
    // Both metadata set aside, each saying which the photograph kept.
    let aside: Vec<(&str, u8, u8)> = receipt
        .report
        .set_aside
        .iter()
        .map(|s| (s.kept, s.here.rating, s.there.rating))
        .collect();
    assert_eq!(aside, [("here", 3, 5), ("there", 3, 5)]);
    let file = receipt.report_file.unwrap();
    assert!(file.starts_with(w.main.directory.join("import-reports")));
    let kept: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept["from"], "Laptop");
    assert_eq!(kept["setAside"][0]["there"]["rating"], 5);
    // The report's name and time keep their spelling (pinned, DEPC1):
    // `YYYY-MM-DD HHMMSS.mmm <id>.json` and RFC 3339 UTC to the millisecond,
    // the same instant.
    let shape = |text: &str, pattern: &str| {
        text.len() == pattern.len()
            && text.bytes().zip(pattern.bytes()).all(|(t, p)| match p {
                b'd' => t.is_ascii_digit(),
                _ => t == p,
            })
    };
    let name = file.file_name().unwrap().to_str().unwrap();
    let stamp = &name[.."dddd-dd-dd dddddd.ddd".len()];
    assert!(shape(stamp, "dddd-dd-dd dddddd.ddd"), "{name}");
    let at = kept["importedAt"].as_str().unwrap();
    assert!(shape(at, "dddd-dd-ddTdd:dd:dd.dddZ"), "{at}");
    let same = format!(
        "{} {}{}{}{}",
        &at[..10],
        &at[11..13],
        &at[14..16],
        &at[17..19],
        &at[19..23]
    );
    assert_eq!(same, stamp, "{name} {at}");
    // Importing again adds no second snapshot of the same edit.
    let again = import(&w.main, &w.laptop.directory, &opts, &go(), |_| {}).unwrap();
    assert_eq!(again.report.snapshots_kept, 0);
    assert_eq!(w.main.snapshots(&version).unwrap().len(), 1);
}

/// A new photograph sent without its original (an edits-only return of a
/// photograph the target never had) cannot come in; the import goes on
/// with the rest and says how many were left out.
#[test]
fn a_new_photograph_without_its_original_is_left_out_not_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonical().unwrap();
    let main = Library::create(&root.join("Main"), "Main", Mode::Catalog).unwrap();
    let shoot = root.join("Shoot");
    fs::create_dir_all(&shoot).unwrap();
    let file = shoot.join("a.arw");
    fs::write(&file, b"a").unwrap();
    let a = main.add_asset(&file).unwrap().id;
    let export = |from: &Path, ids: &[String], to: &str, originals: bool| {
        export_catalog(
            from,
            ids,
            &root.join(to),
            &catalog_export::Options {
                name: to.into(),
                include_originals: originals,
                leave_out_owned_elsewhere: false,
            },
            &go(),
            |_| {},
            |_, _, _| Ok(0),
        )
        .unwrap()
    };
    export(&main.directory, std::slice::from_ref(&a), "Laptop", true);
    let laptop = Library::open(&root.join("Laptop")).unwrap();
    let card = laptop.directory.join("Photos/Card");
    fs::create_dir_all(&card).unwrap();
    fs::write(card.join("new.arw"), b"shot on the trip").unwrap();
    let new = laptop.add_asset(&card.join("new.arw")).unwrap().id;
    laptop.save_editor_state(&a, &edit(1.0)).unwrap();
    export(&laptop.directory, &[a.clone(), new.clone()], "Back", false);
    for mode in [NewPhotos::Reference, NewPhotos::Copy(root.join("Shoot"))] {
        let receipt = import(&main, &root.join("Back"), &options(mode), &go(), |_| {}).unwrap();
        assert_eq!(receipt.without_original, 1);
        assert_eq!(receipt.report.added, 0);
        assert!(main.asset(&new).is_err());
    }
    assert_eq!(exposure(&main, &a), json!(1.0));
}

/// Review round 1: a photograph registered on each side independently (Add
/// Folder: other asset ids, no content hash recorded yet) and sent back
/// edits only is still matched by its content: the export reads the hash
/// while the original is at hand.
#[test]
fn an_edits_only_photograph_is_matched_by_content_without_a_recorded_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonical().unwrap();
    let project = Library::create(&root.join("Project"), "Project", Mode::Catalog).unwrap();
    let own = project.directory.join("Photos/a.arw");
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, b"the same raw").unwrap();
    let in_project = project.add_asset(&own).unwrap().id;
    project.save_editor_state(&in_project, &edit(1.2)).unwrap();
    let master = Library::create(&root.join("Master"), "Master", Mode::Catalog).unwrap();
    let copy = root.join("Archive/a.arw");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::write(&copy, b"the same raw").unwrap();
    let in_master = master.add_asset(&copy).unwrap().id;
    assert_ne!(in_project, in_master);
    assert_eq!(project.checksum(&in_project).unwrap(), None);
    let receipt = export_catalog(
        &project.directory,
        std::slice::from_ref(&in_project),
        &root.join("Back"),
        &catalog_export::Options {
            name: "Back".into(),
            include_originals: false,
            leave_out_owned_elsewhere: false,
        },
        &go(),
        |_| {},
        |_, _, _| Ok(0),
    )
    .unwrap();
    assert_eq!(receipt.edits_only, 1);
    let source = open_source(&master, &root.join("Back")).unwrap();
    let seen = review(&master, &source).unwrap();
    drop(source);
    assert_eq!((seen.new, seen.changed), (0, 1));
    assert_eq!(seen.photos[0].matched_by, Some("sha256"));
    assert_eq!(seen.photos[0].target.as_deref(), Some(in_master.as_str()));
    // The project's original and record are as they were.
    assert_eq!(fs::read(&own).unwrap(), b"the same raw");
    assert_eq!(project.checksum(&in_project).unwrap(), None);
}

/// Review round 2: the laptop's edit names a LUT and a camera profile the
/// photograph was developed with, but neither travelled with the exported
/// catalog and neither is here — they are gone. Their references differ
/// only in the library they are relative to (the laptop's folder there, the
/// Main catalog's here); with no file to compare by content, a second Keep
/// current import read them as another edit and kept a second snapshot.
#[test]
fn a_kept_edit_naming_a_missing_lut_is_not_kept_twice() {
    let (_tmp, w) = world();
    for id in &w.ids[..2] {
        w.laptop
            .save_editor_state(
                id,
                &json!({"version": 1, "adjustments": {
                    "exposure": 1.5,
                    "lutPath": "rawtonic-resource:resources/gone/look.cube",
                    "cameraProfile": "rawtonic-resource:resources/gone/camera.dcp",
                }}),
            )
            .unwrap();
        w.main.save_editor_state(id, &edit(0.9)).unwrap();
    }
    let opts = options(NewPhotos::Reference);
    let receipt = import(&w.main, &w.laptop.directory, &opts, &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.kept, 2);
    // Neither catalog has the files the edit names.
    for lib in [&w.laptop, &w.main] {
        assert!(!lib.directory.join("resources/gone").exists());
    }
    assert_eq!(receipt.report.snapshots_kept, 2);
    let version = w.main.primary_version(&w.ids[0]).unwrap();
    let snapshots = w.main.snapshots(&version).unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].name, "Not imported");
    assert_eq!(snapshots[0].adjustments["exposure"], json!(1.5));
    // The photograph here keeps its own edit.
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(0.9));
    // Importing again adds no second snapshot of the same edit.
    let again = import(&w.main, &w.laptop.directory, &opts, &go(), |_| {}).unwrap();
    assert_eq!(again.report.snapshots_kept, 0);
    assert_eq!(w.main.snapshots(&version).unwrap().len(), 1);
    let other = w.main.primary_version(&w.ids[1]).unwrap();
    assert_eq!(w.main.snapshots(&other).unwrap().len(), 1);
}

/// A file this catalog holds is never registered a second time, also when
/// the other catalog has a second row for it under another spelling of its
/// folder (RATE: one file, three rows after imports on Windows).
#[cfg(unix)]
#[test]
fn a_file_the_catalog_holds_is_never_added_again() {
    let (_tmp, w) = world();
    // The laptop has a's file a second time, under a link to its folder.
    let link = w.root.join("Link");
    std::os::unix::fs::symlink(w.root.join("Shoot"), &link).unwrap();
    let card = w.root.join("Card");
    fs::create_dir_all(&card).unwrap();
    // Registered there from another file of the same name, its folder
    // record then spelled as the link (a folder relinked there).
    fs::write(card.join("a.arw"), b"another file").unwrap();
    let second = w.laptop.add_asset(&card.join("a.arw")).unwrap().id;
    w.laptop.save_editor_state(&second, &edit(2.0)).unwrap();
    rusqlite::Connection::open(w.laptop.directory.join("catalog.sqlite"))
        .unwrap()
        .execute(
            "UPDATE roots SET path=? WHERE id=(SELECT root_id FROM assets WHERE id=?)",
            rusqlite::params![link.to_string_lossy().as_ref(), second],
        )
        .unwrap();
    let before: i64 = rusqlite::Connection::open(w.main.directory.join("catalog.sqlite"))
        .unwrap()
        .query_row("SELECT count(*) FROM assets", [], |r| r.get(0))
        .unwrap();

    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    assert_eq!(seen.new, 0, "nothing new: the catalog holds that file");
    assert!(seen.photos.iter().all(|p| p.id != second));
    assert_eq!(
        seen.unchanged, 3,
        "a and b, and a's file again: the same photograph"
    );
    let receipt = import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(receipt.report.added, 0);
    let after: i64 = rusqlite::Connection::open(w.main.directory.join("catalog.sqlite"))
        .unwrap()
        .query_row("SELECT count(*) FROM assets", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before, "one file, one photograph");
    assert_eq!(w.main.asset_at(&w.files[0]).unwrap().unwrap().id, w.ids[0]);
    assert_eq!(exposure(&w.main, &w.ids[0]), json!(0.0), "a's own edit");
}

/// G42: a creator cleared in the exported catalog (the text is the same as
/// here, empty) comes back as a change, with its clear, so the export of the
/// photograph here does not take the camera's value again.
#[test]
fn a_clear_of_creator_there_comes_back_with_the_same_text() {
    let (_tmp, w) = world();
    let mut meta = w.laptop.metadata(&w.ids[1]).unwrap();
    meta.creator = "Camera Artist".into();
    w.laptop.set_metadata(&w.ids[1], &meta).unwrap();
    meta.creator.clear();
    w.laptop.set_metadata(&w.ids[1], &meta).unwrap();
    let there = w.laptop.metadata(&w.ids[1]).unwrap();
    assert!(there.rights_cleared.creator);
    assert_eq!(there, w.main.metadata(&w.ids[1]).unwrap(), "same text");

    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let b = seen.photos.iter().find(|p| p.id == w.ids[1]).unwrap();
    assert_eq!(b.status, Status::Changed);
    assert_eq!(b.changes, ["metadata"]);
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert!(w.main.metadata(&w.ids[1]).unwrap().rights_cleared.creator);
}

/// A photograph that carries generated content (an Edit With render) keeps
/// its mark and its Digital Source Type when it comes over, new or replaced,
/// without relying on its file's own XMP.
#[test]
fn the_generated_content_mark_comes_over_with_a_new_and_a_replaced_photograph() {
    let (_tmp, w) = world();
    let type_of = |lib: &Library, id: &str| lib.facts(id).unwrap().unwrap().0.source_type;
    let marker = "compositeWithTrainedAlgorithmicMedia";
    // A marked photograph that is new here.
    let card = w.root.join("Card");
    fs::create_dir_all(&card).unwrap();
    let extra = card.join("d.arw");
    fs::write(&extra, b"a render from another program").unwrap();
    let d = w.laptop.add_asset(&extra).unwrap().id;
    w.laptop.mark_generated_provenance(&d, marker).unwrap();
    // A photograph both catalogs hold, marked only there, with a new edit.
    w.laptop
        .mark_generated_provenance(&w.ids[0], marker)
        .unwrap();
    w.laptop.save_editor_state(&w.ids[0], &edit(1.5)).unwrap();
    // And one marked only there whose only difference is an album.
    w.laptop
        .mark_generated_provenance(&w.ids[1], marker)
        .unwrap();
    let picks = w.laptop.create_collection("Laptop picks", None).unwrap();
    w.laptop
        .add_to_collection(&picks.id, &[w.ids[1].clone()])
        .unwrap();
    assert!(!w.main.has_generated_provenance(&w.ids[0]).unwrap());
    assert!(!w.main.has_generated_provenance(&w.ids[1]).unwrap());

    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    for id in [&d, &w.ids[0], &w.ids[1]] {
        let which = if id == &d { "new" } else { "replaced" };
        assert!(w.main.has_generated_provenance(id).unwrap(), "{which}");
        assert!(type_of(&w.main, id).is_some(), "{which}");
    }
    assert!(!w.main.has_generated_provenance(&w.ids[2]).unwrap());
}

/// A photograph that differs only by the generated-content mark (edit,
/// metadata and albums equal) is a changed photograph of its own kind, so
/// the mark travels with the default import; the mark is only ever added
/// (a mark here that the other catalog lacks is no difference), and the
/// review's JSON names the kind the dialog translates.
#[test]
fn a_photograph_differing_only_by_the_generated_content_mark_is_offered_and_gets_it() {
    let (_tmp, w) = world();
    let marker = "compositeWithTrainedAlgorithmicMedia";
    // a: marked only there. b: marked only here (nothing to bring over).
    w.laptop
        .mark_generated_provenance(&w.ids[0], marker)
        .unwrap();
    w.main.mark_generated_provenance(&w.ids[1], marker).unwrap();
    assert!(!w.main.has_generated_provenance(&w.ids[0]).unwrap());

    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let a = seen.photos.iter().find(|p| p.id == w.ids[0]).unwrap();
    assert_eq!(a.status, Status::Changed);
    assert_eq!(a.changes, ["provenance"]);
    assert_eq!(a.side, Some(Side::There), "adding the mark cannot conflict");
    assert_eq!(
        serde_json::to_value(a).unwrap()["changes"],
        json!(["provenance"]),
        "the dialog's change kind"
    );
    assert_eq!(
        serde_json::to_value(a).unwrap()["side"],
        json!("there"),
        "the dialog's default is Replace"
    );
    assert_eq!(seen.photos.len(), 1, "a mark only here is no difference");
    assert_eq!(seen.unchanged, 1);

    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert!(w.main.has_generated_provenance(&w.ids[0]).unwrap());
    assert!(
        w.main.has_generated_provenance(&w.ids[1]).unwrap(),
        "never dropped"
    );
    assert!(!w.main.has_generated_provenance(&w.ids[2]).unwrap());
    // Brought over, the next review has nothing left to offer for it.
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    assert!(seen.photos.is_empty());
    assert_eq!(seen.unchanged, 2);
}

/// The mark's own offer takes nothing else with it: Import as virtual copy
/// carries the mark too (the export of the asset stays marked), and in a
/// stack changed there the mark never overrides another member's Keep
/// current, while the default brings the stack and the mark together.
#[test]
fn the_generated_content_mark_goes_with_a_virtual_copy_and_leaves_a_kept_stack_alone() {
    use rawtonic_catalog::stacks::Member;
    let marker = "compositeWithTrainedAlgorithmicMedia";
    // As a virtual copy.
    let (_tmp, w) = world();
    w.laptop
        .mark_generated_provenance(&w.ids[0], marker)
        .unwrap();
    let mut copy = options(NewPhotos::Reference);
    copy.overrides.insert(w.ids[0].clone(), Choice::VirtualCopy);
    let receipt = import(&w.main, &w.laptop.directory, &copy, &go(), |_| {}).unwrap();
    assert_eq!(receipt.report.virtual_copies, 1);
    assert!(w.main.has_generated_provenance(&w.ids[0]).unwrap());

    // In a stack: a marked only there, b unmarked, the stack made there.
    let (_tmp, w) = world();
    w.laptop
        .mark_generated_provenance(&w.ids[0], marker)
        .unwrap();
    w.laptop
        .group_stack(&[
            Member::photo(w.ids[0].clone()),
            Member::photo(w.ids[1].clone()),
        ])
        .unwrap();
    let source = open_source(&w.main, &w.laptop.directory).unwrap();
    let seen = review(&w.main, &source).unwrap();
    drop(source);
    let kinds: HashMap<&str, Vec<&str>> = seen
        .photos
        .iter()
        .map(|p| (p.id.as_str(), p.changes.clone()))
        .collect();
    assert_eq!(kinds[w.ids[0].as_str()], ["provenance", "stacks"]);
    assert_eq!(kinds[w.ids[1].as_str()], ["stacks"]);
    // Keep current for both: two photographs kept, as the dialog listed.
    let mut keep_all = options(NewPhotos::Reference);
    keep_all.changed = Some(Choice::Keep);
    let receipt = import(&w.main, &w.laptop.directory, &keep_all, &go(), |_| {}).unwrap();
    assert_eq!((receipt.report.kept, receipt.report.stacks), (2, 0));
    assert!(!w.main.has_generated_provenance(&w.ids[0]).unwrap());
    let mut keep_b = options(NewPhotos::Reference);
    keep_b.overrides.insert(w.ids[1].clone(), Choice::Keep);
    import(&w.main, &w.laptop.directory, &keep_b, &go(), |_| {}).unwrap();
    assert!(
        w.main.stacks().unwrap().is_empty(),
        "b's Keep current stands"
    );
    assert!(w.main.has_generated_provenance(&w.ids[0]).unwrap());
    // Whole default: the stack comes too (a is marked now: only b is offered).
    import(
        &w.main,
        &w.laptop.directory,
        &options(NewPhotos::Reference),
        &go(),
        |_| {},
    )
    .unwrap();
    assert_eq!(w.main.stacks().unwrap(), w.laptop.stacks().unwrap());
}
