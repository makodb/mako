//! Date construction preserves classic and native validation order.
use super::{Context, Expression, Scope};
use crate::{
    bson_diagnostic,
    error::{Error, Result},
    expression_value::Value,
};
use bson::{Bson, DateTime};
use mako_mongodb_calendar::{ConstructionError, TimeZone};

pub(super) const NAMES: [&str; 11] = [
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "millisecond",
    "isoWeekYear",
    "isoWeek",
    "isoDayOfWeek",
    "timezone",
];

#[derive(Clone)]
pub(crate) struct Function {
    pub children: [Option<Expression>; 11],
    pub classic: bool,
    zone: Option<TimeZone>,
}

impl Function {
    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        let fields = value.as_document().ok_or_else(|| {
            error(
                40519,
                "$dateFromParts only supports an object as its argument",
            )
        })?;
        for (key, _) in fields {
            if !key.as_str().is_some_and(|name| NAMES.contains(&name)) {
                let mut message = b"Unrecognized argument to $dateFromParts: ".to_vec();
                message.extend_from_slice(key.as_bytes());
                return Err(bytes_error(40518, message));
            }
        }
        let calendar = fields.contains_key("year");
        let iso = fields.contains_key("isoWeekYear");
        if !calendar && !iso {
            return Err(error(
                40516,
                "$dateFromParts requires either 'year' or 'isoWeekYear' to be present",
            ));
        }
        if calendar && NAMES[7..10].iter().any(|name| fields.contains_key(*name)) {
            return Err(error(
                40489,
                "$dateFromParts does not allow mixing natural dates with ISO dates",
            ));
        }
        if iso
            && ["month", "day"]
                .iter()
                .any(|name| fields.contains_key(*name))
        {
            return Err(error(
                40525,
                "$dateFromParts does not allow mixing ISO dates with natural dates",
            ));
        }
        let mut children = std::array::from_fn(|_| None);
        for (index, name) in NAMES.iter().enumerate() {
            children[index] = fields
                .get(*name)
                .map(|value| Expression::parse(value, context))
                .transpose()?;
        }
        Ok(Self {
            children,
            classic: true,
            zone: None,
        })
    }

    pub fn is_constant(&self) -> bool {
        self.children.iter().flatten().all(Expression::is_constant)
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Expression> {
        for child in &mut self.children {
            *child = child
                .take()
                .map(|child| child.optimize_tracking(classic))
                .transpose()?;
        }
        if self.is_constant() {
            let expression = Expression::DateFromParts(Box::new(self));
            return Ok(Expression::Constant(
                expression
                    .evaluate(&Value::object(Vec::new()), None)?
                    .unwrap_or_else(Value::null),
            ));
        }
        if self.children[10]
            .as_ref()
            .is_none_or(Expression::is_constant)
        {
            let value = self.children[10]
                .as_ref()
                .map(|child| child.evaluate(&Value::object(Vec::new()), None))
                .transpose()?
                .flatten();
            self.zone = self.parse_zone(value.as_ref(), true)?;
            if self.zone.is_none() {
                return Ok(Expression::Constant(Value::null()));
            }
        }
        Ok(Expression::DateFromParts(Box::new(self)))
    }

    fn numeric(&self, index: usize, root: &Scope<'_>) -> Result<Option<i64>> {
        let Some(child) = &self.children[index] else {
            return Ok(Some(if matches!(index, 1 | 2 | 8 | 9) { 1 } else { 0 }));
        };
        let value = child.eval(root, None)?.unwrap_or_else(Value::missing);
        if value.is_nullish() {
            return Ok(None);
        }
        if let Some(value) = value
            .scalar()
            .map(crate::key::numeric_integer)
            .transpose()?
            .flatten()
        {
            if self.classic {
                self.bound(index, value)?;
            }
            return Ok(Some(value));
        }
        let name = NAMES[index];
        if !self.classic {
            return Err(error(
                7157917,
                format!("'{name}' must evaluate to an integer"),
            ));
        }
        let kind = super::inspection::type_name(Some(&value));
        let mut message =
            format!("'{name}' must evaluate to an integer, found {kind} with value ").into_bytes();
        bson_diagnostic::shared(&mut message, &value, true)?;
        Err(bytes_error(40515, message))
    }

    fn bound(&self, index: usize, value: i64) -> Result<()> {
        if !matches!(index, 1 | 2 | 3 | 4 | 8 | 9) || i16::try_from(value).is_ok() {
            return Ok(());
        }
        let name = NAMES[index];
        if self.classic {
            Err(error(
                31034,
                format!(
                    "'{name}' must evaluate to a value in the range [-32768, 32767]; value {value} is not in range"
                ),
            ))
        } else {
            Err(error(
                7157916,
                format!("'{name}' must evaluate to a value in the range [-32768, 32767]"),
            ))
        }
    }

    fn year_bound(&self, index: usize, value: i64) -> Result<()> {
        if (1..=9999).contains(&value) {
            return Ok(());
        }
        let name = NAMES[index];
        let message = format!("'{name}' must evaluate to an integer in the range 1 to 9999");
        if self.classic {
            Err(error(
                if index == 0 { 40523 } else { 31095 },
                format!("{message}, found {value}"),
            ))
        } else {
            Err(error(7157916, message))
        }
    }

    fn parse_zone(&self, value: Option<&Value>, classic: bool) -> Result<Option<TimeZone>> {
        if self.children[10].is_none() {
            return Ok(Some(TimeZone::utc()));
        }
        let Some(value) = value.filter(|value| !value.is_nullish()) else {
            return Ok(None);
        };
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            return Err(error(
                40517,
                format!(
                    "timezone must evaluate to a string, found {}",
                    super::inspection::type_name(Some(value))
                ),
            ));
        };
        if !classic && bytes.is_empty() {
            return Ok(Some(TimeZone::utc()));
        }
        if let Some(zone) = super::date_parts::zone(bytes) {
            return Ok(Some(zone));
        }
        let mut message = b"unrecognized time zone identifier: \"".to_vec();
        message.extend_from_slice(bytes);
        message.push(b'"');
        Err(bytes_error(40485, message))
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let iso = self.children[7].is_some();
        let indices = if iso {
            [7, 8, 9, 3, 4, 5, 6]
        } else {
            [0, 1, 2, 3, 4, 5, 6]
        };
        let mut parts = [0; 7];
        let timezone = || {
            self.children[10]
                .as_ref()
                .map(|child| child.eval(root, None))
                .transpose()
                .map(Option::flatten)
        };
        let zone = if self.classic {
            for (slot, index) in parts[3..].iter_mut().zip(&indices[3..]) {
                let Some(value) = self.numeric(*index, root)? else {
                    return Ok(Value::null());
                };
                *slot = value;
            }
            let zone = match &self.zone {
                Some(zone) => Some(zone.clone()),
                None => self.parse_zone(timezone()?.as_ref(), true)?,
            };
            let Some(zone) = zone else {
                return Ok(Value::null());
            };
            for (slot, index) in parts[..3].iter_mut().zip(&indices[..3]) {
                let Some(value) = self.numeric(*index, root)? else {
                    return Ok(Value::null());
                };
                *slot = value;
            }
            self.year_bound(indices[0], parts[0])?;
            zone
        } else {
            // A later known-null binding can eliminate earlier unused numeric
            // bindings. Bindings after that point still evaluate and convert.
            let last_null = indices.iter().rposition(|index| {
                self.children[*index].as_ref().is_some_and(|child| {
                    matches!(child, Expression::Remove) || super::strings::known_null(child)
                })
            });
            let mut null = last_null.is_some();
            for (position, (slot, index)) in parts.iter_mut().zip(&indices).enumerate() {
                if last_null.is_some_and(|last| position <= last) {
                    continue;
                }
                match self.numeric(*index, root)? {
                    Some(value) => *slot = value,
                    None => null = true,
                }
            }
            let timezone = timezone()?;
            if self.children[10].is_some()
                && timezone
                    .as_ref()
                    .and_then(Value::scalar)
                    .and_then(Bson::as_string_bytes)
                    .is_none()
            {
                return Err(error(7157918, "'timezone' must evaluate to a string"));
            }
            if null {
                return Ok(Value::null());
            }
            for (index, value) in indices[1..5].iter().zip(&parts[1..5]).rev() {
                self.bound(*index, *value)?;
            }
            self.year_bound(indices[0], parts[0])?;
            self.parse_zone(timezone.as_ref(), false)?
                .expect("validated native timezone")
        };
        let milliseconds = mako_mongodb_calendar::from_parts(parts, iso, &zone).map_err(|failure| {
            if failure == ConstructionError::Overflow {
                error(159, "Overflow casting from a lower-precision duration to a higher-precision duration")
            } else {
                Error::new(1, "InternalError", "calendar construction failed")
            }
        })?;
        Value::from_bson(Bson::DateTime(DateTime::from_millis(milliseconds)))
    }
}

fn error(code: i32, message: impl Into<String>) -> Error {
    bytes_error(code, message.into().into_bytes())
}

fn bytes_error(code: i32, message: Vec<u8>) -> Error {
    let name = match code {
        159 => "DurationOverflow",
        31034 => "Location31034",
        31095 => "Location31095",
        40485 => "Location40485",
        40489 => "Location40489",
        40515 => "Location40515",
        40516 => "Location40516",
        40517 => "Location40517",
        40518 => "Location40518",
        40519 => "Location40519",
        40523 => "Location40523",
        40525 => "Location40525",
        7157916 => "Location7157916",
        7157917 => "Location7157917",
        7157918 => "Location7157918",
        _ => unreachable!("registered date construction error"),
    };
    Error::from_bytes(code, name, message)
}
