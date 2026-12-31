//! [`Journal::recover_reporting`]: what the next start can say.
use super::*;

/// Starts a move, crashes it at `point` and recovers, reporting.
fn broken_off(world: &World, point: &'static str) -> Vec<Recovered> {
    crash::arm_at(point);
    let run = catch_unwind(AssertUnwindSafe(|| {
        world
            .journal()
            .execute("move", "Move", world.steps(), &world.trash)
    }));
    assert!(!crash::disarm() && run.is_err(), "no crash at {point}");
    let mut report = Vec::new();
    world
        .journal()
        .recover_reporting(&world.trash, &mut report)
        .unwrap();
    report
}

fn again(world: &World) -> Vec<Recovered> {
    let mut report = Vec::new();
    world
        .journal()
        .recover_reporting(&world.trash, &mut report)
        .unwrap();
    report
}

#[test]
fn a_rolled_back_move_is_reported_once() {
    let world = World::new();
    if world.publishes_in_place() {
        return;
    }
    let report = broken_off(&world, "journaled");
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].before, State::Applying);
    assert_eq!(report[0].operation.state, State::RolledBack);
    assert_eq!(report[0].operation.note, None);
    assert!(again(&world).is_empty());
}

#[test]
fn a_move_finished_with_originals_left_is_reported_once() {
    let world = World::new();
    if world.publishes_in_place() {
        return;
    }
    let report = broken_off(&world, "trash recorded");
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].before, State::Finishing);
    assert_eq!(report[0].operation.state, State::Done);
    let kept = report[0]
        .operation
        .steps
        .iter()
        .filter(|s| matches!(&s.to, Target::OtherVolume { copy, .. } if copy.kept))
        .count();
    assert_eq!(kept, FILES.len() - 1);
    assert!(again(&world).is_empty());
}

#[test]
fn nothing_broken_off_reports_nothing() {
    let world = World::new();
    world
        .journal()
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    assert!(again(&world).is_empty());
}
