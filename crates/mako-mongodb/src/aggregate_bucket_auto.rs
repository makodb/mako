//! Automatically choose bucket boundaries from the sorted input. Carry the
//! source position through spills so order-sensitive outputs can use it.
use super::{
    accumulator::{Spec, State},
    Sorting,
};
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    expression::{compare_values, Context, Dependencies, Expression},
    expression_value::Value,
};
use bson::{doc, Bson, Document};
use std::cmp::Ordering;

#[path = "aggregate_bucket_series.rs"]
mod series;
use series::Series;

pub(in crate::aggregate) struct BucketAuto {
    key: Expression,
    buckets: u64,
    specs: Vec<Spec>,
    series: Option<Series>,
    granularity: Option<String>,
    sorted: Sorting,
    restore_order: bool,
    seen: u64,
    target: u64,
    emitted: u64,
    pending: Option<Entry>,
    lower: Option<Value>,
}

struct Entry {
    key: Value,
    position: Value,
    row: Value,
}

fn count(value: &Bson) -> Result<u64> {
    let number = crate::arithmetic::as_double(value).ok_or_else(|| {
        Error::new(
            40241,
            "Location40241",
            format!(
                "The $bucketAuto 'buckets' field must be a numeric value, but found type: {}",
                bson_type_name(value)
            ),
        )
    })?;
    let Some(n) = crate::key::numeric_integer(value)?.and_then(|n| i32::try_from(n).ok()) else {
        return Err(Error::new(
            40242,"Location40242",
            format!("The $bucketAuto 'buckets' field must be representable as a 32-bit integer, but found {}",crate::bson_diagnostic::stream_double(number)),
        ));
    };
    if n <= 0 {
        return Err(Error::new(
            40243,
            "Location40243",
            format!("The $bucketAuto 'buckets' field must be greater than 0, but found: {n}"),
        ));
    }
    Ok(n as u64)
}

fn group_by(value: &Bson, context: &Context) -> Result<Expression> {
    let path = value
        .as_string_bytes()
        .is_some_and(|s| s.len() > 1 && s.starts_with(b"$"));
    let expression = value
        .as_document()
        .and_then(|d| d.keys().next())
        .is_some_and(|name| name.starts_with('$'));
    if !path && !expression {
        let mut error = Error::new(
            40239, "Location40239",
            "The $bucketAuto 'groupBy' field must be defined as a $-prefixed path or an expression object, but found: ",
        );
        crate::bson_diagnostic::value(&mut error.message, value)?;
        return Err(error);
    }
    Expression::parse(value, context)
}

impl BucketAuto {
    pub fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Self> {
        let fields = operand.as_document().ok_or_else(|| {
            Error::new(
                40240,
                "Location40240",
                format!(
                    "The argument to $bucketAuto must be an object, but found type: {}",
                    bson_type_name(operand)
                ),
            )
        })?;
        let (mut key, mut buckets, mut series) = (None, None, None);
        let mut granularity = None;
        let mut specs = Vec::new();
        let mut restore_order = false;
        for (name, value) in fields {
            match name.as_str() {
                Some("groupBy") => key = Some(group_by(value, context)?),
                Some("buckets") => buckets = Some(count(value)?),
                Some("granularity") => {
                    series = Some(Series::parse(value)?);
                    granularity = value.as_str().map(str::to_owned);
                }
                Some("output") => {
                    let output=value.as_document().ok_or_else(||Error::new(
                        40244,"Location40244",
                        format!("The $bucketAuto 'output' field must be an object, but found type: {}",bson_type_name(value)),
                    ))?;
                    for (field, accum) in output {
                        let spec = Spec::parse(field, accum, context)?;
                        let op = accum
                            .as_document()
                            .and_then(|doc| doc.keys().next())
                            .and_then(|name| name.as_str());
                        restore_order |= matches!(
                            op,
                            Some(
                                "$first"
                                    | "$last"
                                    | "$push"
                                    | "$firstN"
                                    | "$lastN"
                                    | "$mergeObjects"
                            )
                        );
                        specs.push(spec);
                    }
                }
                _ => {
                    return Err(Error::new(
                        40245,
                        "Location40245",
                        format!("Unrecognized option to $bucketAuto: {name}"),
                    ))
                }
            }
        }
        let (Some(key), Some(buckets)) = (key, buckets) else {
            return Err(Error::new(
                40246,
                "Location40246",
                "$bucketAuto requires 'groupBy' and 'buckets' to be specified",
            ));
        };
        if specs.is_empty() {
            specs.push(Spec::parse(
                &"count".into(),
                &Bson::Document(doc! {"$sum":1}),
                context,
            )?);
        }
        let sorted = Sorting::parse(&Bson::Document(doc! {"key":1,"position":1}), allow_disk)?;
        Ok(Self {
            key,
            buckets,
            specs,
            series,
            granularity,
            sorted,
            restore_order,
            seen: 0,
            target: 0,
            emitted: 0,
            pending: None,
            lower: None,
        })
    }

    pub fn describe(&self) -> Result<Document> {
        let key = self
            .key
            .serialize_for_plan()?
            .materialize(crate::expression::MAX_RESULT_BYTES)?;
        let mut spec = doc! {"groupBy":key,"buckets":self.buckets as i32};
        if let Some(name) = &self.granularity {
            spec.insert("granularity", name);
        }
        let mut output = Document::new();
        for item in &self.specs {
            output.insert(&item.name, item.explain()?);
        }
        spec.insert("output", output);
        Ok(doc! {"$bucketAuto":spec})
    }

    pub fn optimize(&mut self) -> Result<()> {
        self.key = self.key.clone().optimize()?;
        for spec in &mut self.specs {
            spec.classic = true;
            spec.expression = spec.expression.clone().optimize()?;
            if let Some(init) = &mut spec.initializer {
                *init = init.clone().optimize()?;
            }
            spec.validate_auto_initializer()?;
            if let Some(sort) = &spec.sort {
                sort.validate()?;
            }
        }
        Ok(())
    }

    pub fn dependencies(&mut self, dependencies: &mut Dependencies) {
        self.key.dependencies(dependencies);
        for spec in &mut self.specs {
            spec.expression.dependencies(dependencies);
            if let Some(init) = &mut spec.initializer {
                init.dependencies(dependencies);
            }
            if let Some(sort) = &spec.sort {
                sort.dependencies(dependencies);
            }
        }
    }

    pub fn push(&mut self, row: Value) -> Result<()> {
        let key = self.key.evaluate(&row, None)?.unwrap_or_else(Value::null);
        if self.series.is_some() {
            Series::number(&key)?;
        }
        let position = Value::from_bson(Bson::Int64(self.seen as i64))?;
        self.sorted.push_keyed(row, vec![key, position])?;
        self.seen += 1;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        self.sorted.finish()?;
        self.target = ((self.seen + self.buckets / 2) / self.buckets).max(1);
        self.pending = self.read()?;
        Ok(())
    }

    fn read(&mut self) -> Result<Option<Entry>> {
        Ok(self.sorted.next_keyed()?.map(|(mut keys, row)| {
            let position = keys.pop().expect("source position");
            let key = keys.pop().expect("group key");
            Entry { key, position, row }
        }))
    }
    fn add(&self, states: &mut [State], row: &Value) -> Result<()> {
        for (state, spec) in states.iter_mut().zip(&self.specs) {
            if state.needs_input(spec) {
                state.add_row(row, spec)?;
            }
        }
        Ok(())
    }

    pub fn next(&mut self) -> Result<Option<Value>> {
        let Some(mut current) = self.pending.take() else {
            return Ok(None);
        };
        self.emitted += 1;
        let lower = match (self.lower.take(), self.series) {
            (Some(lower), _) => lower,
            (None, Some(series)) => series.round(&current.key, false)?,
            (None, None) => current.key.clone(),
        };
        let mut states = self
            .specs
            .iter()
            .map(|spec| State::new(spec, &Value::null(), false))
            .collect::<Result<Vec<_>>>()?;
        let mut by_position = if self.restore_order {
            Some(Sorting::parse(
                &Bson::Document(doc! {"position":1}),
                self.sorted.allows_disk(),
            )?)
        } else {
            None
        };
        let mut count = 0;
        let upper = loop {
            if let Some(sort) = &mut by_position {
                sort.push_keyed(current.row, vec![current.position])?;
            } else {
                self.add(&mut states, &current.row)?;
            }
            count += 1;
            let Some(next) = self.read()? else {
                break match self.series {
                    Some(series) => series.round(&current.key, true)?,
                    None => current.key,
                };
            };
            // The final bucket absorbs the remainder. Never split equal
            // keys, even when a single value exceeds the target count.
            if count >= self.target
                && self.emitted < self.buckets
                && compare_values(&current.key, &next.key)? != Ordering::Equal
            {
                let bound = match self.series {
                    None => next.key.clone(),
                    Some(series) if Series::number(&current.key)? == 0.0 => {
                        series.round(&next.key, false)?
                    }
                    Some(series) => series.round(&current.key, true)?,
                };
                if compare_values(&bound, &next.key)? != Ordering::Greater {
                    self.pending = Some(next);
                    self.lower = Some(bound.clone());
                    break bound;
                }
            }
            current = next;
        };
        if let Some(mut sort) = by_position {
            sort.finish()?;
            while let Some(row) = sort.next()? {
                self.add(&mut states, &row)?;
            }
        }
        let bounds = Value::object(vec![("min".into(), lower), ("max".into(), upper)]);
        let mut fields = vec![("_id".into(), bounds)];
        for (spec, state) in self.specs.iter().zip(states) {
            if spec.name == "_id" {
                fields[0].1 = state.value()?;
            } else {
                fields.push((spec.name.clone(), state.value()?));
            }
        }
        Ok(Some(Value::object(fields)))
    }

    pub fn clear(&mut self) {
        self.sorted.clear();
        self.pending = None;
        self.lower = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_bucket_script_init_requires_constants() {
        let _scope = crate::javascript::Scope::enter(true);
        let check = |init: Bson| {
            let mut stage = BucketAuto::parse(
                &Bson::Document(doc! {
                    "groupBy": "$g", "buckets": 2,
                    "output": {"total": {"$accumulator": {
                        "init": "function(k){return k;}", "initArgs": [init],
                        "accumulate": "function(s,x){return s+x;}", "accumulateArgs": ["$v"],
                        "merge": "function(a,b){return a+b;}", "lang": "js"
                    }}}
                }),
                &Context::default(),
                false,
            )?;
            stage.optimize()
        };
        for expr in [Bson::from("$g"), Bson::Document(doc! {"$add": ["$g", 1]})] {
            assert_eq!(check(expr).unwrap_err().code, 2);
        }
        check(Bson::Int32(1)).unwrap();
        check(Bson::Document(doc! {"$literal": "$g"})).unwrap();
        check(Bson::Document(doc! {"$add": [1,2]})).unwrap();
    }

    #[test]
    fn sorted_runs_keep_input_order_for_automatic_buckets() {
        let mut stage = BucketAuto::parse(
            &Bson::Document(doc! {
                "groupBy":"$k","buckets":2,
                "output":{"ids":{"$push":"$_id"}}
            }),
            &Context::default(),
            true,
        )
        .unwrap();
        stage.optimize().unwrap();
        stage.sorted.use_shared_spill(256);
        for id in 0..64 {
            stage
                .push(Value::from_document(doc! {"_id":id,"k":(63-id)%8}).unwrap())
                .unwrap();
        }
        stage.finish().unwrap();
        for (lo, hi) in [(0, 4), (4, 7)] {
            let ids = (0..64)
                .filter(|id| ((63 - id) % 8) / 4 == lo / 4)
                .collect::<Vec<_>>();
            let row = stage.next().unwrap().unwrap().materialize(4096).unwrap();
            assert_eq!(
                row,
                Bson::Document(doc! {"_id":{"min":lo,"max":hi},"ids":ids})
            );
        }
        assert!(stage.next().unwrap().is_none());
    }
}
