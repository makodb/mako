//! An ObjectId uses a four-byte timestamp, five process bytes and a
//! three-byte counter. Keep BSON's timestamp and counter while allowing
//! the features command to replace the process bytes on either listener.
use bson::{doc, oid::ObjectId, Document};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    LazyLock,
};

static MEMBER: LazyLock<Machine> = LazyLock::new(Machine::new);
static ROUTER: LazyLock<Machine> = LazyLock::new(Machine::new);

struct Machine(AtomicU64);

impl Machine {
    fn new() -> Self {
        Self(AtomicU64::new(rand::random()))
    }

    fn generate(&self) -> ObjectId {
        let mut bytes = ObjectId::new().bytes();
        let process = self.0.load(Ordering::Relaxed).to_le_bytes();
        bytes[4..9].copy_from_slice(&process[..5]);
        ObjectId::from_bytes(bytes)
    }

    fn describe(&self, reset: bool) -> Document {
        let mut reply = Document::new();
        if crate::javascript::enabled() {
            reply.insert("js", doc! {"utf8":true});
        }
        // The diagnostic reports the low four bytes, widened to a
        // positive BSON long. Exchange all five bytes atomically.
        let value = if reset {
            let next = rand::random();
            let previous = self.0.swap(next, Ordering::Relaxed);
            reply.insert("oidMachineOld", i64::from(previous as u32));
            next
        } else {
            self.0.load(Ordering::Relaxed)
        };
        reply.insert("oidMachine", i64::from(value as u32));
        reply.insert("ok", 1.0);
        reply
    }
}

fn endpoint() -> &'static Machine {
    if crate::router::active() {
        &ROUTER
    } else {
        &MEMBER
    }
}

pub(crate) fn features(reset: bool) -> Document {
    endpoint().describe(reset)
}

/// Insert and bulkWrite add missing identifiers before routing the writes.
pub(crate) fn for_insert() -> ObjectId {
    endpoint().generate()
}

/// Upserts and aggregation output generate identifiers on the data member.
pub(crate) fn on_member() -> ObjectId {
    MEMBER.generate()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn features_reports_the_process_bytes_used_on_both_sides_of_a_reset() {
        let machine = Machine::new();
        let value =
            |id: ObjectId| i64::from(u32::from_le_bytes(id.bytes()[4..8].try_into().unwrap()));
        let before = value(machine.generate());
        assert_eq!(
            machine.describe(false),
            doc! {"js":{"utf8":true},"oidMachine":before,"ok":1.0}
        );
        let reset = machine.describe(true);
        let after = value(machine.generate());
        assert_eq!(
            reset,
            doc! {"js":{"utf8":true},"oidMachineOld":before,"oidMachine":after,"ok":1.0}
        );
        let _disabled = crate::javascript::Scope::enter(false);
        assert_eq!(machine.describe(false), doc! {"oidMachine":after,"ok":1.0});
    }
}
