//! Typed conversions retain ordered validation and lazy fallback expressions.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::{doc, Bson};

#[path = "expression_cast_value.rs"]
mod conversion;

#[derive(Clone)]
pub(crate) struct Function {
    pub input: Expression,
    pub target: Expression,
    pub format: Option<Expression>,
    pub on_error: Option<Expression>,
    pub on_null: Option<Expression>,
}

impl Function {
    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        if name != "$convert" {
            let values = match value {
                Bson::Array(values) => values.as_slice(),
                value => std::slice::from_ref(value),
            };
            let [input]: [Expression; 1] = values
                .iter()
                .map(|v| Expression::parse(v, context))
                .collect::<Result<Vec<_>>>()?
                .try_into()
                .map_err(|_| {
                    failure(
                        50723,
                        format!("{name} requires a single argument, got {}", values.len()),
                    )
                })?;
            let target = match name {
                "$toBool" => "bool",
                "$toInt" => "int",
                "$toLong" => "long",
                "$toDouble" => "double",
                "$toDecimal" => "decimal",
                "$toString" => "string",
                "$toDate" => "date",
                "$toObjectId" => "objectId",
                "$toUUID" => "binData",
                _ => unreachable!("registered conversion alias"),
            };
            let target = if name == "$toUUID" {
                Value::from_document(doc! {"type":target,"subtype":4})?
            } else {
                Value::from_bson(Bson::String(target.into()))?
            };
            let format = match name {
                "$toString" => Some("auto"),
                "$toUUID" => Some("uuid"),
                _ => None,
            }
            .map(|value| {
                Expression::Constant(Value::from_bson(Bson::String(value.into())).unwrap())
            });
            return Ok(Self {
                input,
                target: Expression::Constant(target),
                format,
                on_error: None,
                on_null: None,
            });
        }
        let fields = value.as_document().ok_or_else(|| {
            failure(
                9,
                format!(
                    "$convert expects an object of named arguments but found: {}",
                    crate::command::bson_type_name(value)
                ),
            )
        })?;
        let (mut input, mut target, mut format, mut on_error, mut on_null) =
            (None, None, None, None, None);
        for (name, value) in fields {
            let slot = match name.as_str() {
                Some("input") => &mut input,
                Some("to") => &mut target,
                Some("format") => &mut format,
                Some("onError") => &mut on_error,
                Some("onNull") => &mut on_null,
                _ => {
                    return Err(failure(
                        9,
                        format!("$convert found an unknown argument: {name}"),
                    ))
                }
            };
            *slot = Some(Expression::parse(value, context)?);
        }
        Ok(Self {
            input: input.ok_or_else(|| failure(9, "Missing 'input' parameter to $convert"))?,
            target: target.ok_or_else(|| failure(9, "Missing 'to' parameter to $convert"))?,
            format,
            on_error,
            on_null,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.input = self.input.optimize_tracking(classic)?;
        self.target = self.target.optimize_tracking(classic)?;
        self.format = self
            .format
            .map(|v| v.optimize_tracking(classic))
            .transpose()?;
        self.on_error = self
            .on_error
            .map(|v| v.optimize_tracking(classic))
            .transpose()?;
        self.on_null = self
            .on_null
            .map(|v| v.optimize_tracking(classic))
            .transpose()?;
        Ok(self)
    }

    pub fn is_constant(&self) -> bool {
        self.input.is_constant()
            && self.target.is_constant()
            && [&self.format, &self.on_error, &self.on_null]
                .iter()
                .all(|v| v.as_ref().is_none_or(Expression::is_constant))
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        let target = self.target.eval(root, None)?.unwrap_or_else(Value::missing);
        let input = self.input.eval(root, None)?.unwrap_or_else(Value::missing);
        let format = self
            .format
            .as_ref()
            .map(|v| v.eval(root, None))
            .transpose()?
            .flatten()
            .unwrap_or_else(Value::missing);
        let target = conversion::target(&target)?;
        if input.is_nullish() {
            return self
                .on_null
                .as_ref()
                .map_or_else(|| Ok(Some(Value::null())), |v| v.eval(root, None));
        }
        let Some(target) = target else {
            return Ok(Some(Value::null()));
        };
        let format = conversion::format(&format)?;
        match conversion::convert(&input, target, format) {
            Err(failure) if failure.code == 241 && self.on_error.is_some() => {
                self.on_error.as_ref().unwrap().eval(root, None)
            }
            result => result.map(Some),
        }
    }
}

fn error(code: i32) -> Error {
    failure(
        code,
        match code {
            4341106 => "In $convert, numeric 'subtype' argument is not an integer",
            13016800 => "$convert to BinData subtype ByteArrayDeprecated (2) is not allowed",
            13016801 => "$convert to BinData subtype Encrypt (6) is not allowed",
            12910300 => "$convert to BinData subtype Column (7) is not allowed",
            _ => "invalid conversion argument or value",
        },
    )
}

fn failure(code: i32, message: impl Into<String>) -> Error {
    let name = match code {
        159 => "DurationOverflow",
        9 => "FailedToParse",
        241 => "ConversionFailure",
        2 => "BadValue",
        50723 => "Location50723",
        4341114 => "Location4341114",
        4341125 => "Location4341125",
        4341115 => "Location4341115",
        4341106 => "Location4341106",
        4341107 => "Location4341107",
        4341108 => "Location4341108",
        13016800 => "Location13016800",
        13016801 => "Location13016801",
        12910300 => "Location12910300",
        13016802 => "Location13016802",
        _ => unreachable!("registered conversion error"),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(hex: &str) -> bson::Document {
        let bytes: Vec<_> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn conversions_match_captured_bson_and_error_phases() {
        for (index, line) in include_str!("../tests/fixtures/expression_cast.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let columns: Vec<_> = line.split('\t').collect();
            let root = Value::from_document(decode(columns[0])).unwrap();
            let result = (|| -> Result<bson::Document> {
                let expression =
                    Expression::parse(decode(columns[1]).get("r").unwrap(), &Context::default())?;
                let mut classic = columns[2] == "aggregate";
                let mut expression = expression.optimize_for_group(&mut classic)?;
                if !classic {
                    expression.validate_native_constants()?;
                }
                expression.configure_group_execution(classic);
                if columns[2] == "group_key" {
                    expression.configure_group_key();
                }
                let value = expression.evaluate(&root, None)?;
                let mut output = bson::Document::new();
                if let Some(value) = value {
                    output.insert("r", value.materialize(crate::MAX_BSON_BYTES)?);
                } else if columns[2] != "aggregate" {
                    output.insert("r", Bson::Null);
                }
                Ok(output)
            })();
            if let Some(code) = columns[3].strip_prefix("error:") {
                assert_eq!(
                    result.as_ref().err().map(|error| error.code),
                    Some(code.parse::<i32>().unwrap()),
                    "fixture {index}: {line}, result {result:?}"
                );
            } else {
                assert_eq!(
                    crate::codec::encode(&result.unwrap()).unwrap(),
                    crate::codec::encode(&decode(columns[3])).unwrap(),
                    "fixture {index}: {line}"
                );
            }
        }
    }
}
