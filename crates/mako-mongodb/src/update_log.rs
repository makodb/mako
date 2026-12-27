//! Preserve modifier intent for the operation log. In particular setting a
//! whole object and setting a dotted path in it have different change events
//! even if the resulting documents are identical.
use super::*;

pub(crate) enum Log {
    Replacement,
    Pipeline,
    Modifiers(Box<Trace>),
}

#[derive(Default)]
pub(crate) struct Trace {
    pub(crate) whole: bool,
    pub(crate) filtered: bool,
    pub(crate) append: bool,
    pub(crate) children: BTreeMap<bson::FieldName, Trace>,
}

impl Trace {
    fn at(&mut self, path: &[bson::FieldName]) -> Option<&mut Self> {
        let mut trace = self;
        for name in path {
            // If several array elements matched a filter the log stores the
            // changed element or the entire array. Bound memory per filter.
            if trace.filtered {
                return None;
            }
            trace = trace.children.entry(name.clone()).or_default();
        }
        Some(trace)
    }

    pub(super) fn multiple(&mut self, path: &[bson::FieldName]) {
        if let Some(trace) = self.at(path) {
            trace.filtered = true;
            trace.children.clear();
        }
    }

    pub(super) fn record(&mut self, old: &Document, path: &[bson::FieldName], action: &Action) {
        let Some(trace) = self.at(path) else {
            return;
        };
        match action {
            Action::Array(update) => {
                let len = tree::lookup(old, path)
                    .and_then(Bson::as_array)
                    .map_or(0, Vec::len);
                trace.append = update.logs_append(len);
                trace.whole = !trace.append;
            }
            _ => trace.whole = true,
        }
    }
}
