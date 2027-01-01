use super::*;

fn actor(user: &str, roles: &[Name]) -> Access {
    let id = bson::Binary {
        subtype: bson::spec::BinarySubtype::Uuid,
        bytes: bson::Uuid::new().bytes().into(),
    };
    let login = identity::Login {
        name: Name::new("example", user),
        id,
    };
    Access {
        owner: Some(Owner::new(&login)),
        inherited: Graph::default().resolve(roles).unwrap(),
        ..Access::default()
    }
}

#[test]
fn namespace_patterns_respect_special_databases_and_system_collections() {
    let reader = actor("reader", &[Name::new("admin", "readAnyDatabase")]);
    assert!(reader.ns("example", "events", "find"));
    assert!(reader.ns("example", "system.js", "find"));
    assert!(!reader.ns("example", "system.users", "find"));
    assert!(!reader.ns("example", "system.profile", "find"));
    assert!(!reader.ns("local", "events", "find"));
    assert!(!reader.ns("config", "events", "find"));
    assert!(!reader.ns("example", "events", "insert"));
    let cluster = Resource::Cluster;
    assert!(!cluster.matches_namespace("admin", ""));
    let named = Resource::Namespace {
        db: String::new(),
        collection: "system.profile".into(),
    };
    assert!(named.matches_namespace("local", "system.profile"));
    assert!(!named.matches_namespace("local", "system.users"));
    let bucket = Resource::Buckets {
        db: Some("readings".into()),
        collection: "metrics".into(),
    };
    assert!(bucket.matches_namespace("readings", "system.buckets.metrics"));
    assert!(!bucket.matches_namespace("other", "system.buckets.metrics"));
    assert!(!bucket.matches_namespace("readings", "metrics"));
}

#[test]
fn maintenance_actions_distinguish_node_and_collection_scope() {
    let mut user = actor("maintenance", &[]);
    let target = doc! {"db": "reports", "collection": "items"};
    for (resource, action, allowed) in [
        (target.clone(), "compact", "compact"),
        (target, "reIndex", "reIndex"),
        (doc! {"cluster": true}, "compact", "autoCompact"),
    ] {
        let grant = doc! {"resource": resource, "actions":[action]};
        user.inherited.grants =
            privilege::Grant::parse(&[Bson::Document(grant)], "privileges").unwrap();
        for (cmd, name, db) in [
            (doc! {"compact":"items"}, "compact", "reports"),
            (doc! {"reIndex":"items"}, "reIndex", "reports"),
            (doc! {"autoCompact":true}, "autoCompact", "admin"),
        ] {
            assert_eq!(user.allows(&cmd, name, db), allowed == name);
        }
        assert!(!user.allows(&doc! {"compact":"other"}, "compact", "reports"));
    }
}

#[test]
fn query_stats_transformation_requires_an_additional_cluster_grant() {
    let basic = doc! {"aggregate":1,"pipeline":[{"$queryStats":{}}],"cursor":{}};
    let transformed = doc! {"aggregate":1,"pipeline":[{"$queryStats":{"transformIdentifiers":{
        "algorithm":"hmac-sha-256","hmacKey":Binary {
            subtype: bson::spec::BinarySubtype::from(8), bytes: vec![0;32],
        }
    }}}],"cursor":{}};
    let mut reader = actor("reader", &[]);
    assert!(!reader.allows(&basic, "aggregate", "admin"));
    assert!(!reader.allows(&transformed, "aggregate", "admin"));
    let grant = doc! {"resource":{"cluster":true},"actions":["queryStatsRead"]};
    reader.inherited.grants =
        privilege::Grant::parse(&[Bson::Document(grant)], "privileges").unwrap();
    assert!(reader.allows(&basic, "aggregate", "admin"));
    assert!(!reader.allows(&transformed, "aggregate", "admin"));
    let monitor = actor("metrics", &[Name::new("admin", "clusterMonitor")]);
    assert!(monitor.allows(&basic, "aggregate", "admin"));
    assert!(monitor.allows(&transformed, "aggregate", "admin"));
}

#[test]
fn nested_reads_outputs_and_write_options_have_independent_checks() {
    let writer = actor("writer", &[Name::new("example", "readWrite")]);
    let aggregate = |stage: Document| {
        writer.allows(
            &doc! {"aggregate":"events","pipeline":[stage],"cursor":{}},
            "aggregate",
            "example",
        )
    };
    assert!(aggregate(doc! {"$out":"out"}));
    assert!(aggregate(doc! {"$merge":{"into":"out"}}));
    assert!(!aggregate(
        doc! {"$merge":{"into":{"db":"elsewhere","coll":"out"}}}
    ));
    assert!(!aggregate(doc! {"$out":{"db":"elsewhere","coll":"out"}}));
    assert!(!aggregate(
        doc! {"$lookup":{"from":{"db":"local","coll":"oplog.rs"},"as":"x","pipeline":[]}}
    ));
    assert!(!aggregate(
        doc! {"$facet":{"a":[{"$lookup":{"from":"events","pipeline":[{"$unionWith":"system.profile"}],"as":"x"}}]}}
    ));
    assert!(writer.write("example", "events", "update", true, false));
    assert!(!writer.write("example", "events", "insert", false, true));
    assert!(!writer.write("another", "events", "delete", false, false));
    assert!(!writer.allows(&doc! {"unexpected":1}, "unexpected", "example"));
    let manager = actor("manager", &[Name::new("example", "userAdmin")]);
    assert!(manager.allows(
        &doc! {"createUser":"c","roles":["read"]},
        "createUser",
        "example"
    ));
    assert!(!manager.allows(
        &doc! {"createUser":"c","roles":[{"db":"admin","role":"root"}]},
        "createUser",
        "example"
    ));
    assert!(!manager.allows(
        &doc! {"updateUser":"c","roles":["read"]},
        "updateUser",
        "example"
    ));
}

#[test]
fn operation_scope_binds_uids_and_cursor_owners_and_restores_prior_identity() {
    let roles = [Name::new("example", "read")];
    let a = actor("a", &roles);
    let b = actor("b", &roles);
    let first = a.owner.clone();
    let second = b.owner.clone();
    let find = doc! {"find":"events","$db":"example"};
    let before = uid();
    let scope = a.enter(&find, "find", None).unwrap();
    let id = uid();
    assert_ne!(before, id);
    let catalog = Catalog::capture();
    assert!(continuation(first.as_ref(), &find, &catalog).is_ok());
    assert!(continuation(second.as_ref(), &find, &catalog).is_err());
    assert!(!may_observe(second.as_ref(), true));
    assert!(!may_kill(second.as_ref(), "example", "events"));
    {
        let _second = b.enter(&find, "find", None).unwrap();
        assert!(check_session(&id).is_err());
        assert!(!own_session(&id));
        assert!(!may_observe(first.as_ref(), false));
        assert!(continuation(first.as_ref(), &find, &catalog).is_err());
    }
    assert_eq!(uid(), id);
    {
        let _recreated = actor("a", &roles).enter(&find, "find", None).unwrap();
        // The externally visible user digest is name based. Cursor
        // ownership also requires the stored account UUID.
        assert_eq!(uid(), id);
        assert!(continuation(first.as_ref(), &find, &catalog).is_err());
    }
    drop(scope);
    assert_eq!(uid(), before);
    assert!(owner().is_none());
}

#[test]
fn expanded_operation_filters_and_interrupts_respect_owner_visibility() -> Result<()> {
    // client.operation_own / client.operation_all. A filter can narrow the
    // caller's inventory, but it cannot reveal another principal's work.
    use crate::operation;
    use std::sync::atomic::Ordering;
    let registry = operation::Registry::new("local".into());
    let writer = registry.connect(41, None)?;
    let observer = registry.connect(82, None)?;
    let active = writer.begin(&doc! {"insert":"stations","$db":"weather"})?;
    operation::set_owner(actor("writer", &[]).owner);
    let token = operation::current_token().unwrap();
    let run = |role: &str, cmd: Document| {
        let name = cmd.keys().next().unwrap().as_str().unwrap();
        let _request = observer.begin(&cmd)?;
        let _auth = actor("observer", &[Name::new("admin", role)]).enter(&cmd, name, None)?;
        operation::set_owner(owner());
        crate::operation_command::execute(&cmd, None, false, name, false)
    };
    let inspect = |all: bool, own: bool, filter: Document| -> Result<Vec<Bson>> {
        let mut cmd = doc! {"currentOp":1,"$db":"admin","$all":all,"$ownOps":own};
        cmd.extend(filter);
        Ok(run("clusterMonitor", cmd)?
            .get_array("inprog")
            .unwrap()
            .clone())
    };
    let other = doc! {"ns":"weather.stations"};
    assert!(inspect(true, true, other.clone())?.is_empty());
    let visible = inspect(true, false, other)?;
    assert_eq!(visible.len(), 1);
    let id = visible[0].as_document().unwrap().get_i32("opid").unwrap();
    let kill = doc! {"killOp":1,"op":id,"$db":"admin"};
    assert_eq!(run("clusterMonitor", kill.clone()).unwrap_err().code, 13);
    run("hostManager", kill.clone())?;
    assert_eq!(token.load(Ordering::Acquire), 0);
    run("clusterAdmin", kill)?;
    assert_eq!(token.load(Ordering::Acquire), 11601);
    drop(active);
    let idle = doc! {"active":false};
    assert!(inspect(false, false, idle.clone())?.is_empty());
    assert!(inspect(true, true, idle.clone())?.is_empty());
    let visible = inspect(true, false, idle)?;
    assert_eq!(visible.len(), 1);
    assert_eq!(
        visible[0].as_document().unwrap().get_i32("connectionId"),
        Ok(41)
    );
    Ok(())
}

#[test]
fn stale_localhost_exception_is_rechecked_in_the_write_transaction() {
    let store = Store::in_memory().unwrap();
    let mut worker = store.attach_worker().unwrap();
    let bootstrap = || Access {
        localhost: true,
        ..Access::default()
    };
    let create = doc! {"createUser":"first","$db":"admin","roles":["root"]};
    let _stale = bootstrap().enter(&create, "createUser", None).unwrap();
    let user = Name::new("admin", "first");
    store
        .transaction(&mut worker, |tx| {
            tx.save_user(&user, Some(&doc! {"user":"first"}))
        })
        .unwrap();
    let second = Name::new("admin", "second");
    let result = store.transaction(&mut worker, |tx| {
        tx.save_user(&second, Some(&doc! {"user":"second"}))
    });
    assert_eq!(result.unwrap_err().code, 13);
    assert!(store
        .read_transaction(&mut worker, |tx| tx.user(&second))
        .unwrap()
        .is_none());
}

#[test]
fn localhost_exception_depends_on_socket_and_first_account_state() {
    use crate::{
        document::{Context, Engine},
        startup::Startup,
    };
    let startup = Startup::parse(
        ["mako-mongodb", "--dbpath", "unused", "--auth"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    )
    .unwrap()
    .unwrap();
    let engine = Engine::with_startup(Store::in_memory().unwrap(), startup);
    let mut ctx = Context::new(engine).unwrap();
    let admin = doc! {"createUser":"first","roles":["root"],"pwd":"example-only","$db":"admin"};
    let local = "127.0.0.1:27017".parse().unwrap();
    let remote = "192.0.2.1:52112".parse().unwrap();
    let mut hello = doc! {"hello":1,"client":{
        "driver":{"name":"test","version":"1"}, "os":{"type":"unknown"},
        "address":"127.0.0.1"
    },"$db":"admin"};
    ctx.authentication.socket(remote, local);
    assert_eq!(ctx.execute(&hello, 1).get_f64("ok"), Ok(1.0));
    assert_eq!(ctx.execute(&admin, 1).get_i32("code"), Ok(13));
    ctx.authentication.socket(local, local);
    assert_eq!(ctx.execute(&admin, 1).get_f64("ok"), Ok(1.0));
    assert_eq!(ctx.execute(&admin, 1).get_i32("code"), Ok(13));
    hello.remove("client");
    hello.insert("saslSupportedMechs", "admin.first");
    assert_eq!(
        ctx.execute(&hello, 1)
            .get_array("saslSupportedMechs")
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        ctx.execute(&doc! {"find":"visible","$db":"example"}, 1)
            .get_i32("code"),
        Ok(13)
    );
}

#[test]
fn shard_analysis_requires_both_grants_on_the_target_namespace() {
    let analysis = Name::new("example", "enableSharding");
    let read = Name::new("example", "read");
    let other = Name::new("other", "read");
    let allowed = |roles: &[Name]| {
        actor("analyst", roles).allows(
            &doc! {"analyzeShardKey":"example.events","key":{"region":1}},
            "analyzeShardKey",
            "admin",
        )
    };
    assert!(!allowed(std::slice::from_ref(&analysis)));
    assert!(!allowed(std::slice::from_ref(&read)));
    assert!(!allowed(&[analysis.clone(), other]));
    assert!(allowed(&[analysis, read]));
}
