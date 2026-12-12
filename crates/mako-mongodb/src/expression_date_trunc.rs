//! Date truncation with reference bins and executor-specific validation.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::{Bson, DateTime};
use mako_mongodb_calendar::{AddError, TimeZone, TruncError, Unit};

pub(super) const NAMES: [&str; 5] = ["date", "unit", "binSize", "timezone", "startOfWeek"];

#[derive(Clone)]
pub(crate) struct Function {
    pub children: [Option<Expression>; 5],
    pub classic: bool,
    unit: Option<Unit>,
    zone: Option<TimeZone>,
    weekday: Option<u8>,
    bin: Option<u64>,
}

impl Function {
    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        let fields = value.as_document().ok_or_else(|| {
            error(
                5439007,
                "$dateTrunc only supports an object as its argument",
            )
        })?;
        for (key, _) in fields {
            if !key.as_str().is_some_and(|name| NAMES.contains(&name)) {
                let mut message = b"Unrecognized argument to $dateTrunc: ".to_vec();
                message.extend_from_slice(key.as_bytes());
                message.extend_from_slice(b". Expected arguments are date, unit, and optionally, binSize, timezone, startOfWeek");
                return Err(bytes_error(5439008, message));
            }
        }
        for (index, name) in NAMES[..2].iter().enumerate() {
            if !fields.contains_key(*name) {
                return Err(error(
                    5439009 + index as i32,
                    format!("Missing '{name}' parameter to $dateTrunc"),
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
            bin: None,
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
            let expression = Expression::DateTrunc(Box::new(self));
            return Ok(Expression::Constant(
                expression
                    .evaluate(&Value::object(Vec::new()), None)?
                    .unwrap_or_else(Value::null),
            ));
        }
        if let Some(Expression::Constant(value)) = &self.children[1] {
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
        if let Some(Expression::Constant(value)) = &self.children[2] {
            if value.is_nullish() {
                return Ok(Expression::Constant(Value::null()));
            }
            self.bin = Some(self.parse_bin(value, true)?);
        }
        Ok(Expression::DateTrunc(Box::new(self)))
    }

    fn parse_unit(&self, value: &Value, classic: bool) -> Result<Unit> {
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            return Err(if classic {
                error(
                    5439013,
                    format!(
                        "$dateTrunc requires 'unit' to be a string, but got {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(7157935, "$dateTrunc parameter 'unit' must be a string")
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
                let mut message = b"$dateTrunc parameter 'unit' value parsing failed :: caused by :: unknown time unit value: ".to_vec();
                message.extend_from_slice(bytes);
                Err(bytes_error(9, message))
            }
            _ => Err(error(
                7157936,
                "$dateTrunc parameter 'unit' must be a valid time unit",
            )),
        }
    }

    fn parse_weekday(&self, value: &Value, classic: bool) -> Result<u8> {
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            return Err(if classic {
                error(
                    5439015,
                    format!(
                        "$dateTrunc requires 'startOfWeek' to be a string, but got {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(
                    7157943,
                    "$dateTrunc parameter 'startOfWeek' must be a string",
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
                7157944,
                "$dateTrunc parameter 'startOfWeek' must be a valid day of the week",
            ));
        }
        let mut message =
            b"$dateTrunc parameter 'startOfWeek' value cannot be recognized as a day of a week: "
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
                error(
                    40517,
                    format!(
                        "$dateTrunc parameter 'timezone' value parsing failed :: caused by :: timezone must evaluate to a string, found {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(7157930, "$dateTrunc parameter 'timezone' must be a string")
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
                7157931,
                "$dateTrunc parameter 'timezone' must be a valid timezone",
            ));
        }
        let mut message = b"$dateTrunc parameter 'timezone' value parsing failed :: caused by :: unrecognized time zone identifier: \"".to_vec();
        message.extend_from_slice(bytes);
        message.push(b'"');
        Err(bytes_error(40485, message))
    }

    fn date(&self, value: &Value) -> Result<i64> {
        match value.scalar() {
            Some(Bson::DateTime(value)) => Ok(value.timestamp_millis()),
            Some(Bson::Timestamp(value)) => Ok(i64::from(value.time) * 1000),
            Some(Bson::ObjectId(value)) => {
                Ok(i64::from(i32::from_be_bytes(value.bytes()[..4].try_into().unwrap())) * 1000)
            }
            _ if self.classic => Err(error(
                5439012,
                format!(
                    "$dateTrunc requires '{}' to be a date, but got {}",
                    NAMES[0],
                    super::inspection::type_name(Some(value))
                ),
            )),
            _ => Err(error(
                7157932,
                format!(
                    "$dateTrunc parameter '{}' must be coercible to date",
                    NAMES[0]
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

    fn parse_bin(&self, value: &Value, classic: bool) -> Result<u64> {
        let integer = value
            .scalar()
            .map(crate::key::numeric_integer)
            .transpose()?
            .flatten();
        if !classic {
            return integer.filter(|value| *value > 0).map(|value| value as u64).ok_or_else(||
                error(7157940, "$dateTrunc parameter 'binSize' must be coercible to a positive 64-bit integer"));
        }
        let Some(integer) = integer else {
            let mut message =
                b"$dateTrunc requires 'binSize' to be a 64-bit integer, but got value '".to_vec();
            crate::bson_diagnostic::shared(&mut message, value, true)?;
            message.extend_from_slice(
                format!("' of type {}", super::inspection::type_name(Some(value))).as_bytes(),
            );
            return Err(bytes_error(5439017, message));
        };
        if integer <= 0 {
            return Err(error(
                5439018,
                format!(
                    "$dateTrunc requires 'binSize' to be greater than 0, but got value {integer}"
                ),
            ));
        }
        Ok(integer as u64)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let (date, unit, bin, weekday, zone);
        if self.classic {
            let value = self.child(0, root)?;
            if value.is_nullish() {
                return Ok(Value::null());
            }
            bin = if let Some(bin) = self.bin {
                bin
            } else if self.children[2].is_some() {
                let value = self.child(2, root)?;
                if value.is_nullish() {
                    return Ok(Value::null());
                }
                self.parse_bin(&value, true)?
            } else {
                1
            };
            unit = if let Some(unit) = self.unit {
                unit
            } else {
                let value = self.child(1, root)?;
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
                        failure.with_context("$dateTrunc parameter 'timezone' value parsing failed")
                    })?;
                    self.parse_zone(Some(&value), true)?
                }
            };
            let Some(parsed) = parsed else {
                return Ok(Value::null());
            };
            zone = parsed;
            date = self.date(&value)?;
        } else {
            // All native bindings evaluate before the builtin and its fallback
            // validation, including bindings following a known-null date.
            let value = self.child(0, root)?;
            let unit_value = self.child(1, root)?;
            let bin_value = self.child(2, root)?;
            let timezone = self.child(3, root)?;
            let week_value = self.child(4, root)?;
            let is_week = unit_value.scalar().and_then(Bson::as_string_bytes) == Some(b"week");
            if value.is_nullish()
                || unit_value.is_nullish()
                || (self.children[2].is_some() && bin_value.is_nullish())
                || (self.children[3].is_some() && timezone.is_nullish())
                || (is_week && self.children[4].is_some() && week_value.is_nullish())
            {
                return Ok(Value::null());
            }
            // The builtin runs before fallback validation and accepts an
            // empty dynamic timezone as UTC. If another operand cannot be
            // converted, fallback validation instead rejects that timezone.
            let empty_timezone = timezone.scalar().and_then(Bson::as_string_bytes) == Some(b"");
            let builtin_accepts_empty = empty_timezone
                && self.date(&value).is_ok()
                && self.parse_unit(&unit_value, false).is_ok()
                && (self.children[2].is_none() || self.parse_bin(&bin_value, false).is_ok())
                && (!is_week
                    || self.children[4].is_none()
                    || self.parse_weekday(&week_value, false).is_ok());
            zone = if builtin_accepts_empty {
                TimeZone::utc()
            } else {
                self.parse_zone(Some(&timezone), false)?
                    .expect("non-null truncation timezone")
            };
            date = self.date(&value)?;
            unit = self.parse_unit(&unit_value, false)?;
            bin = if self.children[2].is_some() {
                self.parse_bin(&bin_value, false)?
            } else {
                1
            };
            weekday = if is_week && self.children[4].is_some() {
                self.parse_weekday(&week_value, false)?
            } else {
                7
            };
        }
        let result = mako_mongodb_calendar::truncate_date(date, unit, bin, &zone, weekday)
            .map_err(|failure| match failure {
                TruncError::InvalidBin => error(5439005, "expected binSize > 0"),
                TruncError::ShiftOverflow => error(5439000, "dateTrunc overflowed"),
                TruncError::ResultOverflow => error(5439001, "dateTrunc overflowed"),
                TruncError::BinOverflow => error(5439002, "dateTrunc overflowed"),
                TruncError::DistanceOverflow => error(5439004, "dateTrunc overflowed"),
                TruncError::UnsupportedBin => error(5439006, "dateTrunc unsupported binSize value"),
                TruncError::Add {
                    amount,
                    error: AddError::AmountOutOfRange,
                } => error(
                    5976500,
                    format!(
                        "invalid dateAdd 'amount' parameter value: {amount} {}",
                        unit_name(unit)
                    ),
                ),
                TruncError::Add {
                    error: AddError::DateOverflow,
                    ..
                } => error(5166406, "dateAdd overflowed"),
                TruncError::Add {
                    error:
                        AddError::MillisecondOverflow {
                            amount,
                            wrapped_total,
                        },
                    ..
                } => error(
                    159,
                    format!("Overflow while adding {amount}ms to {wrapped_total}ms"),
                ),
                TruncError::Calendar
                | TruncError::Add {
                    error: AddError::Calendar,
                    ..
                } => Error::new(1, "InternalError", "calendar date truncation failed"),
            })?;
        Value::from_bson(Bson::DateTime(DateTime::from_millis(result)))
    }
}

fn error(code: i32, message: impl Into<String>) -> Error {
    bytes_error(code, message.into().into_bytes())
}
fn bytes_error(code: i32, message: Vec<u8>) -> Error {
    let name = match code {
        9 => "FailedToParse",
        159 => "DurationOverflow",
        40485 => "Location40485",
        40517 => "Location40517",
        5166406 => "Location5166406",
        5439000 => "Location5439000",
        5439001 => "Location5439001",
        5439002 => "Location5439002",
        5439004 => "Location5439004",
        5439005 => "Location5439005",
        5439006 => "Location5439006",
        5439007 => "Location5439007",
        5439008 => "Location5439008",
        5439009 => "Location5439009",
        5439010 => "Location5439010",
        5439012 => "Location5439012",
        5439013 => "Location5439013",
        5439015 => "Location5439015",
        5439016 => "Location5439016",
        5439017 => "Location5439017",
        5439018 => "Location5439018",
        5976500 => "Location5976500",
        7157930 => "Location7157930",
        7157931 => "Location7157931",
        7157932 => "Location7157932",
        7157935 => "Location7157935",
        7157936 => "Location7157936",
        7157940 => "Location7157940",
        7157943 => "Location7157943",
        7157944 => "Location7157944",
        _ => unreachable!("date truncation error code"),
    };
    Error::from_bytes(code, name, message)
}

fn unit_name(unit: Unit) -> &'static str {
    match unit {
        Unit::Year => "year",
        Unit::Quarter => "quarter",
        Unit::Month => "month",
        Unit::Week => "week",
        Unit::Day => "day",
        Unit::Hour => "hour",
        Unit::Minute => "minute",
        Unit::Second => "second",
        Unit::Millisecond => "millisecond",
    }
}
