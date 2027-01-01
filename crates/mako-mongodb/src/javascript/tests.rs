use super::*;
use crate::{
    document::{Context as Client, Engine},
    startup::Startup,
    storage::Store,
};
use bson::doc;

#[test]
fn no_host_bindings_or_global_state_across_commands() {
    let source = "function(){return ++globalThis.count || (globalThis.count=1)}";
    for _ in 0..2 {
        let _scope = Scope::enter(true);
        assert_eq!(call(source, &[]).unwrap(), Bson::Double(1.0));
        assert_eq!(call(source, &[]).unwrap(), Bson::Double(2.0));
        let globals = "function(){return [typeof db,typeof process,typeof std,typeof os,typeof require,typeof fetch,typeof Atomics,typeof SharedArrayBuffer]}";
        assert_eq!(
            call(globals, &[]).unwrap(),
            Bson::Array(vec![Bson::String("undefined".to_owned()); 8])
        );
        let _inner = Scope::enter(false);
        assert_eq!(call(source, &[]).unwrap_err().code, 31264);
    }
}

#[test]
fn failures_discard_heap_and_leave_the_next_evaluation_usable() {
    let _scope = Scope::enter(true);
    for (body, code) in [
        ("function(){return new ArrayBuffer(200 * 1024 * 1024)}", 139),
        (
            "function(){function loop(){return loop() + 1} return loop()}",
            139,
        ),
        ("function(){let d={};d.x=d;return d}", 17279),
        (
            "function(){let s='x'.repeat(10 * 1024 * 1024);return [s,s]}",
            10334,
        ),
        ("function(){return 1n}", 2),
    ] {
        assert_eq!(call(body, &[]).unwrap_err().code, code, "{body}");
        assert_eq!(call("return 17", &[]).unwrap(), Bson::Double(17.0));
    }
}

#[test]
fn indirect_cycles_reach_the_bson_depth_limit() {
    let _scope = Scope::enter(true);
    let cycle = "function(){const root = {links: []}; root.links.push(root); return root}";
    assert_eq!(call(cycle, &[]).unwrap_err().code, 17279);
    assert_eq!(call("return 43", &[]).unwrap(), Bson::Double(43.0));
}

#[test]
fn field_names_and_bson_code_are_data() {
    let _scope = Scope::enter(true);
    let body =
        "function(x){return [Object.keys(x), x.__proto__.value, typeof globalThis.called, x.code]}";
    let source = Bson::JavaScriptCode("globalThis.called=true".to_owned());
    let doc = doc! {"__proto__":{"value":3},"code":source.clone(),"constructor":1,"x.y":2};
    let result = call(body, &[Bson::Document(doc)]).unwrap();
    assert_eq!(
        result,
        bson::bson!([
            ["__proto__", "code", "constructor", "x.y"],
            3.0,
            "undefined",
            source
        ])
    );
}

fn aggregate(body: &str) -> Document {
    doc! {"aggregate":"c","pipeline":[{"$project":{"x":{"$function":{"body":body,"args":[],"lang":"js"}}}}],"cursor":{},"$db":"test"}
}

#[test]
fn sleep_waits_synchronously_and_rejects_unbounded_arguments() {
    let _scope = Scope::enter(true);
    let start = Instant::now();
    assert!(matches("sleep(15) || true", &doc! {}).unwrap());
    assert!(start.elapsed() >= Duration::from_millis(15));
    for bad in ["-1", "0.1", "NaN", "Infinity", "2147483648", "'0'", ""] {
        let body = format!("sleep({bad}) || true");
        assert_eq!(matches(&body, &doc! {}).unwrap_err().code, 139, "{body}");
    }
    assert!(matches("sleep(0) || true", &doc! {}).unwrap());
}

#[test]
fn command_deadline_interrupts_execution_and_javascript_in_getters() {
    let mut client = Client::new(Engine::new(Store::in_memory().unwrap())).unwrap();
    client.execute(&doc! {"insert":"c","documents":[{"_id":1}],"$db":"test"}, 1);
    let forever = "function(){while(true) {}}";
    let accessor = "function(){return {get k(){while(true){}}}}";
    for mut command in [
        aggregate(forever),
        aggregate(accessor),
        doc! {"find":"c","filter":{"$where":forever},"$db":"test"},
        doc! {"find":"c","filter":{"$where":"function(){try{sleep(2147483647)}catch(e){}return true}"},"$db":"test"},
    ] {
        command.insert("maxTimeMS", 40);
        let started = Instant::now();
        let failed = client.execute(&command, 1);
        assert_eq!(failed.get_i32("code"), Ok(50), "{failed:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            client.execute(&aggregate("return 1"), 1).get_f64("ok"),
            Ok(1.0)
        );
    }
}

#[test]
fn disabled_engine_checks_predicates_at_parse_and_functions_at_execution() {
    let args = ["mako-mongodb", "--dbpath", "db", "--noscripting"];
    let options = Startup::parse(args.map(str::to_owned).to_vec())
        .unwrap()
        .unwrap();
    let mut client =
        Client::new(Engine::with_startup(Store::in_memory().unwrap(), options)).unwrap();
    let fun = aggregate("return 1");
    assert_eq!(client.execute(&fun, 1).get_f64("ok"), Ok(1.0));
    let query = doc! {"find":"c","filter":{"$where":"true"},"$db":"test"};
    assert_eq!(client.execute(&query, 1).get_i32("code"), Ok(6108304));
    client.execute(&doc! {"insert":"c","documents":[{"_id":1}],"$db":"test"}, 1);
    assert_eq!(client.execute(&fun, 1).get_i32("code"), Ok(31264));
    let opts = client.execute(&doc! {"getCmdLineOpts":1,"$db":"admin"}, 1);
    let security = opts
        .get_document("parsed")
        .unwrap()
        .get_document("security")
        .unwrap();
    assert_eq!(security.get_bool("javascriptEnabled"), Ok(false));
}
