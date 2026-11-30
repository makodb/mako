//! Exact negative-point dependencies in STO's existing predicate protocol.
//!
//! The row adapter keeps its no-predicate direct commit capability. This second
//! binding borrows the same native table and stores no values or separate read
//! set. Predicate validation has the transaction owner needed when another item
//! in that transaction later inserts and locks this key.
use super::{rows, Worker};
use std::sync::Arc;
use sto_core::*;

pub(super) struct Adapter {
    rows: rows::Rows,
}
impl Adapter {
    pub(super) fn new(rows: rows::Rows) -> Self {
        Self { rows }
    }
    fn validate(&self, key: &[u8], token: &Token, owner: Option<u32>) -> Result<(), CheckError> {
        self.rows
            .check_absence(&token.worker, key, owner)
            .map_err(|_| Conflict::ReadValidation.into())
    }
}

#[derive(Clone)]
pub(super) struct Token {
    worker: masstree::WorkerLease,
}
impl OpacityToken for Token {
    fn observation_order(&self) -> ObservationOrder {
        ObservationOrder::Unordered
    }
}
// This binding cannot stage a write or emit a physical lock.
pub(super) enum Intent {}

pub(super) fn observe(
    txn: &mut Transaction<'_, Active>,
    resource: &RegisteredResource<Adapter>,
    worker: &Worker,
    key: &[u8],
) -> Result<(), AccessError> {
    txn.with_item(resource, Arc::from(key), |entry| {
        match entry.observation() {
            ObservationRef::Unobserved => entry.set_predicate(Token {
                worker: worker.lease(),
            }),
            // Repeated reads retain the original dependency and worker lease.
            ObservationRef::Predicate(_) | ObservationRef::UpgradedPredicate(_) => Ok(()),
            _ => Err(Conflict::ReadValidation.into()),
        }
    })
}

impl TObject for Adapter {
    type Key = Arc<[u8]>;
    type Local = ();
    type Observation = Token;
    type Predicate = Token;
    type Intent = Intent;
    type Prepared = ();

    fn new_local(&self, _: &Self::Key) -> Result<(), ItemInitError> {
        Ok(())
    }
    fn lock(
        &self,
        _: &Self::Key,
        _: PreflightItem<'_, Self>,
        _: &mut LockContext<'_>,
    ) -> Result<(), PrepareError> {
        Ok(())
    }
    fn revalidate_read(
        &self,
        key: &Self::Key,
        observation: &Token,
        _: &ExecutionCheckContext<'_>,
    ) -> Result<(), CheckError> {
        self.validate(key, observation, None)
    }
    fn revalidate_predicate(
        &self,
        key: &Self::Key,
        predicate: &Token,
        _: &ExecutionCheckContext<'_>,
    ) -> Result<ObservationOrder, CheckError> {
        self.validate(key, predicate, None)?;
        Ok(ObservationOrder::Unordered)
    }
    fn check_predicate(
        &self,
        key: &Self::Key,
        predicate: &Token,
        _: &(),
        cx: &PredicateContext<'_>,
    ) -> Result<Token, CheckError> {
        self.validate(key, predicate, Some(cx.owner().get()))?;
        Ok(predicate.clone())
    }
    fn check(
        &self,
        key: &Self::Key,
        observation: &Token,
        _: &(),
        cx: &ValidationContext<'_>,
    ) -> Result<(), CheckError> {
        self.validate(key, observation, Some(cx.owner().get()))
    }
    fn install(
        &self,
        _: &Self::Key,
        item: InstallItem<'_, Self>,
        _: &mut (),
        _: &mut InstallContext<'_>,
    ) {
        match *item.intent() {}
    }
    fn cleanup(
        &self,
        _: &Self::Key,
        _: CleanupItem<'_, Self>,
        _: Option<&mut ()>,
        _: CleanupDisposition,
        _: &mut CleanupContext<'_>,
    ) {
    }
}
