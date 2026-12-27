//! Shared native cluster and SQLite observation comparison for C fixtures.
use super::support;
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub(super) fn load_manifest() -> (PathBuf, Value) {
    let path = PathBuf::from(
        std::env::var_os("MAKO_SQL_CAPI_FIXTURES")
            .expect("build C fixtures against the production library before this suite"),
    );
    let manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(manifest["error"].is_null());
    (path, manifest)
}

pub(super) fn compare(suite: &str, mode: &str) {
    let (path, manifest) = load_manifest();
    let entry = &manifest["suites"][suite];
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["mode"].as_str() == Some(mode))
        .expect("missing pinned SQLite fixture mode");
    // On failure, unwind while this case still owns the cluster so the shared
    // fixture retains the native history. Every mode has the normal test timeout.
    compare_case(&path, suite, entry, case);
}

fn compare_case(path: &std::path::Path, suite: &str, entry: &Value, case: &Value) {
    let mode = case["mode"].as_str().unwrap();
    let cluster = support::Cluster::new_sql();
    let config = cluster.reopen_config();
    let directory = config.persistence.as_ref().unwrap().directory.clone();
    let config_path = directory.join("c-fixture.json");
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let _peer = cluster.release_backend();
    let output = path
        .parent()
        .unwrap()
        .join(format!("{suite}-{mode}-mako.log"));
    // Retain the path before starting the C process. A timeout can kill this
    // test before unwinding prints the shared fixture's preservation message.
    std::fs::write(
        output.with_extension("history.json"),
        serde_json::to_vec(&serde_json::json!({
            "suite": suite,
            "mode": mode,
            "directory": directory.parent().unwrap(),
            "config": config_path,
        }))
        .unwrap(),
    )
    .unwrap();
    let errors = output.with_extension("stderr.log");
    let status = Command::new(entry["binary"].as_str().unwrap())
        .arg(&config_path)
        .arg(mode)
        .stdout(Stdio::from(std::fs::File::create(&output).unwrap()))
        .stderr(Stdio::from(std::fs::File::create(&errors).unwrap()))
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&output).unwrap();
    let mut actual: Vec<Value> = text
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).expect("invalid C fixture JSON"))
        .collect();
    if case["optional_overlap"] == true {
        for row in &mut actual {
            row.as_object_mut().unwrap().remove("finished_early");
        }
    }
    let expected = case["expected"].as_array().unwrap();
    if status.success() && &actual == expected {
        println!(
            "C fixture {suite}/{mode}: {} observations match SQLite",
            actual.len()
        );
    } else {
        eprintln!(
            "C fixture {suite}/{mode}: {status}; output {}",
            output.display()
        );
        eprintln!("expected {expected:?}\nactual {actual:?}");
        eprintln!("{}", std::fs::read_to_string(&errors).unwrap());
        panic!("C fixture difference in {suite}/{mode}");
    }
}
