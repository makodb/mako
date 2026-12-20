//! Native groups consume the verified rows of a text cursor. A suffix
//! constraint can test the index key before the record is fetched.
use super::*;

fn rows(node: &Document) -> u64 {
    match node.get("nReturned") {
        Some(Bson::Int32(n)) => *n as u64,
        Some(Bson::Int64(n)) => *n as u64,
        _ => 0,
    }
}

impl Slots {
    fn unique(&mut self, id: i32, input: Document, duplicates: u64, eof: bool) -> Document {
        let count = rows(&input);
        let mut unique = stage("unique", id, count.saturating_sub(duplicates), eof);
        unique.extend(doc! {
            "dupsTested":number(count), "dupsDropped":number(duplicates),
            "keySlots":[self.allocate()], "inputStage": input
        });
        self.instructions.push(format!("[{id}] unique"));
        unique
    }

    fn text_filter(
        &mut self,
        id: i32,
        input: Document,
        count: u64,
        eof: bool,
        expression: String,
    ) -> Document {
        let mut filter = stage("filter", id, count, eof);
        filter.extend(
            doc! {"numTested":number(rows(&input)), "filter":expression, "inputStage":input},
        );
        self.instructions.push(format!("[{id}] filter"));
        filter
    }

    fn term(&mut self, node: &Document, m: &Metrics, ordinal: usize) -> Document {
        let empty = Stats::default();
        let stats = m.read.branches.get(ordinal).unwrap_or(&empty);
        let seek = self.scan(node, m, stats);
        if node.get_bool("isMultiKey").unwrap_or(false) {
            self.unique(node.get_i32("planNodeId").unwrap(), seek, 0, !stats.stopped)
        } else {
            seek
        }
    }

    fn postings(&mut self, node: &Document, m: &Metrics) -> Document {
        let s = &m.read;
        let id = node.get_i32("planNodeId").unwrap();
        let input = match node.get_str("stage").unwrap() {
            "IXSCAN" => self.term(node, m, 0),
            "OR" => {
                let children = node.get_array("inputStages").unwrap();
                let branches: Vec<_> = children
                    .iter()
                    .enumerate()
                    .map(|(i, child)| self.term(child.as_document().unwrap(), m, i))
                    .collect();
                let mut union = stage("union", id, branches.iter().map(rows).sum(), !s.stopped);
                union.insert("inputStages", branches);
                self.instructions.push(format!("[{id}] union"));
                self.unique(id, union, s.duplicates, !s.stopped)
            }
            _ => self.scan(node, m, s),
        };
        if let Ok(filter) = node.get_document("filter") {
            self.text_filter(id, input, s.visited, !s.stopped, filter.to_string())
        } else {
            input
        }
    }

    // A second FETCH over a text match already has the document. That
    // operation tests the remaining predicate without a second storage seek.
    fn text_fetch(
        &mut self,
        id: i32,
        input: Document,
        s: &Stats,
        name: &str,
        reuse: bool,
    ) -> Document {
        let n = rows(&input);
        let mut join = stage("nlj", id, n, !s.stopped);
        let names: Vec<_> = s.branches.iter().map(|_| name).collect();
        join.extend(doc! {
            "totalDocsExamined": number(s.docs), "totalKeysExamined":number(s.keys),
            "collectionScans":0, "collectionSeeks":number(s.docs),
            "indexScans":0,"indexSeeks":number(s.seeks), "indexesUsed":names,
            "innerOpens":number(n),"innerCloses":i32::from(n>0),
            "outerProjects":[], "outerCorrelated":[], "outerStage":input
        });
        let seek_count = if reuse { 0 } else { n };
        let mut seek = stage("seek", id, seek_count, false);
        seek.extend(
            doc! {"recordSlot":self.allocate(),"recordIdSlot":self.allocate(),
            "numReads":number(seek_count), "scanFieldNames":[], "scanFieldSlots":[]},
        );
        let mut limit = stage("limit", id, seek_count, seek_count > 0);
        limit.extend(doc! {"limit":1,"inputStage":seek});
        if reuse {
            let mut project = stage("project", id, n, n > 0);
            let mut once = stage("limit", id, n, n > 0);
            once.extend(doc! {"limit":1,"inputStage":stage("coscan",id,n,false)});
            project.insert("inputStage", once);
            let mut branch = stage("branch", id, n, n > 0);
            branch.extend(
                doc! {"numTested":number(n),"thenBranchOpens":0,"elseBranchOpens":number(n),
                "thenStage":limit,"elseStage":project},
            );
            join.insert("innerStage", branch);
        } else {
            join.insert("innerStage", limit);
        }
        self.instructions.push(format!("[{id}] nlj"));
        join
    }

    pub(super) fn text_match(&mut self, node: &Document, m: &Metrics) -> Document {
        let s = &m.read;
        let id = node.get_i32("planNodeId").unwrap();
        let name = node.get_str("indexName").unwrap();
        let fetch = node.get_document("inputStage").unwrap();
        let input = self.postings(fetch.get_document("inputStage").unwrap(), m);
        let joined = self.text_fetch(fetch.get_i32("planNodeId").unwrap(), input, s, name, false);
        let terms = node.get_document("parsedTextQuery").unwrap();
        self.text_filter(
            id,
            joined,
            s.checks,
            !s.stopped,
            format!("ftsMatch({terms})"),
        )
    }

    pub(super) fn text_residual(
        &mut self,
        node: &Document,
        text: &Document,
        m: &Metrics,
    ) -> Document {
        let s = &m.read;
        let id = node.get_i32("planNodeId").unwrap();
        let name = text.get_str("indexName").unwrap();
        let input = self.text_match(text, m);
        let joined = self.text_fetch(id, input, s, name, true);
        self.text_filter(
            id,
            joined,
            s.matched,
            !s.stopped,
            node.get_document("filter").unwrap().to_string(),
        )
    }
}
