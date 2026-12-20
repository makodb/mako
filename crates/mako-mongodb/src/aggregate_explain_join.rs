//! Physical counters on a native lookup include all operations under the
//! join. Keep the source scan figures separate from later foreign reads.
use super::*;

#[derive(Default)]
pub(super) struct Totals {
    docs: u64,
    keys: u64,
    scans: u64,
    seeks: u64,
    index_seeks: u64,
    indexes: Vec<String>,
}

impl Totals {
    pub(super) fn from_scan(mut source: &Document, s: &Stats) -> Self {
        let mut totals = Self {
            docs: s.docs,
            keys: s.keys,
            ..Self::default()
        };
        loop {
            match source.get_str("stage").unwrap() {
                "COLLSCAN" | "CLUSTERED_IXSCAN" => totals.scans += 1,
                "FETCH" => totals.seeks += s.docs,
                "IXSCAN" | "COUNT_SCAN" => {
                    totals.index_seeks += s.seeks;
                    if let Ok(name) = source.get_str("indexName") {
                        totals.indexes.push(name.to_owned());
                    }
                }
                _ => (),
            }
            let Ok(child) = source.get_document("inputStage") else {
                break;
            };
            source = child;
        }
        totals
    }

    fn add_to(&self, stats: &mut Document) {
        stats.extend(doc!{"totalDocsExamined":number(self.docs),"totalKeysExamined":number(self.keys),
            "collectionScans":number(self.scans),"collectionSeeks":number(self.seeks),
            "indexScans":0,"indexSeeks":number(self.index_seeks),"indexesUsed":self.indexes.clone()});
    }
}

impl Slots {
    pub(super) fn join(
        &mut self,
        node: &Node,
        input: Document,
        totals: &mut Totals,
        residual: bool,
    ) -> Document {
        let Operator::Lookup(join) = &node.op else {
            unreachable!()
        };
        let id = node.node;
        let n = node.returned;
        let (docs, keys, seeks) = join.native_stats();
        totals.docs += docs;
        totals.keys += keys;
        let strategy = node.spec.get_str("strategy").unwrap();
        let table = node.spec.get_str("foreignCollection").unwrap();
        let result = match strategy {
            "HashJoin" => {
                totals.scans += 1;
                let mut right = stage("scan", id, docs, true);
                right.insert("numReads", number(docs));
                let mut hash = stage("hash_lookup", id, n, true);
                totals.add_to(&mut hash);
                hash.extend(
                    doc! {"usedDisk":false,"spilledRecords":0,"spilledBytesApprox":0,
                    "inputStages":[input,right]},
                );
                let mut result = stage("project", id, n, true);
                result.insert("inputStage", hash);
                result
            }
            "NonExistentForeignCollection" => {
                let mut result = stage("project", id, n, true);
                result.insert("inputStage", input);
                result
            }
            _ => {
                let indexed = strategy == "IndexedLoopJoin";
                let mut inner = if indexed {
                    let name = node.spec.get_str("indexName").unwrap();
                    totals.indexes.push(name.to_owned());
                    totals.seeks += docs;
                    totals.index_seeks += seeks;
                    let mut ix = stage("ixseek", id, keys, true);
                    ix.extend(
                        doc! {"indexName":name,"keysExamined":number(keys),"seeks":number(seeks)},
                    );
                    let mut fetch = stage("seek", id, docs, true);
                    fetch.insert("inputStage", ix);
                    fetch
                } else {
                    totals.scans += node.input;
                    stage("scan", id, docs, true)
                };
                inner.insert("numReads", number(docs));
                inner.insert("opens", number(node.input));
                inner.insert("closes", number(node.input));
                let mut result = stage("nlj", id, n, true);
                totals.add_to(&mut result);
                result.insert("outerStage", input);
                result.insert("innerStage", inner);
                result
            }
        };
        let slot = self.allocate();
        self.instructions
            .push(format!("[{id}] {strategy} {table:?} s{slot}"));
        let kind = if residual { "mkobj" } else { "mkbson" };
        self.instructions.push(format!("[{id}] {kind} s{slot}"));
        let mut root = stage(kind, id, n, true);
        root.insert("inputStage", result);
        root
    }
}
