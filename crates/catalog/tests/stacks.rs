//! Stacks (schema 22): Group into Stack, Unstack, Remove from Stack, Move to
//! Top, Collapse/Expand, each one step undone and redone through
//! `restore_stacks`; members leaving the library; Auto-Stack by capture
//! time, brackets and bursts; and an older library taking stacks.

use rawtonic_catalog::stacks::{AutoKind, AutoStackOptions, Member, StackChange};
use rawtonic_catalog::{CaptureFacts, Library, Mode};
use serde_json::json;
use std::fs;
use std::path::Path;

fn session(dir: &Path, names: &[&str]) -> (Library, Vec<String>) {
    let lib = Library::create(&dir.join("Job"), "Job", Mode::Session).unwrap();
    let ids = names
        .iter()
        .map(|name| {
            let path = lib.directory.join("Capture").join(name);
            fs::write(&path, format!("raw {name}")).unwrap();
            lib.add_asset(&path).unwrap().id
        })
        .collect();
    (lib, ids)
}

fn photos(ids: &[String], which: &[usize]) -> Vec<Member> {
    which
        .iter()
        .map(|&i| Member::photo(ids[i].clone()))
        .collect()
}

/// The stack of photo `i` as indices into `ids` (top first) and its
/// collapsed flag.
fn stack(lib: &Library, ids: &[String], i: usize) -> Option<(Vec<usize>, bool)> {
    lib.stack_of(&Member::photo(ids[i].clone()))
        .unwrap()
        .map(|s| {
            (
                s.members
                    .iter()
                    .map(|m| ids.iter().position(|id| *id == m.asset_id).unwrap())
                    .collect(),
                s.collapsed,
            )
        })
}

/// Undo then redo `change`, checking the state before and after each.
fn undo_redo(lib: &Library, change: &StackChange, check_before: impl Fn(), check_after: impl Fn()) {
    lib.restore_stacks(change, true).unwrap();
    check_before();
    lib.restore_stacks(change, false).unwrap();
    check_after();
}

#[test]
fn group_unstack_remove_top_and_collapse_are_one_step_each() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW"]);

    // Group: the first given (the active photo) is the top; collapsed.
    let grouped = lib.group_stack(&photos(&ids, &[1, 0, 2])).unwrap();
    assert_eq!(stack(&lib, &ids, 0), Some((vec![1, 0, 2], true)));
    assert!(grouped.before.is_empty());
    undo_redo(
        &lib,
        &grouped,
        || assert_eq!(stack(&lib, &ids, 0), None),
        || assert_eq!(stack(&lib, &ids, 2), Some((vec![1, 0, 2], true))),
    );
    // One photograph alone is no stack.
    assert!(lib.group_stack(&photos(&ids, &[3])).unwrap().is_empty());

    // Expand, toggle.
    let expanded = lib
        .set_stacks_collapsed(&photos(&ids, &[0]), Some(false))
        .unwrap();
    assert!(!stack(&lib, &ids, 0).unwrap().1);
    undo_redo(
        &lib,
        &expanded,
        || assert!(stack(&lib, &ids, 0).unwrap().1),
        || assert!(!stack(&lib, &ids, 0).unwrap().1),
    );
    lib.set_stacks_collapsed(&photos(&ids, &[2]), None).unwrap();
    assert!(stack(&lib, &ids, 0).unwrap().1);

    // Move to Top.
    let top = lib
        .move_to_stack_top(&Member::photo(ids[2].clone()))
        .unwrap();
    assert_eq!(stack(&lib, &ids, 0).unwrap().0, [2, 1, 0]);
    undo_redo(
        &lib,
        &top,
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [1, 0, 2]),
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [2, 1, 0]),
    );

    // Remove the top: the next one is the top.
    let removed = lib.remove_from_stack(&photos(&ids, &[2])).unwrap();
    assert_eq!(stack(&lib, &ids, 0).unwrap().0, [1, 0]);
    assert_eq!(stack(&lib, &ids, 2), None);
    undo_redo(
        &lib,
        &removed,
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [2, 1, 0]),
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [1, 0]),
    );
    // Removing one of the last two dissolves the stack.
    let dissolved = lib.remove_from_stack(&photos(&ids, &[0])).unwrap();
    assert_eq!(stack(&lib, &ids, 1), None);
    assert!(dissolved.after.is_empty());
    lib.restore_stacks(&dissolved, true).unwrap();
    assert_eq!(stack(&lib, &ids, 1).unwrap().0, [1, 0]);

    // Unstack.
    let unstacked = lib.unstack(&photos(&ids, &[0])).unwrap();
    assert_eq!(stack(&lib, &ids, 1), None);
    undo_redo(
        &lib,
        &unstacked,
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [1, 0]),
        || assert_eq!(stack(&lib, &ids, 0), None),
    );
    // The change travels through the webview as JSON.
    let text = serde_json::to_string(&unstacked).unwrap();
    let back: StackChange = serde_json::from_str(&text).unwrap();
    assert_eq!(back, unstacked);
}

#[test]
fn grouping_members_of_stacks_merges_them_and_a_photo_is_in_one_stack() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW", "E.ARW"]);
    lib.group_stack(&photos(&ids, &[0, 1])).unwrap();
    lib.group_stack(&photos(&ids, &[2, 3])).unwrap();
    let merged = lib.group_stack(&photos(&ids, &[4, 3])).unwrap();
    // E on top, then D's stack in its order; A's stack untouched.
    assert_eq!(stack(&lib, &ids, 4).unwrap().0, [4, 2, 3]);
    assert_eq!(stack(&lib, &ids, 0).unwrap().0, [0, 1]);
    assert_eq!(merged.before.len(), 1);
    // An active member of a stack is the new top: [C, D] + E with D active.
    lib.restore_stacks(&merged, true).unwrap();
    lib.group_stack(&photos(&ids, &[3, 4])).unwrap();
    assert_eq!(stack(&lib, &ids, 4).unwrap().0, [3, 2, 4]);
    lib.unstack(&photos(&ids, &[4])).unwrap();
    lib.group_stack(&photos(&ids, &[2, 3])).unwrap();
    lib.group_stack(&photos(&ids, &[4, 3])).unwrap();
    lib.restore_stacks(&merged, true).unwrap();
    assert_eq!(stack(&lib, &ids, 2).unwrap().0, [2, 3]);
    assert_eq!(stack(&lib, &ids, 4), None);
    assert_eq!(lib.listed_stacks().unwrap().len(), 2);
}

#[test]
fn virtual_copies_stack_and_leave_when_forgotten() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW"]);
    lib.save_copy_state(&ids[0], "a1b2c3", &json!({"exposure": 1.0}))
        .unwrap();
    let copy = Member {
        asset_id: ids[0].clone(),
        copy: "a1b2c3".into(),
    };
    let members = vec![
        Member::photo(ids[0].clone()),
        copy.clone(),
        Member::photo(ids[1].clone()),
    ];
    lib.group_stack(&members).unwrap();
    let listed = lib.listed_stacks().unwrap();
    assert_eq!(listed[0].members.len(), 3);
    assert_eq!(listed[0].members[1].copy, "a1b2c3");
    assert!(listed[0].members[1].path.ends_with("Capture/A.ARW"));
    // An unknown copy is not stacked.
    let ghost = Member {
        asset_id: ids[1].clone(),
        copy: "ffffff".into(),
    };
    lib.group_stack(&[Member::photo(ids[1].clone()), ghost])
        .unwrap();
    assert_eq!(lib.stack_of(&copy).unwrap().unwrap().members.len(), 3);
    assert!(lib.remove_copy(&ids[0], "a1b2c3").unwrap());
    assert_eq!(
        lib.stack_of(&Member::photo(ids[0].clone()))
            .unwrap()
            .unwrap()
            .members
            .len(),
        2
    );
}

#[test]
fn a_trashed_top_stays_a_member_for_undo_and_a_forgotten_one_promotes_the_next() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW"]);
    lib.group_stack(&photos(&ids, &[0, 1, 2])).unwrap();
    // Move to Trash keeps the row (Undo puts it back where it was); the
    // listing leaves it out, so the next member shows as the top.
    let a = lib.asset(&ids[0]).unwrap().path;
    lib.set_trashed_at(&a, true).unwrap();
    assert_eq!(stack(&lib, &ids, 1).unwrap().0, [0, 1, 2]);
    // Emptied from the Trash: forgotten, the next is the top.
    assert_eq!(lib.forget_at(&a).unwrap(), 1);
    let left = stack(&lib, &ids[1..], 0).unwrap().0;
    assert_eq!(left, [0, 1]);
    // Forgetting one more dissolves it.
    lib.forget_at(&lib.asset(&ids[1]).unwrap().path).unwrap();
    assert!(lib.listed_stacks().unwrap().is_empty());
}

fn facts(time: &str, mode: Option<u8>, bias: Option<f64>, sequence: Option<u32>) -> CaptureFacts {
    CaptureFacts {
        captured: Some(time.into()),
        make: Some("Maker".into()),
        model: Some("Body".into()),
        exposure: Some(0.004),
        exposure_mode: mode,
        exposure_bias: bias,
        sequence,
        ..CaptureFacts::default()
    }
}

#[test]
fn auto_stack_groups_brackets_bursts_and_time_and_never_restacks() {
    let d = tempfile::tempdir().unwrap();
    let names = [
        "01.ARW", "02.ARW", "03.ARW", "04.ARW", "05.ARW", "06.ARW", "07.ARW", "08.ARW", "09.ARW",
    ];
    let (lib, ids) = session(d.path(), &names);
    let rows = [
        // A three-frame bracket, 0 / −2 / +2 EV.
        facts("2026-10-30 10:00:00", Some(2), Some(0.0), None),
        facts("2026-10-30 10:00:00", Some(2), Some(-2.0), None),
        facts("2026-10-30 10:00:01", Some(2), Some(2.0), None),
        // A burst, the maker's frames 1–3.
        facts("2026-10-30 10:00:02", Some(0), Some(0.0), Some(1)),
        facts("2026-10-30 10:00:02", Some(0), Some(0.0), Some(2)),
        facts("2026-10-30 10:00:03", Some(0), Some(0.0), Some(3)),
        // Two single frames 20 s apart, then one an hour later.
        facts("2026-10-30 10:05:00", Some(0), None, None),
        facts("2026-10-30 10:05:20", Some(0), None, None),
        facts("2026-10-30 11:05:20", Some(0), None, None),
    ];
    for (id, f) in ids.iter().zip(&rows) {
        assert!(lib.record_facts(id, f).unwrap());
    }
    let (read, _) = lib.facts(&ids[1]).unwrap().unwrap();
    assert_eq!(read.exposure_mode, Some(2));
    assert_eq!(read.exposure_bias, Some(-2.0));
    let options = AutoStackOptions {
        interval_secs: 30,
        use_camera_data: true,
        similarity: None,
    };
    let plan = lib.auto_stack_plan(&ids, options).unwrap();
    let kinds: Vec<_> = plan
        .groups
        .iter()
        .map(|g| (g.kind, g.assets.len()))
        .collect();
    assert_eq!(
        kinds,
        [
            (AutoKind::Bracket, 3),
            (AutoKind::Burst, 3),
            (AutoKind::Time, 2)
        ]
    );
    assert_eq!((plan.photos, plan.considered), (8, 9));
    // Without camera data, the first six are one stack by time.
    let by_time = lib
        .auto_stack_plan(
            &ids,
            AutoStackOptions {
                use_camera_data: false,
                ..options
            },
        )
        .unwrap();
    assert_eq!(
        by_time
            .groups
            .iter()
            .map(|g| g.assets.len())
            .collect::<Vec<_>>(),
        [6, 2]
    );
    // An hour's interval takes all nine.
    let hour = lib
        .auto_stack_plan(
            &ids,
            AutoStackOptions {
                interval_secs: 3600,
                use_camera_data: false,
                similarity: None,
            },
        )
        .unwrap();
    assert_eq!(hour.groups.len(), 1);

    // Photos stacked already are left out; the run is one undo step.
    lib.group_stack(&photos(&ids, &[6, 7])).unwrap();
    let plan = lib.auto_stack_plan(&ids, options).unwrap();
    assert_eq!(plan.groups.len(), 2);
    let change = lib.auto_stack(&plan.groups).unwrap();
    assert_eq!(change.after.len(), 2);
    assert_eq!(lib.listed_stacks().unwrap().len(), 3);
    assert_eq!(stack(&lib, &ids, 1).unwrap().0, [0, 1, 2]);
    lib.restore_stacks(&change, true).unwrap();
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);
    lib.restore_stacks(&change, false).unwrap();
    assert_eq!(lib.listed_stacks().unwrap().len(), 3);
    assert!(
        lib.auto_stack_plan(&ids, options)
            .unwrap()
            .groups
            .is_empty()
    );
}

#[test]
fn a_library_of_schema_21_takes_stacks_and_reads_facts_again() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW"]);
    lib.record_facts(&ids[0], &facts("2026-10-30 10:00:00", None, None, None))
        .unwrap();
    drop(lib);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(include_str!("undo_0022.sql")).unwrap();
    drop(db);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    // The bracket and burst facts of dated photographs are read again by
    // the background pass.
    let (_, read) = lib.facts(&ids[0]).unwrap().unwrap();
    assert!(!read);
    lib.group_stack(&photos(&ids, &[0, 1])).unwrap();
    assert_eq!(lib.listed_stacks().unwrap()[0].members.len(), 2);
    // Removing a photograph removes it from its stack (and the stack).
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    db.execute("DELETE FROM assets WHERE id=?", [&ids[0]])
        .unwrap();
    let left: i64 = db
        .query_row("SELECT count(*) FROM stacks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn a_library_of_schema_23_reads_sony_burst_numbers_again() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.RAF", "C.ARW"]);
    let sony = CaptureFacts {
        make: Some("SONY".into()),
        ..facts("2026-10-30 10:00:00", None, None, None)
    };
    // With a lens: schema 40 reads photographs without one again.
    let fuji = CaptureFacts {
        make: Some("FUJIFILM".into()),
        lens: Some("Lens".into()),
        ..facts("2026-10-30 10:00:00", None, None, Some(2))
    };
    let undated = CaptureFacts {
        captured: None,
        lens: Some("Lens".into()),
        ..sony.clone()
    };
    lib.record_facts(&ids[0], &sony).unwrap();
    lib.record_facts(&ids[1], &fuji).unwrap();
    lib.record_facts(&ids[2], &undated).unwrap();
    drop(lib);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(include_str!("undo_0024.sql")).unwrap();
    drop(db);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    let read = |i: usize| lib.facts(&ids[i]).unwrap().unwrap().1;
    // Dated Sony photographs are read again; others keep what was read.
    assert!(!read(0));
    assert!(read(1));
    assert!(read(2));
}

/// Auto-Stack on 10,000 catalog rows: bursts of 5 frames 0–1 s apart every
/// 30 s, every tenth burst a bracket. Prints plan and apply times
/// (`cargo test -p rawtonic-catalog --release --test stacks -- --ignored
/// --nocapture`).
#[test]
#[ignore = "measurement"]
fn auto_stack_on_ten_thousand_rows() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let paths: Vec<_> = (0..10_000)
        .map(|i| {
            let path = lib.directory.join("Capture").join(format!("{i:05}.ARW"));
            fs::write(&path, format!("raw {i}")).unwrap();
            path
        })
        .collect();
    lib.add_files(&paths).unwrap();
    let ids: Vec<String> = paths
        .iter()
        .map(|p| lib.asset_at(p).unwrap().unwrap().id)
        .collect();
    let start = jiff::civil::date(2026, 10, 30).at(8, 0, 0, 0);
    for (i, id) in ids.iter().enumerate() {
        let (burst, frame) = (i / 5, i % 5);
        let time = start
            .checked_add(jiff::SignedDuration::from_secs(
                (burst * 30 + frame / 3) as i64,
            ))
            .unwrap();
        let bracket = burst % 10 == 0;
        let f = facts(
            &time.strftime("%Y-%m-%d %H:%M:%S").to_string(),
            Some(if bracket { 2 } else { 0 }),
            Some(if bracket {
                [0.0, -1.0, 1.0, -2.0, 2.0][frame]
            } else {
                0.0
            }),
            (!bracket).then_some(frame as u32 + 1),
        );
        lib.record_facts(id, &f).unwrap();
    }
    let options = AutoStackOptions {
        interval_secs: 5,
        use_camera_data: true,
        similarity: None,
    };
    let mut plans = Vec::new();
    for _ in 0..5 {
        let t = std::time::Instant::now();
        let plan = lib.auto_stack_plan(&ids, options).unwrap();
        plans.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(plan.groups.len(), 2000);
        assert_eq!(plan.photos, 10_000);
    }
    let plan = lib.auto_stack_plan(&ids, options).unwrap();
    let t = std::time::Instant::now();
    let change = lib.auto_stack(&plan.groups).unwrap();
    let apply = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(change.after.len(), 2000);
    let t = std::time::Instant::now();
    let listed = lib.listed_stacks().unwrap();
    let list = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(listed.len(), 2000);
    let t = std::time::Instant::now();
    lib.restore_stacks(&change, true).unwrap();
    let undo = t.elapsed().as_secs_f64() * 1000.0;
    assert!(lib.listed_stacks().unwrap().is_empty());
    plans.sort_by(f64::total_cmp);
    println!(
        "auto-stack 10000 rows: plan median {:.1} ms (min {:.1}, max {:.1}); apply 2000 stacks {:.1} ms; list {:.1} ms; undo {:.1} ms",
        plans[2], plans[0], plans[4], apply, list, undo
    );
}

#[test]
fn split_stack_divides_at_the_photo_and_undo_restores_the_whole_stack() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW", "E.ARW"]);
    use rawtonic_catalog::stacks::Stack;

    // In the middle: A B | C D, as one step.
    lib.group_stack(&photos(&ids, &[0, 1, 2, 3])).unwrap();
    lib.set_stacks_collapsed(&photos(&ids, &[0]), Some(false))
        .unwrap();
    let grouped = lib
        .stack_of(&Member::photo(ids[0].clone()))
        .unwrap()
        .unwrap();
    assert!(lib.can_split_stack(&Member::photo(ids[2].clone())).unwrap());
    let (split, done) = lib.split_stack(&Member::photo(ids[2].clone())).unwrap();
    assert!(done);
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1], false)));
    assert_eq!(stack(&lib, &ids, 2), Some((vec![2, 3], false)));
    // The new stack's id differs from the old one's.
    let made = lib
        .stack_of(&Member::photo(ids[2].clone()))
        .unwrap()
        .unwrap();
    assert_ne!(made.id, grouped.id);
    assert_eq!(split.before, std::slice::from_ref(&grouped));
    assert_eq!(split.after.len(), 2);
    // One undo step puts the stack back exactly: members, order, expanded.
    lib.restore_stacks(&split, true).unwrap();
    assert_eq!(
        lib.stack_of(&Member::photo(ids[0].clone())).unwrap(),
        Some(Stack {
            id: grouped.id.clone(),
            collapsed: false,
            members: photos(&ids, &[0, 1, 2, 3]),
        })
    );
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);
    lib.restore_stacks(&split, false).unwrap();
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1], false)));
    assert_eq!(stack(&lib, &ids, 3), Some((vec![2, 3], false)));

    // At the second member: the first one is no stack; one undo restores it.
    let (second, done) = lib.split_stack(&Member::photo(ids[1].clone())).unwrap();
    assert!(done);
    assert_eq!(stack(&lib, &ids, 0), None);
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);
    lib.restore_stacks(&second, true).unwrap();
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1], false)));

    // At the last member: the part before stays a stack.
    lib.set_stacks_collapsed(&photos(&ids, &[0]), Some(true))
        .unwrap();
    let (last, done) = lib.split_stack(&Member::photo(ids[1].clone())).unwrap();
    assert!(done);
    assert_eq!(stack(&lib, &ids, 0), None);
    assert_eq!(stack(&lib, &ids, 1), None);
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);
    lib.restore_stacks(&last, true).unwrap();
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1], true)));

    // The top is no split, nor is a photo outside a stack.
    assert!(!lib.can_split_stack(&Member::photo(ids[0].clone())).unwrap());
    let (top, done) = lib.split_stack(&Member::photo(ids[0].clone())).unwrap();
    assert!(!done);
    assert!(top.is_empty());
    assert!(!lib.can_split_stack(&Member::photo(ids[4].clone())).unwrap());
    assert!(!lib.split_stack(&Member::photo(ids[4].clone())).unwrap().1);
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1], true)));
}

#[test]
fn splitting_at_the_last_member_dissolves_the_one_member_stack_and_undo_restores_the_stack() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW"]);
    use rawtonic_catalog::stacks::Stack;

    // A B C D, expanded, and D the active photo: the last member.
    lib.group_stack(&photos(&ids, &[0, 1, 2, 3])).unwrap();
    lib.set_stacks_collapsed(&photos(&ids, &[0]), Some(false))
        .unwrap();
    let grouped = lib
        .stack_of(&Member::photo(ids[0].clone()))
        .unwrap()
        .unwrap();
    assert_eq!(grouped.members, photos(&ids, &[0, 1, 2, 3]));
    assert!(lib.can_split_stack(&Member::photo(ids[3].clone())).unwrap());
    let (split, done) = lib.split_stack(&Member::photo(ids[3].clone())).unwrap();
    assert!(done);
    // The surviving prefix keeps its top and order; the one-member stack D
    // dissolved, so only one stack is left, A B C.
    let kept = lib
        .stack_of(&Member::photo(ids[0].clone()))
        .unwrap()
        .unwrap();
    assert_eq!(kept.members, photos(&ids, &[0, 1, 2]));
    assert!(!kept.collapsed);
    assert_eq!(stack(&lib, &ids, 3), None);
    assert_eq!(stack(&lib, &ids, 2), Some((vec![0, 1, 2], false)));
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);
    // One undo step puts the stack back exactly: members, order, top,
    // expanded, the same id.
    lib.restore_stacks(&split, true).unwrap();
    assert_eq!(
        lib.stack_of(&Member::photo(ids[0].clone())).unwrap(),
        Some(grouped.clone())
    );
    assert_eq!(
        lib.stack_of(&Member::photo(ids[3].clone())).unwrap(),
        Some(Stack {
            id: grouped.id.clone(),
            collapsed: false,
            members: photos(&ids, &[0, 1, 2, 3]),
        })
    );
    assert_eq!(
        lib.stack_of(&Member::photo(ids[2].clone())).unwrap(),
        lib.stack_of(&Member::photo(ids[0].clone())).unwrap()
    );
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);

    // Redo splits it again; splitting once more at the last member keeps
    // A B, and one undo gives A B C back.
    lib.restore_stacks(&split, false).unwrap();
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1, 2], false)));
    assert_eq!(stack(&lib, &ids, 3), None);
    let (again, done) = lib.split_stack(&Member::photo(ids[2].clone())).unwrap();
    assert!(done);
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1], false)));
    assert_eq!(stack(&lib, &ids, 2), None);
    lib.restore_stacks(&again, true).unwrap();
    assert_eq!(stack(&lib, &ids, 0), Some((vec![0, 1, 2], false)));
}

#[test]
fn splitting_at_the_second_of_four_dissolves_the_top_and_keeps_the_new_stacks_order() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW"]);
    use rawtonic_catalog::stacks::Stack;

    // A B C D, collapsed: the split takes the collapsed state along.
    lib.group_stack(&photos(&ids, &[0, 1, 2, 3])).unwrap();
    let grouped = lib
        .stack_of(&Member::photo(ids[0].clone()))
        .unwrap()
        .unwrap();
    assert!(grouped.collapsed);
    let (split, done) = lib.split_stack(&Member::photo(ids[1].clone())).unwrap();
    assert!(done);
    // The prefix A is no stack; B C D keep their order, B at the top.
    assert_eq!(stack(&lib, &ids, 0), None);
    let made = lib
        .stack_of(&Member::photo(ids[1].clone()))
        .unwrap()
        .unwrap();
    assert_ne!(made.id, grouped.id);
    assert_eq!(made.members, photos(&ids, &[1, 2, 3]));
    assert!(made.collapsed);
    assert_eq!(stack(&lib, &ids, 2), Some((vec![1, 2, 3], true)));
    assert_eq!(stack(&lib, &ids, 3), Some((vec![1, 2, 3], true)));
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);
    // One undo step: A B C D again, A the top, collapsed, the same id.
    lib.restore_stacks(&split, true).unwrap();
    assert_eq!(
        lib.stack_of(&Member::photo(ids[1].clone())).unwrap(),
        Some(grouped.clone())
    );
    assert_eq!(
        lib.stack_of(&Member::photo(ids[3].clone())).unwrap(),
        Some(Stack {
            id: grouped.id.clone(),
            collapsed: true,
            members: photos(&ids, &[0, 1, 2, 3]),
        })
    );
    assert_eq!(lib.listed_stacks().unwrap().len(), 1);
    // Redo: B C D again.
    lib.restore_stacks(&split, false).unwrap();
    assert_eq!(stack(&lib, &ids, 0), None);
    assert_eq!(stack(&lib, &ids, 1), Some((vec![1, 2, 3], true)));
}

#[test]
fn a_virtual_copy_splits_the_stack_it_is_in() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW"]);
    lib.save_copy_state(&ids[0], "a1b2c3", &json!({"exposure": 1.0}))
        .unwrap();
    let copy = Member {
        asset_id: ids[0].clone(),
        copy: "a1b2c3".into(),
    };
    lib.group_stack(&[
        Member::photo(ids[0].clone()),
        copy.clone(),
        Member::photo(ids[1].clone()),
    ])
    .unwrap();
    // Expanded, the copy is a member below the top.
    lib.set_stacks_collapsed(std::slice::from_ref(&copy), Some(false))
        .unwrap();
    let (change, done) = lib.split_stack(&copy).unwrap();
    assert!(done);
    let copy_stack = lib.stack_of(&copy).unwrap().unwrap();
    assert_eq!(
        copy_stack.members,
        [copy.clone(), Member::photo(ids[1].clone())]
    );
    lib.restore_stacks(&change, true).unwrap();
    assert_eq!(lib.stack_of(&copy).unwrap().unwrap().members.len(), 3);
}

#[test]
fn moving_in_a_stack_swaps_with_the_neighbour_and_undo_restores_the_order() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW"]);
    lib.group_stack(&photos(&ids, &[0, 1, 2, 3])).unwrap();
    let member = |i: usize| Member::photo(ids[i].clone());

    // Up and down inside the stack, one undo step each.
    let up = lib.move_in_stack(&member(2), true).unwrap();
    assert_eq!(stack(&lib, &ids, 0).unwrap().0, [0, 2, 1, 3]);
    undo_redo(
        &lib,
        &up,
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [0, 1, 2, 3]),
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [0, 2, 1, 3]),
    );
    let down = lib.move_in_stack(&member(0), false).unwrap();
    // The top moved down: the next member is the top.
    assert_eq!(stack(&lib, &ids, 0).unwrap().0, [2, 0, 1, 3]);
    assert_eq!(stack(&lib, &ids, 2).unwrap().0, [2, 0, 1, 3]);
    undo_redo(
        &lib,
        &down,
        || assert_eq!(stack(&lib, &ids, 0).unwrap().0, [0, 2, 1, 3]),
        || assert_eq!(stack(&lib, &ids, 3).unwrap().0, [2, 0, 1, 3]),
    );

    // The ends are no-ops and say so: the top cannot go up, the last cannot
    // go down, and neither move changes anything.
    assert!(!lib.can_move_in_stack(&member(2), true).unwrap());
    assert!(lib.can_move_in_stack(&member(2), false).unwrap());
    assert!(lib.can_move_in_stack(&member(3), true).unwrap());
    assert!(!lib.can_move_in_stack(&member(3), false).unwrap());
    assert!(lib.move_in_stack(&member(2), true).unwrap().is_empty());
    assert!(lib.move_in_stack(&member(3), false).unwrap().is_empty());
    assert_eq!(stack(&lib, &ids, 0).unwrap().0, [2, 0, 1, 3]);
    // A photo outside the stack has no neighbour either.
    let path = lib.directory.join("Capture").join("E.ARW");
    fs::write(&path, "raw E.ARW").unwrap();
    let outside = Member::photo(lib.add_asset(&path).unwrap().id);
    assert!(!lib.can_move_in_stack(&outside, true).unwrap());
    assert!(!lib.can_move_in_stack(&outside, false).unwrap());
}

#[test]
fn a_stack_offered_by_another_catalog_replaces_only_untouched_ones() {
    use rawtonic_catalog::stacks::Stack;
    let tmp = tempfile::tempdir().unwrap();
    let (lib, ids) = session(tmp.path(), &["a.arw", "b.arw", "c.arw", "d.arw"]);
    let theirs = |which: &[usize]| Stack {
        id: "theirs".into(),
        collapsed: true,
        members: photos(&ids, which),
    };
    lib.group_stack(&photos(&ids, &[0, 1, 2])).unwrap();
    let here = lib
        .stack_of(&Member::photo(ids[0].clone()))
        .unwrap()
        .unwrap();
    let known: std::collections::HashSet<String> = ids.iter().cloned().collect();
    let offered = |which: &[usize], common: &[Stack]| {
        lib.stack_import_offered(&theirs(which), common, &known)
            .unwrap()
    };

    // Nothing in common: what is stacked here is the photographer's.
    assert!(!offered(&[1, 0, 2], &[]));
    // The state both had: a change there is offered, the same state is not,
    // and a state that was in common is not a change.
    let common = [here.clone()];
    assert!(offered(&[1, 0, 2], &common));
    assert!(!offered(&[0, 1, 2], &common));
    assert!(!offered(
        &[0, 1, 2],
        &[Stack {
            members: photos(&ids, &[1, 0, 2]),
            ..here.clone()
        }]
    ));
    // One photograph here is no stack.
    assert!(!offered(&[3], &common));
    // Changed here since (expanded): kept.
    lib.set_stacks_collapsed(&photos(&ids, &[0]), Some(false))
        .unwrap();
    assert!(!offered(&[1, 0, 2], &common));
}
