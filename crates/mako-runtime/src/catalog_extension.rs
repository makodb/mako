//! Tentative catalog authorization on an unchanged native transaction/view.
use super::*;
use sto_core::protocol::{read_lease::Origin, scope_set::Admission};

impl NativeEngine {
    pub(super) fn catalog_extension(
        &mut self,
        store: &Arc<Store>,
        origin: Origin,
        action: &Action,
    ) -> Result<Value> {
        let (owner, extension) = match action {
            Action::PrepareCatalogExtension { owner, extension }
            | Action::ConfirmCatalogExtension { owner, extension }
            | Action::CancelCatalogExtension { owner, extension } => (*owner, extension),
            _ => unreachable!("catalog extension action"),
        };
        let invalid = || {
            Error::new(
                ErrorCode::Invalid,
                "catalog extension changed its original scope transition or authority",
            )
        };
        if owner != store.owner
            || !self.captured_view
            || self.snapshot_only
            || !matches!(self.phase, Phase::Executing)
            || self.writer_claims.iter().any(|held| held.promotion_pending)
        {
            return Err(invalid());
        }
        self.catalog_views.check()?;
        let protection = self.protection.as_ref().ok_or_else(invalid)?;
        protection.check()?;
        let readers = self.reader_claim.as_ref().ok_or_else(invalid)?;
        readers.check(protection)?;
        if matches!(action, Action::ConfirmCatalogExtension { .. })
            && self.pending_extension.is_none()
            && self.confirmed_extension.as_ref() == Some(extension)
            && readers.scopes() == extension.desired()
        {
            return Ok(Value::Done);
        }
        if readers.scopes() != extension.expected() {
            return Err(invalid());
        }
        if self
            .pending_extension
            .as_ref()
            .is_some_and(|(pending, _)| pending != extension)
        {
            return Err(invalid());
        }
        match action {
            Action::PrepareCatalogExtension { .. } => {
                if let Some((_, readers)) = &self.pending_extension {
                    readers.check(protection)?;
                    return Ok(Value::CatalogExtension(Admission::Admitted));
                }
                let (admission, readers) = store.writer_claims.try_capture_readers(
                    origin,
                    extension.desired(),
                    protection,
                )?;
                if let Some(readers) = readers {
                    self.pending_extension = Some((extension.clone(), readers));
                }
                Ok(Value::CatalogExtension(admission))
            }
            Action::ConfirmCatalogExtension { .. } => {
                let (_, readers) = self.pending_extension.as_ref().ok_or_else(invalid)?;
                readers.check(protection)?;
                let (_, readers) = self
                    .pending_extension
                    .take()
                    .expect("checked pending collection");
                if let Some(view) = self.exported_read_view.take() {
                    self.prior_read_views.push(view);
                }
                if let Some(connection) = self.exported_connection.take() {
                    self.prior_connections.push(connection);
                }
                self.reader_claim = Some(readers);
                self.confirmed_extension = Some(extension.clone());
                Ok(Value::Done)
            }
            Action::CancelCatalogExtension { .. } => {
                // Dropping tentative guards releases only additions. Old guards
                // remain owned by reader_claim and any immutable exports.
                self.pending_extension.take();
                Ok(Value::Done)
            }
            _ => unreachable!("catalog extension action"),
        }
    }
}
