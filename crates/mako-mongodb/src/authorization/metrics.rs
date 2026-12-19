//! Count one request per authentication conversation, irrespective of the
//! number of saslContinue messages. Speculation contributes to both totals.
use super::{settings::METHODS, *};
use std::{
    sync::atomic::{AtomicI64, Ordering::Relaxed},
    time::Instant,
};

#[derive(Default)]
struct Totals {
    received: AtomicI64,
    successful: AtomicI64,
}

impl Totals {
    fn snapshot(&self) -> Document {
        doc! {"received":self.received.load(Relaxed),"successful":self.successful.load(Relaxed)}
    }
}

#[derive(Default)]
struct Method {
    all: Totals,
    speculative: Totals,
}

#[derive(Default)]
pub(super) struct Counters {
    queries: AtomicI64,
    micros: AtomicI64,
    methods: [Method; METHODS.len()],
}

pub(super) struct Attempt {
    index: usize,
    speculative: bool,
    start: Instant,
}

impl Counters {
    pub fn negotiation(&self) {
        self.queries.fetch_add(1, Relaxed);
    }
    pub fn start(&self, name: Option<&str>, speculative: bool) -> Option<Attempt> {
        let index = METHODS.iter().position(|n| Some(*n) == name)?;
        let method = &self.methods[index];
        method.all.received.fetch_add(1, Relaxed);
        if speculative {
            method.speculative.received.fetch_add(1, Relaxed);
        }
        Some(Attempt {
            index,
            speculative,
            start: Instant::now(),
        })
    }
    pub fn finish(&self, attempt: Attempt, successful: bool) {
        self.micros.fetch_add(
            attempt.start.elapsed().as_micros().min(i64::MAX as u128) as i64,
            Relaxed,
        );
        if successful {
            let method = &self.methods[attempt.index];
            method.all.successful.fetch_add(1, Relaxed);
            if attempt.speculative {
                method.speculative.successful.fetch_add(1, Relaxed);
            }
        }
    }
    pub fn snapshot(&self, settings: &Settings) -> Document {
        let mut methods = Document::new();
        for (name, method) in METHODS.into_iter().zip(&self.methods) {
            if name == "SCRAM-SHA-1" && !settings.supports(name) {
                continue;
            }
            methods.insert(
                name,
                doc! {
                    "speculativeAuthenticate":method.speculative.snapshot(),
                    "clusterAuthenticate":{"received":0_i64,"successful":0_i64},
                    "authenticate":method.all.snapshot(),
                },
            );
        }
        doc! {"saslSupportedMechsReceived":self.queries.load(Relaxed),
        "mechanisms":methods, "totalAuthenticationTimeMicros":self.micros.load(Relaxed)}
    }
}
