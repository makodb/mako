//! Date-string parsing with executor-specific validation and lazy fallbacks.
use super::{Context, Expression, Scope};
use crate::{
    bson_diagnostic,
    error::{Error, Result},
    expression_value::Value,
};
use bson::{Bson, DateTime};
use mako_mongodb_calendar::{ParseError, TimeZone};

pub(super) const NAMES: [&str; 5] = ["dateString", "timezone", "format", "onNull", "onError"];

#[derive(Clone)]
pub(crate) struct Function {
    pub children: [Option<Expression>; 5],
    pub classic: bool,
    pub group_key: bool,
    zone: Option<TimeZone>,
}

impl Function {
    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        let fields = value.as_document().ok_or_else(|| {
            error(
                40540,
                format!(
                    "$dateFromString only supports an object as an argument, found: {}",
                    crate::command::bson_type_name(value)
                ),
            )
        })?;
        for (key, _) in fields {
            if !key.as_str().is_some_and(|name| NAMES.contains(&name)) {
                let mut message = b"Unrecognized argument to $dateFromString: ".to_vec();
                message.extend_from_slice(key.as_bytes());
                return Err(bytes_error(40541, message));
            }
        }
        if !fields.contains_key("dateString") {
            return Err(error(
                40542,
                "Missing 'dateString' parameter to $dateFromString",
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
            group_key: false,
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
            let expression = Expression::DateFromString(Box::new(self));
            return Ok(Expression::Constant(
                expression
                    .evaluate(&Value::object(Vec::new()), None)?
                    .unwrap_or_else(Value::null),
            ));
        }
        if self.children[1]
            .as_ref()
            .is_none_or(Expression::is_constant)
        {
            let value = self.children[1]
                .as_ref()
                .map(|child| child.evaluate(&Value::object(Vec::new()), None))
                .transpose()?
                .flatten();
            self.zone = self.parse_zone(value.as_ref(), true)?;
        }
        Ok(Expression::DateFromString(Box::new(self)))
    }

    pub fn validate_native(&self) -> Result<()> {
        if let Some(Expression::Constant(value)) = &self.children[2] {
            if !value.is_nullish() {
                self.format(value, true).map_err(Error::before_execution)?;
            }
        }
        Ok(())
    }

    fn format<'a>(&self, value: &'a Value, preparation: bool) -> Result<&'a [u8]> {
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            if self.classic && !preparation {
                return Err(typed_error(40684, "format", value)?);
            }
            return Err(error(
                if preparation { 4997802 } else { 4997803 },
                "$dateFromString requires that 'format' be a string",
            ));
        };
        let mut position = 0;
        while position < bytes.len() {
            if bytes[position] == b'%' {
                position += 1;
                let Some(&specifier) = bytes.get(position) else {
                    return Err(error(18535, "Unmatched '%' at end of format string"));
                };
                if !b"YmdHMSLbBjGVuzZ%\0".contains(&specifier) {
                    let mut message = b"Invalid format character '%".to_vec();
                    message.push(specifier);
                    message.extend_from_slice(b"' in format string");
                    return Err(bytes_error(18536, message));
                }
            }
            position += 1;
        }
        Ok(bytes)
    }

    fn parse_zone(&self, value: Option<&Value>, classic: bool) -> Result<Option<TimeZone>> {
        if self.children[1].is_none() {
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
                    4997807,
                    "$dateFromString parameter 'timezone' must be a string",
                )
            });
        };
        // The UTC spelling denotes the default zone; named zero-offset zones
        // still conflict with a timezone embedded in the input string.
        if bytes == b"UTC" {
            return Ok(Some(TimeZone::utc()));
        }
        if let Some(zone) = super::date_parts::zone(bytes) {
            return Ok(Some(zone));
        }
        if !classic {
            return Err(error(
                4997808,
                "$dateFromString parameter 'timezone' must be a valid timezone",
            ));
        }
        let mut message = b"unrecognized time zone identifier: \"".to_vec();
        message.extend_from_slice(bytes);
        message.push(b'"');
        Err(bytes_error(40485, message))
    }

    fn child(&self, index: usize, root: &Scope<'_>) -> Result<Value> {
        self.children[index].as_ref().map_or_else(
            || Ok(Value::missing()),
            |child| Ok(child.eval(root, None)?.unwrap_or_else(Value::missing)),
        )
    }

    fn fallback(&self, index: usize, root: &Scope<'_>) -> Result<Value> {
        if self.children[index].is_none() {
            Ok(Value::null())
        } else {
            self.child(index, root)
        }
    }

    fn converted(&self, result: Result<Value>, root: &Scope<'_>) -> Result<Value> {
        match result {
            Err(error) if error.code == 241 && self.children[4].is_some() => self.child(4, root),
            Ok(value) if !self.classic && value.is_missing() && self.children[4].is_some() => {
                self.child(4, root)
            }
            result => result,
        }
    }

    fn wrong_input(&self, input: &Value) -> Result<Value> {
        Err(if self.classic {
            typed_error(241, "dateString", input)?
        } else {
            error(
                241,
                "$dateFromString requires that 'dateString' be a string",
            )
        })
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        if self.classic {
            let input = self.child(0, root)?;
            let format = self.child(2, root)?;
            if self.children[2].is_some() && !format.is_nullish() {
                self.format(&format, false)?;
            }
            let zone = match &self.zone {
                Some(zone) => Some(zone.clone()),
                None => self.parse_zone(Some(&self.child(1, root)?), true)?,
            };
            if input.is_nullish() {
                return self.fallback(3, root);
            }
            let Some(bytes) = input.scalar().and_then(Bson::as_string_bytes) else {
                return self.converted(self.wrong_input(&input), root);
            };
            let Some(zone) = zone else {
                return Ok(Value::null());
            };
            if self.children[2].is_some() && format.is_nullish() {
                return Ok(Value::null());
            }
            let format = if self.children[2].is_some() {
                Some(self.format(&format, false)?)
            } else {
                None
            };
            return self.converted(parse_date(bytes, format, &zone), root);
        }
        let known_null = |index: usize| {
            self.children[index].as_ref().is_some_and(|child| {
                matches!(child, Expression::Remove) || super::strings::known_null(child)
            })
        };
        if known_null(0) {
            let value = self.fallback(3, root)?;
            return self.converted(Ok(value), root);
        }
        let input = self.child(0, root)?;
        // Group keys can inline option bindings into their remaining branch.
        // Accumulator inputs retain eager bindings. Constants validate earlier.
        let known_non_string = matches!(&self.children[0], Some(Expression::Constant(value)) if !value.is_nullish() && value.scalar().and_then(Bson::as_string_bytes).is_none());
        let null_option = known_null(1) || known_null(2);
        // A constant string and a known-null timezone reduce the whole
        // conversion to null, removing the format binding for either group use.
        let known_string = matches!(&self.children[0], Some(Expression::Constant(value)) if value.scalar().and_then(Bson::as_string_bytes).is_some());
        if (self.group_key && (known_non_string || null_option)) || (known_string && known_null(1))
        {
            if input.is_nullish() {
                let value = self.fallback(3, root)?;
                return self.converted(Ok(value), root);
            }
            if input.scalar().and_then(Bson::as_string_bytes).is_none() {
                return self.converted(self.wrong_input(&input), root);
            }
            // A null format still leaves the earlier timezone null check.
            // Its single remaining use moves after the input checks for keys.
            if !known_null(1) {
                self.child(1, root)?;
            }
            return Ok(Value::null());
        }
        let timezone = self.child(1, root)?;
        let format = self.child(2, root)?;
        if input.is_nullish() {
            let value = self.fallback(3, root)?;
            return self.converted(Ok(value), root);
        }
        let Some(bytes) = input.scalar().and_then(Bson::as_string_bytes) else {
            return self.converted(self.wrong_input(&input), root);
        };
        if self.children[1].is_some() && timezone.is_nullish() {
            return Ok(Value::null());
        }
        if self.children[2].is_some() && format.is_nullish() {
            return Ok(Value::null());
        }
        let format = if self.children[2].is_some() {
            Some(self.format(&format, false)?)
        } else {
            None
        };
        let Some(zone) = self.parse_zone(Some(&timezone), false)? else {
            return Ok(Value::null());
        };
        self.converted(parse_date(bytes, format, &zone), root)
    }
}

fn typed_error(code: i32, field: &str, value: &Value) -> Result<Error> {
    let mut message = format!(
        "$dateFromString requires that '{field}' be a string, found: {} with value ",
        super::inspection::type_name(Some(value))
    )
    .into_bytes();
    bson_diagnostic::shared(&mut message, value, true)?;
    Ok(bytes_error(code, message))
}

fn parse_date(input: &[u8], format: Option<&[u8]>, zone: &TimeZone) -> Result<Value> {
    let failure = match mako_mongodb_calendar::from_string(input, format, zone) {
        Ok(milliseconds) => {
            return Value::from_bson(Bson::DateTime(DateTime::from_millis(milliseconds)));
        }
        Err(failure) => failure,
    };
    let message = match failure {
        ParseError::Diagnostics(diagnostics) => {
            let mut message = b"Error parsing date string '".to_vec();
            message.extend_from_slice(input);message.push(b'\'');
            for diagnostic in diagnostics {
                message.extend_from_slice(format!("; {}: ", diagnostic.position).as_bytes());
                if !diagnostic.warning && diagnostic.code == 0x202 {
                    message.extend_from_slice(b"passing a time zone identifier as part of the string is not allowed");
                } else { message.extend_from_slice(&diagnostic.message); }
                message.extend_from_slice(b" '");message.push(diagnostic.character);message.push(b'\'');
            }
            message
        }
        ParseError::Incomplete => {
            let mut message = b"an incomplete date/time string has been found, with elements missing: \"".to_vec();
            message.extend_from_slice(input);message.push(b'"');message
        }
        ParseError::OffsetConflict => b"you cannot pass in a date/time string with GMT offset together with a timezone argument".to_vec(),
        ParseError::AbbreviationConflict(name) => {
            let mut message = b"you cannot pass in a date/time string with time zone information ('".to_vec();
            message.extend_from_slice(&name);message.extend_from_slice(b"') together with a timezone argument");message
        }
        ParseError::TimezoneConflict => b"you cannot pass in a date/time string with time zone information and a timezone argument at the same time".to_vec(),
        ParseError::DurationOverflow => return Err(error(159, "Overflow casting from a lower-precision duration to a higher-precision duration")),
        ParseError::AdditionOverflow { microseconds, wrapped_total } => return Err(error(159, format!("Overflow while adding {microseconds}μs to {wrapped_total}μs"))),
        _ => return Err(Error::new(1, "InternalError", "calendar string parsing failed")),
    };
    Err(bytes_error(241, message))
}

fn error(code: i32, message: impl Into<String>) -> Error {
    bytes_error(code, message.into().into_bytes())
}

fn bytes_error(code: i32, message: Vec<u8>) -> Error {
    let name = match code {
        159 => "DurationOverflow",
        241 => "ConversionFailure",
        18535 => "Location18535",
        18536 => "Location18536",
        40485 => "Location40485",
        40517 => "Location40517",
        40540 => "Location40540",
        40541 => "Location40541",
        40542 => "Location40542",
        40684 => "Location40684",
        4997802 => "Location4997802",
        4997803 => "Location4997803",
        4997807 => "Location4997807",
        4997808 => "Location4997808",
        _ => unreachable!("date-string error code"),
    };
    Error::from_bytes(code, name, message)
}
