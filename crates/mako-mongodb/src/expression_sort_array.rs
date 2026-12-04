//! Array ordering preserves expression values and uses BSON views for field keys.
use super::{Context, Expression, Scope, MAX_RESULT_BYTES};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
    selection_order::compatibility_sort,
};
use bson::Bson;
use std::cmp::Ordering;

#[derive(Clone)]
enum Pattern {
    Value(bool),
    Fields(Vec<(bson::FieldName, bool)>),
}

#[derive(Clone)]
pub(crate) struct Function {
    pub input: Expression,
    pub sort_by: Value,
    pattern: Pattern,
    pub classic: bool,
}

impl Function {
    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        let fields = value
            .as_document()
            .ok_or_else(|| error(2942500, "$sortArray requires an object"))?;
        let mut input = None;
        let mut pattern = None;
        for (name, value) in fields {
            match name.as_str() {
                Some("input") => input = Some(Expression::parse(value, context)?),
                Some("sortBy") => pattern = Some(Pattern::parse(value)?),
                _ => return Err(error(2942501, "unknown $sortArray argument")),
            }
        }
        Ok(Self {
            input: input.ok_or_else(|| error(2942502, "$sortArray requires input"))?,
            pattern: pattern.ok_or_else(|| error(2942503, "$sortArray requires sortBy"))?,
            sort_by: Value::from_bson(fields.get("sortBy").unwrap().clone())?,
            classic: true,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.input = self.input.optimize_tracking(classic)?;
        Ok(self)
    }

    pub fn evaluate(&self, scope: &Scope<'_>) -> Result<Option<Value>> {
        let Some(value) = self.input.eval(scope, None)?.filter(|v| !v.is_nullish()) else {
            return Ok(Some(Value::null()));
        };
        let Data::Array(values) = value.data() else {
            return Err(error(
                if self.classic { 2942504 } else { 7158001 },
                "$sortArray input must be an array",
            ));
        };
        if self.classic && values.len() < 2 {
            return Ok(Some(value));
        }
        let mut output = values.clone();
        compatibility_sort(&mut output, &|left, right| self.compare(left, right))?;
        Ok(Some(Value::array(output)))
    }

    fn compare(&self, left: &Value, right: &Value) -> Result<Ordering> {
        crate::session_cache::check_interrupt()?;
        match &self.pattern {
            Pattern::Value(ascending) => {
                let order = if self.classic {
                    super::compare_values(left, right)?
                } else {
                    super::comparison::compare_native_values(left, right)?
                        .unwrap_or(Ordering::Equal)
                };
                Ok(directed(order, *ascending))
            }
            Pattern::Fields(fields) => {
                let left = self.bson_view(left)?;
                let right = self.bson_view(right)?;
                let null = Value::null();
                for (path, ascending) in fields {
                    let order = super::compare_values(
                        field(&left, path).unwrap_or(&null),
                        field(&right, path).unwrap_or(&null),
                    )?;
                    if order != Ordering::Equal {
                        return Ok(directed(order, *ascending));
                    }
                }
                Ok(Ordering::Equal)
            }
        }
    }

    fn bson_view(&self, value: &Value) -> Result<Value> {
        let object = matches!(value.data(), Data::Object { .. });
        if object || !self.classic {
            if self.classic && value.serialization_depth() > 200 {
                return Err(Error::new(
                    15,
                    "Overflow",
                    "sort key exceeds BSON nesting limit",
                ));
            }
            let bytes = value.bytes().saturating_add(if object { 0 } else { 7 });
            if bytes > 125 * 1024 * 1024 {
                return Err(error(13548, "sort key exceeds BSON buffer limit"));
            }
            if bytes > MAX_RESULT_BYTES {
                return Err(Error::new(
                    10334,
                    "BSONObjectTooLarge",
                    "sort key exceeds BSON size limit",
                ));
            }
        }
        Ok(if object {
            value.without_missing_slots()
        } else {
            Value::null()
        })
    }
}

impl Pattern {
    fn parse(value: &Bson) -> Result<Self> {
        if let Bson::Document(fields) = value {
            if fields.is_empty() {
                return Err(error(2942505, "sort pattern must not be empty"));
            }
            let mut pattern = Vec::new();
            for (name, value) in fields {
                let ascending = direction(value)
                    .ok_or_else(|| error(2942505, "sort direction must be 1 or -1"))?;
                if name.split('.').any(|part| part.is_empty()) {
                    return Err(error(2942505, "sort field must not have empty components"));
                }
                pattern.push((name.clone(), ascending));
            }
            return Ok(Self::Fields(pattern));
        }
        if crate::compare::rank(value) != 10 {
            return Err(error(2942507, "sortBy must be 1, -1 or an object"));
        }
        direction(value)
            .map(Self::Value)
            .ok_or_else(|| error(2942506, "sort direction must be 1 or -1"))
    }
}

fn direction(value: &Bson) -> Option<bool> {
    let value = match value {
        Bson::Int32(value) => f64::from(*value),
        Bson::Int64(value) => *value as f64,
        Bson::Double(value) => *value,
        Bson::Decimal128(value) => value.to_string().parse::<f64>().ok()?,
        _ => return None,
    };
    if value == 1.0 {
        Some(true)
    } else if value == -1.0 {
        Some(false)
    } else {
        None
    }
}

fn directed(order: Ordering, ascending: bool) -> Ordering {
    if ascending {
        order
    } else {
        order.reverse()
    }
}

fn field(value: &Value, path: impl AsRef<[u8]>) -> Option<&Value> {
    let path = path.as_ref();
    if let Some(value) = value.get(path) {
        return Some(value);
    }
    let (part, rest) = split_path(path).map_or((path, None), |(a, b)| (a, Some(b)));
    let child = match value.data() {
        Data::Object { .. } => value.get(part)?,
        Data::Array(values) => {
            let index = std::str::from_utf8(part).ok()?.parse::<usize>().ok()?;
            if part != index.to_string().as_bytes() {
                return None;
            }
            values.get(index)?
        }
        _ => return None,
    };
    rest.map_or(Some(child), |rest| field(child, rest))
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        2942500 => "Location2942500",
        2942501 => "Location2942501",
        2942502 => "Location2942502",
        2942503 => "Location2942503",
        2942504 => "Location2942504",
        2942505 => "Location2942505",
        2942506 => "Location2942506",
        2942507 => "Location2942507",
        7158001 => "Location7158001",
        13548 => "Location13548",
        _ => unreachable!(),
    };
    Error::new(code, name, message)
}

fn split_path(path: &[u8]) -> Option<(&[u8], &[u8])> {
    let index = path.iter().position(|byte| *byte == b'.')?;
    Some((&path[..index], &path[index + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_value_sorting_keeps_shared_intermediates_unmaterialized() {
        let mut shared = Value::from_bson(Bson::Int32(1)).unwrap();
        for _ in 0..80 {
            shared = Value::object(vec![("a".into(), shared.clone()), ("b".into(), shared)]);
        }
        assert_eq!(shared.bytes(), usize::MAX);
        let values = (0..33)
            .rev()
            .map(|index| {
                Value::object(vec![
                    ("key".into(), Value::from_bson(Bson::Int32(index)).unwrap()),
                    ("payload".into(), shared.clone()),
                ])
            })
            .collect();
        let input = Value::array(values);
        for classic in [true, false] {
            let expression = Expression::SortArray(Box::new(Function {
                input: Expression::Constant(input.clone()),
                sort_by: Value::int32(1),
                pattern: Pattern::Value(true),
                classic,
            }));
            let output = expression
                .evaluate(&Value::object(Vec::new()), None)
                .unwrap()
                .unwrap();
            let Data::Array(values) = output.data() else {
                panic!("sorted output must be an array")
            };
            for (index, value) in values.iter().enumerate() {
                assert_eq!(
                    value.get("key").unwrap().scalar(),
                    Some(&Bson::Int32(index as i32))
                );
                assert_eq!(value.get("payload").unwrap().identity(), shared.identity());
            }
        }
    }

    #[test]
    fn sorted_arrays_preserve_executor_allocation_through_copies_and_spills() {
        let mut differences = Vec::new();
        for (index, line) in include_str!("../tests/fixtures/sort_array_expression_memory.tsv")
            .lines()
            .chain(include_str!("../tests/fixtures/sort_array_field_memory.tsv").lines())
            .chain(include_str!("../tests/fixtures/sort_array_wrapped_memory.tsv").lines())
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let mode = parts[0];
            let root = Value::from_document(decode(parts[1])).unwrap();
            root.enable_cursor_cache();
            let expression =
                Expression::parse(decode(parts[2]).get("v").unwrap(), &Context::default()).unwrap();
            let mut classic = mode != "group";
            let mut expression = if matches!(mode, "group" | "classic") {
                expression.optimize_for_group(&mut classic).unwrap()
            } else {
                expression.optimize().unwrap()
            };
            let mut dependencies = super::super::Dependencies::default();
            expression.dependencies(&mut dependencies);
            if mode == "aggregate" && (dependencies.whole || !dependencies.paths.is_empty()) {
                expression.reparse_constants();
            }
            if matches!(mode, "group" | "classic") {
                expression.configure_group_execution(classic);
            }
            let value = expression.evaluate(&root, None).unwrap().unwrap();
            assert_eq!(
                crate::codec::encode(
                    &bson::doc! {"r": value.materialize(crate::MAX_BSON_BYTES).unwrap()}
                )
                .unwrap(),
                crate::codec::encode(&decode(parts[3])).unwrap(),
                "row {index}, {mode}"
            );
            let expected = parts[4].parse::<usize>().unwrap();
            for copy in [
                value.clone(),
                value.owned(),
                crate::expression_value::storage::decode(
                    &crate::expression_value::storage::serialize(&value).unwrap(),
                )
                .unwrap(),
            ] {
                let actual = copy.expression_memory(classic);
                if actual != expected {
                    differences.push((index, mode, actual, expected));
                }
            }
        }
        assert!(
            differences.is_empty(),
            "{} allocation differences; first {:?}",
            differences.len(),
            &differences[..differences.len().min(12)]
        );
    }

    fn decode(text: &str) -> bson::Document {
        let bytes = text
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        crate::codec::decode(&bytes).unwrap()
    }
}
