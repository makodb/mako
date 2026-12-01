//! Export and exclude alias membership under the original native participant.
use super::*;

impl NativeEngine {
    pub(super) fn catalog_connection(
        &mut self,
        store: &Arc<Store>,
        descriptor: &Descriptor,
        operation: &Operation,
    ) -> Result<Reply> {
        if self.catalog_views.pending() {
            return Err(invalid());
        }
        let protection = self.protection.as_ref().ok_or_else(invalid)?.clone();
        let origin = self.writer_origin();
        let serial = descriptor.serial();
        let slot = self
            .catalog_views
            .slots
            .get_mut(&serial)
            .ok_or_else(invalid)?;
        let alias = slot.alias.as_ref().ok_or_else(invalid)?;
        if matches!(operation, Operation::ExcludeConnections { .. }) && !alias.is_writable() {
            return Err(invalid());
        }
        if slot.connection.is_none() {
            slot.connection = Some(store.writer_claims.capture_alias_connection(
                origin,
                serial,
                &slot.reader,
                &protection,
            )?);
        }
        match operation {
            Operation::ExportConnection => {
                let id = if let Some(id) = slot.exported_connection {
                    store.connections.renew(id)?;
                    id
                } else {
                    let id = store.connections.export_alias(
                        store,
                        &protection,
                        origin,
                        descriptor.scope().clone(),
                        slot.connection
                            .as_ref()
                            .expect("captured membership")
                            .clone(),
                    )?;
                    slot.exported_connection = Some(id);
                    id
                };
                Ok(Reply::ConnectionExported(id))
            }
            Operation::ExcludeConnections { source } => {
                let held = self
                    .writer_claims
                    .iter_mut()
                    .find(|held| held.claim.scope == *descriptor.scope())
                    .ok_or_else(invalid)?;
                // Lease registry precedes Claims; the borrowed source survives
                // concurrent close until the registry has saved its exemption.
                let source_connection = if held.connection_exclusion.is_none() {
                    source.map(|id| store.connections.get(id)).transpose()?
                } else {
                    None
                };
                let claim = source_connection
                    .as_ref()
                    .map(|connection| connection.claim(descriptor.scope()))
                    .transpose()?;
                let admission = store.writer_claims.exclude_alias_connections(
                    held,
                    origin,
                    serial,
                    (*source, claim),
                    &protection,
                )?;
                Ok(Reply::ConnectionExclusion(admission))
            }
            _ => Err(invalid()),
        }
    }
}
