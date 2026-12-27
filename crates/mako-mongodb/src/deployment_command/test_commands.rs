//! Test-only external command faults. The engine constructs this registry
//! only when enableTestCommands was set at startup.
use super::{fail_point, lookup, Request};
use crate::error::{Error, Result};
use crate::router::Endpoint;
use bson::{doc, Bson, Document};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod point;
use point::{Counter, Point};

#[cfg(test)]
mod tests;

const COMMAND: &str = "configureFailPoint";
const HELP: &str = "Configure a supported fail point on this test server.";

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
    command: Point<Selection>,
    primary: Point<CommitFault>,
    checkout: Point<CheckoutFault>,
}

const PRIMARY: &str = "onPrimaryTransactionalWrite";
const CHECKOUT: &str = "failGetMoreAfterCursorCheckout";

#[derive(Clone, Copy)]
struct CheckoutFault {
    code: i32,
    name: &'static str,
}

impl CheckoutFault {
    fn parse(command: &Document) -> Result<Self> {
        let data = command
            .get_document("data")
            .map_err(|_| invalid("data must be a document"))?;
        if data.len() != 2 || data.get_bool("closeConnection") != Ok(false) {
            return Err(invalid("expected errorCode and closeConnection false"));
        }
        let code = integer(
            data.get("errorCode")
                .ok_or_else(|| invalid("missing errorCode"))?,
        )?;
        let name = match code {
            6 => "HostUnreachable",
            7 => "HostNotFound",
            89 => "NetworkTimeout",
            91 => "ShutdownInProgress",
            133 => "FailedToSatisfyReadPreference",
            150 => "StaleEpoch",
            189 => "PrimarySteppedDown",
            234 => "RetryChangeStream",
            262 => "ExceededTimeLimit",
            9001 => "SocketException",
            10107 => "NotWritablePrimary",
            11600 => "InterruptedAtShutdown",
            11602 => "InterruptedDueToReplStateChange",
            13435 => "NotPrimaryNoSecondaryOk",
            13436 => "NotPrimaryOrSecondary",
            _ => return Err(invalid("unsupported cursor checkout error")),
        };
        Ok(Self {
            code: code as i32,
            name,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CommitFault {
    pub(crate) close: bool,
    pub(crate) before: Option<i32>,
}

impl CommitFault {
    fn parse(command: &Document) -> Result<Self> {
        let mut fault = Self {
            close: true,
            before: None,
        };
        if let Some(data) = command.get("data") {
            let data = data
                .as_document()
                .ok_or_else(|| invalid("data must be a document"))?;
            for (key, value) in data {
                match key.as_str() {
                    Some("closeConnection") => {
                        fault.close = value
                            .as_bool()
                            .ok_or_else(|| invalid("expected a boolean"))?;
                    }
                    Some("failBeforeCommitExceptionCode") => {
                        let code = i32::try_from(integer(value)?)
                            .map_err(|_| invalid("exception code outside int32"))?;
                        if code <= 0 {
                            return Err(invalid("exception code must be positive"));
                        }
                        fault.before = Some(code);
                    }
                    _ => return Err(invalid("unsupported onPrimaryTransactionalWrite option")),
                }
            }
        }
        Ok(fault)
    }
}

struct Selection {
    names: Vec<String>,
    app: Option<String>,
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
    Error::bad_value(format!("configureFailPoint: {message}"))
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
    fn parse(command: &Document) -> Result<Self> {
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
        Ok(Self {
            names,
            app,
            action: Arc::new(Action::parse(data)?),
        })
    }

    fn matches(&self, name: &str, app: Option<&str>, command: &Document) -> bool {
        // The handshake specification admits precisely two legacy spellings.
        // hello remains a distinct command for failCommand selection.
        self.names.iter().any(|key| {
            key == name
                || matches!(
                    (key.as_str(), name),
                    ("isMaster", "ismaster") | ("ismaster", "isMaster")
                )
        }) && self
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
                50 => Some("MaxTimeMSExpired"),
                91 => Some("ShutdownInProgress"),
                112 => Some("WriteConflict"),
                246 => Some("SnapshotUnavailable"),
                251 => Some("NoSuchTransaction"),
                267 => Some("PreparedTransactionInProgress"),
                10107 => Some("NotWritablePrimary"),
                11601 => Some("Interrupted"),
                _ => None,
            };
            if let Some(name) = name {
                reply.insert("codeName", name);
            }
            // The transactions and convenient API specs distinguish errors
            // that permit restarting the whole transaction from failures
            // that leave the commit outcome unknown. The driver owns
            // UnknownTransactionCommitResult, including for MaxTimeMSExpired.
            if command.get_bool("autocommit") == Ok(false)
                && command.contains_key("lsid")
                && command.contains_key("txnNumber")
            {
                let terminal = matches!(
                    crate::command::command_name(command)?,
                    "commitTransaction" | "abortTransaction"
                );
                if matches!(code, 24 | 112 | 246 | 251 | 267)
                    || (!terminal && matches!(code, 91 | 10107))
                {
                    reply.insert("errorLabels", vec!["TransientTransactionError"]);
                }
            }
            // Explicit errorLabels, including an empty array, take precedence.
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
        let count = match command.get_str(COMMAND) {
            Ok("failCommand") => self.command.configure(command, Selection::parse)?,
            Ok(CHECKOUT) => self.checkout.configure(command, CheckoutFault::parse)?,
            Ok(PRIMARY) if !crate::router::active() => {
                self.primary.configure(command, CommitFault::parse)?
            }
            _ => {
                return Err(Error::new(
                    266,
                    "FailPointSetFailed",
                    "unknown or unavailable fail point",
                ))
            }
        };
        Ok(doc! {"ok": 1.0, "count": count})
    }

    pub(super) fn counter(&self, name: &[u8]) -> Option<&dyn Counter> {
        match name {
            b"failCommand" => Some(&self.command),
            b"onPrimaryTransactionalWrite" => Some(&self.primary),
            b"failGetMoreAfterCursorCheckout" => Some(&self.checkout),
            _ => None,
        }
    }

    pub(crate) fn commit_fault(&self) -> Result<Option<CommitFault>> {
        self.primary.select(|fault| Some(*fault))
    }

    pub(crate) fn after_checkout(&self, change_stream: bool) -> Result<()> {
        let Some(fault) = self.checkout.select(|fault| Some(*fault))? else {
            return Ok(());
        };
        let error = Error::new(fault.code, fault.name, "interrupted after cursor checkout");
        Err(if change_stream {
            error.with_details(doc! {"errorLabels":["ResumableChangeStreamError"]})
        } else {
            error
        })
    }

    fn select(&self, command: &Document, app: Option<&str>) -> Result<Option<Arc<Action>>> {
        let name = crate::command::command_name(command)?;
        self.command
            .select(|s| s.matches(name, app, command).then(|| s.action.clone()))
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
}
