//! Date differences with calendar boundaries and executor-specific validation.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;
use mako_mongodb_calendar::{DiffError, TimeZone, Unit};

pub(super) const NAMES: [&str; 5] = ["startDate", "endDate", "unit", "timezone", "startOfWeek"];

#[derive(Clone)]
pub(crate) struct Function {
    pub children: [Option<Expression>; 5],
    pub classic: bool,
    unit: Option<Unit>,
    zone: Option<TimeZone>,
    weekday: Option<u8>,
}

impl Function {
    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        let fields = value
            .as_document()
            .ok_or_else(|| error(5166301, "$dateDiff only supports an object as its argument"))?;
        for (key, _) in fields {
            if !key.as_str().is_some_and(|name| NAMES.contains(&name)) {
                let mut message = b"Unrecognized argument to $dateDiff: ".to_vec();
                message.extend_from_slice(key.as_bytes());
                return Err(bytes_error(5166302, message));
            }
        }
        for (index, name) in NAMES[..3].iter().enumerate() {
            if !fields.contains_key(*name) {
                return Err(error(
                    5166303 + index as i32,
                    format!("Missing '{name}' parameter to $dateDiff"),
                ));
            }
        }
        let mut children = std::array::from_fn(|_| None);
        // The pinned reference parses constructor operands from right to left,
        // independently of BSON field order. All 120 permutations agree.
        for index in (0..5).rev() {
            children[index] = fields
                .get(NAMES[index])
                .map(|value| Expression::parse(value, context))
                .transpose()?;
        }
        Ok(Self {
            children,
            classic: true,
            unit: None,
            zone: None,
            weekday: None,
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
            let expression = Expression::DateDiff(Box::new(self));
            return Ok(Expression::Constant(
                expression
                    .evaluate(&Value::object(Vec::new()), None)?
                    .unwrap_or_else(Value::null),
            ));
        }
        if let Some(Expression::Constant(value)) = &self.children[2] {
            if value.is_nullish() {
                return Ok(Expression::Constant(Value::null()));
            }
            self.unit = Some(self.parse_unit(value, true)?);
        }
        if let Some(Expression::Constant(value)) = &self.children[4] {
            if value.is_nullish() {
                return Ok(Expression::Constant(Value::null()));
            }
            self.weekday = Some(self.parse_weekday(value, true)?);
        }
        if self.children[3]
            .as_ref()
            .is_none_or(Expression::is_constant)
        {
            let value = self.children[3]
                .as_ref()
                .map(|child| child.evaluate(&Value::object(Vec::new()), None))
                .transpose()?
                .flatten();
            self.zone = self.parse_zone(value.as_ref(), true)?;
            if self.zone.is_none() {
                return Ok(Expression::Constant(Value::null()));
            }
        }
        Ok(Expression::DateDiff(Box::new(self)))
    }

    fn parse_unit(&self, value: &Value, classic: bool) -> Result<Unit> {
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            return Err(if classic {
                error(
                    5439013,
                    format!(
                        "$dateDiff requires 'unit' to be a string, but got {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(7157923, "$dateDiff parameter 'unit' must be a string")
            });
        };
        match bytes {
            b"year" => Ok(Unit::Year),
            b"quarter" => Ok(Unit::Quarter),
            b"month" => Ok(Unit::Month),
            b"week" => Ok(Unit::Week),
            b"day" => Ok(Unit::Day),
            b"hour" => Ok(Unit::Hour),
            b"minute" => Ok(Unit::Minute),
            b"second" => Ok(Unit::Second),
            b"millisecond" => Ok(Unit::Millisecond),
            _ if classic => {
                let mut message = b"$dateDiff parameter 'unit' value parsing failed :: caused by :: unknown time unit value: ".to_vec();
                message.extend_from_slice(bytes);
                Err(bytes_error(9, message))
            }
            _ => Err(error(
                7157924,
                "$dateDiff parameter 'unit' must be a valid time unit",
            )),
        }
    }

    fn parse_weekday(&self, value: &Value, classic: bool) -> Result<u8> {
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            return Err(if classic {
                error(
                    5439015,
                    format!(
                        "$dateDiff requires 'startOfWeek' to be a string, but got {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(
                    7157925,
                    "$dateDiff parameter 'startOfWeek' must be a string",
                )
            });
        };
        for (index, (short, full)) in [
            (b"mon".as_slice(), b"monday".as_slice()),
            (b"tue", b"tuesday"),
            (b"wed", b"wednesday"),
            (b"thu", b"thursday"),
            (b"fri", b"friday"),
            (b"sat", b"saturday"),
            (b"sun", b"sunday"),
        ]
        .iter()
        .enumerate()
        {
            if bytes.eq_ignore_ascii_case(short) || bytes.eq_ignore_ascii_case(full) {
                return Ok(index as u8 + 1);
            }
        }
        if !classic {
            return Err(error(
                7157926,
                "$dateDiff parameter 'startOfWeek' must be a valid day of the week",
            ));
        }
        let mut message =
            b"$dateDiff parameter 'startOfWeek' value cannot be recognized as a day of a week: "
                .to_vec();
        message.extend_from_slice(bytes);
        Err(bytes_error(5439016, message))
    }

    fn parse_zone(&self, value: Option<&Value>, classic: bool) -> Result<Option<TimeZone>> {
        if self.children[3].is_none() {
            return Ok(Some(TimeZone::utc()));
        }
        let Some(value) = value.filter(|value| !value.is_nullish()) else {
            return Ok(None);
        };
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            return Err(if classic {
                error(40517, format!("$dateDiff parameter 'timezone' value parsing failed :: caused by :: timezone must evaluate to a string, found {}", super::inspection::type_name(Some(value))))
            } else {
                error(7157919, "$dateDiff parameter 'timezone' must be a string")
            });
        };
        if bytes == b"UTC" {
            return Ok(Some(TimeZone::utc()));
        }
        if let Some(zone) = super::date_parts::zone(bytes) {
            return Ok(Some(zone));
        }
        if !classic {
            return Err(error(
                7157920,
                "$dateDiff parameter 'timezone' must be a valid timezone",
            ));
        }
        let mut message = b"$dateDiff parameter 'timezone' value parsing failed :: caused by :: unrecognized time zone identifier: \"".to_vec();
        message.extend_from_slice(bytes);
        message.push(b'"');
        Err(bytes_error(40485, message))
    }

    fn date(&self, value: &Value, index: usize) -> Result<i64> {
        match value.scalar() {
            Some(Bson::DateTime(value)) => Ok(value.timestamp_millis()),
            Some(Bson::Timestamp(value)) => Ok(i64::from(value.time) * 1000),
            Some(Bson::ObjectId(value)) => {
                Ok(i64::from(i32::from_be_bytes(value.bytes()[..4].try_into().unwrap())) * 1000)
            }
            _ if self.classic => Err(error(
                5166307,
                format!(
                    "$dateDiff requires '{}' to be a date, but got {}",
                    NAMES[index],
                    super::inspection::type_name(Some(value))
                ),
            )),
            _ => Err(error(
                7157921 + index as i32,
                format!(
                    "$dateDiff parameter '{}' must be coercible to date",
                    NAMES[index]
                ),
            )),
        }
    }

    fn child(&self, index: usize, root: &Scope<'_>) -> Result<Value> {
        self.children[index].as_ref().map_or_else(
            || Ok(Value::missing()),
            |child| Ok(child.eval(root, None)?.unwrap_or_else(Value::missing)),
        )
    }

    fn known_null(&self, index: usize) -> bool {
        self.children[index].as_ref().is_some_and(|child| {
            matches!(child, Expression::Remove) || super::strings::known_null(child)
        })
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let (start, end, unit, weekday, zone);
        if self.classic {
            let a = self.child(0, root)?;
            if a.is_nullish() {
                return Ok(Value::null());
            }
            let b = self.child(1, root)?;
            if b.is_nullish() {
                return Ok(Value::null());
            }
            unit = if let Some(unit) = self.unit {
                unit
            } else {
                let value = self.child(2, root)?;
                if value.is_nullish() {
                    return Ok(Value::null());
                }
                self.parse_unit(&value, true)?
            };
            weekday = if unit == Unit::Week && self.children[4].is_some() {
                if let Some(day) = self.weekday {
                    day
                } else {
                    let value = self.child(4, root)?;
                    if value.is_nullish() {
                        return Ok(Value::null());
                    }
                    self.parse_weekday(&value, true)?
                }
            } else {
                7
            };
            let parsed = match &self.zone {
                Some(zone) => Some(zone.clone()),
                None => {
                    let value = self.child(3, root).map_err(|failure| {
                        failure.with_context("$dateDiff parameter 'timezone' value parsing failed")
                    })?;
                    self.parse_zone(Some(&value), true)?
                }
            };
            let Some(parsed) = parsed else {
                return Ok(Value::null());
            };
            zone = parsed;
            start = self.date(&a, 0)?;
            end = self.date(&b, 1)?;
        } else {
            // A statically null binding removes later bindings. Earlier dynamic
            // operands still evaluate, even when their value will not be used.
            if self.known_null(0) {
                return Ok(Value::null());
            }
            let a = self.child(0, root)?;
            if self.known_null(1) {
                return Ok(Value::null());
            }
            let b = self.child(1, root)?;
            if self.known_null(2) {
                return Ok(Value::null());
            }
            let unit_value = self.child(2, root)?;
            if self.known_null(3) {
                return Ok(Value::null());
            }
            let timezone = self.child(3, root)?;
            let week_value = if self.unit.is_some_and(|unit| unit != Unit::Week) {
                Value::missing()
            } else {
                self.child(4, root)?
            };
            let is_week = unit_value.scalar().and_then(Bson::as_string_bytes) == Some(b"week");
            if a.is_nullish()
                || b.is_nullish()
                || unit_value.is_nullish()
                || (self.children[3].is_some() && timezone.is_nullish())
                || (is_week && self.children[4].is_some() && week_value.is_nullish())
            {
                return Ok(Value::null());
            }
            zone = self
                .parse_zone(Some(&timezone), false)?
                .expect("non-null difference timezone");
            start = self.date(&a, 0)?;
            end = self.date(&b, 1)?;
            unit = self.parse_unit(&unit_value, false)?;
            weekday = if is_week && self.children[4].is_some() {
                self.parse_weekday(&week_value, false)?
            } else {
                7
            };
        }
        let difference = mako_mongodb_calendar::diff_dates(start, end, unit, &zone, weekday)
            .map_err(|failure| match failure {
                DiffError::Overflow => error(5166308, "dateDiff overflowed"),
                DiffError::Calendar => {
                    Error::new(1, "InternalError", "calendar date difference failed")
                }
            })?;
        Value::from_bson(Bson::Int64(difference))
    }
}

fn error(code: i32, message: impl Into<String>) -> Error {
    bytes_error(code, message.into().into_bytes())
}
fn bytes_error(code: i32, message: Vec<u8>) -> Error {
    let name = match code {
        9 => "FailedToParse",
        40485 => "Location40485",
        40517 => "Location40517",
        5166301 => "Location5166301",
        5166302 => "Location5166302",
        5166303 => "Location5166303",
        5166304 => "Location5166304",
        5166305 => "Location5166305",
        5166307 => "Location5166307",
        5166308 => "Location5166308",
        5439013 => "Location5439013",
        5439015 => "Location5439015",
        5439016 => "Location5439016",
        7157919 => "Location7157919",
        7157920 => "Location7157920",
        7157921 => "Location7157921",
        7157922 => "Location7157922",
        7157923 => "Location7157923",
        7157924 => "Location7157924",
        7157925 => "Location7157925",
        7157926 => "Location7157926",
        _ => unreachable!("date difference error code"),
    };
    Error::from_bytes(code, name, message)
}
