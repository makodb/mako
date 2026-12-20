//! Per-listener verbosity. Validate a whole patch against a copy before publishing it.
use crate::error::{Error, Result};
use bson::{doc, Bson, Document};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

const COMPONENTS: &[&str] = &[
    "accessControl",
    "assert",
    "command",
    "control",
    "ftdc",
    "geo",
    "index",
    "network",
    "query",
    "query.rejected",
    "queryStats",
    "replication",
    "replication.election",
    "replication.heartbeats",
    "replication.initialSync",
    "replication.rollback",
    "sharding",
    "storage",
    "storage.journal",
    "storage.recovery",
    "transaction",
    "write",
];

#[derive(Clone, Copy)]
pub(super) struct Levels {
    pub(super) root: i32,
    components: [i32; COMPONENTS.len()],
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            root: 0,
            components: [-1; COMPONENTS.len()],
        }
    }
}

impl Levels {
    pub(super) fn document(self) -> Document {
        let mut doc = doc! {"verbosity":self.root};
        for (&name, level) in COMPONENTS.iter().zip(self.components) {
            let settings = doc! {"verbosity":level};
            if let Some((parent, child)) = name.split_once('.') {
                doc.get_document_mut(parent)
                    .expect("parent listed before child")
                    .insert(child, settings);
            } else {
                doc.insert(name, settings);
            }
        }
        doc
    }

    fn apply(&mut self, parent: &str, patch: &Document) -> Result<()> {
        for (name, value) in patch {
            let name = name
                .as_str()
                .ok_or_else(|| Error::bad_value("Invalid log component"))?;
            let component = if name == "verbosity" {
                parent.to_owned()
            } else if parent.is_empty() {
                name.to_owned()
            } else {
                format!("{parent}.{name}")
            };
            let slot = if component.is_empty() && name == "verbosity" {
                &mut self.root
            } else {
                let i = COMPONENTS
                    .iter()
                    .position(|key| key == &component)
                    .ok_or_else(|| Error::bad_value("Unknown log component"))?;
                if let Bson::Document(child) = value {
                    if name != "verbosity" {
                        self.apply(&component, child)?;
                        continue;
                    }
                }
                &mut self.components[i]
            };
            let min = if component.is_empty() { 0 } else { -1 };
            *slot = crate::key::numeric_integer(value)?
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| (min..=5).contains(n))
                .ok_or_else(|| {
                    Error::bad_value(format!("Log verbosity must be an integer from {min} to 5"))
                })?;
        }
        Ok(())
    }

    fn effective(&self, mut component: &str) -> i32 {
        while let Some(i) = COMPONENTS.iter().position(|key| *key == component) {
            if self.components[i] != -1 {
                return self.components[i];
            }
            let Some((parent, _)) = component.rsplit_once('.') else {
                break;
            };
            component = parent;
        }
        self.root
    }
}

#[derive(Default)]
pub(super) struct Verbosity {
    configured: Mutex<Levels>,
    debugging: AtomicBool,
}

impl Verbosity {
    pub(super) fn snapshot(&self) -> Levels {
        *self.configured.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn for_router(&self) -> Self {
        let levels = self.snapshot();
        Self {
            configured: Mutex::new(levels),
            debugging: AtomicBool::new(levels.root > 0 || levels.components.iter().any(|&n| n > 0)),
        }
    }

    pub(super) fn debugging(&self) -> bool {
        self.debugging.load(Ordering::Acquire)
    }

    pub(super) fn effective(&self, component: &str) -> i32 {
        self.snapshot().effective(component)
    }

    fn apply(&self, patch: &Document) -> Result<Levels> {
        let mut guard = self.configured.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = *guard;
        changed.apply("", patch)?;
        let previous = std::mem::replace(&mut *guard, changed);
        self.debugging.store(
            changed.root > 0 || changed.components.iter().any(|&n| n > 0),
            Ordering::Release,
        );
        Ok(previous)
    }

    pub(super) fn set(&self, value: &Bson) -> Result<Document> {
        let patch = value
            .as_document()
            .ok_or_else(|| Error::bad_value("Expected a verbosity document"))?;
        Ok(self.apply(patch)?.document())
    }

    pub(super) fn set_root(&self, level: &Bson) -> Result<i32> {
        let level = crate::key::numeric_integer(level)?
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| Error::bad_value("Expected integer log level"))?;
        Ok(self.apply(&doc! {"verbosity":level})?.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_inherit_and_explicit_zero_mutes_the_parent() {
        let settings = Verbosity::default();
        assert!(!settings.debugging());
        let old = settings
            .set(&Bson::Document(doc! {
                "verbosity":1, "storage":{"verbosity":3, "journal":-1}, "write":0
            }))
            .unwrap();
        assert_eq!(old, Levels::default().document());
        assert_eq!(settings.effective("storage.journal"), 3);
        assert_eq!(settings.effective("query.rejected"), 1);
        assert_eq!(settings.effective("write"), 0);
        let router = settings.for_router();
        assert!(router.debugging());
        assert_eq!(settings.set_root(&Bson::Int32(0)).unwrap(), 1);
        assert!(settings.debugging());
        settings.set(&Bson::Document(doc! {"storage":-1})).unwrap();
        assert!(!settings.debugging());
        assert_eq!(settings.effective("storage.journal"), 0);
        assert_eq!(router.effective("storage.journal"), 3);
        assert_eq!(router.effective("command"), 1);
    }

    #[test]
    fn invalid_nested_changes_leave_siblings_and_root_intact() {
        let settings = Verbosity::default();
        let before = settings.snapshot().document();
        for patch in [
            doc! {"query":3, "storage":{"journal":6}},
            doc! {"verbosity":3, "command":{"verbosity":-2}},
            doc! {"query":3, "badComponent":1},
            doc! {"verbosity":1, "storage":{"query":2}},
            doc! {"query":2.5},
            doc! {"query":true},
            doc! {"verbosity":-1},
        ] {
            assert!(settings.set(&Bson::Document(patch)).is_err());
            assert_eq!(settings.snapshot().document(), before);
            assert!(!settings.debugging());
        }
        assert!(settings.set_root(&Bson::Double(5.5)).is_err());
        assert!(!settings.debugging());
    }
}
