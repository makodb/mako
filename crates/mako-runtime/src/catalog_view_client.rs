//! Alias-specific immutable bases certified under the original transaction ID.
use super::*;
use sto_core::protocol::{
    catalog_view::{Descriptor, Operation, Reply},
    scope_set::Admission,
    verified::read_view::Round,
    write_reservations::Scope,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogReadView {
    transaction: journal::TransactionId,
    pub(super) descriptor: Descriptor,
}
impl CatalogReadView {
    pub fn transaction_id(&self) -> journal::TransactionId {
        self.transaction
    }
    pub fn serial(&self) -> u64 {
        self.descriptor.serial()
    }
    pub fn scope(&self) -> &Scope {
        self.descriptor.scope()
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CatalogCapture {
    Ready(CatalogReadView),
    Blocked,
    Capacity,
}

impl Transaction<'_, '_> {
    /// Return captured generations, not a fresh view of the data. The token
    /// retains no lease; reads still require the original live transaction.
    pub fn catalog_snapshot(&mut self, alias: &CatalogReadView) -> Result<Vec<(u32, u64, u64, u64)>> {
        self.attempt(|this| {
            let started = Instant::now();
            this.check_catalog_view(alias)?;
            this.maintain_read_view()?;
            let owners = this.read_view.clone().ok_or_else(bad_reply)?;
            if owners != this.remotes.owners() {
                return Err(Error::new(ErrorCode::Invalid, "catalog snapshot owner set changed"));
            }
            let mut captured = Vec::with_capacity(owners.len());
            for owner in owners {
                // This checks the confirmed alias and its original authority;
                // Check is reserved for a still-unconfirmed capture round.
                let Reply::Snapshot { incarnation, epoch, generation } =
                    this.catalog_view_call(owner, &alias.descriptor, Operation::Snapshot)?
                else { return Err(bad_reply()); };
                if incarnation == 0 { return Err(bad_reply()); }
                captured.push((owner, incarnation, epoch, generation));
            }
            deadline(started)?;
            Ok(captured)
        })
    }
    /// Check every original participant before a client reuses alias data.
    /// Metadata and record objects may be routed to different owners.
    pub fn check_catalog_read_authority(&mut self, alias: &CatalogReadView) -> Result<()> {
        self.attempt(|this| {
            this.check_catalog_view(alias)?;
            this.heartbeat()
        })
    }
    pub fn check_catalog_read_source(&mut self, alias: &CatalogReadView) -> Result<()> {
        self.attempt(|this| {
            this.check_catalog_view(alias)?;
            this.maintain_read_view()?;
            this.catalog_read_sources.get(&alias.serial())
                .ok_or_else(|| Error::new(ErrorCode::Invalid, "alias has no inherited reader"))?
                .0.check()
        })
    }
    /// One exact completed reader supplies the exemption for this new alias.
    /// Its membership and scope are fixed; other catalogs may already be writers.
    pub fn bind_catalog_read_source(
        &mut self, alias: &CatalogReadView,
        source: Arc<crate::retained_client::RetainedReadView>,
    ) -> Result<()> {
        self.attempt(|this| {
            this.check_catalog_view(alias)?;
            this.maintain_read_view()?;
            if let Some((prior, _)) = this.catalog_read_sources.get(&alias.serial()) {
                return if Arc::ptr_eq(prior, &source) { Ok(()) } else {
                    Err(Error::new(ErrorCode::Invalid, "alias reader source changed"))
                };
            }
            if this.writer_claims.iter().any(|claim| claim.scope == *alias.scope()) {
                return Err(Error::new(ErrorCode::Invalid, "alias reader binding must precede its writer admission"));
            }
            let owners = this.read_view.as_ref().ok_or_else(bad_reply)?;
            let sources = source.exclusion_sources(&alias.scope().clone().into(), owners)?;
            this.catalog_read_sources.insert(alias.serial(), (source, sources));
            Ok(())
        })
    }
    /// Retain partial all-owner exclusion while siblings or foreign readers
    /// still hold this catalog. The caller must first admit this alias Reserved.
    pub fn exclude_catalog_alias_readers(
        &mut self, alias: &CatalogReadView,
    ) -> Result<sto_core::protocol::reader_exclusion::Admission> {
        self.attempt(|this| {
            let started = Instant::now();
            this.check_catalog_view(alias)?;
            this.maintain_read_view()?;
            if !this.writer_claims.iter().any(|claim|
                claim.scope == *alias.scope()
                && claim.mode == sto_core::protocol::write_reservations::Mode::Reserved)
            {
                return Err(Error::new(ErrorCode::Invalid, "alias exclusion requires Reserved ownership"));
            }
            let owners = this.read_view.as_ref().ok_or_else(bad_reply)?;
            let sources = this.catalog_read_sources.get(&alias.serial()).map(|(_, sources)| sources)
                .or_else(|| this.exclusion_source.as_ref()
                .filter(|(source, _)| source.contains_scope(alias.scope()))
                .map(|(_, sources)| sources));
            let admission = this.remotes.exclude_catalog_alias_readers(
                owners, &alias.descriptor, sources,
            )?;
            deadline(started)?;
            Ok(admission)
        })
    }

    /// Export this exact immutable base under the original completion identity.
    /// The base excludes every alias's effects. Repeated calls share one owner.
    pub fn export_catalog_view(
        &mut self, alias: &CatalogReadView,
    ) -> Result<Arc<crate::retained_client::RetainedReadView>> {
        self.attempt(|this| {
            this.check_catalog_view(alias)?;
            this.maintain_read_view()?;
            if let Some(view) = this.catalog_exports.get(&alias.serial()) {
                return Ok(view.clone());
            }
            let owners = this.read_view.as_ref().ok_or_else(bad_reply)?;
            let remotes = this.remotes.export_catalog_read_views(owners, &alias.descriptor)?;
            let view = Arc::new(crate::retained_client::RetainedReadView::new(
                remotes, this.protection.as_ref().expect("transaction epoch").clone(),
                this.store.owner, this.store.migration, this.timeout, Some(alias.scope().clone().into()),
            ));
            // All exports share the original activation/abandonment paths.
            this.prior_read_views.push(view.clone());
            this.catalog_exports.insert(alias.serial(), view.clone());
            Ok(view)
        })
    }
    /// Capture a later immutable base for one authorized SQL alias. This does
    /// not replace the original base or admit writes against the new one.
    pub fn capture_catalog_view(&mut self, scope: Scope) -> Result<CatalogCapture> {
        self.attempt(|this| {
            let started = Instant::now();
            this.maintain_read_view()?;
            if this
                    .read_scopes
                    .as_ref()
                    .is_none_or(|scopes| !scopes.contains_scope(&scope))
            {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "alias capture requires an authorized catalog",
                ));
            }
            let owners = this.read_view.clone().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "alias capture requires a certified original view",
                )
            })?;
            if owners != this.remotes.owners() {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "alias capture owner set changed",
                ));
            }
            this.catalog_view_serial = this
                .catalog_view_serial
                .checked_add(1)
                .ok_or_else(|| Error::new(ErrorCode::Capacity, "catalog view serial exhausted"))?;
            let descriptor = Descriptor::new(this.catalog_view_serial, scope)?;
            let mut round = Round::new(owners.len()).ok_or_else(bad_reply)?;
            let mut captured = Vec::new();
            let mut refusal = None;
            for (member, &owner) in owners.iter().enumerate() {
                match this.catalog_view_call(owner, &descriptor, Operation::Capture)? {
                    Reply::Admission(Admission::Admitted) => {
                        captured.push(owner);
                        if !round.record_capture(member) {
                            return Err(bad_reply());
                        }
                    }
                    Reply::Admission(admission) => {
                        refusal = Some(admission);
                        break;
                    }
                    _ => return Err(bad_reply()),
                }
            }
            if refusal.is_none() {
                if !round.begin_validation() {
                    return Err(bad_reply());
                }
                for (member, &owner) in owners.iter().enumerate() {
                    let Reply::Check(facts) =
                        this.catalog_view_call(owner, &descriptor, Operation::Check)?
                    else {
                        return Err(bad_reply());
                    };
                    if facts.captured_epoch != facts.current_epoch {
                        return Err(Error::new(
                            ErrorCode::Conflict,
                            "catalog capture epoch changed",
                        ));
                    }
                    if !round.record_check(member, facts.is_current()) {
                        refusal = Some(Admission::Blocked);
                        break;
                    }
                }
            }
            if let Some(refusal) = refusal {
                // Try every captured owner even if one cancellation is lost.
                let mut failure = None;
                for owner in captured {
                    match this.catalog_view_call(owner, &descriptor, Operation::Cancel) {
                        Ok(Reply::Done) => (),
                        Ok(_) => {
                            failure.get_or_insert_with(bad_reply);
                        }
                        Err(error) => {
                            failure.get_or_insert(error);
                        }
                    }
                }
                if let Some(error) = failure {
                    return Err(error);
                }
                deadline(started)?;
                return Ok(match refusal {
                    Admission::Blocked => CatalogCapture::Blocked,
                    Admission::Capacity => CatalogCapture::Capacity,
                    Admission::Admitted => unreachable!("refusal"),
                });
            }
            if !round.ready() {
                return Err(bad_reply());
            }
            // After the first confirmation, a lost reply requires cleanup of
            // this original transaction, never a replacement capture round.
            for owner in owners {
                if this.catalog_view_call(owner, &descriptor, Operation::Confirm)? != Reply::Done {
                    return Err(bad_reply());
                }
            }
            deadline(started)?;
            this.catalog_views
                .insert(descriptor.serial(), descriptor.clone());
            Ok(CatalogCapture::Ready(CatalogReadView {
                transaction: this.id(),
                descriptor,
            }))
        })
    }
    pub(super) fn catalog_view_call(
        &mut self,
        owner: u32,
        descriptor: &Descriptor,
        operation: Operation,
    ) -> Result<Reply> {
        match self.remotes.call(
            owner,
            Action::CatalogView {
                owner,
                view: descriptor.clone(),
                operation,
            },
        )? {
            Value::CatalogView { view, reply } if view == *descriptor => Ok(reply),
            _ => Err(bad_reply()),
        }
    }
    pub(super) fn check_catalog_view(&self, view: &CatalogReadView) -> Result<()> {
        if view.transaction != self.id()
            || self.catalog_views.get(&view.descriptor.serial()) != Some(&view.descriptor)
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "catalog view belongs to a different capture or transaction",
            ));
        }
        Ok(())
    }
    pub fn get_catalog_view(
        &mut self,
        view: &CatalogReadView,
        target: &Target,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        self.attempt(|this| {
            this.check_catalog_view(view)?;
            this.access_owner(target.owner)?;
            if key.len() > MAX_KEY {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "key exceeds protocol limit",
                ));
            }
            match this.catalog_view_call(
                target.owner,
                &view.descriptor,
                Operation::Get {
                    access: target.access.clone(),
                    key: key.to_vec(),
                },
            )? {
                Reply::Point { value, .. }
                    if value.as_ref().is_none_or(|bytes| bytes.len() <= MAX_VALUE) =>
                {
                    Ok(value)
                }
                _ => Err(bad_reply()),
            }
        })
    }
    pub fn get_catalog_view_routed(
        &mut self,
        view: &CatalogReadView,
        schema: &crate::migration::Schema,
        table: TableKey,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        self.attempt(|this| {
            let target = this.routed_target(schema, table, key)?;
            this.get_catalog_view(view, &target, key)
        })
    }
    pub fn scan_catalog_view_page(
        &mut self,
        view: &CatalogReadView,
        schema: &crate::migration::Schema,
        table: TableKey,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        self.scan_routed_with(schema, table, lower, upper, reverse, (64, true, Some(view)))
    }
}
fn deadline(started: Instant) -> Result<()> {
    if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
        Err(Error::new(
            ErrorCode::Transport,
            "catalog capture exceeded its participant lease budget",
        ))
    } else {
        Ok(())
    }
}
fn bad_reply() -> Error {
    Error::new(
        ErrorCode::Transport,
        "missing or mismatched catalog view reply",
    )
}
