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
    names: Vec<bson::FieldName>,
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

    pub fn insert(&mut self, name: impl AsRef<[u8]>) {
        let name = name.as_ref();
        self.names.push(bson::FieldName::from(name));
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
    Bson {
        owned: bool,
        cache: Mutex<Cache>,
    },
    Edited {
        backing: usize,
        order: Vec<bson::FieldName>,
        layout: Mutex<Layout>,
    },
}

impl Clone for Budget {
    fn clone(&self) -> Self {
        match self {
            Self::Fixed(size) => Self::Fixed(*size),
            Self::Array => Self::Array,
            Self::Object(layout) => Self::Object(layout.clone()),
            Self::Bson { owned, cache } => Self::Bson {
                owned: *owned,
                cache: Mutex::new(cache.lock().unwrap().clone()),
            },
            Self::Edited {
                backing,
                order,
                layout,
            } => Self::Edited {
                backing: *backing,
                order: order.clone(),
                layout: Mutex::new(layout.lock().unwrap().clone()),
            },
        }
    }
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
            Self::Object(value) => {
                doc! {"kind": 2, "layout": layout(value), "names": value.names.clone()}
            }
            Self::Bson { owned, cache } => {
                let cache = cache.lock().unwrap();
                doc! {"kind": 3, "owned": *owned, "enabled": cache.enabled,
                "layout": layout(&cache.layout),
                "names": cache.layout.names.clone(),
                "fields": cache.fields.iter().map(|n| Bson::Int64(*n as i64)).collect::<Vec<_>>()}
            }
            Self::Edited {
                backing,
                order,
                layout: value,
            } => {
                let value = value.lock().unwrap();
                doc! {"kind": 4, "backing": *backing as i64, "order": order.clone(),
                "layout": layout(&value), "names": value.names.clone()}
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
                names: document
                    .get_array("names")
                    .map_or(Ok(Vec::new()), |names| {
                        names
                            .iter()
                            .map(|v| {
                                v.as_string_bytes()
                                    .map(bson::FieldName::from)
                                    .ok_or_else(|| invalid("invalid layout field"))
                            })
                            .collect()
                    })?,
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
            4 => Self::Edited {
                backing: document.get_i64("backing").map_err(invalid)? as usize,
                order: document
                    .get_array("order")
                    .map_err(invalid)?
                    .iter()
                    .map(|v| {
                        v.as_string_bytes()
                            .map(bson::FieldName::from)
                            .ok_or_else(|| invalid("invalid field order"))
                    })
                    .collect::<Result<_>>()?,
                layout: Mutex::new(layout()?),
            },
            _ => return Err(invalid("invalid budget kind")),
        })
    }

    pub(super) fn serialized_fields(&self, value: &Value) -> Option<Vec<usize>> {
        match self {
            Self::Bson { cache, .. } => {
                Some(cache.lock().unwrap().fields.iter().copied().collect())
            }
            Self::Edited { layout, .. } => {
                let Data::Object { index, .. } = value.data() else {
                    unreachable!()
                };
                Some(
                    layout
                        .lock()
                        .unwrap()
                        .names
                        .iter()
                        .filter_map(|name| index.get(name).copied())
                        .collect(),
                )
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

    pub fn cache(&self, position: usize, name: impl AsRef<[u8]>) -> bool {
        let name = name.as_ref();
        if let Self::Edited { layout, .. } = self {
            let mut layout = layout.lock().unwrap();
            if !layout.names.iter().any(|n| n == name) {
                layout.insert(name);
            }
            return true;
        }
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

    /// Copy the mutable document's backing BSON and cache, retaining slots for
    /// deleted fields. A subsequent assignment can restore their old position.
    pub(super) fn edit(
        &self,
        value: &Value,
        name: impl AsRef<[u8]>,
    ) -> (Self, Vec<bson::FieldName>) {
        let name = name.as_ref();
        let visible = || {
            value
                .fields()
                .unwrap()
                .iter()
                .map(|(n, _)| n.clone())
                .collect::<Vec<_>>()
        };
        let (backing, mut order, mut layout) = match self {
            Self::Bson { cache, .. } => (
                value.bytes(),
                visible(),
                cache.lock().unwrap().layout.clone(),
            ),
            Self::Object(layout) => (
                5,
                if layout.names.is_empty() {
                    visible()
                } else {
                    layout.names.clone()
                },
                layout.clone(),
            ),
            Self::Edited {
                backing,
                order,
                layout,
            } => (*backing, order.clone(), layout.lock().unwrap().clone()),
            _ => unreachable!("only objects have editable fields"),
        };
        if !layout.names.iter().any(|n| n == name) {
            layout.insert(name);
        }
        if !order.iter().any(|n| n == name) {
            order.push(bson::FieldName::from(name));
        }
        (
            Self::Edited {
                backing,
                order: order.clone(),
                layout: Mutex::new(layout),
            },
            order,
        )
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

    pub fn size(
        &self,
        value: &Value,
        memo: &mut HashMap<usize, usize>,
        snapshot_root: bool,
    ) -> usize {
        let root = value.identity();
        let mut pending = vec![(value, false)];
        while let Some((value, visited)) = pending.pop() {
            if memo.contains_key(&value.identity()) {
                continue;
            }
            // Source cursors measure their current root layout. Nested Values
            // and expression allocations retain DocumentStorage's first size
            // snapshot even if later field reads grow its materialized cache.
            let snapshot = (snapshot_root || value.identity() != root)
                && matches!(value.data(), Data::Object { .. });
            if snapshot {
                if let Some(size) = value.0.classic_snapshot.get() {
                    memo.insert(value.identity(), *size);
                    continue;
                }
            }
            let (base, inline, children) = value.0.budget.components(value);
            if !visited && !children.is_empty() {
                pending.push((value, true));
                pending.extend(children.into_iter().map(|child| (child, false)));
                continue;
            }
            let size = children.iter().fold(base, |size, child| {
                size.saturating_add(memo[&child.identity()].saturating_sub(inline))
            });
            let size = if snapshot {
                *value.0.classic_snapshot.get_or_init(|| size)
            } else {
                size
            };
            memo.insert(value.identity(), size);
        }
        memo[&value.identity()]
    }

    fn components<'a>(&self, value: &'a Value) -> (usize, usize, Vec<&'a Value>) {
        match self {
            Self::Fixed(size) => (*size, 0, Vec::new()),
            Self::Array => {
                let Data::Array(values) = value.data() else {
                    unreachable!()
                };
                (56, 0, values.iter().collect())
            }
            Self::Object(layout) if layout.capacity == 0 => (24, 0, Vec::new()),
            Self::Object(layout) => (
                133usize.saturating_add(layout.capacity),
                16,
                value
                    .fields()
                    .unwrap()
                    .iter()
                    .map(|(_, child)| child)
                    .collect(),
            ),
            Self::Bson { cache, .. } => {
                let cache = cache.lock().unwrap();
                let fields = value.fields().unwrap();
                (
                    128usize
                        .saturating_add(value.bytes())
                        .saturating_add(cache.layout.capacity),
                    16,
                    cache
                        .fields
                        .iter()
                        .map(|position| &fields[*position].1)
                        .collect(),
                )
            }
            Self::Edited {
                backing, layout, ..
            } => {
                let layout = layout.lock().unwrap();
                (
                    128usize
                        .saturating_add(*backing)
                        .saturating_add(layout.capacity),
                    16,
                    layout
                        .names
                        .iter()
                        .filter_map(|name| value.get(name))
                        .collect(),
                )
            }
        }
    }
}
