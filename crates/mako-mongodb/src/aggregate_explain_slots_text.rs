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

    fn term(&mut self, node: &Document, m: &Metrics, prefix: &Stats, ordinal: usize) -> Document {
        let empty = Stats::default();
        let stats = prefix.branches.get(ordinal).unwrap_or(&empty);
        let seek = self.scan(node, m, stats);
        if node.get_bool("isMultiKey").unwrap_or(false) {
            self.unique(node.get_i32("planNodeId").unwrap(), seek, 0, !stats.stopped)
        } else {
            seek
        }
    }

    fn postings(&mut self, node: &Document, m: &Metrics, s: &Stats) -> Document {
        let id = node.get_i32("planNodeId").unwrap();
        let input = match node.get_str("stage").unwrap() {
            "IXSCAN" => self.term(node, m, s, 0),
            "OR" => {
                let children = node.get_array("inputStages").unwrap();
                let branches: Vec<_> = children
                    .iter()
                    .enumerate()
                    .map(|(i, child)| self.term(child.as_document().unwrap(), m, s, i))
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
        names: Vec<&str>,
        reused: Option<u64>,
    ) -> Document {
        let n = rows(&input);
        let mut join = stage("nlj", id, n, !s.stopped);
        join.extend(doc! {
            "totalDocsExamined": number(s.docs), "totalKeysExamined":number(s.keys),
            "collectionScans":0, "collectionSeeks":number(s.docs),
            "indexScans":0,"indexSeeks":number(s.seeks), "indexesUsed":names,
            "innerOpens":number(n),"innerCloses":i32::from(n>0),
            "outerProjects":[], "outerCorrelated":[], "outerStage":input
        });
        let seek_count = n.saturating_sub(reused.unwrap_or(0));
        let mut seek = stage("seek", id, seek_count, false);
        seek.extend(
            doc! {"recordSlot":self.allocate(),"recordIdSlot":self.allocate(),
            "numReads":number(seek_count), "scanFieldNames":[], "scanFieldSlots":[]},
        );
        let mut limit = stage("limit", id, seek_count, seek_count > 0);
        limit.extend(doc! {"limit":1,"inputStage":seek});
        if let Some(reuse) = reused {
            let mut project = stage("project", id, reuse, reuse > 0);
            let mut once = stage("limit", id, reuse, reuse > 0);
            once.extend(doc! {"limit":1,"inputStage":stage("coscan",id,reuse,false)});
            project.insert("inputStage", once);
            let mut branch = stage("branch", id, n, n > 0);
            branch.extend(
                doc! {"numTested":number(n),"thenBranchOpens":number(seek_count),"elseBranchOpens":number(reuse),
                "thenStage":limit,"elseStage":project},
            );
            join.insert("innerStage", branch);
        } else {
            join.insert("innerStage", limit);
        }
        self.instructions.push(format!("[{id}] nlj"));
        join
    }

    pub(super) fn text_match(&mut self, node: &Document, m: &Metrics, s: &Stats) -> Document {
        let id = node.get_i32("planNodeId").unwrap();
        let name = node.get_str("indexName").unwrap();
        let fetch = node.get_document("inputStage").unwrap();
        let input = self.postings(fetch.get_document("inputStage").unwrap(), m, s);
        let joined = self.text_fetch(
            fetch.get_i32("planNodeId").unwrap(),
            input,
            s,
            vec![name; s.branches.len()],
            None,
        );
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
        s: &Stats,
    ) -> Document {
        let id = node.get_i32("planNodeId").unwrap();
        let name = text.get_str("indexName").unwrap();
        let input = self.text_match(text, m, s);
        let joined = self.text_fetch(id, input, s, vec![name; s.branches.len()], Some(s.checks));
        self.text_filter(
            id,
            joined,
            s.matched,
            !s.stopped,
            node.get_document("filter").unwrap().to_string(),
        )
    }

    fn point_input(&mut self, scan: &Document, m: &Metrics, s: &Stats) -> Document {
        let id = scan.get_i32("planNodeId").unwrap();
        let mut seek = self.scan(scan, m, s);
        if s.point_probes != 0 {
            seek.insert("numReads", number(s.keys));
        }
        if s.point_probes < 2 {
            return seek;
        }
        let count = s.seeks;
        let mut once = stage("limit", id, 1, true);
        once.extend(doc! {"limit":1,"inputStage":stage("coscan",id,1,false)});
        let mut unwind = stage("unwind", id, count, !s.stopped);
        unwind.insert("inputStage", once);
        let mut project = stage("project", id, count, !s.stopped);
        project.insert("inputStage", unwind);
        let mut join = stage("nlj", id, s.visited, !s.stopped);
        join.extend(doc! {
            "totalDocsExamined":0, "totalKeysExamined":number(s.keys),
            "collectionScans":0,"collectionSeeks":0,"indexScans":0,
            "indexSeeks":number(s.seeks), "indexesUsed":[scan.get_str("indexName").unwrap()],
            "innerOpens":number(count),"innerCloses":i32::from(count>0),
            "outerStage":project,"innerStage":seek
        });
        self.instructions.push(format!("[{id}] nlj"));
        join
    }

    pub(super) fn text_union(
        &mut self,
        node: &Document,
        fetch: Option<&Document>,
        m: &Metrics,
        s: &Stats,
    ) -> Document {
        let id = node.get_i32("planNodeId").unwrap();
        let empty = Stats::default();
        let mut children = Vec::new();
        let mut names = Vec::new();
        for (i, child) in node.get_array("inputStages").unwrap().iter().enumerate() {
            let branch = child.as_document().unwrap();
            let input = branch
                .get_document("inputStage")
                .ok()
                .filter(|_| branch.get_str("stage") == Ok("FETCH"));
            let scan = input.unwrap_or(branch);
            let work = s.branches.get(i).unwrap_or(&empty);
            let name = scan.get_str("indexName").unwrap();
            let mut physical = if scan.get_str("stage") == Ok("TEXT_MATCH") {
                names.extend(std::iter::repeat_n(name, work.branches.len()));
                self.scan(branch, m, work)
            } else {
                names.push(name);
                self.point_input(scan, m, work)
            };
            if input.is_some() && scan.get_str("stage") == Ok("IXSCAN") {
                let branch_id = branch.get_i32("planNodeId").unwrap();
                physical = self.text_fetch(branch_id, physical, work, vec![name], None);
                if let Ok(predicate) = branch.get_document("filter") {
                    physical = self.text_filter(
                        branch_id,
                        physical,
                        work.matched,
                        !work.stopped,
                        predicate.to_string(),
                    );
                }
            }
            children.push(physical);
        }
        let mut union = stage("union", id, children.iter().map(rows).sum(), !s.stopped);
        union.insert("inputStages", children);
        self.instructions.push(format!("[{id}] union"));
        let mut output = self.unique(id, union, s.duplicates, !s.stopped);
        if let Some(fetch) = fetch {
            let id = fetch.get_i32("planNodeId").unwrap();
            output = self.text_fetch(id, output, s, names, Some(s.checks));
            if let Ok(predicate) = fetch.get_document("filter") {
                output = self.text_filter(id, output, s.matched, !s.stopped, predicate.to_string());
            }
        }
        output
    }
}
