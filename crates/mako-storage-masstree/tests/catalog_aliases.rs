use mako_storage_api::conformance::catalog_aliases as cases;
macro_rules! case {
    ($name:ident) => {
        #[test]
        fn $name() {
            cases::$name(&mako_storage_masstree::database().unwrap());
        }
    };
}
case!(stale_alias_and_fresh_writer);
case!(tentative_cancellation_and_retain);
case!(private_scans_and_original_dependencies);
case!(foreign_frames_and_scoped_argument_refusals);
case!(pending_completion_and_rollback);
case!(legacy_and_alias_conflict_domains);
case!(journal_ids_and_independent_tables);
case!(aliases_release_pin_capacity);
#[test]
fn foreign_databases() {
    cases::foreign_databases(
        &mako_storage_masstree::database().unwrap(),
        &mako_storage_masstree::database().unwrap(),
    );
}
