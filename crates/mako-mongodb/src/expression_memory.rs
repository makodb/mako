//! Observable source-cursor accounting for the pinned 64-bit reference. This
//! models its document/value storage, not this process's allocation footprint.
use super::{Data, Value};
use crate::error::Result;
use bson::{doc, Bson, Document};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Mutex,
};

#[derive(Clone, Default)]
pub(crate) struct Layout {
    capacity: usize,
    used: usize,
    fields: usize,
    buckets: usize,
}

impl Layout {
    pub fn reserved(fields: usize) -> Self {
        if fields == 0 {
            return Self::default();
        }
        let buckets = fields.max(8).next_power_of_two();
        Self {
            capacity: (fields + 1).saturating_mul(32).saturating_add(buckets * 4),
            buckets,
            ..Self::default()
        }
    }

    pub fn insert(&mut self, name: &str) {
        self.used = self
            .used
            .saturating_add((26 + name.len()).next_multiple_of(8));
        if self.used > self.capacity.saturating_sub(self.buckets * 4) {
            self.buckets = self.buckets.max(8);
            while self.buckets < self.fields.saturating_mul(2) {
                self.buckets = self.buckets.saturating_mul(2);
            }
            self.capacity = self
                .used
                .saturating_add(self.buckets * 4)
                .max(128)
                .checked_next_power_of_two()
                .unwrap_or(usize::MAX);
        }
        self.fields += 1;
    }
}

#[derive(Clone, Default)]
pub(super) struct Cache {
    enabled: bool,
    layout: Layout,
    fields: BTreeSet<usize>,
}

pub(super) enum Budget {
    Fixed(usize),
    Array,
    Object(Layout),
    Bson { owned: bool, cache: Mutex<Cache> },
}

impl Budget {
    // Cursor trials retain the field-cache state as well as the value. A BSON
    // round trip alone would change observable source-batch accounting.
    pub(super) fn snapshot(&self) -> Document {
        let layout = |layout: &Layout| {
            vec![
                layout.capacity as i64,
                layout.used as i64,
                layout.fields as i64,
                layout.buckets as i64,
            ]
        };
        match self {
            Self::Fixed(size) => doc! {"kind": 0, "size": *size as i64},
            Self::Array => doc! {"kind": 1},
            Self::Object(value) => doc! {"kind": 2, "layout": layout(value)},
            Self::Bson { owned, cache } => {
                let cache = cache.lock().unwrap();
                doc! {"kind": 3, "owned": *owned, "enabled": cache.enabled,
                "layout": layout(&cache.layout),
                "fields": cache.fields.iter().map(|n| Bson::Int64(*n as i64)).collect::<Vec<_>>()}
            }
        }
    }

    pub(super) fn restore(document: &Document) -> Result<Self> {
        use super::storage::invalid;
        let layout = || -> Result<Layout> {
            let values = document.get_array("layout").map_err(invalid)?;
            if values.len() != 4 {
                return Err(invalid("invalid layout"));
            }
            let number = |index: usize| -> Result<usize> {
                values[index]
                    .as_i64()
                    .map(|n| n as usize)
                    .ok_or_else(|| invalid("invalid layout size"))
            };
            Ok(Layout {
                capacity: number(0)?,
                used: number(1)?,
                fields: number(2)?,
                buckets: number(3)?,
            })
        };
        Ok(match document.get_i32("kind").map_err(invalid)? {
            0 => Self::Fixed(document.get_i64("size").map_err(invalid)? as usize),
            1 => Self::Array,
            2 => Self::Object(layout()?),
            3 => Self::Bson {
                owned: document.get_bool("owned").map_err(invalid)?,
                cache: Mutex::new(Cache {
                    enabled: document.get_bool("enabled").map_err(invalid)?,
                    layout: layout()?,
                    fields: document
                        .get_array("fields")
                        .map_err(invalid)?
                        .iter()
                        .map(|value| {
                            value
                                .as_i64()
                                .map(|n| n as usize)
                                .ok_or_else(|| invalid("invalid cache field"))
                        })
                        .collect::<Result<_>>()?,
                }),
            },
            _ => return Err(invalid("invalid budget kind")),
        })
    }

    pub(super) fn serialized_fields(&self) -> Option<Vec<usize>> {
        match self {
            Self::Bson { cache, .. } => {
                Some(cache.lock().unwrap().fields.iter().copied().collect())
            }
            _ => None,
        }
    }

    pub fn bson(owned: bool) -> Self {
        Self::Bson {
            owned,
            cache: Mutex::default(),
        }
    }

    pub fn enable(&self) {
        if let Self::Bson { cache, .. } = self {
            cache.lock().unwrap().enabled = true;
        }
    }

    pub fn cache(&self, position: usize, name: &str) -> bool {
        if let Self::Bson { cache, .. } = self {
            let mut cache = cache.lock().unwrap();
            if !cache.enabled {
                return false;
            }
            if cache.fields.insert(position) {
                cache.layout.insert(name);
            }
            return true;
        }
        false
    }

    // A reference to an unowned source document becomes owned when used as an
    // expression value. Its current field cache is copied at that moment.
    pub fn owned_copy(&self) -> Option<Self> {
        match self {
            Self::Bson {
                owned: false,
                cache,
            } => {
                let cache = cache.lock().unwrap();
                cache.enabled.then(|| Self::Bson {
                    owned: true,
                    cache: Mutex::new(cache.clone()),
                })
            }
            _ => None,
        }
    }

    pub fn size(&self, value: &Value, memo: &mut HashMap<usize, usize>) -> usize {
        if let Some(size) = memo.get(&value.identity()) {
            return *size;
        }
        let extra = |child: &Value, memo: &mut HashMap<usize, usize>| {
            child.0.budget.size(child, memo).saturating_sub(16)
        };
        let size = match self {
            Self::Fixed(size) => *size,
            Self::Array => {
                let Data::Array(values) = value.data() else {
                    unreachable!()
                };
                values.iter().fold(56usize, |size, child| {
                    size.saturating_add(child.0.budget.size(child, memo))
                })
            }
            Self::Object(layout) if layout.capacity == 0 => 24,
            Self::Object(layout) => value.fields().unwrap().iter().fold(
                133usize.saturating_add(layout.capacity),
                |size, (_, child)| size.saturating_add(extra(child, memo)),
            ),
            Self::Bson { cache, .. } => {
                let cache = cache.lock().unwrap();
                let fields = value.fields().unwrap();
                cache.fields.iter().fold(
                    128usize
                        .saturating_add(value.bytes())
                        .saturating_add(cache.layout.capacity),
                    |size, position| size.saturating_add(extra(&fields[*position].1, memo)),
                )
            }
        };
        memo.insert(value.identity(), size);
        size
    }
}
