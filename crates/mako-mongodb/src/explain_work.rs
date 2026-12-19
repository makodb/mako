//! Work counters recorded while an explain stage executes.
use crate::{error::Result, index_scan::Step};
use bson::Document;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Stats {
    pub elapsed: Duration,
    pub works: i64,
    pub advanced: i64,
    pub need_time: i64,
    pub documents: i64,
    pub eof: bool,
    pub failed: bool,
}

impl Stats {
    pub fn record<T>(&mut self, result: &Result<Step<T>>, elapsed: Duration, eof: bool) {
        self.works += 1;
        self.elapsed += elapsed;
        match result {
            Ok(Step::Advanced(_)) => self.advanced += 1,
            Ok(Step::NeedTime) => self.need_time += 1,
            Ok(Step::Eof) => self.eof = true,
            Err(_) => self.failed = true,
        }
        self.eof |= eof;
    }

    pub fn append(&self, document: &mut Document) {
        use crate::explain::read::number;
        document.insert("nReturned", number(self.advanced as u64));
        document.insert(
            "executionTimeMillisEstimate",
            number(self.elapsed.as_millis() as u64),
        );
        document.insert("works", number(self.works as u64));
        document.insert("advanced", number(self.advanced as u64));
        document.insert("needTime", number(self.need_time as u64));
        document.insert("needYield", 0);
        document.insert("saveState", 0);
        document.insert("restoreState", 0);
        document.insert("isEOF", i32::from(self.eof));
        if self.failed {
            document.insert("failed", true);
        }
    }
}
