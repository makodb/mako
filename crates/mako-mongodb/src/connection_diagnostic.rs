//! Build metadata and diagnostics for the current connection.
use crate::{administrative::Request, error::Result, parameters::Parameters, request_metadata};
use bson::{doc, Document};

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        name,
        "buildInfo"
            | "buildinfo"
            | "connectionStatus"
            | "whatsmyuri"
            | "listCommands"
            | "getCmdLineOpts"
            | "getParameter"
            | "setParameter"
    )
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    has_document_sequences: bool,
    name: &str,
    parameters: &Parameters,
) -> Result<Document> {
    let name = if name == "buildinfo" {
        "buildInfo"
    } else {
        name
    };
    let request = Request::parse(
        command,
        raw,
        name,
        matches!(
            name,
            "buildInfo" | "whatsmyuri" | "listCommands" | "testVersion2"
        ) && has_document_sequences,
    )?;
    let fields = &request.fields;
    let mut privileges = false;
    if matches!(name, "connectionStatus" | "getCmdLineOpts") {
        let mut seen = std::collections::HashSet::new();
        for field in fields.0.iter().skip(1) {
            let key = field.name.as_str();
            if key.is_some_and(|key| request_metadata::FIELDS.contains(&key)) {
                continue;
            }
            if name != "connectionStatus" || key != Some("showPrivileges") {
                return Err(crate::ddl_request::unknown(name, &field.name));
            }
            if field.is_null() {
                continue;
            }
            let value = crate::write_concern::safe_bool(
                "connectionStatus.showPrivileges",
                &field.value,
                "bool, long, double, decimal, int",
            )?;
            field.check_duplicate(&mut seen, name)?;
            privileges = value.unwrap_or(false);
        }
    }
    if request.help_requested()? {
        let text = match name {
            "buildInfo" => "get version #, etc.\n{ buildinfo:1 }",
            "whatsmyuri" => "{whatsmyuri:1}",
            "listCommands" => "get a list of all db commands",
            "getParameter" | "setParameter" => &crate::parameters::help(name),
            _ => "no help defined",
        };
        return Ok(doc! {"help":format!("help for: {name} {text}"),"ok":1.0});
    }
    request.options(matches!(
        name,
        "getCmdLineOpts" | "getParameter" | "setParameter"
    ))?;
    if name == "buildInfo" {
        return Ok(build_info());
    }
    if name == "testVersion2" {
        // The test command is outside Stable API V1. Request::parse has
        // already enforced strict mode and validated the supplied API flags.
        let mut reply = Document::new();
        for key in ["apiVersion", "apiStrict", "apiDeprecationErrors"] {
            if let Some(value) = request.metadata.command.get(key) {
                reply.insert(key, value.clone());
            }
        }
        reply.insert("ok", 1.0);
        return Ok(reply);
    }
    if name == "whatsmyuri" {
        return Ok(doc! {"you":crate::operation::client_address()?,"ok":1.0});
    }
    if name == "listCommands" {
        if crate::router::active() {
            return Ok(crate::router::catalog::listing());
        }
        return Ok(crate::command_listing::response(
            parameters.sessions.enable_test_commands,
        ));
    }
    if name == "getParameter" {
        return parameters.get(&request.metadata.command);
    }
    if name == "setParameter" {
        return parameters.set(fields);
    }
    if name == "getCmdLineOpts" {
        return Ok(parameters
            .startup
            .clone()
            .unwrap_or_else(|| doc! {"argv":[],"parsed":{},"ok":1.0}));
    }
    // The document engine fills these arrays from the connection's current
    // user record when a client has authenticated.
    let mut info = doc! {"authenticatedUsers":[],"authenticatedUserRoles":[]};
    if privileges {
        info.insert("authenticatedUserPrivileges", bson::Bson::Array(Vec::new()));
    }
    Ok(doc! {"authInfo":info,"ok":1.0})
}

pub(crate) const VERSION: &str = concat!("8.0.0-mako-", env!("CARGO_PKG_VERSION"));

fn build_info() -> Document {
    doc! {
        "version":VERSION,
        "gitVersion":env!("MAKO_MONGODB_BUILD_REVISION"),
        "modules":[],
        "allocator":"system",
        "javascriptEngine":"QuickJS",
        "sysInfo":env!("MAKO_MONGODB_BUILD_TARGET"),
        "versionArray":[8,0,0,0],
        "openssl":{},
        "buildEnvironment":{
            "target_arch":std::env::consts::ARCH,
            "target_os":std::env::consts::OS,
            "target":env!("MAKO_MONGODB_BUILD_TARGET"),
            "rustc":env!("MAKO_MONGODB_BUILD_RUSTC"),
            "makoVersion":env!("CARGO_PKG_VERSION"),
            "tlsLibrary":"rustls",
            "mongodbCompatibilityVersion":"8.0",
        },
        "bits":usize::BITS as i32,
        "debug":cfg!(debug_assertions),
        "maxBsonObjectSize":crate::MAX_BSON_BYTES as i32,
        "storageEngines":["sto-rocksdb"],
        "ok":1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn unhex(s: &str) -> Vec<u8> {
        s.as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
    fn normalize(mut reply: Document) -> Document {
        if reply.contains_key("versionArray") {
            for key in reply.keys().cloned().collect::<Vec<_>>() {
                if !matches!(
                    key.as_str(),
                    Some("bits") | Some("maxBsonObjectSize") | Some("ok")
                ) {
                    reply.insert(key, "<implementation-specific>");
                }
            }
        }
        reply
    }
    #[test]
    fn diagnostic_contracts_match_reference() {
        let mut differences = Vec::new();
        let mut count = 0;
        for line in crate::test_fixture("connection_diagnostics.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let (command, expected) = line.split_once('\t').unwrap();
            let bytes = unhex(command);
            let command = crate::codec::decode(&bytes).unwrap();
            let name = command
                .keys()
                .next()
                .unwrap()
                .as_str()
                .expect("fixture command name");
            let actual = execute(&command, Some(&bytes), false, name, &Parameters::default())
                .unwrap_or_else(|error| error.response());
            let expected = crate::codec::decode(&unhex(expected)).unwrap();
            if crate::codec::encode(&normalize(actual.clone())).unwrap()
                != crate::codec::encode(&normalize(expected.clone())).unwrap()
            {
                differences.push(format!(
                    "case {count}: {command:?}\nactual {actual:?}\nexpected {expected:?}"
                ));
            }
            count += 1;
        }
        assert!(
            differences.is_empty(),
            "{} mismatches:\n{}",
            differences.len(),
            differences.join("\n")
        );
        assert_eq!(count, 1611);
    }

    #[test]
    fn startup_envelopes_match_reference() {
        let mut count = 0;
        let mut differences = Vec::new();
        let startup = doc! {"argv":["mako-mongodb","--dbpath","data"],"parsed":{"storage":{"dbPath":"data"}},"ok":1.0};
        for line in include_str!("../tests/fixtures/get_cmd_line_opts.tsv").lines() {
            let (encoded, expected) = line.split_once('\t').unwrap();
            let bytes = unhex(encoded);
            let command = crate::codec::decode(&bytes).unwrap();
            let actual = execute(
                &command,
                Some(&bytes),
                false,
                "getCmdLineOpts",
                &Parameters::new(Default::default(), Some(startup.clone()), true),
            )
            .unwrap_or_else(|error| error.response());
            let matches = if expected == "startup" {
                actual == startup
                    || (command.contains_key("maxTimeMS") && actual.get_i32("code") == Ok(50))
            } else {
                crate::codec::encode(&actual).unwrap() == unhex(expected)
            };
            if !matches {
                differences.push(format!("{count}: {command:?} -> {actual:?}"));
            }
            count += 1;
        }
        assert_eq!(count, 537);
        assert!(
            differences.is_empty(),
            "{} mismatches: {:?}",
            differences.len(),
            &differences[..differences.len().min(4)]
        );
    }

    #[test]
    fn command_listing_envelopes_match_reference() {
        let mut count = 0;
        for line in include_str!("../tests/fixtures/list_commands.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let (encoded, expected) = line.split_once('\t').unwrap();
            let bytes = unhex(encoded);
            let command = crate::codec::decode(&bytes).unwrap();
            let actual = execute(
                &command,
                Some(&bytes),
                false,
                "listCommands",
                &Parameters::default(),
            )
            .unwrap_or_else(|error| error.response());
            if expected == "catalog" {
                let timed = matches!(command.get("maxTimeMS"), Some(bson::Bson::Int32(value)) if *value > 0)
                    || matches!(command.get("maxTimeMS"), Some(bson::Bson::Int64(value)) if *value > 0);
                if timed && actual.get_i32("code") == Ok(50) {
                    assert_eq!(
                        actual,
                        doc! {"ok":0.0,"errmsg":"operation exceeded time limit",
                        "code":50,"codeName":"MaxTimeMSExpired"}
                    );
                } else {
                    assert_eq!(actual.get_f64("ok"), Ok(1.0), "case {count}: {actual:?}");
                    assert_eq!(actual, crate::command_listing::response(false));
                }
            } else {
                assert_eq!(
                    crate::codec::encode(&actual).unwrap(),
                    unhex(expected),
                    "case {count}: {command:?}, actual: {actual:?}"
                );
            }
            count += 1;
        }
        assert_eq!(count, 537);
        let request = doc! {"listCommands":1,"$db":"admin"};
        let mut parameters = Parameters::default();
        let ordinary = execute(&request, None, false, "listCommands", &parameters).unwrap();
        parameters.sessions.enable_test_commands = true;
        let mut testing = execute(&request, None, false, "listCommands", &parameters).unwrap();
        let commands = testing.get_document_mut("commands").unwrap();
        assert!(commands.contains_key("collMod"));
        assert!(commands.contains_key("dbHash"));
        assert!(commands.contains_key("validate"));
        assert!(commands.contains_key("validateDBMetadata"));
        assert!(commands.remove("refreshLogicalSessionCacheNow").is_some());
        assert!(commands.remove("configureFailPoint").is_some());
        let probe = commands.get_document("testVersion2").unwrap();
        assert_eq!(
            probe.get_array("apiVersions").unwrap()[0].as_str(),
            Some("2")
        );
        commands.remove("testVersion2");
        assert_eq!(ordinary, testing);
    }

    #[test]
    fn test_version_probe_requires_test_commands_and_obeys_stable_api() {
        use crate::document::{Context, Engine};
        use crate::session_options::Options;
        use crate::storage::Store;

        let context = |options| {
            Context::new(Engine::with_session_options(
                Store::in_memory().unwrap(),
                options,
            ))
            .unwrap()
        };
        let mut ordinary = context(Options::default());
        let mut options = Options::default();
        options.set_parameter("enableTestCommands=1").unwrap();
        let mut testing = context(options);
        let mut probe =
            doc! {"testVersion2":1, "$db":"example", "apiVersion":"1", "apiStrict":true};
        assert_eq!(ordinary.execute(&probe, 1).get_i32("code"), Ok(59));
        let strict = testing.execute(&probe, 1);
        assert_eq!(strict.get_i32("code"), Ok(323));
        assert_eq!(strict.get_str("codeName"), Ok("APIStrictError"));
        assert!(strict
            .get_str("errmsg")
            .unwrap()
            .contains("command testVersion2 is not in API Version 1"));

        probe.insert("apiStrict", false);
        assert_eq!(
            testing.execute(&probe, 1),
            doc! {"apiVersion":"1", "apiStrict":false, "ok":1.0}
        );
        probe.insert("apiVersion", "2");
        assert_eq!(testing.execute(&probe, 1).get_i32("code"), Ok(322));
    }

    #[test]
    fn remote_address_contracts_match_reference() {
        let registry = crate::operation::Registry::new("test".into());
        let connection = registry.connect(1, Some("127.0.0.1:27017".into())).unwrap();
        let mut count = 0;
        for line in include_str!("../tests/fixtures/whatsmyuri.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let (command, expected) = line.split_once('\t').unwrap();
            let bytes = unhex(command);
            let command = crate::codec::decode(&bytes).unwrap();
            let _scope = connection.begin(&command).unwrap();
            let mut actual = execute(
                &command,
                Some(&bytes),
                false,
                "whatsmyuri",
                &Parameters::default(),
            )
            .unwrap_or_else(|error| error.response());
            if actual.contains_key("you") {
                assert_eq!(actual.get_str("you"), Ok("127.0.0.1:27017"));
                actual.insert("you", "<observed-client-address>");
            }
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                unhex(expected),
                "case {count}: {command:?}, actual: {actual:?}"
            );
            count += 1;
        }
        assert_eq!(count, 537);
    }

    #[test]
    fn server_parameters_match_reference() {
        let parameters = Parameters::default();
        let mut differences = Vec::new();
        let rows = include_str!("../tests/fixtures/parameters.tsv").lines();
        assert_eq!(rows.clone().count(), 473);
        for (i, line) in rows.enumerate() {
            let (command, expected) = line.split_once('\t').unwrap();
            let bytes = unhex(command);
            let command = crate::codec::decode(&bytes).unwrap();
            let name = command.keys().next().unwrap().as_str().unwrap();
            let actual = execute(&command, Some(&bytes), false, name, &parameters)
                .unwrap_or_else(|error| error.response());
            if crate::codec::encode(&actual).unwrap() != unhex(expected) {
                differences.push(format!("{i}: {actual:?}"));
            }
        }
        assert!(
            differences.is_empty(),
            "{} differences: {:?}",
            differences.len(),
            &differences[..differences.len().min(5)]
        );
    }

    #[test]
    fn remote_address_tracks_the_active_connection_scope() {
        let registry = crate::operation::Registry::new("test".into());
        let first = registry.connect(1, Some("127.0.0.1:32001".into())).unwrap();
        let second = registry.connect(2, Some("[::1]:32002".into())).unwrap();
        let command = doc! {"whatsmyuri":1,"$db":"admin"};
        let _first_scope = first.begin(&command).unwrap();
        assert_eq!(
            crate::operation::client_address().unwrap(),
            "127.0.0.1:32001"
        );
        {
            let _second_scope = second.begin(&command).unwrap();
            assert_eq!(crate::operation::client_address().unwrap(), "[::1]:32002");
        }
        assert_eq!(
            crate::operation::client_address().unwrap(),
            "127.0.0.1:32001"
        );
    }
}
