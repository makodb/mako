//! Per-listener counts. Contacting a participant again costs a request,
//! but never a second participant. Commit accounting is separate from
//! transaction outcome because an initiated commit can fail.
use super::Lifetime;
use crate::router::Endpoint;
use bson::{doc, Document};
use std::time::Instant;

pub(super) fn slot() -> Option<usize> {
    match crate::router::endpoint() {
        Endpoint::Member => None,
        Endpoint::FirstRouter => Some(0),
        Endpoint::SecondRouter => Some(1),
    }
}

#[derive(Default)]
struct Commits {
    initiated: i64,
    successful: i64,
    micros: i64,
}

impl Commits {
    fn succeed(&mut self, started: Instant) {
        self.successful += 1;
        let elapsed = i64::try_from(started.elapsed().as_micros()).unwrap_or(i64::MAX);
        self.micros = self.micros.saturating_add(elapsed);
    }

    fn document(&self) -> Document {
        doc! {"initiated": self.initiated, "successful": self.successful,
        "successfulDurationMicros": self.micros}
    }
}

#[derive(Default)]
pub(super) struct Router {
    pub(super) lifetime: Lifetime,
    contacted: i64,
    participants: i64,
    requests: i64,
    single: Commits,
    one_writer: Commits,
    read_only: Commits,
    two_phase: Commits,
    recovery: Commits,
}

impl Router {
    pub(super) fn snapshot(&self) -> Document {
        let mut report = self.lifetime.document();
        report.extend(doc! {
            "totalContactedParticipants": self.contacted,
            "totalParticipantsAtCommit": self.participants,
            "totalRequestsTargeted": self.requests,
            "commitTypes": {
                "noShards": Commits::default().document(),
                "singleShard": self.single.document(),
                "singleWriteShard": self.one_writer.document(),
                "readOnly": self.read_only.document(),
                "twoPhaseCommit": self.two_phase.document(),
                "recoverWithToken": self.recovery.document(),
            }
        });
        report
    }

    pub(super) fn recovered(&mut self, started: Instant) {
        self.recovery.initiated += 1;
        self.recovery.succeed(started);
    }

    fn counters(&mut self, class: Class) -> &mut Commits {
        match class {
            Class::Single => &mut self.single,
            Class::OneWriter => &mut self.one_writer,
            Class::ReadOnly => &mut self.read_only,
            Class::TwoPhase => &mut self.two_phase,
        }
    }
}

#[derive(Clone, Copy)]
enum Class {
    Single,
    OneWriter,
    ReadOnly,
    TwoPhase,
}

pub(super) struct Routing {
    pub(super) slot: usize,
    remote: bool,
    attempt: Option<(Class, Instant)>,
}

impl Routing {
    pub(super) fn new(slot: usize) -> Self {
        Self {
            slot,
            remote: false,
            attempt: None,
        }
    }

    pub(super) fn target(&mut self, router: &mut Router, local: &mut bool, remote: bool) {
        let contacted = if remote { &mut self.remote } else { local };
        router.requests += 1;
        if !*contacted {
            router.contacted += 1;
            *contacted = true;
        }
    }

    pub(super) fn terminal(
        &mut self,
        router: &mut Router,
        local: bool,
        commit: bool,
        writers: usize,
    ) {
        let participants = i64::from(local) + i64::from(self.remote);
        debug_assert!(participants > 0);
        if !commit {
            router.requests += participants;
            return;
        }
        let class = match (participants, writers) {
            (1, _) => Class::Single,
            (_, 0) => Class::ReadOnly,
            (_, 1) => Class::OneWriter,
            _ => Class::TwoPhase,
        };
        // A two-phase commit targets the coordinator. The other protocols
        // address each participant. An explicit retry can start another
        // attempt for the same transaction without changing its membership.
        router.requests += if matches!(class, Class::TwoPhase) {
            1
        } else {
            participants
        };
        if self.attempt.is_none() {
            router.participants += participants;
        }
        router.counters(class).initiated += 1;
        self.attempt = Some((class, Instant::now()));
    }

    pub(super) fn commit(&self, router: &mut Router) {
        if let Some((class, start)) = self.attempt {
            router.counters(class).succeed(start);
        }
    }
}
