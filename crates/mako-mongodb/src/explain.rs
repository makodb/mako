//! Explain's outer command is parsed separately from the command it describes.
use crate::{
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    request_fields::Fields,
    request_metadata,
};
use bson::{doc, Document};
use std::{cell::Cell, collections::HashSet};

#[path = "explain_find_fields.rs"]
mod find_fields;
pub(crate) mod read;

/// Assemble a single winning plan from a prepared command. The caller
/// provides execution data only when the requested verbosity runs it.
pub(crate) struct Response<'a> {
    request: &'a Request,
    body: Document,
}

impl<'a> Response<'a> {
    pub fn plan(
        request: &'a Request,
        ns: (&str, &str),
        parsed: Option<Document>,
        filtered: bool,
        started: std::time::Instant,
        winning: Document,
    ) -> Self {
        let mut planner = doc! {"namespace":format!("{}.{}",ns.0,ns.1)};
        if let Some(parsed) = parsed {
            planner.insert("parsedQuery", parsed);
            if let Some(locale) = crate::collation::current().spec() {
                planner.insert("collation", locale);
            }
            planner.insert("indexFilterSet", filtered);
        }
        planner.extend(
            doc! {"optimizationTimeMillis":read::number(started.elapsed().as_millis() as u64),
            "maxIndexedOrSolutionsReached":false,"maxIndexedAndSolutionsReached":false,
            "maxScansToExplodeReached":false,"prunedSimilarIndexes":false,
            "winningPlan":winning,"rejectedPlans":[]},
        );
        Self {
            request,
            body: doc! {"explainVersion":"1","queryPlanner":planner},
        }
    }

    pub fn execution(
        &mut self,
        stats: &read::Stats,
        returned: u64,
        stages: Document,
        failure: Option<Error>,
    ) {
        let mut exec = doc! {"executionSuccess":failure.is_none()};
        let failed = failure.is_some()
            && !matches!(
                stages.get_str("stage"),
                Ok("EXPRESS_UPDATE" | "EXPRESS_DELETE")
            );
        if let Some(error) = failure {
            exec.insert("errorMessage", error.response().remove("errmsg").unwrap());
            exec.insert("errorCode", error.code);
        }
        exec.extend(doc! {"nReturned":read::number(returned),
        "executionTimeMillis":read::number(stats.ms),"totalKeysExamined":read::number(stats.keys),
        "totalDocsExamined":read::number(stats.docs)});
        if failed {
            exec.insert("failed", true);
        }
        exec.insert("executionStages", stages);
        if self.request.verbosity == Verbosity::AllPlansExecution {
            exec.insert("allPlansExecution", bson::Bson::Array(Vec::new()));
        }
        self.body.insert("executionStats", exec);
    }

    pub(crate) fn optimized_pipeline(&mut self) {
        self.body
            .get_document_mut("queryPlanner")
            .unwrap()
            .insert("optimizedPipeline", true);
    }

    pub(crate) fn measured_plan(&mut self, plan: Document) {
        self.body
            .get_document_mut("queryPlanner")
            .unwrap()
            .insert("winningPlan", plan);
    }

    pub(crate) fn native_pipeline(&mut self) {
        self.body.insert("explainVersion", "2");
    }

    pub(crate) fn alternatives(&mut self, rejected: Vec<Document>, trials: Vec<Document>) {
        self.body
            .get_document_mut("queryPlanner")
            .unwrap()
            .insert("rejectedPlans", rejected);
        if self.request.verbosity == Verbosity::AllPlansExecution {
            self.body
                .get_document_mut("executionStats")
                .unwrap()
                .insert("allPlansExecution", trials);
        }
    }

    pub fn finish(self) -> Document {
        let command = &self.request.command;
        self.finish_as(command)
    }

    pub(crate) fn pipeline(
        self,
        stages: Vec<Document>,
        counts: Option<&[i64]>,
        elapsed: i64,
    ) -> Document {
        let native = self.body.get_str("explainVersion") == Ok("2");
        let name = if self
            .request
            .command
            .get_array("pipeline")
            .ok()
            .and_then(|p| p.first())
            .and_then(bson::Bson::as_document)
            .is_some_and(|stage| stage.contains_key("$geoNear"))
        {
            "$geoNearCursor"
        } else {
            "$cursor"
        };
        let cursor = bson::doc! {name:self.body.into_iter().filter(|(k,_)| k!="explainVersion").collect::<Document>()};
        let mut result = Self::source_pipeline(self.request, cursor, stages, counts, elapsed);
        if native {
            result.insert("explainVersion", "2");
        }
        result
    }

    pub(crate) fn source_pipeline(
        request: &Request,
        source: Document,
        mut stages: Vec<Document>,
        counts: Option<&[i64]>,
        elapsed: i64,
    ) -> Document {
        stages.insert(0, source);
        Self::annotate_stages(&mut stages, counts, elapsed);
        doc! {"explainVersion":"1","stages":stages,"command":&request.command,"ok":1.0}
    }

    pub(crate) fn annotate_stages(stages: &mut [Document], counts: Option<&[i64]>, elapsed: i64) {
        if let Some(rows) = counts {
            for (i, stage) in stages.iter_mut().enumerate() {
                stage.insert("nReturned", rows.get(i).copied().unwrap_or(0));
                stage.insert("executionTimeMillisEstimate", elapsed);
            }
        }
    }

    pub fn finish_as(mut self, command: &Document) -> Document {
        self.body.insert("command", command);
        self.body.insert("ok", 1.0);
        self.body
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verbosity {
    QueryPlanner,
    ExecutionStats,
    AllPlansExecution,
}

pub(crate) struct Request {
    pub command: Document,
    pub verbosity: Verbosity,
    // A subpipeline retains its cursor stage even when the query executor
    // can absorb every stage in that pipeline.
    pub nested: bool,
    pub help: bool,
    pub deadline: Option<std::time::Instant>,
    pub metadata: Document,
}

impl Request {
    // Even a planner-only mapReduce evaluates its read pipeline. The
    // script can fail, but the reply still omits execution statistics.
    pub(crate) fn runs_pipeline(&self) -> bool {
        self.verbosity != Verbosity::QueryPlanner
            || matches!(
                self.command.keys().next().and_then(|n| n.as_str()),
                Some("mapReduce" | "mapreduce")
            )
    }

    pub fn parse(command: &Document, raw: Option<&[u8]>, sequences: bool) -> Result<Self> {
        let fields = match raw {
            Some(raw) => Fields::raw(
                bson::RawDocument::from_bytes(raw)
                    .map_err(|error| Error::bad_value(error.to_string()))?,
            )?,
            None => Fields::borrowed(command),
        };
        let metadata = request_metadata::parse(&fields)?;
        request_metadata::api(&metadata.command)?;
        crate::read_metadata::command_preference(&metadata.command, raw)?;
        if sequences {
            return Err(Error::new(
                40472,
                "Location40472",
                "The explain command does not support document sequences.",
            ));
        }
        let mut verbosity = Verbosity::AllPlansExecution;
        let mut seen = HashSet::new();
        // IDL parses options before deserializing the command parameter.
        for field in fields.0.iter().skip(1) {
            let key = field.name.as_str();
            if key.is_some_and(|key| request_metadata::FIELDS.contains(&key)) {
                continue;
            }
            if key == Some("verbosity") && field.is_null() {
                continue;
            }
            match key {
                Some("verbosity") if field.value.as_string_bytes().is_none() => {
                    return Err(wrong_type("explain.verbosity", &field.value, "string"))
                }
                _ => (),
            }
            field.check_duplicate(&mut seen, "explain")?;
            match key {
                Some("verbosity") => {
                    verbosity = match field.value.as_string_bytes().unwrap() {
                        b"queryPlanner" => Verbosity::QueryPlanner,
                        b"executionStats" => Verbosity::ExecutionStats,
                        b"allPlansExecution" => Verbosity::AllPlansExecution,
                        value => {
                            let mut message = b"Enumeration value '".to_vec();
                            message.extend_from_slice(value);
                            message.extend_from_slice(
                                b"' for field 'explain.verbosity' is not a valid value.",
                            );
                            return Err(Error::from_bytes(2, "BadValue", message));
                        }
                    }
                }
                _ => return Err(unknown("explain", &field.name)),
            }
        }
        let parameter = fields
            .0
            .first()
            .filter(|field| !field.is_null())
            .ok_or_else(|| missing("explain.explain"))?;
        let mut nested = parameter
            .value
            .as_document()
            .cloned()
            .ok_or_else(|| wrong_type("explain.explain", &parameter.value, "object"))?;
        validate_nested(&nested, &metadata.database)?;
        if nested.keys().next().is_some_and(|name| name == "find") {
            find_fields::validate(&parameter.document("explain.explain")?)?;
        }
        metadata.session.validate("explain")?;
        request_metadata::validate_database(&metadata.database)?;
        let help = crate::distinct::help_requested(&metadata.command)?;
        let mut request = Self {
            command: nested.clone(),
            verbosity,
            nested: false,
            help,
            deadline: None,
            metadata: metadata.command,
        };
        if help {
            return Ok(request);
        }
        request.deadline = crate::read_metadata::deadline(&request.metadata)?;
        crate::read_metadata::collection_concern(&request.metadata, "explain", raw)?;
        if request.metadata.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        if !nested.contains_key("$db") {
            nested.insert("$db", request.metadata.get("$db").unwrap().clone());
        }
        request.command = nested;
        crate::operation::set_deadline(request.deadline);
        crate::read_metadata::check_deadline(request.deadline)?;
        Ok(request)
    }
}

fn validate_nested(command: &Document, expected_database: &[u8]) -> Result<()> {
    if let Some(database) = command.get("$db") {
        let bytes = database.as_string_bytes().ok_or_else(|| {
            Error::new(
                13111,
                "Location13111",
                format!(
                    "wrong type for field ($db) {} != string",
                    crate::command::bson_type_name(database)
                ),
            )
        })?;
        if bytes != expected_database {
            let mut message = b"Mismatched $db in explain command. Expected ".to_vec();
            message.extend_from_slice(expected_database);
            message.extend_from_slice(b" but got ");
            message.extend_from_slice(bytes);
            return Err(Error::from_bytes(73, "InvalidNamespace", message));
        }
    }
    let name = command.keys().next();
    if !name.is_some_and(|name| crate::command_catalog::contains(name.as_bytes())) {
        let mut message = b"Explain failed due to unknown command: ".to_vec();
        if let Some(name) = name {
            message.extend_from_slice(name.as_bytes());
        }
        return Err(Error::from_bytes(59, "CommandNotFound", message));
    }
    Ok(())
}

pub(crate) fn help() -> Document {
    doc! {"help":"help for: explain explain database reads and writes", "ok":1.0}
}

pub(crate) fn point_fetch(value: &bson::Bson) -> Result<Document> {
    let mut formatted = Vec::new();
    crate::bson_diagnostic::value(&mut formatted, value)?;
    let mut interval = Vec::with_capacity(formatted.len() * 2 + 4);
    interval.push(b'[');
    interval.extend_from_slice(&formatted);
    interval.extend_from_slice(b", ");
    interval.extend_from_slice(&formatted);
    interval.push(b']');
    let interval = match String::from_utf8(interval) {
        Ok(value) => bson::Bson::String(value),
        Err(error) => bson::Bson::RawString(error.into_bytes()),
    };
    Ok(identifier_fetch(doc! {"_id":[interval]}, false))
}

pub(crate) fn identifier_fetch(bounds: Document, reverse: bool) -> Document {
    doc! {"stage":"FETCH","inputStage":{"stage":"IXSCAN","keyPattern":{"_id":1},
    "indexName":"_id_","isMultiKey":false,"isUnique":true,"isSparse":false,"isPartial":false,
    "indexVersion":2,"direction":if reverse {"backward"} else {"forward"},"indexBounds":bounds}}
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Counters {
    pub documents: i64,
    pub keys: i64,
    pub matched: i64,
    pub selected: i64,
    pub projected: i64,
    pub sorted: i64,
    pub sort_projected: i64,
    pub sort_spills: i64,
    pub sort_spilled_bytes: i64,
}
thread_local! { static COUNTERS: Cell<Option<Counters>> = const { Cell::new(None) }; }
/// Nested scopes restore the caller's measurements, including on errors.
pub(crate) struct Execution(Option<Counters>);
impl Execution {
    pub fn active() -> bool {
        COUNTERS.get().is_some()
    }

    pub fn new() -> Self {
        Self(COUNTERS.replace(Some(Counters::default())))
    }
    pub fn counters(&self) -> Counters {
        COUNTERS.get().expect("active explain execution")
    }
}
impl Drop for Execution {
    fn drop(&mut self) {
        COUNTERS.set(self.0);
    }
}
pub(crate) fn examined_document(point: bool) {
    COUNTERS.with(|slot| {
        if let Some(mut counters) = slot.get() {
            counters.documents += 1;
            counters.keys += i64::from(point);
            slot.set(Some(counters));
        }
    });
}

pub(crate) fn examined_key() {
    examined_keys(1);
}

pub(crate) fn examined_keys(n: i64) {
    COUNTERS.with(|slot| {
        if let Some(mut counters) = slot.get() {
            counters.keys += n;
            slot.set(Some(counters));
        }
    });
}

pub(crate) enum Advanced {
    Match,
    Select,
    Project,
    Sort,
    SortProject,
}

pub(crate) fn advanced(stage: Advanced) {
    COUNTERS.with(|slot| {
        if let Some(mut counters) = slot.get() {
            match stage {
                Advanced::Match => counters.matched += 1,
                Advanced::Select => counters.selected += 1,
                Advanced::Project => counters.projected += 1,
                Advanced::Sort => counters.sorted += 1,
                Advanced::SortProject => counters.sort_projected += 1,
            }
            slot.set(Some(counters));
        }
    });
}

pub(crate) fn sort_spilled(bytes: i64) {
    COUNTERS.with(|slot| {
        if let Some(mut counters) = slot.get() {
            counters.sort_spills += 1;
            counters.sort_spilled_bytes += bytes;
            slot.set(Some(counters));
        }
    });
}

pub(crate) fn execution_stages(plan: &mut Document, counters: Counters, below_sort: bool) {
    let is_sort = plan.get_str("stage") == Ok("SORT");
    let returned = match plan.get_str("stage").unwrap() {
        "COLLSCAN" => {
            plan.insert("docsExamined", counters.documents);
            counters.matched
        }
        "EXPRESS_IXSCAN" => {
            plan.insert("docsExamined", counters.documents);
            plan.insert("keysExamined", counters.keys);
            counters.projected
        }
        "IXSCAN" => {
            plan.insert("keysExamined", counters.keys);
            counters.keys
        }
        "FETCH" => {
            plan.insert("docsExamined", counters.documents);
            counters.matched
        }
        "SKIP" => counters.selected,
        "LIMIT" => counters.projected,
        "PROJECTION_DEFAULT" if below_sort => counters.sort_projected,
        "PROJECTION_DEFAULT" => counters.projected,
        "SORT" => {
            plan.insert("usedDisk", counters.sort_spills != 0);
            plan.insert("spills", counters.sort_spills);
            plan.insert("spilledDataStorageSize", counters.sort_spilled_bytes);
            counters.sorted
        }
        "EOF" => 0,
        _ => unreachable!("unsupported explain stage"),
    };
    plan.insert("nReturned", returned);
    if let Ok(child) = plan.get_document_mut("inputStage") {
        execution_stages(child, counters, below_sort || is_sort);
    }
}
