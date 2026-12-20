//! Lookup stages expose their join specification and combined
//! foreign query statistics. Cached values do not open another cursor.
use super::*;
use crate::explain::Execution;
use bson::FieldPath;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Metrics {
    docs: i64,
    pub(super) keys: i64,
    scans: i64,
    indexes: BTreeSet<String>,
}

impl Metrics {
    pub(super) fn opened(&mut self, pipeline: &mut Pipeline, clustered: bool) {
        if pipeline.source_done {
            return;
        }
        pipeline.source_metadata.clustered = clustered;
        match pipeline.lookup_access() {
            None => self.scans += 1,
            Some("_id_") if clustered => self.scans += 1,
            Some(index) => {
                self.indexes.insert(index.to_owned());
            }
        }
    }
}

impl Lookup {
    pub(in super::super) fn dependencies(&mut self, deps: &mut crate::expression::Dependencies) {
        if let Some(local) = &self.local {
            deps.insert(local);
        }
        for (_, expr) in &mut self.bindings {
            expr.dependencies(deps);
        }
        if self.output.len() > 1 {
            deps.insert(&self.output[..1]);
        }
    }

    pub(in super::super) fn describe(&mut self, execute: bool) -> Result<Document> {
        // An express point read or an earlier classic stage can end
        // the executable prefix after the initial join classification.
        self.set_classic_keys(true);
        self.foreign_plan = None;
        let path = |p: &[FieldName]| Bson::from_string_bytes(p.join_names(".").as_bytes().to_vec());
        let from = if self.documents.is_some() {
            "$cmd.aggregate"
        } else {
            self.view_name.as_deref().unwrap_or(&self.collection)
        };
        let mut spec = doc! {"from":from,"as":path(&self.output)};
        if let (Some(local), Some(foreign)) = (&self.local, &self.foreign) {
            spec.insert("localField", path(local));
            spec.insert(
                "foreignField",
                Bson::from_string_bytes(foreign.as_bytes().to_vec()),
            );
        }
        let mut pipeline = self.pipeline[self.view_stages..].to_vec();
        if let Some(input) = &self.documents {
            pipeline.insert(0, Bson::Document(doc! {"$documents":input}));
        }
        if let Some(q) = &self.absorbed_match {
            pipeline.push(Bson::Document(doc! {"$match":q.explain_document()?}));
        }
        if self.local.is_none() || !pipeline.is_empty() {
            let mut bindings = Document::new();
            for (name, expr) in &self.bindings {
                bindings.insert(
                    name,
                    expr.serialize_for_plan()?
                        .materialize(crate::expression::MAX_RESULT_BYTES)?,
                );
            }
            spec.insert("let", bindings);
            spec.insert("pipeline", pipeline);
        }
        if let Some(unwind) = &self.unwind {
            let mut u = unwind.explain().remove("$unwind").unwrap();
            let u = u.as_document_mut().unwrap();
            u.remove("path");
            let mut options = doc! {"preserveNullAndEmptyArrays":unwind.preserves()};
            if let Some(index) = u.remove("includeArrayIndex") {
                options.insert("includeArrayIndex", index);
            }
            spec.insert("unwinding", options);
        }
        if execute {
            self.explain = Some(Box::default());
        }
        Ok(doc! {"$lookup":spec})
    }

    pub(in super::super) fn native_plan(&mut self, database: &str, execute: bool) -> Document {
        let path = |p: &[FieldName]| Bson::from_string_bytes(p.join_names(".").as_bytes().to_vec());
        let database = self.database.as_deref().unwrap_or(database);
        let mut spec = doc! {"foreignCollection":format!("{database}.{}", self.collection),
        "localField":path(self.local.as_ref().unwrap()),
        "foreignField":Bson::from_string_bytes(self.foreign.as_ref().unwrap().as_bytes().to_vec()),
        "asField":path(&self.output)};
        spec.extend(self.foreign_plan.as_ref().unwrap().describe());
        spec.insert("scanDirection", "forward");
        if execute {
            self.explain = Some(Box::default());
        }
        spec
    }

    pub(in super::super) fn open_native(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
    ) -> Result<()> {
        self.measured(|join| {
            let _physical = join.ordering.as_ref().map(|o| o.enter());
            let db = join.database.as_deref().unwrap_or(database);
            join.foreign_plan
                .as_mut()
                .unwrap()
                .open(tx, db, &join.collection)
        })
    }

    pub(in super::super) fn native_stats(&self) -> (u64, u64, u64) {
        self.explain
            .as_ref()
            .map(|stats| {
                (
                    stats.docs as u64,
                    stats.keys as u64,
                    self.foreign_plan.as_ref().unwrap().seeks,
                )
            })
            .unwrap_or_default()
    }

    pub(in super::super) fn measured<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if self.explain.is_none() {
            return run(self);
        }
        // Include work done during foreign plan selection, as well as
        // rows fetched on the first and subsequent unwind pulls.
        let trace = Execution::new();
        let result = run(self);
        let count = trace.counters();
        let stats = self.explain.as_mut().unwrap();
        stats.docs += count.documents;
        stats.keys += count.keys;
        result
    }

    pub(in super::super) fn describe_stats(&mut self, stage: &mut Document) {
        if let Some(stats) = self.explain.take() {
            stage.extend(doc!{"totalDocsExamined":stats.docs,"totalKeysExamined":stats.keys,
            "collectionScans":stats.scans,"indexesUsed":stats.indexes.into_iter().collect::<Vec<_>>()});
        }
    }
}
