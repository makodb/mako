use super::*;
use crate::document::{Context, Engine};

fn run(ctx: &mut Context, mut cmd: Document) -> Document {
    if !cmd.contains_key("$db") {
        cmd.insert("$db", "tenant");
    }
    let reply = ctx.execute(&cmd, 1);
    assert_eq!(reply.get_f64("ok"), Ok(1.0), "{cmd:?} {reply:?}");
    reply
}

#[test]
fn sasl_challenges_are_bounded_and_owned_by_one_connection() {
    use bson::{spec::BinarySubtype, Binary};
    let mut ctx = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
    run(
        &mut ctx,
        doc! {"createUser":"reader","roles":[],"pwd":"example-only"},
    );
    let binary = |bytes| Binary {
        subtype: BinarySubtype::Generic,
        bytes,
    };
    let mut start = doc! {"saslStart":1,"mechanism":"SCRAM-SHA-256",
    "payload":binary(b"n,,n=reader,r=examplenonce12345678".to_vec())};
    let step =
        doc! {"saslContinue":1,"conversationId":1,"payload":binary(Vec::new()),"$db":"tenant"};
    let challenge = run(&mut ctx, start.clone());
    assert!(!challenge.get_bool("done").unwrap());
    assert_eq!(ctx.execute(&step, 2).get_i32("code"), Ok(17));
    assert_eq!(ctx.execute(&step, 1).get_i32("code"), Ok(17));
    let other = run(&mut ctx, start.clone());
    assert_ne!(challenge.get("payload"), other.get("payload"));
    assert_eq!(ctx.execute(&step, 1).get_i32("code"), Ok(18));
    assert_eq!(ctx.execute(&step, 1).get_i32("code"), Ok(17));
    start.insert("payload", binary(vec![b'x'; exchange::MAX_PAYLOAD + 1]));
    start.insert("$db", "tenant");
    assert_eq!(ctx.execute(&start, 1).get_i32("code"), Ok(18));
    assert_eq!(ctx.execute(&step, 1).get_i32("code"), Ok(17));
    let status = run(&mut ctx, doc! {"connectionStatus":1});
    assert!(status
        .get_document("authInfo")
        .unwrap()
        .get_array("authenticatedUsers")
        .unwrap()
        .is_empty());
}

#[test]
fn long_inheritance_and_shared_ancestors_are_iterative() {
    let store = Store::in_memory().unwrap();
    {
        let mut worker = store.attach_worker().unwrap();
        store.transaction(&mut worker,|tx|{
            for n in 0..1024{
                let role=Name::new("tenant",&format!("r{n}"));
                let parent=if n==0{"read".into()}else{format!("r{}",n-1)};
                tx.save_role(&role,Some(&doc!{"role":&role.name,"db":"tenant","roles":[{"role":parent,"db":"tenant"}],"privileges":[],"authenticationRestrictions":[]}))?;
            }
            Ok(())
        }).unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                let graph = Graph::load(tx)?;
                let result =
                    graph.resolve(&[Name::new("tenant", "r1023"), Name::new("tenant", "r65")])?;
                assert_eq!(result.roles.len(), 1025);
                assert_eq!(result.grants.len(), 2);
                Ok(())
            })
            .unwrap();
    }
    let mut ctx = Context::new(Engine::new(store)).unwrap();
    let err = ctx.execute(
        &doc! {"grantRolesToRole":"r0","roles":["r1023"],"$db":"tenant"},
        1,
    );
    assert_eq!(err.get_i32("code"), Ok(49));
    let first = run(&mut ctx, doc! {"rolesInfo":"r0"});
    assert_eq!(
        first.get_array("roles").unwrap()[0]
            .as_document()
            .unwrap()
            .get_array("roles")
            .unwrap(),
        &vec![Bson::Document(doc! {"role":"read","db":"tenant"})]
    );
}

#[test]
fn cross_database_role_cleanup_is_atomic_and_durable() {
    let dir = tempfile::tempdir().unwrap();
    let member = Name::new("tenant", "user");
    let parent = Name::new("admin", "shared");
    {
        let store = Store::open(dir.path()).unwrap();
        {
            let mut ctx = Context::new(Engine::new(store.clone())).unwrap();
            run(
                &mut ctx,
                doc! {"createRole":"user","roles":["read"],"privileges":[]},
            );
            run(
                &mut ctx,
                doc! {"createRole":"shared","roles":[member.role()],"privileges":[],"$db":"admin"},
            );
        }
        let mut worker = store.attach_worker().unwrap();
        let rejected = store.transaction(&mut worker, |tx| -> Result<()> {
            let graph = Graph::load(tx)?;
            graph.apply(
                tx,
                "dropRole",
                Change {
                    name: member.clone(),
                    roles: None,
                    grants: None,
                    restrictions: None,
                },
            )?;
            Err(Error::bad_value(
                "roll back the role and reference deletions",
            ))
        });
        assert!(rejected.is_err());
    }
    {
        let store = Store::open(dir.path()).unwrap();
        let mut ctx = Context::new(Engine::new(store.clone())).unwrap();
        let info = run(&mut ctx, doc! {"rolesInfo":parent.role()});
        let found = info.get_array("roles").unwrap()[0].as_document().unwrap();
        assert_eq!(found.get_array("roles").unwrap().len(), 1);
        assert_eq!(found.get_array("inheritedRoles").unwrap().len(), 2);
        run(&mut ctx, doc! {"dropAllRolesFromDatabase":1});
    }
    let mut ctx = Context::new(Engine::new(Store::open(dir.path()).unwrap())).unwrap();
    let info = run(
        &mut ctx,
        doc! {"rolesInfo":[parent.role(),member.role()],"showPrivileges":true},
    );
    let roles = info.get_array("roles").unwrap();
    assert_eq!(roles.len(), 1);
    assert!(roles[0]
        .as_document()
        .unwrap()
        .get_array("roles")
        .unwrap()
        .is_empty());
    assert!(roles[0]
        .as_document()
        .unwrap()
        .get_array("inheritedPrivileges")
        .unwrap()
        .is_empty());
}

#[test]
fn startup_credential_policy_survives_connection_changes_and_rejects_bad_values() {
    let startup = |setting: &str| {
        crate::startup::Startup::parse(
            [
                "mako-mongodb",
                "--dbpath",
                "test",
                "--setParameter",
                setting,
            ]
            .map(str::to_owned)
            .to_vec(),
        )
    };
    for k in [
        "scramIterationCount=4999",
        "scramSHA256IterationCount=-1",
        "scramSHA256IterationCount=5.5",
        "authenticationMechanisms=unknown",
    ] {
        assert!(startup(k).is_err());
    }
    let config = startup("authenticationMechanisms=SCRAM-SHA-256")
        .unwrap()
        .unwrap();
    let engine = Engine::with_startup(Store::in_memory().unwrap(), config);
    let mut ctx = Context::new(engine.clone()).unwrap();
    run(
        &mut ctx,
        doc! {"createUser":"reader","pwd":"example-only","roles":[]},
    );
    for id in [1, 2, 3, 1] {
        let hello = ctx.execute(
            &doc! {"hello":1,"saslSupportedMechs":"tenant.reader","$db":"admin"},
            id,
        );
        assert_eq!(
            hello.get_array("saslSupportedMechs").unwrap(),
            &vec![Bson::from("SCRAM-SHA-256")]
        );
        let rejected = ctx.execute(
            &doc! {"saslStart":1,"mechanism":"SCRAM-SHA-1","payload":"","$db":"tenant"},
            id,
        );
        assert_eq!(rejected.get_i32("code"), Ok(334));
    }
    let snapshot = engine.authentication().status();
    assert_eq!(snapshot.get_i64("saslSupportedMechsReceived"), Ok(4));
    assert!(!snapshot
        .get_document("mechanisms")
        .unwrap()
        .contains_key("SCRAM-SHA-1"));
}

#[test]
fn iteration_settings_are_scoped_to_an_engine_and_existing_verifiers_are_stable() {
    let settings = Settings::default();
    let other = Settings::default();
    let name = Name::new("tenant", "reader");
    let derive =
        || credentials::derive(&name, Some("example-only"), true, None, &settings).unwrap();
    let first = derive();
    settings
        .set("scramIterationCount", &Bson::Int32(5500))
        .unwrap();
    settings
        .set("scramSHA256IterationCount", &Bson::Double(6201.7))
        .unwrap();
    let second = derive();
    for (mechanism, old, new) in [("SCRAM-SHA-1", 10000, 5500), ("SCRAM-SHA-256", 15000, 6201)] {
        assert_eq!(
            first
                .get_document(mechanism)
                .unwrap()
                .get_i32("iterationCount"),
            Ok(old)
        );
        assert_eq!(
            second
                .get_document(mechanism)
                .unwrap()
                .get_i32("iterationCount"),
            Ok(new)
        );
        assert_eq!(
            other.iterations(credentials::Mechanism::parse(mechanism).unwrap()),
            old as u32
        );
    }
}
