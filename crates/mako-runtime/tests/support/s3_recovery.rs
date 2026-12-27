use mako_runtime::node::Config;
use std::{
    path::Path,
    process::{Command, Output},
};

/// Use the offline binary for both enrollment and rollback. The journal and
/// working placements are independent CLI inputs, just as they are on a node.
pub fn invoke(cfg: &Config, flags: &[&str], identity: &Path, destination: Option<&Path>) -> Output {
    let config = tempfile::Builder::new().suffix(".json").tempfile().unwrap();
    serde_json::to_writer(config.as_file(), cfg).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mako_s3_recovery"));
    command.arg("--config").arg(config.path()).args(flags);
    match destination {
        Some(path) => command.arg("rebuild").arg(identity).arg(path),
        None => command.arg("enroll").arg(identity),
    };
    command.output().unwrap()
}

pub fn run(cfg: &Config, flags: &[&str], identity: &Path, destination: Option<&Path>) -> String {
    let output = invoke(cfg, flags, identity, destination);
    assert!(
        output.status.success(),
        "recovery {flags:?} {identity:?} {destination:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
