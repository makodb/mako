//! A clustered query starts at a physical record bound and stops when the
//! scan crosses the other end. Unlike a secondary index scan, a list of
//! equalities can require reading the intervening records.
use crate::{
    collation,
    error::Result,
    index_bounds::{Bounds, Endpoint},
    ordered_key,
};
use bson::{doc, spec::BinarySubtype, Bson, Document};

struct Bound {
    value: Bson,
    endpoint: Endpoint,
}

impl Bound {
    fn new(value: Bson, inclusive: bool) -> Result<Self> {
        let endpoint = Endpoint::new(ordered_key::encode(&value)?, inclusive);
        Ok(Self { value, endpoint })
    }

    fn tighten(&mut self, other: Self, lower: bool) {
        if (self.endpoint.key != other.endpoint.key
            && (self.endpoint.key < other.endpoint.key) == lower)
            || (self.endpoint.key == other.endpoint.key
                && !other.endpoint.inclusive
                && self.endpoint.inclusive)
        {
            *self = other;
        }
    }
}

pub(crate) fn bracket(value: &Bson) -> Option<(Bson, Bson, bool)> {
    use Bson::*;
    let binary = || {
        Binary(bson::Binary {
            subtype: BinarySubtype::Generic,
            bytes: Vec::new(),
        })
    };
    let empty = || Document(doc! {});
    Some(match value {
        Int32(_) | Int64(_) | Double(_) | Decimal128(_) => {
            (Double(f64::NAN), Double(f64::INFINITY), true)
        }
        String(_) | Symbol(_) => ("".into(), empty(), false),
        Document(_) => (empty(), Array(Vec::new()), false),
        Array(_) => (Array(Vec::new()), binary(), false),
        Binary(_) => (
            binary(),
            ObjectId(bson::oid::ObjectId::from_bytes([0; 12])),
            false,
        ),
        ObjectId(_) => (
            ObjectId(bson::oid::ObjectId::from_bytes([0; 12])),
            ObjectId(bson::oid::ObjectId::from_bytes([255; 12])),
            true,
        ),
        Boolean(_) => (Boolean(false), Boolean(true), true),
        DateTime(_) => (
            DateTime(bson::DateTime::from_millis(i64::MIN)),
            DateTime(bson::DateTime::from_millis(i64::MAX)),
            true,
        ),
        Timestamp(_) => (
            Timestamp(bson::Timestamp {
                time: 0,
                increment: 0,
            }),
            Timestamp(bson::Timestamp {
                time: u32::MAX,
                increment: u32::MAX,
            }),
            true,
        ),
        MinKey | Null | MaxKey => (value.clone(), value.clone(), true),
        _ => return None,
    })
}

#[derive(Default)]
pub(crate) struct Range {
    lower: Option<Bound>,
    upper: Option<Bound>,
    pub filter: Document,
}

impl Range {
    pub(crate) fn from_parsed(parsed: &Document) -> Result<Self> {
        let mut range = Self::default();
        if let Ok(terms) = parsed.get_array("$and") {
            let mut keep = Vec::new();
            for term in terms {
                if !range.absorb(term.as_document().expect("parsed conjunction"))? {
                    keep.push(term.clone());
                }
            }
            if !keep.is_empty() {
                range.filter.insert("$and", keep);
            }
        } else if !range.absorb(parsed)? {
            range.filter = parsed.clone();
        }
        Ok(range)
    }

    fn tighten(&mut self, lower: bool, value: Bson, inclusive: bool) -> Result<()> {
        let slot = if lower {
            &mut self.lower
        } else {
            &mut self.upper
        };
        let bound = Bound::new(value, inclusive)?;
        if let Some(old) = slot {
            old.tighten(bound, lower);
        } else {
            *slot = Some(bound);
        }
        Ok(())
    }

    // Work from the normalized, typed planner terms. Membership values
    // have already been sorted and deduplicated by the query collator.
    fn absorb(&mut self, term: &Document) -> Result<bool> {
        let Ok(field) = term.get_document("_id") else {
            return Ok(false);
        };
        let Some((op, value)) = field.iter().next() else {
            return Ok(false);
        };
        let same = collation::matches_identifier();
        if op == "$in" {
            let Some(values) = value.as_array() else {
                return Ok(false);
            };
            if values
                .iter()
                .any(|v| matches!(v, Bson::RegularExpression(_)))
            {
                return Ok(false);
            }
            if let Some((first, last)) = values.first().zip(values.last()) {
                for (lower, v) in [(true, first), (false, last)] {
                    if !same && crate::query::clustered::strings(v) {
                        let Some((lo, hi, inclusive)) = bracket(v) else {
                            return Ok(false);
                        };
                        self.tighten(lower, if lower { lo } else { hi }, lower || inclusive)?;
                    } else {
                        self.tighten(lower, collation::comparison_value(v)?, true)?;
                    }
                }
            }
            return Ok(false);
        }
        let (direction, inclusive) = match op.as_str() {
            Some("$gt" | "$_internalExprGt") => (1, false),
            Some("$gte" | "$_internalExprGte") => (1, true),
            Some("$lt" | "$_internalExprLt") => (-1, false),
            Some("$lte" | "$_internalExprLte") => (-1, true),
            Some("$eq" | "$_internalExprEq") => (0, true),
            _ => return Ok(op.starts_with("$_internalExpr")),
        };
        let computed = op.starts_with("$_internalExpr");
        let comparable = same || !crate::query::clustered::strings(value);
        if !computed && (!comparable || direction != 0) {
            let Some((lo, hi, high_inclusive)) = bracket(value) else {
                return Ok(false);
            };
            if direction < 0 || !comparable {
                self.tighten(true, lo, true)?;
            }
            if direction > 0 || !comparable {
                self.tighten(false, hi, high_inclusive)?;
            }
        }
        if comparable {
            let key = collation::comparison_value(value)?;
            if direction >= 0 {
                self.tighten(true, key.clone(), inclusive)?;
            }
            if direction <= 0 {
                self.tighten(false, key, inclusive)?;
            }
        }
        Ok(same || computed)
    }

    pub(crate) fn bounded(&self) -> bool {
        self.lower.is_some() || self.upper.is_some()
    }

    pub(crate) fn describe(&self, doc: &mut Document) {
        if let Some(lower) = &self.lower {
            doc.insert("minRecord", lower.value.clone());
        }
        if let Some(upper) = &self.upper {
            doc.insert("maxRecord", upper.value.clone());
        }
    }

    /// Only the starting bound is a seek. A final read outside the other
    /// bound is observable in executionStats and in tailable cursor state.
    pub(crate) fn seek(&self, reverse: bool) -> Bounds {
        let mut bounds = Bounds::all();
        if reverse {
            if let Some(end) = &self.upper {
                bounds.intervals[0].upper = end.endpoint.clone();
            }
        } else if let Some(start) = &self.lower {
            bounds.intervals[0].lower = start.endpoint.clone();
        }
        bounds
    }

    pub(crate) fn past(&self, key: &[u8], reverse: bool) -> bool {
        let end = if reverse { &self.lower } else { &self.upper };
        end.as_ref().is_some_and(|bound| {
            let limit = bound.endpoint.key.as_ref();
            if key == limit {
                !bound.endpoint.inclusive
            } else if reverse {
                key < limit
            } else {
                key > limit
            }
        })
    }
}
