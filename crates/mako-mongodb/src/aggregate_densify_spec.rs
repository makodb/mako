//! Parse $densify in two passes. IDL field checks precede range semantics
//! even when an earlier option has an invalid value.
use super::{Bounds, Densify, Step};
use crate::{
    aggregate::{sorting::Sorting, Stage},
    command::bson_type_name,
    compare::{compare, rank},
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    expression::{field_path, time_unit, Expression},
    key::numeric_integer,
};
use bson::{doc, Bson, Document, FieldName};
use std::cmp::Ordering;

struct Range<'a> {
    step: &'a Bson,
    bounds: &'a Bson,
    unit: Option<&'a [u8]>,
}

impl<'a> Range<'a> {
    fn parse(value: &'a Bson) -> Result<Self> {
        let object = value
            .as_document()
            .ok_or_else(|| wrong_type("$densify.range", value, "object"))?;
        let (mut bounds, mut step, mut unit) = (None, None, None);
        for (key, value) in object {
            match key.as_str() {
                Some("bounds") => bounds = Some(value),
                Some("step" | "unit") if matches!(value, Bson::Null | Bson::Undefined) => (),
                Some("step") if rank(value) == 10 => step = Some(value),
                Some("step") => {
                    return Err(wrong_types(
                        "$densify.range.step",
                        value,
                        "long, int, decimal, double",
                    ))
                }
                Some("unit") => {
                    unit = Some(
                        value
                            .as_string_bytes()
                            .ok_or_else(|| wrong_type("$densify.range.unit", value, "string"))?,
                    )
                }
                _ => return Err(unknown("$densify.range", key)),
            }
        }
        Ok(Self {
            bounds: bounds.ok_or_else(|| missing("$densify.range.bounds"))?,
            step: step.ok_or_else(|| missing("$densify.range.step"))?,
            unit,
        })
    }

    fn validate(&self) -> Result<(Bounds, Step)> {
        if compare(self.step, &Bson::Int32(0))? != Ordering::Greater {
            return Err(Error::new(
                5733401,
                "Location5733401",
                "The step parameter in a range statement must be a strictly positive numeric value",
            ));
        }
        let step = if let Some(name) = self.unit {
            let amount = numeric_integer(self.step)?.ok_or_else(|| Error::new(6586400,"Location6586400","The step parameter in a range statement must be a whole number when densifying a date range"))?;
            let unit = time_unit(name).ok_or_else(|| {
                Error::from_bytes(
                    9,
                    "FailedToParse",
                    [b"unknown time unit value: ".as_slice(), name].concat(),
                )
            })?;
            Step::Date(unit, amount)
        } else {
            Step::Number(self.step.clone())
        };
        let bounds = if let Some(mode) = self.bounds.as_string_bytes() {
            match mode {
                b"full" => Bounds::Full,
                b"partition" => Bounds::Partition,
                _ => {
                    return Err(Error::new(
                        5946802,
                        "Location5946802",
                        "Bounds string must either be 'full' or 'partition'",
                    ))
                }
            }
        } else if let Some(pair) = self.bounds.as_array() {
            let [lo, hi] = pair.as_slice() else {
                return Err(Error::new(
                    5733403,
                    "Location5733403",
                    "A bounding array in a range statement must have exactly two elements",
                ));
            };
            if compare(lo, hi)? == Ordering::Greater {
                return Err(Error::new(
                    5733402,
                    "Location5733402",
                    "A bounding array must be an ascending array of either two dates or two numbers",
                ));
            }
            let numeric = rank(lo) == 10;
            if !numeric && !matches!(lo, Bson::DateTime(_)) {
                return Err(Error::new(
                    5946800,
                    "Location5946800",
                    "Explicit bounds must be numeric or dates",
                ));
            }
            if rank(lo) != rank(hi) {
                return Err(Error::new(
                    5733406,
                    "Location5733406",
                    "A bounding array must contain either both dates or both numeric types",
                ));
            }
            if numeric && self.unit.is_some() {
                return Err(Error::new(
                    5733409,
                    "Location5733409",
                    "Numeric bounds may not have unit parameter",
                ));
            }
            if !numeric && self.unit.is_none() {
                return Err(Error::new(
                    5733410,
                    "Location5733410",
                    "A bounding array of dates must specify a unit",
                ));
            }
            if numeric
                && (lo.element_type() != hi.element_type()
                    || lo.element_type() != self.step.element_type())
            {
                return Err(Error::new(
                    5876900,
                    "Location5876900",
                    "Upper bound, lower bound, and step must all have the same type",
                ));
            }
            Bounds::Explicit(Box::new([lo.clone(), hi.clone()]))
        } else {
            return Err(Error::new(
                5733404,
                "Location5733404",
                "The bounds in a range statement must be the string 'full', 'partition', or an ascending array of two numbers or two dates",
            ));
        };
        Ok((bounds, step))
    }
}

// Build the nested partition projection in declaration order. Assigning a
// subpath replaces any earlier scalar assignment at its parent, and vice versa.
fn insert(root: &mut Expression, path: &[FieldName]) {
    let mut current = root;
    for part in path {
        if !matches!(current, Expression::Object { .. }) {
            *current = Expression::Object {
                fields: Vec::new(),
                classic: true,
            };
        }
        let Expression::Object { fields, .. } = current else {
            unreachable!()
        };
        let slot = fields
            .iter()
            .position(|(key, _)| key == part)
            .unwrap_or_else(|| {
                fields.push((part.clone(), Expression::Remove));
                fields.len() - 1
            });
        current = &mut fields[slot].1;
    }
    *current = Expression::field(path.to_vec());
}

pub(super) fn parse(operand: &Bson, allow_disk: bool) -> Result<[Stage; 2]> {
    let spec = operand.as_document().ok_or_else(|| {
        Error::new(
            9,
            "FailedToParse",
            format!(
                "The $densify stage specification must be an object, found {}",
                bson_type_name(operand)
            ),
        )
    })?;
    let (mut field, mut range) = (None, None);
    let mut fields = Vec::new();
    for (key, value) in spec {
        match key.as_str() {
            Some("field" | "partitionByFields" | "range")
                if matches!(value, Bson::Null | Bson::Undefined) => {}
            Some("field") => {
                field = Some(
                    value
                        .as_string_bytes()
                        .ok_or_else(|| wrong_type("$densify.field", value, "string"))?,
                )
            }
            Some("range") => range = Some(Range::parse(value)?),
            Some("partitionByFields") => {
                let values = value
                    .as_array()
                    .ok_or_else(|| wrong_type("$densify.partitionByFields", value, "array"))?;
                for (i, item) in values.iter().enumerate() {
                    if !matches!(item, Bson::Null | Bson::Undefined) {
                        fields.push(item.as_string_bytes().ok_or_else(|| {
                            wrong_type(&format!("$densify.partitionByFields.{i}"), item, "string")
                        })?);
                    }
                }
            }
            _ => return Err(unknown("$densify", key)),
        }
    }
    let field = field.ok_or_else(|| missing("$densify.field"))?;
    let range = range.ok_or_else(|| missing("$densify.range"))?;
    let (bounds, step) = range.validate()?;
    let mut partition = Expression::Remove;
    let mut sort = Document::new();
    for name in &fields {
        let key = field_path(name)?;
        if *name == field {
            return Err(Error::new(
                8993000,
                "Location8993000",
                "partitionByFields cannot include field that is being densified",
            ));
        }
        insert(&mut partition, &key);
        if !matches!(bounds, Bounds::Full) && sort.insert(FieldName::from(*name), 1).is_some() {
            return Err(Error::from_bytes(
                7472501,
                "Location7472501",
                [
                    b"$sort key must not contain duplicate keys (field: '".as_slice(),
                    *name,
                    b"')",
                ]
                .concat(),
            ));
        }
    }
    let path = field_path(field)?;
    if matches!(bounds, Bounds::Partition) && fields.is_empty() {
        return Err(Error::new(
            5733408,
            "Location5733408",
            "One cannot specify the bounds as 'partition' without specifying a non-empty array of partitionByFields. You may have meant to specify 'full' bounds.",
        ));
    }
    sort.insert(FieldName::from(field), 1);
    let sort = Sorting::parse(&Bson::Document(sort), allow_disk)?;
    // Date arithmetic uses an integer amount while explain preserves
    // the BSON type of the requested step and the partition path order.
    let mut description = doc! {"step":range.step.clone(),"bounds":range.bounds.clone()};
    if let Some(unit) = range.unit {
        description.insert("unit", Bson::from_string_bytes(unit.to_vec()));
    }
    let names = fields
        .iter()
        .map(|name| Bson::from_string_bytes(name.to_vec()))
        .collect::<Vec<_>>();
    let spec = doc! {"field":Bson::from_string_bytes(field.to_vec()),"partitionByFields":names,"range":description};
    let stage = Densify::new(
        spec,
        path,
        (!fields.is_empty()).then_some(partition),
        bounds,
        step,
    );
    Ok([Stage::Sort(Box::new(sort)), Stage::Densify(Box::new(stage))])
}
