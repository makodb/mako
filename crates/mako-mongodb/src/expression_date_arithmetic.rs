//! Calendar arithmetic preserves each executor's validation and binding order.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::{Bson, DateTime, Decimal128};
use mako_mongodb_calendar::{AddError, TimeZone, Unit};

pub(super) const NAMES: [&str; 4] = ["startDate", "unit", "amount", "timezone"];

#[derive(Clone)]
pub(crate) struct Function {
    pub children: [Option<Expression>; 4],
    pub classic: bool,
    pub group_key: bool,
    subtract: bool,
    unit: Option<Unit>,
    zone: Option<TimeZone>,
}

impl Function {
    pub fn name(&self) -> &'static str {
        if self.subtract {
            "$dateSubtract"
        } else {
            "$dateAdd"
        }
    }

    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let fields = value
            .as_document()
            .ok_or_else(|| error(5166400, format!("{name} expects an object as its argument")))?;
        let mut children = std::array::from_fn(|_| None);
        // Operand parsing follows the supplied BSON field order.
        for (key, value) in fields {
            let Some(index) = NAMES
                .iter()
                .position(|name| key.as_bytes() == name.as_bytes())
            else {
                let mut message = format!("Unrecognized argument to {name}: ").into_bytes();
                message.extend_from_slice(key.as_bytes());
                message.extend_from_slice(
                    b". Expected arguments are startDate, unit, amount, and optionally timezone.",
                );
                return Err(bytes_error(5166401, message));
            };
            children[index] = Some(Expression::parse(value, context)?);
        }
        if children[..3].iter().any(Option::is_none) {
            return Err(error(
                5166402,
                format!("{name} requires startDate, unit, and amount to be present"),
            ));
        }
        Ok(Self {
            children,
            classic: true,
            group_key: false,
            subtract: name == "$dateSubtract",
            unit: None,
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
            let expression = Expression::DateArithmetic(Box::new(self));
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
        Ok(Expression::DateArithmetic(Box::new(self)))
    }

    fn parse_unit(&self, value: &Value, classic: bool) -> Result<Unit> {
        let name = self.name();
        let Some(bytes) = value.scalar().and_then(Bson::as_string_bytes) else {
            return Err(if classic {
                error(
                    5439013,
                    format!(
                        "{name} requires 'unit' to be a string, but got {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(
                    7157905,
                    format!("{name} expects unit argument of type string"),
                )
            });
        };
        match time_unit(bytes) {
            Some(unit) => Ok(unit),
            None if classic => {
                let mut message = format!("{name} parameter 'unit' value parsing failed :: caused by :: unknown time unit value: ").into_bytes();
                message.extend_from_slice(bytes);
                Err(bytes_error(9, message))
            }
            _ => Err(error(7157906, format!("{name} expects a valid time unit"))),
        }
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
                        "timezone must evaluate to a string, found {}",
                        super::inspection::type_name(Some(value))
                    ),
                )
            } else {
                error(
                    7157902,
                    format!("{} expects timezone argument of type string", self.name()),
                )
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
                7157903,
                format!("{} expects a valid timezone", self.name()),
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
                5166403,
                format!(
                    "{} requires startDate to be convertible to a date",
                    self.name()
                ),
            )),
            _ => Err(error(
                7157904,
                format!(
                    "{} must have startDate argument convertable to date",
                    self.name()
                ),
            )),
        }
    }

    fn amount(&self, value: &Value) -> Result<i64> {
        let amount = match value.scalar() {
            Some(value) if self.subtract && !self.classic => {
                // SBE negates the original numeric type before its exact int64
                // conversion. Positive decimal/double 2^63 becomes valid here.
                let negated = match value {
                    Bson::Int32(value) => Some(Bson::Int64(-i64::from(*value))),
                    Bson::Int64(value) => value.checked_neg().map(Bson::Int64),
                    Bson::Double(value) => Some(Bson::Double(-value)),
                    Bson::Decimal128(value) => {
                        let mut bytes = value.bytes();
                        bytes[15] ^= 0x80;
                        Some(Bson::Decimal128(Decimal128::from_bytes(bytes)))
                    }
                    _ => None,
                };
                negated
                    .as_ref()
                    .map(crate::key::numeric_integer)
                    .transpose()?
                    .flatten()
            }
            Some(value) => crate::key::numeric_integer(value)?,
            None => None,
        };
        let amount = amount.ok_or_else(|| {
            if self.classic {
                error(
                    5166405,
                    format!("{} expects integer amount of time units", self.name()),
                )
            } else {
                error(
                    7157907,
                    format!("invalid {} 'amount' argument value", self.name()),
                )
            }
        })?;
        if self.subtract && self.classic {
            amount.checked_neg().ok_or_else(|| {
                error(
                    6045000,
                    format!("invalid $dateSubtract 'amount' parameter value: {amount}"),
                )
            })
        } else {
            Ok(amount)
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
        if !self.classic && self.known_null(0) {
            return Ok(Value::null());
        }
        let input = self.child(0, root)?;
        let unit;
        let zone;
        let amount;
        let milliseconds;
        if self.classic {
            if input.is_nullish() {
                return Ok(Value::null());
            }
            unit = if let Some(unit) = self.unit {
                unit
            } else {
                let value = self.child(1, root)?;
                if value.is_nullish() {
                    return Ok(Value::null());
                }
                self.parse_unit(&value, true)?
            };
            let value = self.child(2, root)?;
            if value.is_nullish() {
                return Ok(Value::null());
            }
            zone = match &self.zone {
                Some(zone) => Some(zone.clone()),
                None => self.parse_zone(Some(&self.child(3, root)?), true)?,
            };
            let Some(zone) = zone else {
                return Ok(Value::null());
            };
            milliseconds = self.date(&input)?;
            amount = self.amount(&value)?;
            return self.add(milliseconds, unit, amount, &zone);
        }
        let unit_value = self.child(1, root)?;
        // Native group keys can remove the amount binding when the earlier
        // unit is known null. The timezone binding still executes.
        let amount_value = if self.group_key && self.known_null(1) {
            Value::null()
        } else {
            self.child(2, root)?
        };
        let timezone = self.child(3, root)?;
        // SBE negates the BSON amount before validating any of the bound
        // arguments. Its date subtraction can overflow even though dates are
        // not valid amounts. Static type and null pruning can remove that use.
        let known_invalid = |index: usize, date: bool| {
            self.children[index]
                .as_ref()
                .is_some_and(|child| known_invalid_type(child, date))
        };
        let unused_conversion = known_invalid(0, true)
            || (self.group_key
                && (self.known_null(1)
                    || self.known_null(3)
                    || known_invalid(1, false)
                    || known_invalid(3, false)));
        if self.subtract
            && !unused_conversion
            && matches!(amount_value.scalar(), Some(Bson::DateTime(value)) if value.timestamp_millis() == i64::MIN)
        {
            return Err(error(15, "date overflow"));
        }
        if input.is_nullish()
            || unit_value.is_nullish()
            || amount_value.is_nullish()
            || (self.children[3].is_some() && timezone.is_nullish())
        {
            return Ok(Value::null());
        }
        zone = self.parse_zone(Some(&timezone), false)?;
        milliseconds = self.date(&input)?;
        unit = self.parse_unit(&unit_value, false)?;
        amount = self.amount(&amount_value)?;
        self.add(
            milliseconds,
            unit,
            amount,
            &zone.expect("non-null arithmetic timezone"),
        )
    }

    fn add(&self, milliseconds: i64, unit: Unit, amount: i64, zone: &TimeZone) -> Result<Value> {
        let result = add_millis(milliseconds, unit, amount, zone)?;
        Value::from_bson(Bson::DateTime(DateTime::from_millis(result)))
    }
}

pub(crate) fn time_unit(bytes: &[u8]) -> Option<Unit> {
    Some(match bytes {
        b"year" => Unit::Year,
        b"quarter" => Unit::Quarter,
        b"month" => Unit::Month,
        b"week" => Unit::Week,
        b"day" => Unit::Day,
        b"hour" => Unit::Hour,
        b"minute" => Unit::Minute,
        b"second" => Unit::Second,
        b"millisecond" => Unit::Millisecond,
        _ => return None,
    })
}

pub(crate) fn add_millis(
    milliseconds: i64,
    unit: Unit,
    amount: i64,
    zone: &TimeZone,
) -> Result<i64> {
    mako_mongodb_calendar::add_date(milliseconds, unit, amount, zone).map_err(|failure| {
        match failure {
            AddError::AmountOutOfRange => error(
                5976500,
                format!(
                    "invalid dateAdd 'amount' parameter value: {amount} {}",
                    unit_name(unit)
                ),
            ),
            AddError::DateOverflow => error(5166406, "dateAdd overflowed"),
            AddError::MillisecondOverflow {
                amount,
                wrapped_total,
            } => error(
                159,
                format!("Overflow while adding {amount}ms to {wrapped_total}ms"),
            ),
            AddError::Calendar => Error::new(1, "InternalError", "calendar date arithmetic failed"),
        }
    })
}

// Native comparison and boolean nodes expose their result types to the
// optimizer. Most value-producing builtins retain an unknown result type.
fn known_invalid_type(expression: &Expression, date: bool) -> bool {
    use super::control::Control;
    match expression {
        Expression::Constant(value) => {
            if date {
                !matches!(
                    value.scalar(),
                    Some(Bson::DateTime(_) | Bson::Timestamp(_) | Bson::ObjectId(_))
                )
            } else {
                value.scalar().and_then(Bson::as_string_bytes).is_none()
            }
        }
        Expression::Remove
        | Expression::Compare(..)
        | Expression::Inspect(
            super::inspection::Operator::IsArray | super::inspection::Operator::IsNumber,
            _,
        )
        | Expression::Control(Control::Boolean { .. } | Control::Not(_)) => true,
        Expression::Control(Control::Cond(parts)) => {
            known_invalid_type(&parts[1], date) && known_invalid_type(&parts[2], date)
        }
        Expression::Control(Control::Switch {
            branches, default, ..
        }) => {
            branches
                .iter()
                .all(|(_, branch)| known_invalid_type(branch, date))
                && default
                    .as_ref()
                    .is_some_and(|branch| known_invalid_type(branch, date))
        }
        _ => false,
    }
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

fn error(code: i32, message: impl Into<String>) -> Error {
    bytes_error(code, message.into().into_bytes())
}

fn bytes_error(code: i32, message: Vec<u8>) -> Error {
    let name = match code {
        9 => "FailedToParse",
        15 => "Overflow",
        159 => "DurationOverflow",
        40485 => "Location40485",
        40517 => "Location40517",
        5166400 => "Location5166400",
        5166401 => "Location5166401",
        5166402 => "Location5166402",
        5166403 => "Location5166403",
        5166405 => "Location5166405",
        5166406 => "Location5166406",
        5439013 => "Location5439013",
        5976500 => "Location5976500",
        6045000 => "Location6045000",
        7157902 => "Location7157902",
        7157903 => "Location7157903",
        7157904 => "Location7157904",
        7157905 => "Location7157905",
        7157906 => "Location7157906",
        7157907 => "Location7157907",
        _ => unreachable!("date arithmetic error code"),
    };
    Error::from_bytes(code, name, message)
}
