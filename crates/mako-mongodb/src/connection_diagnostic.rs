//! Build metadata and the current unauthenticated connection's identity.
use crate::{
    error::{Error, Result},
    parameters::Parameters,
    read_metadata,
    request_fields::Fields,
    request_metadata,
};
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
    let fields = match raw {
        Some(bytes) => Fields::raw(
            bson::RawDocument::from_bytes(bytes)
                .map_err(|error| Error::bad_value(error.to_string()))?,
        )?,
        None => Fields::borrowed(command),
    };
    let name = if name == "buildinfo" {
        "buildInfo"
    } else {
        name
    };
    let request = request_metadata::parse(&fields)?;
    request_metadata::api(&request.command)?;
    if request.command.get_bool("apiStrict") == Ok(true) {
        return Err(Error::new(323,"APIStrictError",format!("Provided apiStrict:true, but the command {name} is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api.")));
    }
    if let Some(field) = fields
        .0
        .iter()
        .find(|field| field.name == "$readPreference")
    {
        read_metadata::read_preference_field(field)?;
    }
    if matches!(name, "buildInfo" | "whatsmyuri" | "listCommands") && has_document_sequences {
        return Err(Error::new(
            40472,
            "Location40472",
            format!("The {name} command does not support document sequences."),
        ));
    }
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
    request.session.validate(name)?;
    request_metadata::validate_database(&request.database)?;
    if crate::distinct::help_requested(&request.command)? {
        let text = match name {
            "buildInfo" => "get version #, etc.\n{ buildinfo:1 }",
            "whatsmyuri" => "{whatsmyuri:1}",
            "listCommands" => "get a list of all db commands",
            "getParameter" | "setParameter" => &crate::parameters::help(name),
            _ => "no help defined",
        };
        return Ok(doc! {"help":format!("help for: {name} {text}"),"ok":1.0});
    }
    if matches!(name, "getCmdLineOpts" | "getParameter" | "setParameter")
        && request.database != b"admin"
    {
        return Err(Error::new(
            13,
            "Unauthorized",
            format!("{name} may only be run against the admin database."),
        ));
    }
    let deadline = read_metadata::deadline(&request.command)?;
    if let Some(field) = request_metadata::optional_field(&fields, "readConcern") {
        read_metadata::read_concern_ordered(&field.document("readConcern")?, name)?;
    }
    if request.command.contains_key("writeConcern") {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "Command does not support writeConcern",
        ));
    }
    read_metadata::check_deadline(deadline)?;
    if name == "buildInfo" {
        return Ok(build_info());
    }
    if name == "whatsmyuri" {
        return Ok(doc! {"you":crate::operation::client_address()?,"ok":1.0});
    }
    if name == "listCommands" {
        return Ok(crate::command_listing::response(
            parameters.sessions.enable_test_commands,
        ));
    }
    if name == "getParameter" {
        return parameters.get(&request.command);
    }
    if name == "setParameter" {
        return parameters.set(&fields);
    }
    if name == "getCmdLineOpts" {
        return Ok(parameters
            .startup
            .clone()
            .unwrap_or_else(|| doc! {"argv":[],"parsed":{},"ok":1.0}));
    }
    // Authentication is not enabled by this endpoint. These arrays describe
    // authenticated identities, not anonymous access granted by server policy.
    let mut info = doc! {"authenticatedUsers":[],"authenticatedUserRoles":[]};
    if privileges {
        info.insert("authenticatedUserPrivileges", bson::Bson::Array(Vec::new()));
    }
    Ok(doc! {"authInfo":info,"ok":1.0})
}

fn build_info() -> Document {
    doc! {
        "version":concat!("8.0.0-mako-",env!("CARGO_PKG_VERSION")),
        "gitVersion":env!("MAKO_MONGODB_BUILD_REVISION"),
        "modules":[],
        "allocator":"system",
        "javascriptEngine":"none",
        "sysInfo":env!("MAKO_MONGODB_BUILD_TARGET"),
        "versionArray":[8,0,0,0],
        "openssl":{},
        "buildEnvironment":{
            "target_arch":std::env::consts::ARCH,
            "target_os":std::env::consts::OS,
            "target":env!("MAKO_MONGODB_BUILD_TARGET"),
            "rustc":env!("MAKO_MONGODB_BUILD_RUSTC"),
            "makoVersion":env!("CARGO_PKG_VERSION"),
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
        for line in include_str!("../tests/fixtures/connection_diagnostics.tsv")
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
                    assert_eq!(actual.get_document("commands").unwrap().len(), 49);
                    assert_eq!(actual.len(), 2);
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
        assert!(commands.contains_key("dbHash"));
        assert!(commands.contains_key("validate"));
        assert!(commands.contains_key("validateDBMetadata"));
        assert!(commands.remove("refreshLogicalSessionCacheNow").is_some());
        assert_eq!(ordinary, testing);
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
        assert_eq!(rows.clone().count(), 217);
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
