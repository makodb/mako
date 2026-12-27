use super::*;
#[path = "vacuum_target_cancellation.rs"]
mod probe;

fn check(mode: probe::Mode) {
    let directory = ExportDirectory::new();
    let (_, db) = database();
    probe::check_export(&db.connect().unwrap(), &directory.path, mode);
}

#[test]
fn export_interrupt_in_index_comparison_stops_target_and_preserves_source() {
    check(probe::Mode::Interrupt);
}

#[test]
fn export_progress_cancel_in_index_comparison_stops_target_and_preserves_source() {
    check(probe::Mode::Progress);
}

#[test]
fn export_progress_during_index_build_can_continue() {
    check(probe::Mode::Continue);
}

#[test]
fn blocking_statement_helpers_preserve_interrupt_errors() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    let mut statement = conn.prepare("SELECT 1").unwrap();
    conn.set_progress_handler(1, Some(Box::new(|| true)));
    assert!(matches!(
        statement.run_ignore_rows(),
        Err(mako_sql::LimboError::Interrupt)
    ));
    statement.reset().unwrap();
    assert!(matches!(
        statement.run_collect_rows(),
        Err(mako_sql::LimboError::Interrupt)
    ));
    statement.reset().unwrap();
    conn.set_progress_handler(0, None);
    assert_eq!(integers(&conn, "SELECT 42"), [vec![42]]);
}
