//! One successor retains every alias, but admits only its selected writer.
use super::*;
use crate::{AliasCapture, CatalogAlias};

impl RetainedSession {
    /// Continue every retained alias without admitting a writer. A later
    /// attachment may capture a new catalog while the earlier aliases keep
    /// their immutable data and committed overlays.
    pub fn begin_alias_reader(&mut self) -> Result<StagedSession> {
        self.check()?;
        if self.state.aliases.is_empty() {
            return Err(
                Error::unsupported("alias continuation requires retained aliases")
                    .with_transaction(self.id()),
            );
        }
        self.begin_alias_attempt(None)
    }

    pub fn begin_alias_successor(
        &mut self,
        writer: &CatalogAlias,
        mode: WriteMode,
    ) -> Result<StagedSession> {
        self.check()?;
        if self
            .state
            .aliases
            .get(&writer.serial())
            .is_none_or(|state| state.handle != *writer)
        {
            return Err(
                Error::invalid("successor writer is not an alias of this reader")
                    .with_transaction(self.id()),
            );
        }
        self.begin_alias_attempt(Some((writer, mode)))
    }

    fn begin_alias_attempt(
        &self,
        writer: Option<(&CatalogAlias, WriteMode)>,
    ) -> Result<StagedSession> {
        let inner = self.base.begin_alias_session()?;
        let mut candidate =
            StagedSession::capture_scoped(inner, self.state.limits, self.base_scope.clone())?;
        let id = candidate.id();
        let result = (|| {
            if candidate.scope != self.state.scope {
                let desired = self.state.scope.clone().expect("SQL aliases have scopes");
                if candidate.extend_catalog_scopes(desired)? != crate::CatalogAdmission::Admitted {
                    return Err(Error::new(
                        ErrorKind::TryAgain,
                        "successor catalog extension is unavailable",
                    ));
                }
            }
            for state in self.state.aliases.values() {
                let old = &state.handle;
                let source = self.alias_bases[&old.serial()].clone();
                let captured = candidate.call(|inner| {
                    inner.inherit_catalog_alias(old.scope().clone(), source.clone())
                })?;
                let alias = match captured {
                    AliasCapture::Ready(alias) => alias,
                    AliasCapture::Blocked | AliasCapture::Capacity => {
                        return Err(Error::new(
                            ErrorKind::TryAgain,
                            "inherited alias capture is unavailable",
                        ));
                    }
                };
                if alias.transaction_id() != id
                    || alias.scope() != old.scope()
                    || candidate.aliases.contains_key(&alias.serial())
                {
                    return Err(Error::invalid("provider changed inherited alias identity"));
                }
                candidate.inherited_views.insert(alias.serial(), source);
                candidate.aliases.insert(
                    alias.serial(),
                    super::super::aliases::AliasState {
                        handle: alias.clone(),
                        mode: None,
                        predecessor: Some(old.clone()),
                    },
                );
                // Read-only values from earlier known commits never enter the
                // new attempt's flush map. Current effects win over older ones.
                for ((target, key), value) in
                    self.state.inherited.iter().chain(self.state.changes.iter())
                {
                    if *target
                        == (Target::Alias {
                            serial: old.serial(),
                            table: old.scope().table(),
                        })
                    {
                        candidate.inherited.insert(
                            (
                                Target::Alias {
                                    serial: alias.serial(),
                                    table: alias.scope().table(),
                                },
                                key.clone(),
                            ),
                            value.clone(),
                        );
                    }
                }
            }
            candidate.inherited_bytes = candidate
                .inherited
                .iter()
                .map(|(key, value)| charge(key, value.as_deref()))
                .sum();
            if candidate.inherited.len() > candidate.limits.keys
                || candidate.inherited_bytes > candidate.limits.bytes
            {
                return Err(Error::invalid(
                    "inherited alias values exceed private state budget",
                ));
            }
            if let Some((writer, mode)) = writer {
                let selected = candidate.successor_alias(writer)?;
                candidate.admit_alias_write(&selected, mode)?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => Ok(candidate),
            Err(operation) => match candidate.rollback() {
                Ok(()) => Err(operation.with_transaction(id)),
                Err(cleanup) => Err(Error::new(
                    cleanup.kind(),
                    format!("alias successor failed: {operation}; cleanup failed: {cleanup}"),
                )
                .with_transaction(id)),
            },
        }
    }
}

impl StagedSession {
    /// Resolve one old handle into this successor's distinct capture identity.
    pub fn successor_alias(&self, source: &CatalogAlias) -> Result<CatalogAlias> {
        self.healthy()?;
        self.aliases
            .values()
            .find(|state| state.predecessor.as_ref() == Some(source))
            .map(|state| state.handle.clone())
            .ok_or_else(|| {
                Error::invalid("alias is not an inherited predecessor").with_transaction(self.id)
            })
    }

    pub(in crate::staged) fn drop_inherited_alias(&mut self, serial: u64) {
        self.inherited.retain(|(target, _), _| !matches!(target, Target::Alias { serial: actual, .. } if *actual == serial));
        self.inherited_views.remove(&serial);
        self.inherited_bytes = self
            .inherited
            .iter()
            .map(|(key, value)| charge(key, value.as_deref()))
            .sum();
    }

    pub(in crate::staged) fn next_effect(
        &self,
        target: Target,
        lower: &Bound,
        upper: &Bound,
        reverse: bool,
    ) -> Option<(&Key, &Value)> {
        let private = next_in(&self.changes, target, lower, upper, reverse);
        let inherited = next_in(&self.inherited, target, lower, upper, reverse);
        match (private, inherited) {
            (Some(private), Some(inherited)) => {
                let private_first = if reverse {
                    private.0 .1 >= inherited.0 .1
                } else {
                    private.0 .1 <= inherited.0 .1
                };
                Some(if private_first { private } else { inherited })
            }
            (private, inherited) => private.or(inherited),
        }
    }
}
fn next_in<'a>(
    map: &'a BTreeMap<Key, Value>,
    target: Target,
    lower: &Bound,
    upper: &Bound,
    reverse: bool,
) -> Option<(&'a Key, &'a Value)> {
    let mut matching = map
        .iter()
        .filter(|((t, key), _)| *t == target && contains(key, lower, upper));
    if reverse {
        matching.next_back()
    } else {
        matching.next()
    }
}
