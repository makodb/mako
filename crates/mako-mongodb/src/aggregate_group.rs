//! Hash aggregation with shared keys and bounded, ordered partial-state runs.
//! Spill records keep input order between runs for $first, $last and $push.
use super::sorting::Sorting;
use crate::{
    error::{Error, Result},
    expression::{compare_values, Context, Dependencies, Expression},
    expression_value::{Data, Value},
};
use bson::{doc, Bson};
use std::{
    cmp::Ordering,
    collections::{HashMap, VecDeque},
};

#[path = "aggregate_group_accumulator.rs"]
mod accumulator;
#[path = "aggregate_group_explain.rs"]
mod explain;
use accumulator::{Spec, State};

#[path = "aggregate_bucket_auto.rs"]
pub(super) mod bucket_auto;
#[path = "aggregate_window_frame.rs"]
pub(super) mod frame;

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;
const SPILL_BYTES: usize = 32 * 1024 * 1024;

pub(super) struct Grouping {
    key: Expression,
    key_field: Option<bson::FieldName>,
    named_key: bool,
    accumulators: Vec<Spec>,
    classic_required: bool,
    pub classic: bool,
    serialization_error: Option<Error>,
    buckets: HashMap<u64, Vec<usize>>,
    groups: Vec<Record>,
    bytes: usize,
    memory_limit: usize,
    allow_disk: bool,
    spill: Option<Sorting>,
    sequence: i64,
    output: Option<VecDeque<Record>>,
    pending: Option<Value>,
    finished: bool,
    metrics: Option<Box<explain::Metrics>>,
}

struct Record {
    key: Value,
    states: Vec<State>,
}

impl Grouping {
    pub(super) fn count_field(&self) -> Option<&bson::FieldName> {
        let [spec] = self.accumulators.as_slice() else {
            return None;
        };
        (self.key_field.is_none()
            && matches!(&self.key, Expression::Constant(v) if v.scalar()==Some(&Bson::Null))
            && spec.counts_rows())
        .then_some(&spec.name)
    }

    pub fn parse_sort_by_count(
        operand: &Bson,
        context: &Context,
        allow_disk: bool,
    ) -> Result<Self> {
        let invalid = if let Some(fields) = operand.as_document() {
            fields
                .keys()
                .next()
                .is_none_or(|name| !name.as_bytes().starts_with(b"$"))
                .then_some((40147, "Location40147"))
        } else if let Some(path) = operand.as_string_bytes() {
            (path.len() < 2 || !path.starts_with(b"$")).then_some((40148, "Location40148"))
        } else {
            return Err(Error::new(
                40149,
                "Location40149",
                "the sortByCount field must be specified as a string or as an object",
            ));
        };
        if let Some((code, name)) = invalid {
            return Err(Error::new(
                code,
                name,
                "the sortByCount field must be defined as a $-prefixed path or an expression inside an object",
            ));
        }
        Self::parse(
            &Bson::Document(doc! {"_id": operand.clone(), "count": {"$sum": 1}}),
            context,
            allow_disk,
        )
    }

    pub fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Self> {
        let object = operand
            .as_document()
            .ok_or_else(|| error(15947, "a group's fields must be specified in an object"))?;
        let mut key = None;
        let mut key_field = None;
        let mut named_key = false;
        let mut accumulators = Vec::new();
        for (name, value) in object {
            if name == "_id" {
                // The group-key object has a legacy inclusion-style check
                // before its fields are parsed as ordinary expressions.
                if let Bson::Document(fields) = value {
                    if fields
                        .keys()
                        .next()
                        .is_none_or(|name| !name.starts_with('$'))
                        && fields.values().any(|value| {
                            matches!(value, Bson::Boolean(_)) || crate::compare::rank(value) == 10
                        })
                    {
                        return Err(error(
                            17390,
                            "group keys do not support inclusion-style expressions",
                        ));
                    }
                }
                let mut expression = Expression::parse(value, context)?;
                if let Expression::Object { fields, .. } = &mut expression {
                    named_key = !fields.is_empty();
                    if fields.len() == 1 {
                        let (name, child) = fields.pop().unwrap();
                        key_field = Some(name);
                        expression = child;
                    }
                }
                key = Some(expression);
            } else {
                accumulators.push(Spec::parse(name, value, context)?);
            }
        }
        Ok(Self {
            key: key.ok_or_else(|| error(15955, "a group specification must include an _id"))?,
            key_field,
            named_key,
            accumulators,
            classic_required: false,
            classic: true,
            serialization_error: None,
            buckets: HashMap::new(),
            groups: Vec::new(),
            bytes: 0,
            memory_limit: MEMORY_LIMIT,
            allow_disk,
            spill: None,
            sequence: 0,
            output: None,
            pending: None,
            finished: false,
            metrics: None,
        })
    }

    pub fn set_classic(&mut self, classic: bool) {
        let classic = classic || self.classic_required;
        self.classic = classic;
        self.serialization_error = if classic {
            None
        } else {
            self.key
                .validate_native_constants()
                .and_then(|_| {
                    for spec in &mut self.accumulators {
                        spec.expression.validate_native_constants()?;
                        if let Some(initializer) = &mut spec.initializer {
                            initializer.validate_native_constants()?;
                        }
                    }
                    Ok(())
                })
                .err()
        };
        self.key.configure_group_execution(classic);
        self.key.configure_group_key();
        for spec in &mut self.accumulators {
            spec.classic = classic;
            spec.expression.configure_group_execution(classic);
            if let Some(initializer) = &mut spec.initializer {
                initializer.configure_group_execution(classic);
            }
        }
    }

    pub fn requires_classic(&self) -> bool {
        self.classic_required
    }

    /// Native group plans bind system slots before reading their input. Classic
    /// groups retain evaluation-time errors, including empty-input shortcuts.
    pub fn validate_native_builtins(&mut self) -> Result<()> {
        if !self.classic {
            self.key.validate_native_builtins()?;
            for spec in &mut self.accumulators {
                spec.expression.validate_native_builtins()?;
                if let Some(initializer) = &mut spec.initializer {
                    initializer.validate_native_builtins()?;
                }
            }
        }
        Ok(())
    }

    pub fn require_classic(&mut self, classic: bool) {
        self.classic_required |= classic;
    }

    pub fn optimize(&mut self) -> Result<()> {
        self.key = self
            .key
            .clone()
            .optimize_for_group(&mut self.classic_required)?;
        for spec in &mut self.accumulators {
            self.classic_required |= spec.requires_classic();
            if let Some(initializer) = &mut spec.initializer {
                *initializer = initializer
                    .clone()
                    .optimize_for_group(&mut self.classic_required)?;
            }
            spec.expression = spec
                .expression
                .clone()
                .optimize_for_group(&mut self.classic_required)?;
        }
        Ok(())
    }

    pub fn validate_patterns(&self) -> Result<()> {
        for spec in &self.accumulators {
            if let Some(sort) = &spec.sort {
                sort.validate()?;
            }
        }
        Ok(())
    }

    pub fn validate_open(&self) -> Result<()> {
        if let Some(error) = &self.serialization_error {
            return Err(error.clone());
        }
        for spec in &self.accumulators {
            spec.validate_open()?;
        }
        Ok(())
    }

    pub fn dependencies(&mut self, dependencies: &mut Dependencies) {
        self.key.dependencies(dependencies);
        for spec in &mut self.accumulators {
            spec.expression.dependencies(dependencies);
            if let Some(sort) = &spec.sort {
                sort.dependencies(dependencies);
            }
        }
    }

    /// A distinct index seek can provide one input per group only when
    /// every requested value comes from the same end of each interval.
    pub fn distinct_key(&self) -> Option<(bson::FieldName, bool)> {
        use bson::FieldPath;
        let Expression::Field(path) = &self.key else {
            return None;
        };
        if path.is_empty() || !matches!(path.name.as_str(), Some("ROOT" | "CURRENT")) {
            return None;
        }
        let mut last = None;
        for spec in &self.accumulators {
            let end = spec.distinct_last()?;
            if last.is_some_and(|other| other != end) {
                return None;
            }
            last = Some(end);
        }
        Some((path.join_names("."), last.unwrap_or(false)))
    }

    pub fn distinct_row(&self, row: Value) -> Result<Value> {
        row.enable_cursor_cache();
        let mut fields = Vec::with_capacity(self.accumulators.len() + 1);
        fields.push(("_id".into(), self.group_key(&row)?));
        for spec in &self.accumulators {
            fields.push((
                spec.name.clone(),
                spec.expression
                    .evaluate(&row, None)?
                    .unwrap_or_else(Value::null),
            ));
        }
        Ok(Value::object(fields))
    }

    fn group_key(&self, row: &Value) -> Result<Value> {
        let key = self.key.evaluate(row, None)?.unwrap_or_else(Value::null);
        Ok(match &self.key_field {
            Some(field) => Value::object(vec![(field.clone(), key)]),
            None => key,
        })
    }

    pub fn push(&mut self, row: Value) -> Result<()> {
        crate::session_cache::check_interrupt()?;
        if self.classic {
            // Classic expressions share cached BSON field values within an
            // input document, including aliases retained by earlier operands.
            row.enable_cursor_cache();
        }
        let key = self.group_key(&row)?;
        let hash = digest(&key)?;
        let mut found = None;
        if let Some(bucket) = self.buckets.get(&hash) {
            for index in bucket {
                if compare_values(&self.groups[*index].key, &key)? == Ordering::Equal {
                    found = Some(*index);
                    break;
                }
            }
        }
        let index = match found {
            Some(index) => index,
            None => {
                let index = self.groups.len();
                self.bytes = self.bytes.saturating_add(128).saturating_add(key.memory());
                let states: Vec<_> = self
                    .accumulators
                    .iter()
                    .map(|spec| State::new(spec, &key, self.named_key))
                    .collect::<Result<_>>()?;
                for (slot, state) in states.iter().enumerate() {
                    let bytes = state.memory();
                    self.bytes = self.bytes.saturating_add(bytes);
                    if let Some(metrics) = &mut self.metrics {
                        metrics.resize(slot, 0, bytes);
                    }
                }
                self.groups.push(Record { key, states });
                self.buckets.entry(hash).or_default().push(index);
                index
            }
        };
        for (slot, (state, spec)) in self.groups[index]
            .states
            .iter_mut()
            .zip(&self.accumulators)
            .enumerate()
        {
            if !state.needs_input(spec) {
                continue;
            }
            let before = state.memory();
            state.add_row(&row, spec)?;
            let after = state.memory();
            self.bytes = self.bytes.saturating_sub(before).saturating_add(after);
            if let Some(metrics) = &mut self.metrics {
                metrics.resize(slot, before, after);
            }
        }
        let threshold = if self.allow_disk {
            SPILL_BYTES.min(self.memory_limit)
        } else {
            self.memory_limit
        };
        if self.bytes > threshold {
            if !self.allow_disk {
                return Err(Error::new(
                    292,
                    "QueryExceededMemoryLimitNoDiskUseAllowed",
                    "$group exceeded its memory limit without disk use",
                ));
            }
            self.spill_groups()?;
        }
        Ok(())
    }

    fn spill_groups(&mut self) -> Result<()> {
        if self.spill.is_none() {
            let mut sort = Sorting::parse(&Bson::Document(doc! {"key": 1, "sequence": 1}), true)?;
            sort.use_shared_spill(self.memory_limit);
            self.spill = Some(sort);
        }
        let sort = self.spill.as_mut().unwrap();
        let sequence = Value::from_bson(Bson::Int64(self.sequence))?;
        let records = self.groups.len();
        for record in self.groups.drain(..) {
            let state = Value::array(
                record
                    .states
                    .iter()
                    .map(State::partial)
                    .collect::<Result<_>>()?,
            );
            let row = Value::object(vec![
                ("key".into(), record.key.clone()),
                ("state".into(), state),
            ]);
            sort.push_keyed(row, vec![record.key, sequence.clone()])?;
        }
        if let Some(metrics) = &mut self.metrics {
            metrics.spill(records, self.bytes, sort.spilled_bytes);
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| error(15, "too many group spill runs"))?;
        self.groups = Vec::new();
        self.buckets = HashMap::new();
        self.bytes = 0;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        if self.spill.is_some() {
            self.spill_groups()?;
            let sort = self.spill.as_mut().unwrap();
            sort.finish()?;
            if let Some(metrics) = &mut self.metrics {
                metrics.spill(0, 0, sort.spilled_bytes);
            }
        } else {
            self.output = Some(std::mem::take(&mut self.groups).into());
        }
        self.buckets = HashMap::new();
        self.finished = true;
        Ok(())
    }

    pub fn next(&mut self) -> Result<Option<Value>> {
        let row = self.next_record()?;
        if let (Some(metrics), Some(value)) = (&mut self.metrics, &row) {
            metrics.returned(value);
        }
        Ok(row)
    }

    fn next_record(&mut self) -> Result<Option<Value>> {
        crate::session_cache::check_interrupt()?;
        if !self.finished {
            return Ok(None);
        }
        if let Some(output) = &mut self.output {
            return output
                .pop_front()
                .map(|record| record.value(&self.accumulators))
                .transpose();
        }
        let Some(sort) = &mut self.spill else {
            return Ok(None);
        };
        let first = match self.pending.take() {
            Some(value) => Some(value),
            None => sort.next()?,
        };
        let Some(first) = first else { return Ok(None) };
        let mut record = Record {
            key: first.get("key").unwrap().clone(),
            states: self
                .accumulators
                .iter()
                .map(|spec| State::new(spec, first.get("key").unwrap(), self.named_key))
                .collect::<Result<_>>()?,
        };
        record.merge(&first, &self.accumulators)?;
        while let Some(next) = sort.next()? {
            if compare_values(&record.key, next.get("key").unwrap())? != Ordering::Equal {
                self.pending = Some(next);
                break;
            }
            record.merge(&next, &self.accumulators)?;
        }
        record.value(&self.accumulators).map(Some)
    }

    pub fn clear(&mut self) {
        self.groups = Vec::new();
        self.buckets = HashMap::new();
        self.output = None;
        self.spill = None;
        self.pending = None;
        self.bytes = 0;
        self.finished = true;
    }
}

impl Record {
    fn value(self, specs: &[Spec]) -> Result<Value> {
        let mut fields = vec![("_id".into(), self.key)];
        for (state, spec) in self.states.into_iter().zip(specs) {
            fields.push((spec.name.clone(), state.value()?));
        }
        Ok(Value::object(fields))
    }

    fn merge(&mut self, partial: &Value, specs: &[Spec]) -> Result<()> {
        let Data::Array(parts) = partial.get("state").unwrap().data() else {
            unreachable!("group spill states")
        };
        for ((state, spec), part) in self.states.iter_mut().zip(specs).zip(parts) {
            state.merge(part, spec)?;
        }
        Ok(())
    }
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        15 => "Overflow",
        10065 => "Location10065",
        5788001 => "Location5788001",
        5788002 => "Location5788002",
        5788003 => "Location5788003",
        5788004 => "Location5788004",
        5788005 => "Location5788005",
        15947 => "Location15947",
        15955 => "Location15955",
        15952 => "Location15952",
        17390 => "Location17390",
        40234 => "Location40234",
        40235 => "Location40235",
        40236 => "Location40236",
        40237 => "Location40237",
        40238 => "Location40238",
        40400 => "Location40400",
        5911200 => "Location5911200",
        31109 => "Location31109",
        5787801 => "Location5787801",
        5787900 => "Location5787900",
        5787901 => "Location5787901",
        5787902 => "Location5787902",
        5787903 => "Location5787903",
        5787906 => "Location5787906",
        5787907 => "Location5787907",
        5787908 => "Location5787908",
        7548600 => "Location7548600",
        7695201 => "Location7695201",
        7548606 => "Location7548606",
        7548607 => "Location7548607",
        7429703 => "Location7429703",
        7436100 => "Location7436100",
        7750300 => "Location7750300",
        7750301 => "Location7750301",
        7750302 => "Location7750302",
        7750303 => "Location7750303",
        _ => unreachable!("registered group error"),
    };
    Error::new(code, name, message)
}

/// Hash container shape and canonical scalar values, memoizing shared nodes.
/// Hash collisions always undergo full BSON comparison before merging groups.
pub(super) fn digest(value: &Value) -> Result<u64> {
    use std::hash::{Hash, Hasher};
    fn visit(value: &Value, memo: &mut HashMap<usize, u64>) -> Result<u64> {
        if let Some(hash) = memo.get(&value.identity()) {
            return Ok(*hash);
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        match value.data() {
            Data::Missing => {
                0u8.hash(&mut hash);
                crate::ordered_key::encode(&Bson::Undefined)?.hash(&mut hash);
            }
            Data::Scalar(value) => {
                0u8.hash(&mut hash);
                crate::collation::key(value)?.hash(&mut hash);
            }
            Data::Array(values) => {
                1u8.hash(&mut hash);
                values.len().hash(&mut hash);
                for value in values {
                    visit(value, memo)?.hash(&mut hash);
                }
            }
            Data::Object { fields, .. } => {
                2u8.hash(&mut hash);
                fields.len().hash(&mut hash);
                for (name, value) in fields {
                    name.hash(&mut hash);
                    visit(value, memo)?.hash(&mut hash);
                }
            }
        }
        let result = hash.finish();
        memo.insert(value.identity(), result);
        Ok(result)
    }
    visit(value, &mut HashMap::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_group_hashes_share_cached_fields_under_projected_roots() {
        // Captured MongoDB 8.0.38 hash for an array containing the same object
        // before and after reading its embedded-NUL DBPointer field.
        let expected = -4_046_659_482_023_778_997i64;
        for key in [false, true] {
            let expression = doc! {"$toHashedIndexKey": ["$obj", "$obj.x", "$obj"]};
            let operand = if key {
                doc! {"_id": expression}
            } else {
                doc! {"_id": Bson::Null, "r": {"$first": expression}}
            };
            let mut grouped =
                Grouping::parse(&Bson::Document(operand), &Context::default(), false).unwrap();
            grouped.optimize().unwrap();
            grouped.set_classic(false);
            assert!(grouped.classic);
            let pointer = Bson::RawLegacy(Box::new(bson::RawLegacy::DbPointer {
                namespace: b"a\0".to_vec(),
                id: bson::oid::ObjectId::from_bytes([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
            }));
            let object = Value::from_bson(Bson::Document(doc! {"x": pointer})).unwrap();
            // Source projection builds this outer document while retaining
            // the nested BSON object as a shared value.
            grouped
                .push(Value::object(vec![("obj".into(), object)]))
                .unwrap();
            grouped.finish().unwrap();
            let row = grouped.next().unwrap().unwrap().materialize(1024).unwrap();
            assert_eq!(
                row.as_document()
                    .unwrap()
                    .get_i64(if key { "_id" } else { "r" }),
                Ok(expected)
            );
            assert!(grouped.next().unwrap().is_none());
        }
    }

    #[test]
    fn group_keys_and_accumulators_keep_missing_slots_across_spills() {
        let operand = Bson::Document(doc! {
            "_id": "$key", "n": {"$sum": 1}, "first": {"$first": "$key"},
            "push": {"$push": "$key"}, "set": {"$addToSet": "$key"},
        });
        for classic in [false, true] {
            let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouped.set_classic(classic);
            grouped.memory_limit = 1024;
            for index in 0..120 {
                grouped
                    .push(Value::object(vec![(
                        "key".into(),
                        Value::array(vec![Value::int32(index % 3), Value::missing()]),
                    )]))
                    .unwrap();
            }
            assert!(grouped.spill.is_some());
            grouped.finish().unwrap();
            let mut count = 0;
            while let Some(row) = grouped.next().unwrap() {
                assert_eq!(row.get("n").unwrap().scalar(), Some(&Bson::Int32(40)));
                for name in ["_id", "first"] {
                    let Data::Array(values) = row.get(name).unwrap().data() else {
                        panic!("array")
                    };
                    assert_eq!(values.len(), 2);
                    assert!(values[1].is_missing());
                }
                for (name, length) in [("push", 40), ("set", 1)] {
                    let Data::Array(values) = row.get(name).unwrap().data() else {
                        panic!("array")
                    };
                    assert_eq!(values.len(), length);
                    for value in values {
                        let Data::Array(values) = value.data() else {
                            panic!("array")
                        };
                        assert_eq!(values.len(), 2);
                        assert!(values[1].is_missing());
                    }
                }
                count += 1;
            }
            assert_eq!(count, 3);
        }
    }

    #[test]
    fn map_reduce_combines_spilled_values_by_key() {
        let _scope = crate::javascript::Scope::enter(true);
        let operand = Bson::Document(doc! {
            "_id":"$key",
            "result":{"$_internalJsReduce":{
                "data":{"k":"$key","v":"$n"},
                "eval":"function(k,v){return Array.sum(v)}"
            }}
        });
        let mut groups = Grouping::parse(&operand, &Context::default(), true).unwrap();
        groups.optimize().unwrap();
        groups.memory_limit = 4096;
        for n in 0..600 {
            groups
                .push(Value::from_document(doc! {"key":n%3,"n":n}).unwrap())
                .unwrap();
        }
        assert!(groups.spill.is_some());
        groups.finish().unwrap();
        let mut seen = Vec::new();
        while let Some(row) = groups.next().unwrap() {
            let doc = row.materialize(4096).unwrap();
            let doc = doc.as_document().unwrap();
            let key = doc.get_i32("_id").unwrap();
            let sum: i32 = (0..600).filter(|n| n % 3 == key).sum();
            assert_eq!(doc.get_f64("result"), Ok(f64::from(sum)));
            seen.push(key);
        }
        seen.sort_unstable();
        assert_eq!(seen, [0, 1, 2]);
    }

    #[test]
    fn js_accumulator_merges_partial_groups_before_finalization() {
        let _scope = crate::javascript::Scope::enter(true);
        let operand = Bson::Document(doc! {
            "_id":"$key","total":{"$sum":"$n"},
            "js":{"$accumulator":{
                "init":"function(){return {sum:0,n:0,merges:0}}",
                "accumulateArgs":["$n"],
                "accumulate":"function(s,n){s.sum+=n;s.n++;return s}",
                "merge":"function(s,p){s.sum+=p.sum;s.n+=p.n;s.merges+=p.merges+1;return s}",
                "finalize":"function(s){return [NumberInt(s.sum),NumberInt(s.n),s.merges>0]}"
            }}
        });
        for spill in [false, true] {
            let mut grouping = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouping.optimize().unwrap();
            grouping.set_classic(false);
            assert!(grouping.classic);
            if spill {
                grouping.memory_limit = 4096;
            }
            for n in 0..600 {
                grouping
                    .push(Value::from_document(doc! {"key":n%2,"n":n}).unwrap())
                    .unwrap();
            }
            assert_eq!(grouping.spill.is_some(), spill);
            grouping.finish().unwrap();
            let mut rows = 0;
            while let Some(value) = grouping.next().unwrap() {
                let row = value.materialize(4096).unwrap();
                let row = row.as_document().unwrap();
                let key = row.get_i32("_id").unwrap();
                let expected: i32 = (0..600).filter(|n| n % 2 == key).sum();
                assert_eq!(row.get_i32("total"), Ok(expected));
                assert_eq!(
                    row.get_array("js").unwrap(),
                    &[
                        Bson::Int32(expected),
                        Bson::Int32(300),
                        Bson::Boolean(spill)
                    ]
                );
                rows += 1;
            }
            assert_eq!(rows, 2);
        }
    }

    #[test]
    fn spilled_accumulators_preserve_groups_input_order_and_numeric_state() {
        let operand = Bson::Document(doc! {
            "_id": "$key", "n": {"$count": {}}, "sum": {"$sum": "$value"},
            "avg": {"$avg": "$value"}, "first": {"$first": "$value"},
            "last": {"$last": "$value"}, "min": {"$min": "$value"},
            "max": {"$max": "$value"}, "push": {"$push": "$value"},
            "set": {"$addToSet": "$key"}, "object": {"$mergeObjects": "$object"},
            "population": {"$stdDevPop": "$value"},
            "sample": {"$stdDevSamp": "$value"},
            "empty": {"$stdDevPop": "$missing"},
        });
        for classic in [false, true] {
            let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouped.set_classic(classic);
            grouped.memory_limit = 1024;
            for index in 0..120 {
                grouped
                    .push(
                        Value::from_document(doc! {
                            "key": index % 3, "value": index, "object": {"last": index},
                        })
                        .unwrap(),
                    )
                    .unwrap();
            }
            assert!(grouped.spill.is_some());
            grouped.finish().unwrap();
            let mut count = 0;
            while let Some(value) = grouped.next().unwrap() {
                let Bson::Document(value) = value.materialize(1024 * 1024).unwrap() else {
                    panic!()
                };
                let key = value.get_i32("_id").unwrap();
                let numbers: Vec<_> = (0..120).filter(|index| index % 3 == key).collect();
                let total: i32 = numbers.iter().sum();
                assert_eq!(value.get_i32("n").unwrap(), 40);
                assert_eq!(value.get_i32("sum").unwrap(), total);
                assert_eq!(value.get_f64("avg").unwrap(), f64::from(total) / 40.0);
                assert_eq!(value.get_f64("population").unwrap(), 1199.25f64.sqrt());
                assert_eq!(value.get_f64("sample").unwrap(), 1230.0f64.sqrt());
                assert_eq!(value.get("empty"), Some(&Bson::Null));
                assert_eq!(value.get_i32("first").unwrap(), key);
                assert_eq!(value.get_i32("last").unwrap(), key + 117);
                assert_eq!(value.get_i32("min").unwrap(), key);
                assert_eq!(value.get_i32("max").unwrap(), key + 117);
                assert_eq!(
                    value.get_array("push").unwrap(),
                    &numbers.into_iter().map(Bson::Int32).collect::<Vec<_>>()
                );
                assert_eq!(value.get_array("set").unwrap(), &[Bson::Int32(key)]);
                assert_eq!(
                    value.get_document("object").unwrap(),
                    &doc! {"last": key + 117}
                );
                count += 1;
            }
            assert_eq!(count, 3);
            grouped.clear();
            assert!(grouped.next().unwrap().is_none());
            assert!(grouped.spill.is_none());
        }
    }

    #[test]
    fn group_keys_hash_by_bson_equality_without_expanding_shared_subtrees() {
        let mut left = Value::from_bson(Bson::Int32(1)).unwrap();
        let mut right = Value::from_bson(Bson::Decimal128("1.00".parse().unwrap())).unwrap();
        for _ in 0..80 {
            left = Value::array(vec![left.clone(), left]);
            right = Value::array(vec![right.clone(), right]);
        }
        assert_eq!(left.bytes(), usize::MAX);
        assert_eq!(digest(&left).unwrap(), digest(&right).unwrap());
        let operand = Bson::Document(doc! {"_id": "$key", "n": {"$sum": 1}});
        let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
        grouped.memory_limit = 512;
        for key in [left, right] {
            grouped
                .push(Value::object(vec![("key".into(), key)]))
                .unwrap();
        }
        grouped.finish().unwrap();
        let value = grouped.next().unwrap().unwrap();
        assert_eq!(value.get("n").unwrap().scalar(), Some(&Bson::Int32(2)));
        assert_eq!(value.get("_id").unwrap().bytes(), usize::MAX);
        assert!(grouped.next().unwrap().is_none());
        let mut bounded = Grouping::parse(&operand, &Context::default(), false).unwrap();
        bounded.memory_limit = 1;
        assert_eq!(
            bounded
                .push(Value::from_document(doc! {"key": 1}).unwrap())
                .unwrap_err()
                .code,
            292
        );
    }

    #[test]
    fn n_accumulators_merge_bounded_sequences_across_many_spills() {
        for classic in [false, true] {
            let operand = Bson::Document(doc! {
                "_id": {"n": "$n"},
                "first": {"$firstN": {"n": "$n", "input": "$v"}},
                "last": {"$lastN": {"n": "$n", "input": "$v"}},
            });
            let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouped.optimize().unwrap();
            grouped.set_classic(classic);
            grouped.memory_limit = 1024;
            for value in 0..120 {
                grouped
                    .push(Value::from_document(doc! {"n": value % 3 + 1, "v": value}).unwrap())
                    .unwrap();
            }
            assert!(grouped.spill.is_some());
            grouped.finish().unwrap();
            let mut count = 0;
            while let Some(value) = grouped.next().unwrap() {
                let Bson::Document(value) = value.materialize(1024 * 1024).unwrap() else {
                    panic!()
                };
                let n = value.get_document("_id").unwrap().get_i32("n").unwrap();
                let input: Vec<_> = (0..120)
                    .filter(|v| v % 3 + 1 == n)
                    .map(Bson::Int32)
                    .collect();
                assert_eq!(value.get_array("first").unwrap(), &input[..n as usize]);
                assert_eq!(
                    value.get_array("last").unwrap(),
                    &input[input.len() - n as usize..]
                );
                count += 1;
            }
            assert_eq!(count, 3);
        }
    }

    #[test]
    fn minmax_n_merge_bounded_values_across_many_spills() {
        for classic in [false, true] {
            let operand = Bson::Document(doc! {
                "_id": {"n": "$n"},
                "minimum": {"$minN": {"n": "$n", "input": "$v"}},
                "maximum": {"$maxN": {"n": "$n", "input": "$v"}},
            });
            let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouped.optimize().unwrap();
            grouped.set_classic(classic);
            grouped.memory_limit = 1024;
            let capacities = [2, 5, 19];
            for index in 0..600 {
                let value = if index % 17 == 0 {
                    Bson::Null
                } else {
                    Bson::Int32(index * 37 % 600)
                };
                grouped
                    .push(
                        Value::from_document(
                            doc! {"n": capacities[index as usize % 3], "v": value},
                        )
                        .unwrap(),
                    )
                    .unwrap();
            }
            assert!(grouped.spill.is_some());
            grouped.finish().unwrap();
            let mut count = 0;
            while let Some(value) = grouped.next().unwrap() {
                let Bson::Document(value) = value.materialize(1024 * 1024).unwrap() else {
                    panic!()
                };
                let n = value.get_document("_id").unwrap().get_i32("n").unwrap();
                let mut input: Vec<_> = (0..600)
                    .filter(|index| capacities[*index as usize % 3] == n && index % 17 != 0)
                    .map(|index| index * 37 % 600)
                    .collect();
                input.sort_unstable();
                let minimum: Vec<_> = input
                    .iter()
                    .take(n as usize)
                    .copied()
                    .map(Bson::Int32)
                    .collect();
                let maximum: Vec<_> = input
                    .iter()
                    .rev()
                    .take(n as usize)
                    .copied()
                    .map(Bson::Int32)
                    .collect();
                assert_eq!(value.get_array("minimum").unwrap(), &minimum);
                assert_eq!(value.get_array("maximum").unwrap(), &maximum);
                count += 1;
            }
            assert_eq!(count, capacities.len());
        }
    }

    #[test]
    fn ranked_accumulators_merge_compound_keys_and_outputs_across_spills() {
        for classic in [false, true] {
            let operand = Bson::Document(doc! {
                "_id": {"n": "$n"},
                "top": {"$top": {"sortBy": {"rank": 1, "_id": -1}, "output": "$v"}},
                "bottom": {"$bottom": {"sortBy": {"rank": 1, "_id": -1}, "output": "$v"}},
                "tops": {"$topN": {"n": "$n", "sortBy": {"rank": 1, "_id": -1}, "output": "$v"}},
                "bottoms": {"$bottomN": {"n": "$n", "sortBy": {"rank": 1, "_id": -1}, "output": "$v"}},
            });
            let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouped.optimize().unwrap();
            grouped.set_classic(classic);
            grouped.memory_limit = 1024;
            let capacities = [2, 5, 19];
            for index in 0..600 {
                let mut row =
                    doc! {"_id": index, "rank": index % 5, "n": capacities[index as usize % 3]};
                if index % 17 != 0 {
                    row.insert("v", index * 11);
                }
                grouped.push(Value::from_document(row).unwrap()).unwrap();
            }
            assert!(grouped.spill.is_some());
            grouped.finish().unwrap();
            let mut count = 0;
            while let Some(value) = grouped.next().unwrap() {
                let Bson::Document(value) = value.materialize(1024 * 1024).unwrap() else {
                    panic!()
                };
                let n = value.get_document("_id").unwrap().get_i32("n").unwrap();
                let mut input: Vec<i32> = (0..600)
                    .filter(|index| capacities[*index as usize % 3] == n)
                    .collect();
                input.sort_by_key(|index| (index % 5, -index));
                let output: Vec<_> = input
                    .into_iter()
                    .map(|index| {
                        if index % 17 == 0 {
                            Bson::Null
                        } else {
                            Bson::Int32(index * 11)
                        }
                    })
                    .collect();
                assert_eq!(value.get("top").unwrap(), &output[0]);
                assert_eq!(value.get("bottom").unwrap(), output.last().unwrap());
                assert_eq!(value.get_array("tops").unwrap(), &output[..n as usize]);
                assert_eq!(
                    value.get_array("bottoms").unwrap(),
                    &output[output.len() - n as usize..]
                );
                count += 1;
            }
            assert_eq!(count, capacities.len());
        }
    }

    #[test]
    fn quantile_accumulators_merge_bounded_summaries_across_spills() {
        let operand = Bson::Document(doc! {
            "_id": "$group",
            "median": {"$median": {"input": "$v", "method": "approximate"}},
            "quantiles": {"$percentile": {"input": "$v", "p": [0.0, 0.25, 0.5, 0.75, 1.0], "method": "approximate"}},
        });
        let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
        grouped.optimize().unwrap();
        grouped.set_classic(false);
        assert!(grouped.requires_classic());
        grouped.memory_limit = 8192;
        let mut expected = [Vec::new(), Vec::new(), Vec::new()];
        for index in 0..15000 {
            let group = index % 3;
            let value = (index * 37 % 15000) as f64;
            let mut row = doc! {"_id": index, "group": group};
            if index % 17 != 0 {
                row.insert("v", value);
                expected[group as usize].push(value);
            }
            grouped.push(Value::from_document(row).unwrap()).unwrap();
        }
        assert!(grouped.spill.is_some());
        grouped.finish().unwrap();
        let mut count = 0;
        while let Some(value) = grouped.next().unwrap() {
            let Bson::Document(row) = value.materialize(1024).unwrap() else {
                panic!()
            };
            let input = &mut expected[row.get_i32("_id").unwrap() as usize];
            input.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let values = row.get_array("quantiles").unwrap();
            assert_eq!(row.get("median").unwrap(), &values[2]);
            assert_eq!(values[0], Bson::Double(input[0]));
            assert_eq!(values[4], Bson::Double(*input.last().unwrap()));
            for (value, p) in values.iter().zip([0.0_f64, 0.25, 0.5, 0.75, 1.0]) {
                let rank = ((input.len() as f64 * p).ceil() as usize).saturating_sub(1);
                let value = value.as_f64().unwrap();
                assert!(value >= input[rank.saturating_sub(16)]);
                assert!(value <= input[(rank + 16).min(input.len() - 1)]);
            }
            count += 1;
        }
        assert_eq!(count, 3);
    }

    #[test]
    fn ranked_array_paths_keep_execution_specific_traversal() {
        for classic in [false, true] {
            let operand = Bson::Document(
                doc! {"_id": Bson::Null, "n": {"$topN": {"n": 2, "sortBy": {"a.0": 1}, "output": "$_id"}}},
            );
            let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouped.optimize().unwrap();
            grouped.set_classic(classic);
            for row in [
                doc! {"_id": 0, "a": [{"0": 9}, 1]},
                doc! {"_id": 1, "a": {"0": 2}},
            ] {
                grouped.push(Value::from_document(row).unwrap()).unwrap();
            }
            grouped.finish().unwrap();
            let Bson::Document(value) = grouped.next().unwrap().unwrap().materialize(1024).unwrap()
            else {
                panic!()
            };
            let expected = if classic {
                vec![Bson::Int32(1), Bson::Int32(0)]
            } else {
                vec![Bson::Int32(0), Bson::Int32(1)]
            };
            assert_eq!(value.get_array("n").unwrap(), &expected);

            let operand = Bson::Document(
                doc! {"_id": Bson::Null, "n": {"$top": {"sortBy": {"a.x": 1, "a.y": 1}, "output": "$_id"}}},
            );
            let mut grouped = Grouping::parse(&operand, &Context::default(), true).unwrap();
            grouped.optimize().unwrap();
            grouped.set_classic(classic);
            let result = grouped
                .push(Value::from_document(doc! {"_id": 0, "a": [{"x": 2, "y": 1}]}).unwrap());
            if classic {
                assert_eq!(result.unwrap_err().code, 2);
            } else {
                result.unwrap();
            }
        }
    }
}
