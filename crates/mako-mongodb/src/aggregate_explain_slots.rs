//! Translate a Mako group plan into the version 2 explain envelope.
//! Logical node numbers are separate from the physical slots. The latter
//! name Mako's input record, group key, accumulator states and result.
use super::*;
use std::fmt::Write;

pub(super) struct Rendered {
    pub(super) plan: Document,
    pub(super) execution: Document,
}

fn scan_node(mut scan: Document, id: &mut i32) -> Document {
    let child = scan.remove("inputStage").map(|node| {
        let Bson::Document(child) = node else {
            unreachable!()
        };
        scan_node(child, id)
    });
    *id += 1;
    scan.remove("isCached");
    let kind = scan.remove("stage").unwrap();
    let mut node = doc! {"stage":kind, "planNodeId":*id};
    if matches!(node.get_str("stage"), Ok("COLLSCAN" | "CLUSTERED_IXSCAN"))
        && !scan.contains_key("filter")
    {
        node.insert("filter", Document::new());
    }
    if matches!(
        node.get_str("stage"),
        Ok("PROJECTION_SIMPLE" | "PROJECTION_COVERED")
    ) {
        if let Ok(fields) = scan.get_document_mut("transformBy") {
            for (_, value) in fields.iter_mut() {
                if let Bson::Int32(flag) = value {
                    *value = Bson::Boolean(*flag != 0);
                }
            }
        }
    }
    node.extend(scan);
    if let Some(child) = child {
        node.insert("inputStage", child);
    }
    node
}

pub(super) fn logical(plan: &Plan, groups: &mut [Group], implicit: bool) -> Document {
    let mut id = 0;
    let mut node = scan_node(plan.render(None), &mut id);
    if node.get_str("stage") == Ok("EOF") {
        return node;
    }
    // A group consumes the scan fields directly when no intervening
    // operation needs the dependency projection. Its id remains reserved.
    if implicit && node.get_str("stage") == Ok("PROJECTION_SIMPLE") {
        let Bson::Document(input) = node.remove("inputStage").unwrap() else {
            unreachable!()
        };
        node = input;
    }
    for group in groups {
        id += 1;
        group.node = id;
        node = doc! {"stage":"GROUP", "planNodeId":id,"inputStage":node};
    }
    node
}

fn stage(name: &str, id: i32, rows: u64, eof: bool) -> Document {
    doc! {"stage":name, "planNodeId":id, "nReturned":number(rows),
    "executionTimeMillisEstimate":0, "opens":1,"closes":1,"saveState":0,"restoreState":0,
    "isEOF":i32::from(eof)}
}

#[derive(Default)]
struct Slots {
    next: i32,
    instructions: Vec<String>,
}

impl Slots {
    fn allocate(&mut self) -> i32 {
        self.next += 1;
        self.next
    }

    fn scan(&mut self, node: &Document, m: &Metrics) -> Document {
        let id = node.get_i32("planNodeId").unwrap();
        let kind = node.get_str("stage").unwrap();
        let s = &m.read;
        let child = node
            .get_document("inputStage")
            .ok()
            .map(|input| self.scan(input, m));
        let eof = !s.stopped;
        let mut result = match kind {
            "EOF" => {
                self.instructions.push(format!("[{id}] coscan"));
                let mut doc = stage("limit", id, 0, true);
                doc.insert("limit", 0);
                doc.insert("inputStage", stage("coscan", id, 0, false));
                doc
            }
            "COLLSCAN" | "CLUSTERED_IXSCAN" => {
                let record = self.allocate();
                let rid = self.allocate();
                let mut scan = stage("scan", id, s.visited, eof);
                scan.extend(
                    doc! {"numReads":number(s.docs),"recordSlot":record,"recordIdSlot":rid,
                    "scanFieldNames":[],"scanFieldSlots":[]},
                );
                if let Ok(filter) = node.get_document("filter") {
                    if !filter.is_empty() {
                        self.instructions
                            .push(format!("[{id}] scan s{record} s{rid}"));
                        let mut check = stage("filter", id, s.matched, eof);
                        check.insert("numTested", number(s.visited));
                        check.insert("filter", filter.to_string());
                        check.insert("inputStage", scan);
                        scan = check;
                    }
                }
                scan
            }
            "IXSCAN" | "COUNT_SCAN" => {
                let mut scan = stage("ixseek", id, s.visited, eof);
                scan.extend(
                    doc! {"indexName":node.get_str("indexName").unwrap_or("_id_"),
                    "keysExamined":number(s.keys),"seeks":number(s.seeks),
                    "numReads":number(s.keys+u64::from(eof)),"recordIdSlot":self.allocate(),
                    "outputSlots":[]},
                );
                scan
            }
            "FETCH" => {
                let mut fetch = stage("nlj", id, s.matched, eof);
                fetch.extend(
                    doc! {"totalDocsExamined":number(s.docs),"totalKeysExamined":number(s.keys),
                    "collectionSeeks":number(s.docs),"indexSeeks":number(s.seeks)},
                );
                let mut seek = stage("seek", id, s.docs, true);
                seek.extend(doc!{"recordSlot":self.allocate(),"recordIdSlot":self.allocate(),"numReads":number(s.docs)});
                fetch.insert("innerStage", seek);
                fetch
            }
            "SORT" => {
                let mut sort = stage("sort", id, m.sorted, eof);
                sort.extend(doc! {"memLimit":number(crate::sort::MEMORY_LIMIT as u64),
                "totalDataSizeSorted":number(m.bytes),"usedDisk":m.spills>0,
                "spills":m.spills,"spilledDataStorageSize":m.spilled_bytes});
                sort
            }
            "LIMIT" | "SKIP" => {
                let skip = kind == "SKIP";
                let mut window = stage(
                    if skip { "limitskip" } else { "limit" },
                    id,
                    m.returned,
                    !skip || eof,
                );
                let field = if skip { "skipAmount" } else { "limitAmount" };
                if let Some(n) = node.get(field) {
                    window.insert(if skip { "skip" } else { "limit" }, n.clone());
                }
                window
            }
            _ => {
                let mut project = stage("project", id, m.returned, eof);
                if let Ok(fields) = node.get_document("transformBy") {
                    let mut projection = Document::new();
                    projection.insert(self.allocate().to_string(), fields.to_string());
                    project.insert("projections", projection);
                }
                project
            }
        };
        if let Some(child) = child {
            result.insert(
                if kind == "FETCH" {
                    "outerStage"
                } else {
                    "inputStage"
                },
                child,
            );
        }
        self.instructions
            .push(format!("[{id}] {}", result.get_str("stage").unwrap()));
        result
    }

    fn group(&mut self, group: &Group, input: Document, residual: bool) -> Document {
        let id = group.node;
        let mut key_slots = Vec::new();
        let key = group.spec.get("_id").unwrap();
        if !key.as_document().is_some_and(|v| v.contains_key("$const")) {
            key_slots.push(self.allocate());
        }
        let mut expressions = Document::new();
        let mut initial = Document::new();
        let mut merge = Document::new();
        let mut project = if residual {
            "newObj(".to_string()
        } else {
            "newBsonObj(".to_string()
        };
        let mut ops = Vec::new();
        for (field, expression) in &group.spec {
            if field == "_id" {
                if let Some(key) = key_slots.first() {
                    let _ = write!(&mut project, "\"_id\", s{key}");
                } else {
                    let _ = write!(&mut project, "\"_id\", {expression}");
                }
                continue;
            }
            let slot = self.allocate();
            let value = expression.to_string();
            expressions.insert(slot.to_string(), &value);
            initial.insert(slot.to_string(), Bson::Null);
            merge.insert(slot.to_string(), format!("merge(s{slot})"));
            let _ = write!(&mut project, ", {field:?}, s{slot}");
            ops.push(format!("s{slot} = {value}"));
        }
        expressions.insert("initExprs", initial);
        project.push(')');
        let names = key_slots
            .iter()
            .map(|slot| format!("s{slot}"))
            .collect::<Vec<_>>();
        self.instructions.push(format!(
            "[{id}] group [{}] [{}]",
            names.join(", "),
            ops.join(", ")
        ));
        let mut measurements = Document::new();
        if let Operator::Aggregate(g) = &group.op {
            g.describe_stats(&mut measurements);
        }
        let count = |name: &str| number(measurements.get_i64(name).unwrap_or(0) as u64);
        let mut state = stage("group", id, group.returned, true);
        state.extend(doc!{"groupBySlots":key_slots,"expressions":expressions,"mergingExprs":merge,
            "usedDisk":measurements.get_bool("usedDisk").unwrap_or(false), "spills":count("spills"),
            "spilledBytes":count("numBytesSpilledEstimate"),"spilledRecords":count("spilledRecords"),
            "spilledDataStorageSize":count("spilledDataStorageSize"),"inputStage":input});
        let slot = self.allocate();
        let mut result = stage("project", id, group.returned, true);
        let mut projection = Document::new();
        self.instructions
            .push(format!("[{id}] project [s{slot} = {project}]"));
        projection.insert(slot.to_string(), project);
        result.extend(doc! {"projections":projection,"inputStage":state});
        result
    }
}

pub(super) fn render(
    logical: Document,
    groups: &[Group],
    metrics: &Metrics,
    residual: bool,
) -> Rendered {
    let mut source = &logical;
    while source.get_str("stage") == Ok("GROUP") {
        source = source.get_document("inputStage").unwrap();
    }
    let mut slots = Slots::default();
    let mut execution = slots.scan(source, metrics);
    if source.get_str("stage") != Ok("EOF") {
        for group in groups {
            execution = slots.group(group, execution, residual);
        }
    } else {
        slots.allocate();
    }
    slots.instructions.reverse();
    let plan = doc! {"isCached":false, "queryPlan":logical, "slotBasedPlan":{
    "slots":format!("$$RESULT=s{} env: {{  }}",slots.next),
    "stages": slots.instructions.join("\n")}};
    Rendered { plan, execution }
}
