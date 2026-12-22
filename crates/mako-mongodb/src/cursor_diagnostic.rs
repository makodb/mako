//! Cursor activity retained across getMore calls, independent of scan storage.
use bson::{doc, DateTime, Document};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Diagnostic {
    pub(crate) routed: bool,
    pub(crate) transaction: Option<i64>,
    pub(crate) point: Option<crate::storage::history::Point>,
    pub owner: Option<crate::authorization::access::Owner>,
    catalog: crate::authorization::access::Catalog,
    created: DateTime,
    accessed: DateTime,
    documents: i64,
    batches: i64,
    command: Arc<Document>,
}

impl Diagnostic {
    pub(crate) fn output_command(&self) -> &Document {
        &self.command
    }

    pub(crate) fn routed_aggregate(&self) -> bool {
        self.routed
            && self
                .command
                .keys()
                .next()
                .is_some_and(|name| name == "aggregate")
    }

    pub(crate) fn metadata_check(&self) -> bool {
        self.routed
            && self
                .command
                .keys()
                .next()
                .is_some_and(|name| name == crate::router::consistency::NAME)
    }

    pub(crate) fn no_timeout(&self) -> bool {
        self.command.get_bool("noCursorTimeout") == Ok(true)
    }
    pub fn is_new(&self) -> bool {
        self.batches == 0
    }
    pub fn returned_second_batch(&self) -> bool {
        self.batches == 2
    }
    pub fn new(command: &Document) -> Self {
        let now = DateTime::now();
        Self {
            routed: crate::router::active(),
            transaction: None,
            point: None,
            owner: crate::authorization::access::owner(),
            catalog: crate::authorization::access::Catalog::capture(),
            created: now,
            accessed: now,
            documents: 0,
            batches: 0,
            command: crate::operation::current_command()
                .unwrap_or_else(|| Arc::new(command.clone())),
        }
    }

    pub(crate) fn authorize(&self) -> crate::error::Result<()> {
        crate::authorization::access::continuation(
            self.owner.as_ref(),
            &self.command,
            &self.catalog,
        )
    }

    pub fn returned(&mut self, documents: usize) {
        let now = DateTime::now();
        if self.batches == 0 {
            self.created = now;
        }
        self.accessed = now;
        self.documents = self
            .documents
            .saturating_add(documents.min(i64::MAX as usize) as i64);
        self.batches = self.batches.saturating_add(1);
    }

    pub fn document(&self, id: i64) -> Document {
        doc! {
            "cursorId":id,
            "createdDate":self.created,
            "lastAccessDate":self.accessed,
            "nDocsReturned":self.documents,
            "nBatchesReturned":self.batches,
            "noCursorTimeout":self.no_timeout(),
            "tailable":self.command.get_bool("tailable")==Ok(true),
            "awaitData":self.command.get_bool("awaitData")==Ok(true),
            "originatingCommand":self.command.as_ref().clone(),
        }
    }
}
