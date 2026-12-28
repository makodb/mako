//! Migration uses the shard's transaction journal. The separate manager
//! must keep its own local authority, even when both shard stores are tiered.
use super::{config, exercise, manager_process, restart, scope, Process};
use std::fs;

#[test]
fn migration_enabled_shard_keeps_manager_journal_local_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cfg = config(root, false);
    cfg.listen = manager_process::listener()
        .local_addr()
        .unwrap()
        .to_string();
    cfg.peers.insert(cfg.owner, cfg.listen.clone());
    cfg.migration = true;
    let mut manager = manager_process::Manager::for_node(&cfg);
    cfg.manager = Some(manager.connection.clone());
    let manager_log = manager.config.directory.join("log");
    let (base, spec) = scope();
    let spec = format!("{spec}/isolation");
    let flags = ["--s3-sim", &spec, "--journal-s3-sim", &spec];
    let prefix = base.child("isolation/shard-0/local").unwrap().identity();
    let data = root.join("data");
    let check_placement = || {
        assert_eq!(
            fs::read(manager_log.join("FORMAT")).unwrap(),
            b"mako-rocks-log/1"
        );
        assert!(!manager_log.join("JOURNAL-S3").try_exists().unwrap());
        let controller = sto_rocksdb::control_path(&data);
        let selected = fs::read_to_string(controller.join("CURRENT")).unwrap();
        assert!(selected.starts_with("s3-"));
        let marker = fs::read_to_string(root.join("log/JOURNAL-S3")).unwrap();
        assert!(marker.starts_with(&format!("{prefix}/journal/j-")));
        marker
    };
    let mut first = Process::spawn_with_args(cfg.clone(), &[], &flags);
    first.wait_ready();
    exercise(&first, None, b"checkpointed", true);
    first.stop();
    manager.stop();
    let binding = check_placement();

    manager.restart();
    restart(&mut cfg, &data, false);
    let mut second = Process::spawn_with_args(cfg, &[], &flags);
    second.wait_ready();
    exercise(&second, Some(b"checkpointed"), b"after restart", false);
    second.stop();
    manager.stop();
    assert_eq!(check_placement(), binding);
}
