//! Execute one manifest-selected C fixture with fresh durable Mako participants.
#[path = "c_fixture_runner.rs"]
mod runner;
#[allow(dead_code)]
#[path = "../../../../crates/mako-kv/tests/support/mod.rs"]
mod support;

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if arguments == ["child_node", "--exact", "--nocapture"] {
        assert!(std::env::var_os("MAKO_KV_HISTORY_CONFIG").is_some());
        support::child_node();
        return;
    }
    assert_eq!(
        arguments.len(),
        2,
        "usage: c_fixture_native SUITE MODE; set MAKO_SQL_CAPI_FIXTURES"
    );
    runner::compare(&arguments[0], &arguments[1]);
}
