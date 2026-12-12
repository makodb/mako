//! Date formatting with executor-specific validation and lazy null fallback.
use super::{Context, Expression, Scope};
use crate::{
    bson_diagnostic,
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;
use mako_mongodb_calendar::{FormatError, TimeZone};

pub(super) const NAMES: [&str; 4] = ["date", "format", "timezone", "onNull"];
const UTC_FORMAT: &[u8] = b"%Y-%m-%dT%H:%M:%S.%LZ";
const LOCAL_FORMAT: &[u8] = b"%Y-%m-%dT%H:%M:%S.%L";

#[derive(Clone)]
pub(crate) struct Function {
    pub children: [Option<Expression>; 4],
    pub classic: bool,
    zone: Option<TimeZone>,
}

impl Function {
    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        let fields = value.as_document().ok_or_else(|| {
            error(
                18629,
                "$dateToString only supports an object as its argument",
            )
        })?;
        for (key, _) in fields {
            if !key.as_str().is_some_and(|name| NAMES.contains(&name)) {
                let mut message = b"Unrecognized argument to $dateToString: ".to_vec();
                message.extend_from_slice(key.as_bytes());
                return Err(bytes_error(18534, message));
            }
        }
        if !fields.contains_key("date") {
            return Err(error(18628, "Missing 'date' parameter to $dateToString"));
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
        for index in [0, 2, 3, 1] {
            self.children[index] = self.children[index]
                .take()
                .map(|child| child.optimize_tracking(classic))
                .transpose()?;
        }
        if self.is_constant() {
            let expression = Expression::DateToString(Box::new(self));
            return Ok(Expression::Constant(
                expression
                    .evaluate(&Value::object(Vec::new()), None)?
                    .unwrap_or_else(Value::null),
            ));
        }
        if self.children[2]
            .as_ref()
            .is_none_or(Expression::is_constant)
        {
            let value = self.children[2]
                .as_ref()
                .map(|child| child.evaluate(&Value::object(Vec::new()), None))
                .transpose()?
                .flatten();
            self.zone = self.parse_zone(value.as_ref(), true)?;
        }
        Ok(Expression::DateToString(Box::new(self)))
    }

    pub fn validate_native(&self) -> Result<()> {
        if let Some(Expression::Constant(value)) = &self.children[1] {
            if !value.is_nullish() {
                self.format(value, true).map_err(Error::before_execution)?;
            }
        }
        Ok(())
    }

    fn format<'a>(&self, value: &'a Value, preparation: bool) -> Result<&'a [u8]> {
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            if self.classic && !preparation {
                let mut message = format!(
                    "$dateToString requires that 'format' be a string, found: {} with value ",
                    super::inspection::type_name(Some(value))
                )
                .into_bytes();
                bson_diagnostic::shared(&mut message, value, true)?;
                return Err(bytes_error(18533, message));
            }
            return Err(error(
                if preparation { 4997902 } else { 4997903 },
                "$dateToString parameter 'format' must be a string",
            ));
        };
        let mut position = 0;
        while position < bytes.len() {
            if bytes[position] == b'%' {
                position += 1;
                let invalid = match bytes.get(position) {
                    None => Some(error(18535, "Unmatched '%' at end of format string")),
                    Some(specifier) if !b"YmdHMSLbBjwUGVuzZ%".contains(specifier) => {
                        let mut message = b"Invalid format character '%".to_vec();
                        message.push(*specifier);
                        message.extend_from_slice(b"' in format string");
                        Some(bytes_error(18536, message))
                    }
                    _ => None,
                };
                if let Some(invalid) = invalid {
                    return Err(if self.classic || preparation {
                        invalid
                    } else {
                        error(
                            4997904,
                            "$dateToString parameter 'format' must be a valid format",
                        )
                    });
                }
            }
            position += 1;
        }
        Ok(bytes)
    }

    fn parse_zone(&self, value: Option<&Value>, classic: bool) -> Result<Option<TimeZone>> {
        if self.children[2].is_none() {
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
                        "timezone must evaluate to a string, found {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(
                    4997907,
                    "$dateToString parameter 'timezone' must be a string",
                )
            });
        };
        if bytes == b"UTC" || (!classic && bytes.is_empty()) {
            return Ok(Some(TimeZone::utc()));
        }
        if let Some(zone) = super::date_parts::zone(bytes) {
            return Ok(Some(zone));
        }
        if !classic {
            return Err(error(
                4997908,
                "$dateToString parameter 'timezone' must be a valid timezone",
            ));
        }
        let mut message = b"unrecognized time zone identifier: \"".to_vec();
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
                16006,
                format!(
                    "can't convert from BSON type {} to Date",
                    super::inspection::type_name(Some(value))
                ),
            )),
            _ => Err(error(
                4997901,
                "$dateToString parameter 'date' must be coercible to date",
            )),
        }
    }

    fn child(&self, index: usize, root: &Scope<'_>) -> Result<Value> {
        self.children[index].as_ref().map_or_else(
            || Ok(Value::missing()),
            |child| Ok(child.eval(root, None)?.unwrap_or_else(Value::missing)),
        )
    }

    fn on_null(&self, root: &Scope<'_>) -> Result<Value> {
        if self.children[3].is_none() {
            Ok(Value::null())
        } else {
            self.child(3, root)
        }
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let input = self.child(0, root)?;
        let format = self.child(1, root)?;
        let zone;
        let milliseconds;
        let mut empty_native_timezone = false;
        if self.classic {
            if self.children[1].is_some() && !format.is_nullish() {
                self.format(&format, false)?;
            }
            zone = match &self.zone {
                Some(zone) => Some(zone.clone()),
                None => self.parse_zone(Some(&self.child(2, root)?), true)?,
            };
            if input.is_nullish() {
                return self.on_null(root);
            }
            if zone.is_none() || (self.children[1].is_some() && format.is_nullish()) {
                return Ok(Value::null());
            }
            milliseconds = self.date(&input)?;
        } else {
            // All bindings remain eager because the native formatting builtin
            // consumes them before null and type validation.
            let timezone = self.child(2, root)?;
            empty_native_timezone = timezone.scalar().and_then(Bson::as_string_bytes) == Some(b"");
            if input.is_nullish() {
                return self.on_null(root);
            }
            if (self.children[1].is_some() && format.is_nullish())
                || (self.children[2].is_some() && timezone.is_nullish())
            {
                return Ok(Value::null());
            }
            milliseconds = self.date(&input)?;
            zone = self.parse_zone(Some(&timezone), false)?;
        }
        let zone = zone.expect("non-null date formatting timezone");
        let format = if self.children[1].is_some() {
            self.format(&format, false).map_err(|failure| {
                if empty_native_timezone {
                    invalid_native_timezone()
                } else {
                    failure
                }
            })?
        } else if (self.classic
            || self.children[2]
                .as_ref()
                .is_none_or(Expression::is_constant))
            && !zone.is_utc()
        {
            LOCAL_FORMAT
        } else {
            UTC_FORMAT
        };
        match mako_mongodb_calendar::format_date(milliseconds, format, &zone) {
            Ok(bytes) => Value::from_bson(Bson::from_string_bytes(bytes)),
            Err(FormatError::ComponentOutOfRange(value)) if self.classic => Err(error(18537,
                format!("Could not convert date to string: date component was outside the supported range of 0-9999: {value}"))),
            // The builtin accepts an empty dynamic timezone as UTC. On failure,
            // native fallback validation rejects it before validating format.
            Err(FormatError::ComponentOutOfRange(_)) if empty_native_timezone => Err(invalid_native_timezone()),
            Err(FormatError::ComponentOutOfRange(_)) => Ok(Value::missing()),
            Err(_) => Err(Error::new(1, "InternalError", "calendar string formatting failed")),
        }
    }
}

fn error(code: i32, message: impl Into<String>) -> Error {
    bytes_error(code, message.into().into_bytes())
}

fn bytes_error(code: i32, message: Vec<u8>) -> Error {
    let name = match code {
        16006 => "Location16006",
        18533 => "Location18533",
        18534 => "Location18534",
        18535 => "Location18535",
        18536 => "Location18536",
        18537 => "Location18537",
        18628 => "Location18628",
        18629 => "Location18629",
        40485 => "Location40485",
        40517 => "Location40517",
        4997901 => "Location4997901",
        4997902 => "Location4997902",
        4997903 => "Location4997903",
        4997904 => "Location4997904",
        4997907 => "Location4997907",
        4997908 => "Location4997908",
        _ => unreachable!("date formatting error code"),
    };
    Error::from_bytes(code, name, message)
}

fn invalid_native_timezone() -> Error {
    error(
        4997908,
        "$dateToString parameter 'timezone' must be a valid timezone",
    )
}
