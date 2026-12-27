//! Calendar extraction keeps BSON coercion and executor-specific validation here.
use super::{Context, Expression, Scope};
use crate::{
    bson_diagnostic,
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;
use mako_mongodb_calendar::{Part, TimeZone};

#[derive(Clone)]
pub(crate) struct Function {
    part: Option<Part>,
    pub input: Expression,
    pub timezone: Option<Expression>,
    pub iso8601: Option<Expression>,
    pub classic: bool,
    zone: Option<TimeZone>,
}

impl Function {
    pub fn name(&self) -> &'static str {
        match self.part {
            Some(Part::Year) => "$year",
            Some(Part::Month) => "$month",
            Some(Part::DayOfMonth) => "$dayOfMonth",
            Some(Part::DayOfWeek) => "$dayOfWeek",
            Some(Part::DayOfYear) => "$dayOfYear",
            Some(Part::Hour) => "$hour",
            Some(Part::Minute) => "$minute",
            Some(Part::Second) => "$second",
            Some(Part::Millisecond) => "$millisecond",
            Some(Part::Week) => "$week",
            Some(Part::IsoDayOfWeek) => "$isoDayOfWeek",
            Some(Part::IsoWeek) => "$isoWeek",
            Some(Part::IsoWeekYear) => "$isoWeekYear",
            None => "$dateToParts",
        }
    }

    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let part = match name {
            "$year" => Some(Part::Year),
            "$month" => Some(Part::Month),
            "$dayOfMonth" => Some(Part::DayOfMonth),
            "$dayOfWeek" => Some(Part::DayOfWeek),
            "$dayOfYear" => Some(Part::DayOfYear),
            "$hour" => Some(Part::Hour),
            "$minute" => Some(Part::Minute),
            "$second" => Some(Part::Second),
            "$millisecond" => Some(Part::Millisecond),
            "$week" => Some(Part::Week),
            "$isoDayOfWeek" => Some(Part::IsoDayOfWeek),
            "$isoWeek" => Some(Part::IsoWeek),
            "$isoWeekYear" => Some(Part::IsoWeekYear),
            "$dateToParts" => None,
            _ => unreachable!("registered date extractor"),
        };
        let (mut input, mut timezone, mut iso8601) = (None, None, None);
        if part.is_none() {
            let fields = value.as_document().ok_or_else(|| {
                error(
                    40524,
                    "$dateToParts only supports an object as its argument",
                )
            })?;
            for (key, _) in fields {
                if !matches!(key.as_str(), Some("date" | "timezone" | "iso8601")) {
                    let mut message = b"Unrecognized argument to $dateToParts: ".to_vec();
                    message.extend_from_slice(key.as_bytes());
                    return Err(bytes_error(40520, message));
                }
            }
            let date = fields
                .get("date")
                .ok_or_else(|| error(40522, "Missing 'date' parameter to $dateToParts"))?;
            input = Some(Expression::parse(date, context)?);
            timezone = fields
                .get("timezone")
                .map(|value| Expression::parse(value, context))
                .transpose()?;
            iso8601 = fields
                .get("iso8601")
                .map(|value| Expression::parse(value, context))
                .transpose()?;
        } else {
            match value {
                Bson::Array(values) => {
                    if values.len() != 1 {
                        return Err(error(40536, format!("{name} accepts exactly one argument if given an array, but was given {}", values.len())));
                    }
                    input = Some(Expression::parse(&values[0], context)?);
                }
                Bson::Document(fields)
                    if !fields
                        .iter()
                        .next()
                        .is_some_and(|(key, _)| key.as_bytes().starts_with(b"$")) =>
                {
                    for (key, value) in fields {
                        match key.as_str() {
                            Some("date") => input = Some(Expression::parse(value, context)?),
                            Some("timezone") => timezone = Some(Expression::parse(value, context)?),
                            _ => {
                                let mut message =
                                    format!("unrecognized option to {name}: \"").into_bytes();
                                message.extend_from_slice(key.as_bytes());
                                message.push(b'"');
                                return Err(bytes_error(40535, message));
                            }
                        }
                    }
                    if input.is_none() {
                        let mut message =
                            format!("missing 'date' argument to {name}, provided: {name}: ")
                                .into_bytes();
                        bson_diagnostic::document(&mut message, fields)?;
                        return Err(bytes_error(40539, message));
                    }
                }
                _ => input = Some(Expression::parse(value, context)?),
            }
        }
        Ok(Self {
            part,
            input: input.unwrap(),
            timezone,
            iso8601,
            classic: true,
            zone: None,
        })
    }

    pub fn is_constant(&self) -> bool {
        self.input.is_constant()
            && [&self.timezone, &self.iso8601]
                .into_iter()
                .all(|child| child.as_ref().is_none_or(Expression::is_constant))
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Expression> {
        self.input = self.input.optimize_tracking(classic)?;
        self.timezone = self
            .timezone
            .map(|child| child.optimize_tracking(classic))
            .transpose()?;
        self.iso8601 = self
            .iso8601
            .map(|child| child.optimize_tracking(classic))
            .transpose()?;
        // Complete constant expressions use ordinary evaluation order before
        // validating a reusable timezone for expressions with dynamic dates.
        if self.is_constant() {
            let expression = Expression::DateParts(Box::new(self));
            return Ok(Expression::Constant(
                expression
                    .evaluate(&Value::object(Vec::new()), None)?
                    .unwrap_or_else(Value::null),
            ));
        }
        if self.timezone.as_ref().is_none_or(Expression::is_constant) {
            let value = self
                .timezone
                .as_ref()
                .map(|child| child.evaluate(&Value::object(Vec::new()), None))
                .transpose()?
                .flatten();
            self.zone = self.parse_zone(value.as_ref(), true)?;
            if self.part.is_none() && self.zone.is_none() {
                return Ok(Expression::Constant(Value::null()));
            }
        }
        Ok(Expression::DateParts(Box::new(self)))
    }

    pub fn validate_native(&self) -> Result<()> {
        if self.part.is_some() {
            if let Some(Expression::Constant(value)) = &self.timezone {
                if value.scalar().and_then(Bson::as_string_bytes).is_none() {
                    return Err(error(
                        5157900,
                        format!("{} parameter 'timezone' must be a string", self.name()),
                    )
                    .before_execution());
                }
            }
            if matches!(&self.timezone, Some(Expression::Remove)) {
                return Err(error(
                    5157900,
                    format!("{} parameter 'timezone' must be a string", self.name()),
                )
                .before_execution());
            }
        }
        Ok(())
    }

    fn parse_zone(&self, value: Option<&Value>, classic: bool) -> Result<Option<TimeZone>> {
        if self.timezone.is_none() {
            return Ok(Some(TimeZone::utc()));
        }
        let Some(value) = value.filter(|value| !value.is_nullish()) else {
            return Ok(None);
        };
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            let kind = super::inspection::type_name(Some(value));
            if !classic {
                return Err(error(
                    if self.part.is_some() {
                        5157902
                    } else {
                        7157912
                    },
                    if self.part.is_some() {
                        format!("{} parameter 'timezone' must be a string", self.name())
                    } else {
                        "$dateToParts timezone must be a string".into()
                    },
                ));
            }
            if self.part.is_none() {
                return Err(error(
                    40517,
                    format!("timezone must evaluate to a string, found {kind}"),
                ));
            }
            let mut message = format!(
                "{} requires a string for the timezone argument, but was given a {kind} (",
                self.name()
            )
            .into_bytes();
            bson_diagnostic::shared(&mut message, value, true)?;
            message.push(b')');
            return Err(bytes_error(40533, message));
        };
        if let Some(zone) = zone(bytes) {
            return Ok(Some(zone));
        }
        if !classic {
            return Err(error(
                if self.part.is_some() {
                    5157903
                } else {
                    7157913
                },
                if self.part.is_some() {
                    format!(
                        "{} parameter 'timezone' must be a valid timezone",
                        self.name()
                    )
                } else {
                    "$dateToParts timezone must be a valid timezone".into()
                },
            ));
        }
        let mut message = b"unrecognized time zone identifier: \"".to_vec();
        message.extend_from_slice(bytes);
        message.push(b'"');
        Err(bytes_error(40485, message))
    }

    fn date(&self, value: &Value) -> Result<i64> {
        match value.date_millis() {
            Some(ms) => Ok(ms),
            _ if self.classic => Err(error(
                16006,
                format!(
                    "can't convert from BSON type {} to Date",
                    super::inspection::type_name(Some(value))
                ),
            )),
            _ if self.part.is_some() => Err(error(
                5157904,
                format!(
                    "{} parameter 'date' must be coercible to date",
                    &self.name()[1..]
                ),
            )),
            _ => Err(error(
                7157915,
                "$dateToParts date must have the format of a date",
            )),
        }
    }

    fn iso(&self, value: &Value) -> Result<Option<bool>> {
        if value.is_nullish() {
            return Ok(None);
        }
        match value.scalar() {
            Some(Bson::Boolean(value)) => Ok(Some(*value)),
            _ if self.classic => Err(error(
                40521,
                format!(
                    "iso8601 must evaluate to a bool, found {}",
                    super::inspection::type_name(Some(value))
                ),
            )),
            _ => Err(error(7157914, "$dateToParts iso8601 must be a boolean")),
        }
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let eval = |child: &Expression| {
            child
                .eval(root, None)
                .map(|value| value.unwrap_or_else(Value::missing))
        };
        let timezone = || self.timezone.as_ref().map(eval).transpose();
        let iso8601 = || {
            self.iso8601.as_ref().map(eval).transpose().map(|value| {
                value.unwrap_or_else(|| Value::from_bson(Bson::Boolean(false)).unwrap())
            })
        };
        let (milliseconds, zone, iso) = if self.part.is_some() && self.classic {
            let input = eval(&self.input)?;
            if input.is_nullish() {
                return Ok(Value::null());
            }
            let milliseconds = self.date(&input)?;
            let zone = match &self.zone {
                Some(zone) => Some(zone.clone()),
                None => self.parse_zone(timezone()?.as_ref(), true)?,
            };
            let Some(zone) = zone else {
                return Ok(Value::null());
            };
            (milliseconds, zone, false)
        } else if self.part.is_some() {
            // Native scalar extraction binds the timezone before the date.
            let timezone = timezone()?;
            let input = eval(&self.input)?;
            if input.is_nullish() || timezone.as_ref().is_some_and(Value::is_nullish) {
                return Ok(Value::null());
            }
            let date = self.date(&input);
            let zone_bytes = timezone
                .as_ref()
                .and_then(Value::scalar)
                .and_then(Bson::as_string_bytes);
            // A usable date reaches the native calendar builtin before its
            // fallback checks. That path accepts an empty identifier as UTC
            // and reports ordinary timezone lookup errors.
            let zone = if date.is_ok() && zone_bytes == Some(b"".as_slice()) {
                Some(TimeZone::utc())
            } else {
                self.parse_zone(timezone.as_ref(), date.is_ok() && zone_bytes.is_some())?
            };
            let Some(zone) = zone else {
                return Ok(Value::null());
            };
            (date?, zone, false)
        } else {
            if !self.classic {
                // Native folding removes the date binding when an earlier
                // timezone or ISO check already determines the result.
                let known_null = |child: &Expression| {
                    matches!(child, Expression::Remove) || super::strings::known_null(child)
                };
                if self.timezone.as_ref().is_some_and(known_null) {
                    return Ok(Value::null());
                }
                let null_iso = self.iso8601.as_ref().is_some_and(known_null);
                let invalid_iso = matches!(&self.iso8601, Some(Expression::Constant(value)) if !matches!(value.scalar(), Some(Bson::Boolean(_))));
                if null_iso || invalid_iso {
                    if self.parse_zone(timezone()?.as_ref(), false)?.is_none() || null_iso {
                        return Ok(Value::null());
                    }
                    self.iso(&iso8601()?)?;
                    unreachable!("a constant non-boolean ISO argument must fail or return null");
                }
            }
            let input = eval(&self.input)?;
            let timezone = timezone()?;
            // Unfolded native execution binds all inputs before validation.
            let native_iso = if self.classic { None } else { Some(iso8601()?) };
            let zone = match &self.zone {
                Some(zone) if self.classic => Some(zone.clone()),
                _ => self.parse_zone(timezone.as_ref(), self.classic)?,
            };
            let Some(zone) = zone else {
                return Ok(Value::null());
            };
            let iso = native_iso.map_or_else(iso8601, Ok)?;
            let Some(iso) = self.iso(&iso)? else {
                return Ok(Value::null());
            };
            if input.is_nullish() {
                return Ok(Value::null());
            }
            (self.date(&input)?, zone, iso)
        };
        let parts = mako_mongodb_calendar::parts(milliseconds, &zone)
            .ok_or_else(|| Error::new(1, "InternalError", "calendar extraction failed"))?;
        if let Some(part) = self.part {
            return Value::from_bson(if part == Part::IsoWeekYear && self.classic {
                Bson::Int64(parts.get(part))
            } else {
                Bson::Int32(parts.get(part) as i32)
            });
        }
        let mut fields = Vec::with_capacity(7);
        for (name, part) in if iso {
            [
                ("isoWeekYear", Part::IsoWeekYear),
                ("isoWeek", Part::IsoWeek),
                ("isoDayOfWeek", Part::IsoDayOfWeek),
            ]
        } else {
            [
                ("year", Part::Year),
                ("month", Part::Month),
                ("day", Part::DayOfMonth),
            ]
        }
        .into_iter()
        .chain([
            ("hour", Part::Hour),
            ("minute", Part::Minute),
            ("second", Part::Second),
            ("millisecond", Part::Millisecond),
        ]) {
            fields.push((
                name.into(),
                Value::from_bson(Bson::Int32(parts.get(part) as i32))?,
            ));
        }
        Ok(Value::object(fields))
    }
}

pub(super) fn zone(bytes: &[u8]) -> Option<TimeZone> {
    if let Ok(name) = std::str::from_utf8(bytes) {
        if let Some(zone) = TimeZone::named(name) {
            return Some(zone);
        }
    }
    let sign = match bytes.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let pair = |bytes: &[u8]| -> Option<i32> {
        if bytes.len() != 2 || !bytes.iter().all(u8::is_ascii_digit) {
            None
        } else {
            Some(i32::from(bytes[0] - b'0') * 10 + i32::from(bytes[1] - b'0'))
        }
    };
    let (hours, minutes) = match bytes.len() {
        3 => (pair(&bytes[1..3])?, 0),
        5 => (pair(&bytes[1..3])?, pair(&bytes[3..5])?),
        6 if bytes[3] == b':' => (pair(&bytes[1..3])?, pair(&bytes[4..6])?),
        _ => return None,
    };
    Some(TimeZone::offset(sign * (hours * 3600 + minutes * 60)))
}

fn error(code: i32, message: impl Into<String>) -> Error {
    bytes_error(code, message.into().into_bytes())
}
fn bytes_error(code: i32, message: Vec<u8>) -> Error {
    let name = match code {
        16006 => "Location16006",
        40485 => "Location40485",
        40517 => "Location40517",
        40520 => "Location40520",
        40521 => "Location40521",
        40522 => "Location40522",
        40524 => "Location40524",
        40533 => "Location40533",
        40535 => "Location40535",
        40536 => "Location40536",
        40539 => "Location40539",
        5157900 => "Location5157900",
        5157902 => "Location5157902",
        5157903 => "Location5157903",
        5157904 => "Location5157904",
        7157912 => "Location7157912",
        7157913 => "Location7157913",
        7157914 => "Location7157914",
        7157915 => "Location7157915",
        _ => unreachable!("registered date error"),
    };
    Error::from_bytes(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, oid::ObjectId};

    #[test]
    fn objectid_calendar_time_uses_unsigned_big_endian_seconds() -> Result<()> {
        for (seconds, year, text) in [
            (0u32, 1970, "1970-01-01T00:00:00.000Z"),
            (0x7fff_ffff, 2038, "2038-01-19T03:14:07.000Z"),
            (0x8000_0000, 2038, "2038-01-19T03:14:08.000Z"),
            (0xffff_ffff, 2106, "2106-02-07T06:28:15.000Z"),
        ] {
            let mut bytes = [0xff; 12];
            bytes[..4].copy_from_slice(&seconds.to_be_bytes());
            let oid = ObjectId::from_bytes(bytes);
            let row = Value::from_document(doc! {"id": oid})?;
            for source in [Bson::from("$id"), Bson::ObjectId(oid)] {
                let evaluate = |expr: bson::Document| -> Result<Bson> {
                    let expr = Bson::Document(expr);
                    let parsed = Expression::parse(&expr, &Context::default())?.optimize()?;
                    parsed.evaluate(&row, None)?.unwrap().materialize(128)
                };
                assert_eq!(
                    evaluate(doc! { "$toDate": &source })?,
                    Bson::DateTime(bson::DateTime::from_millis(i64::from(seconds) * 1000))
                );
                assert_eq!(evaluate(doc! { "$year": &source })?, Bson::Int32(year));
                assert_eq!(
                    evaluate(doc! { "$dateToString": {"date": &source} })?,
                    Bson::from(text)
                );
                let parts = evaluate(doc! { "$dateToParts": {"date": &source} })?;
                assert_eq!(parts.as_document().unwrap().get_i32("year"), Ok(year));
                let ms = i64::from(seconds) * 1000;
                let date = |t| Bson::DateTime(bson::DateTime::from_millis(t));
                for (op, step) in [("$dateAdd", 1), ("$dateSubtract", -1)] {
                    assert_eq!(
                        evaluate(
                            doc! { (op): {"startDate": &source, "unit": "second", "amount": 1} }
                        )?,
                        date(ms + step * 1000)
                    );
                }
                assert_eq!(
                    evaluate(doc! { "$dateDiff": {
                        "startDate": date(0), "endDate": &source, "unit": "second"
                    } })?,
                    Bson::Int64(i64::from(seconds))
                );
                assert_eq!(
                    evaluate(doc! { "$dateTrunc": {"date": &source, "unit": "second"} })?,
                    date(ms)
                );
            }
        }
        Ok(())
    }
}
