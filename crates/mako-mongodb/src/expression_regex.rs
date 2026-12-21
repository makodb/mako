//! Regex expressions retain compiled constant patterns and ordered validation.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;
use pcre2::bytes::{Regex, RegexBuilder};

#[derive(Clone)]
pub(crate) struct Function {
    name: &'static str,
    pub input: Expression,
    pub pattern: Expression,
    pub options: Option<Expression>,
    pub classic: bool,
    pub group_key: bool,
    constant: Option<Option<Regex>>,
}

impl Function {
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let name = match name {
            "$regexFind" => "$regexFind",
            "$regexFindAll" => "$regexFindAll",
            "$regexMatch" => "$regexMatch",
            _ => unreachable!("registered regex expression"),
        };
        let fields = value.as_document().ok_or_else(|| error(51103))?;
        let (mut input, mut pattern, mut options) = (None, None, None);
        for (name, value) in fields {
            match name.as_str() {
                Some("input") => input = Some(Expression::parse(value, context)?),
                Some("regex") => pattern = Some(Expression::parse(value, context)?),
                Some("options") => options = Some(Expression::parse(value, context)?),
                _ => return Err(error(31024)),
            }
        }
        Ok(Self {
            name,
            input: input.ok_or_else(|| error(31022))?,
            pattern: pattern.ok_or_else(|| error(31023))?,
            options,
            classic: true,
            group_key: false,
            constant: None,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.input = self.input.optimize_tracking(classic)?;
        self.pattern = self.pattern.optimize_tracking(classic)?;
        self.options = self
            .options
            .map(|v| v.optimize_tracking(classic))
            .transpose()?;
        if let Some(pattern) = constant(&self.pattern) {
            let options = self
                .options
                .as_ref()
                .map(constant)
                .unwrap_or(Some(Value::null()));
            if let Some(options) = options {
                self.constant = Some(classic_pattern(self.name, &pattern, &options)?);
            }
        }
        Ok(self)
    }

    pub fn validate_native(&self) -> Result<()> {
        if self.constant.is_some() && self.options.is_some() {
            if let Some(pattern) = constant(&self.pattern) {
                if pattern
                    .scalar()
                    .and_then(crate::legacy_value::regex)
                    .is_some_and(|(_, options)| !options.is_empty())
                {
                    return Err(named_error(self.name, 5073406).before_execution());
                }
            }
        }
        Ok(())
    }

    pub fn known_missing_initializer(&self) -> bool {
        // Native rewrites expose some null results before N conversion. A
        // constant pattern follows a different lowering path from a binding.
        if super::strings::known_null(&self.input) {
            return constant(&self.pattern).is_none()
                && !matches!(&self.pattern, Expression::Regex(function)
                    if function.known_null_result() && !function.known_missing_initializer())
                && (constant(&self.input).is_some()
                    || (!super::strings::known_null(&self.pattern)
                        && self.options.as_ref().is_none_or(|options|
                            !matches!(options, Expression::Constant(value) if value.is_nullish()))));
        }
        constant(&self.input)
            .is_some_and(|input| input.scalar().and_then(Bson::as_string_bytes).is_some())
            && !matches!(&self.pattern, Expression::UnaryMath(function)
                if function.known_null_result())
            && !matches!(&self.pattern, Expression::Regex(function)
                if function.known_null_result() && !function.known_missing_initializer())
            && super::strings::known_null(&self.pattern)
            && self.options.as_ref().is_some_and(|options| {
                constant(options).is_none()
                    && (constant(&self.pattern).is_some() || !super::strings::known_null(options))
            })
    }

    pub fn known_null_result(&self) -> bool {
        self.name == "$regexFind" && self.known_default_result()
    }

    pub fn known_default_result(&self) -> bool {
        super::strings::known_null(&self.input)
            || (super::strings::known_null(&self.pattern)
                && constant(&self.input)
                    .is_some_and(|input| input.scalar().and_then(Bson::as_string_bytes).is_some()))
    }

    fn no_match(&self) -> Value {
        match self.name {
            "$regexMatch" => Value::from_bson(Bson::Boolean(false)).unwrap(),
            "$regexFindAll" => Value::array(Vec::new()),
            _ => Value::null(),
        }
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic && super::strings::known_null(&self.input) {
            return Ok(self.no_match());
        }
        let input = self.input.eval(root, None)?.unwrap_or_else(Value::missing);
        if !self.classic
            && self.group_key
            && constant(&self.input).is_some()
            && !input.is_nullish()
            && input.scalar().and_then(Bson::as_string_bytes).is_none()
        {
            return Err(error(5073401));
        }
        let pattern = self
            .pattern
            .eval(root, None)?
            .unwrap_or_else(Value::missing);
        let options = if self.classic {
            Some(
                self.options
                    .as_ref()
                    .map(|v| v.eval(root, None))
                    .transpose()?
                    .flatten()
                    .unwrap_or_else(Value::missing),
            )
        } else {
            None
        };
        if !input.is_nullish() && input.scalar().and_then(Bson::as_string_bytes).is_none() {
            return Err(error(if self.classic { 51104 } else { 5073401 }));
        }
        if !self.classic && input.is_nullish() {
            return Ok(self.no_match());
        }
        let dynamic;
        let compiled = if let Some(compiled) = &self.constant {
            compiled.as_ref()
        } else if self.classic {
            dynamic = classic_pattern(self.name, &pattern, &options.unwrap())?;
            dynamic.as_ref()
        } else {
            if super::strings::known_null(&self.pattern)
                && (self.group_key
                    || constant(&self.input).is_some()
                    || constant(&self.pattern).is_none())
            {
                return Ok(self.no_match());
            }
            let options = self
                .options
                .as_ref()
                .map(|v| v.eval(root, None))
                .transpose()?;
            if pattern.is_missing() {
                return Ok(Value::missing());
            }
            dynamic = native_pattern(self.name, &pattern, options.as_ref().map(|v| v.as_ref()))?;
            dynamic.as_ref()
        };
        if input.is_nullish() {
            return Ok(self.no_match());
        }
        let Some(compiled) = compiled else {
            return Ok(self.no_match());
        };
        self.matches(
            compiled,
            input.scalar().and_then(Bson::as_string_bytes).unwrap(),
        )
    }

    fn matches(&self, regex: &Regex, input: &[u8]) -> Result<Value> {
        let mut locations = regex.capture_locations();
        // Validate once for repeated matches. Invalid BSON string bytes retain
        // the checked PCRE path and its existing error behavior.
        let utf8 = std::str::from_utf8(input).ok();
        let mut start = 0;
        let mut points = 0;
        let mut total = 0usize;
        let mut output = Vec::new();
        loop {
            let result = match utf8 {
                Some(input) => regex.captures_read_utf8_at(&mut locations, input, start),
                None => regex.captures_read_at(&mut locations, input, start),
            }
            .map_err(|failure| matching_error(self.name, self.classic, failure))?;
            let Some(found) = result else {
                break;
            };
            for index in 0..regex.captures_len() {
                if let Some((start, end)) = locations.get(index) {
                    let boundary = |at| input.get(at).is_none_or(|v| v & 0xc0 != 0x80);
                    if !boundary(start) || !boundary(end) {
                        return Err(error(12407700));
                    }
                }
            }
            if self.name == "$regexMatch" {
                return Value::from_bson(Bson::Boolean(true));
            }
            points += input[start..found.start()]
                .iter()
                .filter(|v| **v & 0xc0 != 0x80)
                .count();
            let captures = (1..regex.captures_len())
                .map(|index| match locations.get(index) {
                    Some((start, end)) => self.string(&input[start..end]),
                    None => Ok(Value::null()),
                })
                .collect::<Result<Vec<_>>>()?;
            let value = Value::object(vec![
                ("match".into(), self.string(found.as_bytes())?),
                ("idx".into(), Value::from_bson(Bson::Int32(points as i32))?),
                ("captures".into(), Value::array(captures)),
            ]);
            if self.name == "$regexFind" {
                return Ok(value);
            }
            total = total.saturating_add(value.expression_memory(self.classic));
            if total > 125 * 1024 * 1024 {
                return Err(error(if self.classic { 51151 } else { 5126606 }));
            }
            output.push(value);
            if found.as_bytes().is_empty() {
                if found.end() >= input.len() {
                    break;
                }
                start = found.end() + point_width(input[found.end()]);
                points += 1;
            } else {
                start = found.end();
                points += found
                    .as_bytes()
                    .iter()
                    .filter(|v| **v & 0xc0 != 0x80)
                    .count();
            }
            if start >= input.len() {
                break;
            }
        }
        Ok(if self.name == "$regexFindAll" {
            Value::array(output)
        } else {
            self.no_match()
        })
    }

    fn string(&self, value: &[u8]) -> Result<Value> {
        if self.classic && value.len() >= crate::MAX_BSON_BYTES {
            return Err(error(16493));
        }
        Value::from_bson(Bson::from_string_bytes(value.to_vec()))
    }
}

fn constant(value: &Expression) -> Option<Value> {
    match value {
        Expression::Constant(value) => Some(value.clone()),
        Expression::Remove => Some(Value::missing()),
        _ => None,
    }
}

fn classic_pattern(name: &str, pattern: &Value, options: &Value) -> Result<Option<Regex>> {
    if !pattern.is_nullish()
        && !pattern.scalar().is_some_and(|value| {
            value.as_string_bytes().is_some() || crate::legacy_value::is_regex(value)
        })
    {
        return Err(classic_error(name, 51105));
    }
    if !options.is_nullish() && options.scalar().and_then(Bson::as_string_bytes).is_none() {
        return Err(classic_error(name, 51106));
    }
    let mut flags = options
        .scalar()
        .and_then(Bson::as_string_bytes)
        .unwrap_or(b"");
    let text = match pattern.scalar().and_then(crate::legacy_value::regex) {
        Some((pattern, options_bytes)) => {
            if !options_bytes.is_empty() {
                if !options.is_nullish() {
                    return Err(classic_error(name, 51107));
                }
                flags = options_bytes;
            }
            Some(pattern)
        }
        None => pattern.scalar().and_then(Bson::as_string_bytes),
    };
    if text.is_some_and(|v| v.contains(&0)) {
        return Err(classic_error(name, 51109));
    }
    if flags.contains(&0) {
        return Err(classic_error(name, 51110));
    }
    text.map(|v| compile(name, v, flags, 51111)).transpose()
}

fn native_pattern(
    name: &str,
    pattern: &Value,
    options: Option<Option<&Value>>,
) -> Result<Option<Regex>> {
    // Native lowering can inline validation into the non-null branch while
    // retaining the outer options binding. Its evaluation is handled above.
    if matches!(pattern.scalar(), Some(Bson::Null)) {
        return Ok(None);
    }
    let literal = pattern.scalar().and_then(crate::legacy_value::regex);
    let text = if let Some(options) = options {
        let flags = match options {
            Some(value) if matches!(value.scalar(), Some(Bson::Null)) => b"".as_slice(),
            Some(value) => value
                .scalar()
                .and_then(Bson::as_string_bytes)
                .ok_or_else(|| error(5126603))?,
            None => return Err(named_error(name, 5073403)),
        };
        if flags.contains(&0) {
            return Err(error(5126604));
        }
        if !flags.is_empty() && literal.is_some_and(|(_, options)| !options.is_empty()) {
            return Err(named_error(name, 5126605));
        }
        let flags = if flags.is_empty() {
            literal.map(|(_, options)| options).unwrap_or(flags)
        } else {
            flags
        };
        if matches!(pattern.scalar(), Some(Bson::Null)) {
            return Ok(None);
        }
        let text = pattern
            .scalar()
            .and_then(Bson::as_string_bytes)
            .ok_or_else(|| named_error(name, 5073403))?;
        if text.contains(&0) {
            return Err(named_error(name, 5073403));
        }
        return compile(name, text, flags, 5073402).map(Some);
    } else {
        if matches!(pattern.scalar(), Some(Bson::Null)) {
            return Ok(None);
        }
        match literal {
            Some((pattern, _)) => pattern,
            None => pattern
                .scalar()
                .and_then(Bson::as_string_bytes)
                .ok_or_else(|| error(5126601))?,
        }
    };
    if text.contains(&0) {
        return Err(error(5126602));
    }
    compile(
        name,
        text,
        literal.map(|(_, options)| options).unwrap_or(b""),
        5073402,
    )
    .map(Some)
}

pub(super) fn replacement_pattern(pattern: &[u8], flags: &[u8]) -> Result<Regex> {
    compile("$replaceOne", pattern, flags, 51111)
}

pub(super) fn replacement_span(
    regex: &Regex,
    input: &[u8],
) -> Result<Option<std::ops::Range<usize>>> {
    let found = regex
        .find(input)
        .map_err(|e| matching_error("$replaceOne", true, e))?;
    Ok(found.map(|m| m.start()..m.end()))
}

fn compile(name: &str, pattern: &[u8], flags: &[u8], code: i32) -> Result<Regex> {
    let mut builder = RegexBuilder::new();
    builder.utf(true);
    for byte in flags {
        match byte {
            b'i' => {
                builder.caseless(true);
            }
            b'm' => {
                builder.multi_line(true);
            }
            b's' => {
                builder.dotall(true);
            }
            b'x' => {
                builder.extended(true);
            }
            b'u' => {}
            _ => {
                let context = if code == 51111 { name } else { "" };
                let mut message = format!("{context} invalid flag in regex options: ").into_bytes();
                message.push(*byte);
                return Err(Error::from_bytes(51108, "Location51108", message));
            }
        }
    }
    let failure = |message| {
        if code == 51111 {
            Error::new(
                code,
                "Location51111",
                format!("Invalid Regex in {name}: {message}"),
            )
        } else {
            Error::new(code, "Location5073402", format!("Invalid Regex: {message}"))
        }
    };
    let pattern = std::str::from_utf8(pattern)
        .map_err(|_| failure(crate::regex::invalid_utf8_message(pattern)))?;
    builder
        .build(pattern)
        .map_err(|error| failure(crate::regex::compile_message(error)))
}

fn classic_error(name: &str, code: i32) -> Error {
    let suffix = match code {
        51105 => " needs 'regex' to be of type string or regex",
        51106 => " needs 'options' to be of type string",
        51107 => ": found regex option(s) specified in both 'regex' and 'option' fields",
        51109 => ": regular expression cannot contain an embedded null byte",
        51110 => ": regular expression options cannot contain an embedded null byte",
        _ => unreachable!("classic pattern validation"),
    };
    let mut error = error(code);
    error.message = format!("{name}{suffix}").into_bytes();
    error
}

fn named_error(name: &str, code: i32) -> Error {
    let message = match code {
        5073403 => "error occurred while executing the regular expression",
        5073406 => "found regex options specified in both 'regex' and 'options' fields",
        5126605 => "regex options cannot be specified in both BSON RegEx and 'options' field",
        _ => unreachable!("named native regex error"),
    };
    let mut error = error(code);
    error.message = format!("{name}: {message}").into_bytes();
    error
}

fn matching_error(name: &str, classic: bool, failure: pcre2::Error) -> Error {
    if !classic {
        return named_error(name, 5073403);
    }
    let message = failure.to_string();
    let detail = message
        .strip_prefix("PCRE2: error matching: ")
        .unwrap_or(&message);
    Error::new(
        51156,
        "Location51156",
        format!("Error occurred while executing the regular expression in {name}. Result code: {detail}"),
    )
}

fn point_width(byte: u8) -> usize {
    if byte < 0x80 {
        1
    } else {
        byte.leading_ones() as usize
    }
}

fn error(code: i32) -> Error {
    macro_rules! names {
        ($($value:literal),* $(,)?) => {
            match code { $($value => concat!("Location", stringify!($value)),)*
                _ => unreachable!("registered regex expression error") }
        };
    }
    let name = names!(
        31022, 31023, 31024, 51103, 51104, 51105, 51106, 51107, 51108, 51109, 51110, 51111, 51151,
        51156, 16493, 12407700, 5073401, 5073402, 5073403, 5073406, 5126601, 5126602, 5126603,
        5126604, 5126605, 5126606
    );
    let message = if code == 12407700 {
        "regex match boundary falls inside a UTF-8 character"
    } else {
        "invalid regex expression argument or result"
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
    fn regex_matches_captured_bson_and_bindings() {
        for (index, line) in crate::test_fixture("expression_regex.tsv")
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
