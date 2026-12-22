//! Test-only external command faults. The engine constructs this registry
//! only when enableTestCommands was set at startup.
use super::{fail_point, lookup, Request};
use crate::error::{Error, Result};
use crate::router::Endpoint;
use bson::{doc, Bson, Document};
use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

const COMMAND: &str = "configureFailPoint";
const HELP: &str = "Configure failCommand on this test server.";

pub(crate) fn listing() -> Document {
    doc! {"help": HELP, "requiresAuth": true, "secondaryOk": true, "adminOnly": true,
    "apiVersions": [], "deprecatedApiVersions": []}
}

#[derive(Default)]
pub(crate) struct Endpoints {
    member: Control,
    first: Control,
    second: Control,
}

impl Endpoints {
    pub(crate) fn at(&self, endpoint: Endpoint) -> &Control {
        match endpoint {
            Endpoint::Member => &self.member,
            Endpoint::FirstRouter => &self.first,
            Endpoint::SecondRouter => &self.second,
        }
    }
}

#[derive(Default)]
pub(crate) struct Control {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    count: i64,
    active: Option<Selection>,
}

struct Selection {
    names: Vec<String>,
    app: Option<String>,
    remaining: Option<i64>,
    skip: i64,
    action: Arc<Action>,
}

pub(crate) struct Action {
    delay: Duration,
    close: bool,
    error: Option<i32>,
    labels: Option<Vec<String>>,
    concern: Option<Document>,
}

pub(crate) enum Decision {
    Proceed(Option<Arc<Action>>),
    Reply(Document),
    Disconnect,
}

fn invalid(message: &str) -> Error {
    Error::bad_value(format!("failCommand: {message}"))
}

fn integer(value: &Bson) -> Result<i64> {
    match value {
        Bson::Int32(x) => Ok(i64::from(*x)),
        Bson::Int64(x) => Ok(*x),
        _ => Err(invalid("expected an integer")),
    }
}

fn names(value: &Bson) -> Result<Vec<String>> {
    value
        .as_array()
        .ok_or_else(|| invalid("expected an array"))?
        .iter()
        .map(|name| {
            name.as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid("expected a string"))
        })
        .collect()
}

fn flag(data: &Document, key: &str) -> Result<bool> {
    data.get(key).map_or(Ok(false), |value| {
        value.as_bool().ok_or_else(|| invalid("expected a boolean"))
    })
}

impl Selection {
    fn parse(command: &Document) -> Result<Option<Self>> {
        if command.get_str(COMMAND) != Ok("failCommand") {
            return Err(Error::new(
                266,
                "FailPointSetFailed",
                "unknown or unavailable fail point",
            ));
        }
        let (remaining, skip) = match command.get("mode") {
            Some(Bson::String(mode)) if mode == "off" => return Ok(None),
            Some(Bson::String(mode)) if mode == "alwaysOn" => (None, 0),
            Some(Bson::Document(mode)) if mode.len() == 1 => {
                let (key, value) = mode.iter().next().unwrap();
                match (key.as_str(), integer(value)?) {
                    (Some("times"), n) if n > 0 => (Some(n), 0),
                    (Some("skip"), n) if n >= 0 => (None, n),
                    _ => return Err(invalid("invalid times or skip mode")),
                }
            }
            _ => return Err(invalid("unsupported activation mode")),
        };
        let data = command
            .get_document("data")
            .map_err(|_| invalid("data must be a document"))?;
        for key in data.keys() {
            if !matches!(
                key.as_str(),
                Some(
                    "failCommands"
                        | "appName"
                        | "errorCode"
                        | "errorLabels"
                        | "blockConnection"
                        | "blockTimeMS"
                        | "closeConnection"
                        | "writeConcernError"
                )
            ) {
                return Err(invalid("unsupported failCommand option"));
            }
        }
        let names = names(
            data.get("failCommands")
                .ok_or_else(|| invalid("missing failCommands"))?,
        )?;
        let app = data
            .get("appName")
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid("appName must be a string"))
            })
            .transpose()?;
        Ok(Some(Self {
            names,
            app,
            remaining,
            skip,
            action: Arc::new(Action::parse(data)?),
        }))
    }

    fn matches(&self, name: &str, app: Option<&str>, command: &Document) -> bool {
        self.names.iter().any(|key| key == name)
            && self
                .app
                .as_deref()
                .is_none_or(|required| app == Some(required))
            && (self.action.close
                || self.action.error.is_some()
                || self.action.concern.is_none()
                || writes_output(name, command)
                || matches!(
                    name,
                    "insert"
                        | "update"
                        | "delete"
                        | "bulkWrite"
                        | "findAndModify"
                        | "findandmodify"
                        | "commitTransaction"
                        | "abortTransaction"
                        | "create"
                        | "drop"
                        | "dropDatabase"
                        | "createIndexes"
                        | "dropIndexes"
                        | "renameCollection"
                        | "collMod"
                        | "createUser"
                        | "updateUser"
                        | "dropUser"
                ))
    }
}

// A write concern only applies to the output variant of these commands.
// Decide before consuming a skip or an entry in a finite fault schedule.
fn writes_output(name: &str, command: &Document) -> bool {
    use crate::document::map_reduce::Output;
    match name {
        "aggregate" => {
            command.get_bool("explain") != Ok(true)
                && command
                    .get_array("pipeline")
                    .ok()
                    .and_then(|stages| stages.last()?.as_document())
                    .is_some_and(|stage| stage.contains_key("$out") || stage.contains_key("$merge"))
        }
        "mapReduce" | "mapreduce" => command.get("out").is_some_and(|out| {
            let db = command.get_str("$db").unwrap_or_default();
            matches!(Output::parse(out, db), Ok(Output::Collection { .. }))
        }),
        _ => false,
    }
}

impl Action {
    fn parse(data: &Document) -> Result<Self> {
        let delay = if flag(data, "blockConnection")? {
            let ms = integer(
                data.get("blockTimeMS")
                    .ok_or_else(|| invalid("missing blockTimeMS"))?,
            )?;
            Duration::from_millis(ms.try_into().map_err(|_| invalid("negative blockTimeMS"))?)
        } else {
            Duration::ZERO
        };
        let close = flag(data, "closeConnection")?;
        let error = data
            .get("errorCode")
            .map(|v| i32::try_from(integer(v)?).map_err(|_| invalid("errorCode outside int32")))
            .transpose()?;
        let labels = data.get("errorLabels").map(names).transpose()?;
        let concern = data
            .get("writeConcernError")
            .map(|v| {
                v.as_document()
                    .cloned()
                    .ok_or_else(|| invalid("writeConcernError must be a document"))
            })
            .transpose()?;
        Ok(Self {
            delay,
            close,
            error,
            labels,
            concern,
        })
    }

    fn apply(self: Arc<Self>, command: &Document) -> Result<Decision> {
        if !self.delay.is_zero() {
            let deadline = crate::read_metadata::deadline(command)?;
            let start = Instant::now();
            loop {
                crate::operation::check_wait()?;
                crate::read_metadata::check_deadline(deadline)?;
                let remaining = self.delay.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    break;
                }
                std::thread::sleep(remaining.min(Duration::from_millis(5)));
            }
        }
        if self.close {
            return Ok(Decision::Disconnect);
        }
        if let Some(code) = self.error {
            let mut reply =
                doc! {"ok": 0.0, "code": code, "errmsg": "command failed by failCommand"};
            let name = match code {
                24 => Some("LockTimeout"),
                91 => Some("ShutdownInProgress"),
                11601 => Some("Interrupted"),
                _ => None,
            };
            if let Some(name) = name {
                reply.insert("codeName", name);
            }
            // A router labels statement and completion failures differently.
            // An explicit errorLabels (even an empty array) overrides this.
            if crate::router::active()
                && command.get_bool("autocommit") == Ok(false)
                && command.contains_key("lsid")
                && command.contains_key("txnNumber")
            {
                let terminal = matches!(
                    crate::command::command_name(command)?,
                    "commitTransaction" | "abortTransaction"
                );
                if code == 24 || (code == 91 && !terminal) {
                    reply.insert("errorLabels", vec!["TransientTransactionError"]);
                }
            }
            self.labels(&mut reply);
            return Ok(Decision::Reply(reply));
        }
        Ok(Decision::Proceed(Some(self)))
    }

    fn labels(&self, reply: &mut Document) {
        if let Some(labels) = &self.labels {
            if labels.is_empty() {
                reply.remove("errorLabels");
            } else {
                reply.insert("errorLabels", labels.clone());
            }
        }
    }

    pub(crate) fn finish(&self, reply: &mut Document) {
        if reply.get_f64("ok") == Ok(1.0) {
            if let Some(concern) = &self.concern {
                reply.insert("writeConcernError", concern.clone());
            }
        }
        self.labels(reply);
    }
}

fn poisoned() -> Error {
    Error::new(1, "InternalError", "test command state unavailable")
}

impl Control {
    fn configure(
        &self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        let request = Request::parse(command, raw, COMMAND, sequences)?;
        let mut seen = HashSet::new();
        for field in &request.fields.0 {
            field.check_duplicate(&mut seen, COMMAND)?;
        }
        if request.help_requested()? {
            return Ok(doc! {"ok": 1.0, "help": HELP});
        }
        request.options(true)?;
        let replacement = Selection::parse(command)?;
        let mut state = self.state.lock().map_err(|_| poisoned())?;
        state.active = replacement;
        Ok(doc! {"ok": 1.0, "count": state.count})
    }

    fn select(&self, command: &Document, app: Option<&str>) -> Result<Option<Arc<Action>>> {
        let name = crate::command::command_name(command)?;
        let mut state = self.state.lock().map_err(|_| poisoned())?;
        let Some(point) = &mut state.active else {
            return Ok(None);
        };
        if !point.matches(name, app, command) {
            return Ok(None);
        }
        if point.skip > 0 {
            point.skip -= 1;
            return Ok(None);
        }
        // Take one immutable action before releasing the lock. Reconfiguration
        // must not change the action while its delay or write is in progress.
        let action = point.action.clone();
        if let Some(left) = &mut point.remaining {
            *left -= 1;
            if *left == 0 {
                state.active = None;
            }
        }
        state.count = state.count.saturating_add(1);
        self.changed.notify_all();
        Ok(Some(action))
    }

    pub(crate) fn before(
        &self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Decision> {
        let name = crate::command::command_name(command)?;
        match name {
            COMMAND => return self.configure(command, raw, sequences).map(Decision::Reply),
            "waitForFailPoint" => {
                let entry = lookup(name).expect("registered waitForFailPoint");
                return fail_point::execute(entry, command, raw, Some(self)).map(Decision::Reply);
            }
            _ => {}
        }
        let mut client = Document::new();
        crate::operation::profile_client(&mut client);
        let app = client.get_str("appName").ok().or_else(|| {
            if !matches!(name, "hello" | "isMaster" | "ismaster") {
                return None;
            }
            command
                .get_document("client")
                .ok()?
                .get_document("application")
                .ok()?
                .get_str("name")
                .ok()
        });
        match self.select(command, app)? {
            Some(action) => action.apply(command),
            None => Ok(Decision::Proceed(None)),
        }
    }

    pub(super) fn reached(&self, count: i64) -> bool {
        self.state.lock().is_ok_and(|state| state.count >= count)
    }

    pub(super) fn wait(&self, count: i64, delay: Duration) -> Result<bool> {
        let state = self.state.lock().map_err(|_| poisoned())?;
        let (state, _) = self
            .changed
            .wait_timeout_while(state, delay, |s| s.count < count)
            .map_err(|_| poisoned())?;
        Ok(state.count >= count)
    }
}
