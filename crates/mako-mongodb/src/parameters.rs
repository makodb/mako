//! Per-engine server parameters. Read a request's disk policy once before
//! building its plan so that an existing cursor keeps its original policy.
use crate::{
    error::{Error, Result},
    request_fields::Fields,
    request_metadata,
    session_options::Options,
};
use bson::{doc, Bson, Document};
use std::sync::atomic::{AtomicBool, Ordering};

const DISK: &str = "allowDiskUseByDefault";
const FCV: &str = "featureCompatibilityVersion";
const NAMES: [&str; 13] = [
    DISK,
    "authenticationMechanisms",
    "disableLogicalSessionCacheRefresh",
    "enableLocalhostAuthBypass",
    "enableTestCommands",
    FCV,
    "localLogicalSessionTimeoutMinutes",
    "logicalSessionRefreshMillis",
    "maxSessions",
    "scramIterationCount",
    "scramSHA256IterationCount",
    "sslMode",
    "tlsMode",
];

fn runtime(name: &str) -> bool {
    matches!(
        name,
        DISK | "scramIterationCount" | "scramSHA256IterationCount" | "sslMode" | "tlsMode"
    )
}

fn startup(name: &str) -> bool {
    !matches!(name, FCV | "sslMode" | "tlsMode")
}

pub(crate) fn help(name: &str) -> String {
    let mut text = if name == "getParameter" {
        "get administrative option(s)\nexample:\n{ getParameter:1, allowDiskUseByDefault:1 }\npass a document as the value for getParameter to request options\nexample:\n{ getParameter:{showDetails: true}, allowDiskUseByDefault:1}\nsupported:\n".to_owned()
    } else {
        "set administrative option(s)\n{ setParameter:1, <param>:<value> }\nsupported:\n".to_owned()
    };
    for parameter in NAMES {
        if name == "getParameter" || runtime(parameter) {
            text.push_str(&format!("  {parameter}\n"));
        }
    }
    if name == "getParameter" {
        text.push_str(
            "{ getParameter:'*' } or { getParameter:{allParameters: true} } to get everything\n",
        );
    }
    text
}

pub(crate) struct Parameters {
    pub authentication: std::sync::Arc<crate::authorization::Settings>,
    pub tls: crate::tls::Listener,
    pub sessions: Options,
    pub scripting: bool,
    pub startup: Option<Document>,
    allow_disk: AtomicBool,
}

impl Default for Parameters {
    fn default() -> Self {
        Self::new(Options::default(), None, true)
    }
}

impl Parameters {
    pub fn new(sessions: Options, startup: Option<Document>, allow_disk: bool) -> Self {
        Self {
            tls: crate::tls::Listener::default(),
            authentication: Default::default(),
            scripting: true,
            sessions,
            startup,
            allow_disk: AtomicBool::new(allow_disk),
        }
    }

    pub fn allow_disk(&self) -> bool {
        self.allow_disk.load(Ordering::Relaxed)
    }

    pub fn get(&self, command: &Document) -> Result<Document> {
        let selector = command.get("getParameter").expect("dispatched by name");
        let mut all = selector.as_str() == Some("*");
        let mut details = false;
        let mut set_at = None;
        if let Bson::Document(args) = selector {
            for (name, value) in args {
                match name.as_str() {
                    Some("showDetails" | "allParameters") => {
                        let flag = crate::write_concern::safe_bool(
                            &format!("getParameter.{name}"),
                            value,
                            "decimal, int, bool, long, double",
                        )?
                        .unwrap_or(false);
                        if name == "showDetails" {
                            details = flag;
                        } else {
                            all = flag;
                        }
                    }
                    Some("setAt") if matches!(value, Bson::Null | Bson::Undefined) => (),
                    Some("setAt") => {
                        let at = value.as_str().ok_or_else(|| {
                            crate::ddl_request::wrong_type("getParameter.setAt", value, "string")
                        })?;
                        set_at = match at {
                            "startup" | "runtime" => Some(at),
                            _ => return Err(Error::bad_value(format!(
                                "Enumeration value '{at}' for field 'getParameter.setAt' is not a valid value."
                            ))),
                        };
                    }
                    _ => return Err(crate::ddl_request::unknown("getParameter", name)),
                }
            }
        }
        let mut reply = Document::new();
        for name in NAMES {
            if (!all && !command.contains_key(name))
                || (set_at == Some("runtime") && !runtime(name))
                || (set_at == Some("startup") && !startup(name))
            {
                continue;
            }
            let value = match name {
                DISK => Bson::Boolean(self.allow_disk()),
                FCV => Bson::Document(doc! {"version":"8.0"}),
                "disableLogicalSessionCacheRefresh" => Bson::Boolean(self.sessions.disable_refresh),
                "enableTestCommands" => Bson::Boolean(self.sessions.enable_test_commands),
                "localLogicalSessionTimeoutMinutes" => Bson::Int32(self.sessions.timeout_minutes),
                "logicalSessionRefreshMillis" => {
                    Bson::Int32(self.sessions.refresh_interval.as_millis() as i32)
                }
                "maxSessions" => Bson::Int32(self.sessions.maximum as i32),
                "tlsMode" | "sslMode" => Bson::String(self.tls.mode(name).into()),
                "authenticationMechanisms"
                | "enableLocalhostAuthBypass"
                | "scramIterationCount"
                | "scramSHA256IterationCount" => self.authentication.get(name),
                _ => unreachable!(),
            };
            if details {
                reply.insert(
                    name,
                    doc! {"value":value,"settableAtRuntime":runtime(name),"settableAtStartup":startup(name)},
                );
            } else {
                reply.insert(name, value);
            }
        }
        if reply.is_empty() {
            return Err(Error::new(72, "InvalidOptions", "no option found to get"));
        }
        reply.insert("ok", 1.0);
        Ok(reply)
    }

    pub fn set(&self, fields: &Fields<'_>) -> Result<Document> {
        // Check all names and duplicates before applying values. MongoDB
        // applies in key order and reports only the first previous value.
        let mut settings = std::collections::BTreeMap::new();
        for field in fields.0.iter().skip(1) {
            let name = &field.name;
            if name
                .as_str()
                .is_some_and(|name| request_metadata::FIELDS.contains(&name))
            {
                continue;
            }
            let Some(key) = name.as_str().filter(|key| runtime(key)) else {
                if name.as_str().is_some_and(|name| NAMES.contains(&name)) {
                    return Err(Error::new(
                        20,
                        "IllegalOperation",
                        format!("not allowed to change [{name}] at runtime"),
                    ));
                }
                return Err(Error::new(
                    72, "InvalidOptions",
                    format!("attempted to set unrecognized parameter [{name}], use help:true to see options "),
                ));
            };
            if let Some(old) = settings.insert(key, field.value.as_ref()) {
                let mut message = format!(
                    "attempted to set parameter [{name}] twice in the same setParameter command, once to value: ["
                ).into_bytes();
                crate::bson_diagnostic::value(&mut message, old)?;
                message.extend_from_slice(b"], and once to value: [");
                crate::bson_diagnostic::value(&mut message, &field.value)?;
                message.push(b']');
                return Err(Error::from_bytes(72, "InvalidOptions", message));
            }
        }
        let mut first = None;
        for (key, value) in settings {
            let result = match key {
                DISK => {
                    let enabled = crate::operation_command::truthy(value)?;
                    let previous = self.allow_disk.swap(enabled, Ordering::Relaxed);
                    doc! {"was":previous,"ok":1.0}
                }
                "scramIterationCount" | "scramSHA256IterationCount" => {
                    self.authentication.set(key, value)?
                }
                "sslMode" | "tlsMode" => self.tls.set(key, value)?,
                _ => unreachable!(),
            };
            first.get_or_insert(result);
        }
        first.ok_or_else(|| {
            Error::new(
                72,
                "InvalidOptions",
                "no option found to set, use help:true to see options ",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Context, Engine},
        startup::Startup,
        storage::Store,
    };

    #[test]
    fn server_parameters_are_shared_by_clients_and_isolated_by_engine() {
        let args = [
            "mako-mongodb",
            "--dbpath",
            "data",
            "--setParameter",
            "allowDiskUseByDefault=false",
        ];
        let startup = Startup::parse(args.map(str::to_owned).to_vec())
            .unwrap()
            .unwrap();
        let engine = Engine::with_startup(Store::in_memory().unwrap(), startup);
        let mut reader = Context::new(engine.clone()).unwrap();
        let get = doc! {"getParameter":1,"allowDiskUseByDefault":1,"$db":"admin"};
        let set = doc! {"setParameter":1,"allowDiskUseByDefault":true,"$db":"admin"};
        assert_eq!(reader.execute(&get, 1).get_bool(DISK), Ok(false));
        // Each connection owns a storage worker on its own thread.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut separate = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
                assert_eq!(separate.execute(&get, 2).get_bool(DISK), Ok(true));
            });
            scope.spawn(|| {
                let mut writer = Context::new(engine).unwrap();
                assert_eq!(writer.execute(&set, 3).get_bool("was"), Ok(false));
            });
        });
        assert_eq!(reader.execute(&get, 1).get_bool(DISK), Ok(true));
        let startup = reader.execute(&doc! {"getCmdLineOpts":1,"$db":"admin"}, 1);
        let parsed = startup.get_document("parsed").unwrap();
        assert_eq!(
            parsed.get_document("setParameter").unwrap().get_str(DISK),
            Ok("false")
        );
        assert_eq!(crate::command::execute(&set, 1).get_f64("ok"), Ok(0.0));
    }
}
