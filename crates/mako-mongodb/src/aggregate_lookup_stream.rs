//! Keep one foreign result ahead while emitting a coalesced lookup/unwind.
use super::*;

pub(super) struct Pending {
    input: Value,
    foreign: foreign::Foreign,
    next: Option<Value>,
    position: i64,
}

impl Lookup {
    pub fn unwinding(&self) -> bool {
        self.unwind.is_some()
    }

    pub fn absorb_unwind(&mut self, unwind: Box<super::super::unwind::Unwind>) {
        debug_assert!(self.unwind.is_none());
        self.unwind = Some(unwind);
        self.classic_keys = true;
    }

    pub fn absorb_match(&mut self, query: &crate::query::Query) -> bool {
        if !self
            .unwind
            .as_ref()
            .is_some_and(|unwind| unwind.can_absorb_match())
        {
            return false;
        }
        let Some(query) = query.descend_for_lookup(&self.output) else {
            return false;
        };
        self.absorbed_match = Some(match self.absorbed_match.take() {
            Some(previous) => previous.and(query),
            None => query,
        });
        true
    }

    pub(super) fn start_unwind(
        &mut self,
        input: Value,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
    ) -> Result<Option<Value>> {
        debug_assert!(self.pending.is_none());
        let mut foreign = self.begin_foreign(&input, tx, database, true)?;
        let next = foreign.next(self, tx)?;
        if next.is_none() {
            let input = write(&input, &self.output, Value::array(Vec::new()));
            return self.unwind.as_mut().unwrap().start(input);
        }
        self.pending = Some(Pending {
            input,
            foreign,
            next,
            position: 0,
        });
        self.next_unwind(tx)
    }

    pub fn next_unwind(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<Option<Value>> {
        crate::session_cache::check_interrupt()?;
        let Some(mut pending) = self.pending.take() else {
            return Ok(None);
        };
        let current = pending.next.take().unwrap();
        // A failure in the following foreign row precedes this row's output.
        pending.next = pending.foreign.next(self, tx)?;
        let input = write(&pending.input, &self.output, Value::array(vec![current]));
        let result = self
            .unwind
            .as_mut()
            .unwrap()
            .start_joined(input, pending.position)?;
        pending.position = pending
            .position
            .checked_add(1)
            .ok_or_else(|| Error::new(15, "Overflow", "lookup unwind array index overflow"))?;
        if pending.next.is_some() {
            self.pending = Some(pending);
        }
        Ok(result)
    }
}
