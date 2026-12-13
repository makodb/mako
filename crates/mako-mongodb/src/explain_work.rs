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
        document.insert("nReturned", self.advanced);
        document.insert(
            "executionTimeMillisEstimate",
            self.elapsed.as_millis() as i64,
        );
        document.insert("works", self.works);
        document.insert("advanced", self.advanced);
        document.insert("needTime", self.need_time);
        document.insert("needYield", 0i64);
        document.insert("saveState", 0i64);
        document.insert("restoreState", 0i64);
        document.insert("isEOF", i32::from(self.eof));
        if self.failed {
            document.insert("failed", true);
        }
    }
}
