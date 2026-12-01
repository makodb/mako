//! Observable source-cursor accounting for the pinned 64-bit reference. This
//! models its document/value storage, not this process's allocation footprint.
use super::{Data, Value};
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
