//! Private tagged arrays keep object keys and BSON-only types out of the
//! interpreter's source text. The JS adapter copies its result into dense
//! arrays before Rust reads it, including values produced by accessors.
use super::{engine_error, failure};
use crate::error::{Error, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use bson::{oid::ObjectId, Binary, Bson, DateTime, Document, Regex, Timestamp};
use rquickjs::{Array, Ctx, IntoJs, Value};

const DEPTH: usize = 150;

fn packet<'js>(ctx: &Ctx<'js>, tag: &str) -> Result<Array<'js>> {
    let array = Array::new(ctx.clone()).map_err(engine_error)?;
    // Do not run user-installed Array.prototype setters during conversion.
    array
        .as_object()
        .set_prototype(None)
        .map_err(engine_error)?;
    array.set(0, tag).map_err(engine_error)?;
    Ok(array)
}

fn tagged<'js>(ctx: &Ctx<'js>, tag: &str, value: impl IntoJs<'js>) -> Result<Value<'js>> {
    let array = packet(ctx, tag)?;
    array.set(1, value).map_err(engine_error)?;
    Ok(array.into_value())
}

pub(super) fn arguments<'js>(ctx: &Ctx<'js>, values: &[Bson]) -> Result<Value<'js>> {
    array(ctx, values, 0)
}

fn array<'js>(ctx: &Ctx<'js>, values: &[Bson], depth: usize) -> Result<Value<'js>> {
    let list = packet(ctx, "array")?;
    for (i, item) in values.iter().enumerate() {
        list.set(i + 1, input(ctx, item, depth + 1)?)
            .map_err(engine_error)?;
    }
    Ok(list.into_value())
}

pub(super) fn object<'js>(ctx: &Ctx<'js>, doc: Option<&Document>) -> Result<Value<'js>> {
    document(ctx, doc, 0)
}

fn document<'js>(ctx: &Ctx<'js>, doc: Option<&Document>, depth: usize) -> Result<Value<'js>> {
    let data = packet(ctx, "object")?;
    if let Some(doc) = doc {
        for (i, (field, item)) in doc.iter().enumerate() {
            let key = field
                .as_str()
                .ok_or_else(|| failure("Invalid UTF-8 field name"))?;
            data.set(i * 2 + 1, key).map_err(engine_error)?;
            data.set(i * 2 + 2, input(ctx, item, depth + 1)?)
                .map_err(engine_error)?;
        }
    }
    Ok(data.into_value())
}

fn input<'js>(ctx: &Ctx<'js>, value: &Bson, depth: usize) -> Result<Value<'js>> {
    if depth > DEPTH {
        return Err(depth_limit());
    }
    match value {
        Bson::Array(list) => array(ctx, list, depth),
        Bson::Document(doc) => document(ctx, Some(doc), depth),
        Bson::Null => Ok(Value::new_null(ctx.clone())),
        Bson::Undefined => Ok(Value::new_undefined(ctx.clone())),
        Bson::Boolean(x) => Ok(Value::new_bool(ctx.clone(), *x)),
        Bson::Int32(x) => tagged(ctx, "int", *x),
        Bson::Double(x) => Ok(Value::new_number(ctx.clone(), *x)),
        Bson::String(x) | Bson::Symbol(x) => x.as_str().into_js(ctx).map_err(engine_error),
        Bson::JavaScriptCode(code) => tagged(ctx, "code", code.as_str()),
        Bson::Int64(x) => tagged(ctx, "long", x.to_string()),
        Bson::Decimal128(x) => tagged(ctx, "decimal", x.to_string()),
        Bson::ObjectId(x) => tagged(ctx, "oid", x.to_hex()),
        Bson::DateTime(x) => tagged(ctx, "date", x.timestamp_millis() as f64),
        Bson::Timestamp(x) => {
            let data = packet(ctx, "timestamp")?;
            data.set(1, x.time).map_err(engine_error)?;
            data.set(2, x.increment).map_err(engine_error)?;
            Ok(data.into_value())
        }
        Bson::Binary(x) => {
            let data = packet(ctx, "binary")?;
            data.set(1, u8::from(x.subtype)).map_err(engine_error)?;
            data.set(2, STANDARD.encode(&x.bytes))
                .map_err(engine_error)?;
            Ok(data.into_value())
        }
        Bson::RegularExpression(x) => {
            let data = packet(ctx, "regex")?;
            data.set(1, x.pattern.as_str()).map_err(engine_error)?;
            data.set(2, x.options.as_str()).map_err(engine_error)?;
            Ok(data.into_value())
        }
        Bson::MinKey => Ok(packet(ctx, "min")?.into_value()),
        Bson::MaxKey => Ok(packet(ctx, "max")?.into_value()),
        _ => Err(Error::bad_value("unsupported BSON type in JavaScript")),
    }
}

fn depth_limit() -> Error {
    Error::new(
        17279,
        "Location17279",
        "Exceeded depth limit of 150 when converting js object to BSON. Do you have a cycle?",
    )
}

fn overflow() -> Error {
    Error::new(
        10334,
        "BSONObjectTooLarge",
        "JavaScript output exceeds the BSON result limit",
    )
}

struct Budget(usize);

impl Budget {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.0 = self.0.checked_sub(bytes).ok_or_else(overflow)?;
        Ok(())
    }

    fn string(&mut self, value: rquickjs::String<'_>) -> Result<String> {
        let bytes = value.to_cstring().map_err(engine_error)?;
        self.charge(bytes.len())?;
        String::from_utf8(bytes.as_bytes().to_vec()).map_err(|_| failure("Invalid UTF-8 string"))
    }

    fn text(&mut self, data: &Array<'_>, index: usize) -> Result<String> {
        self.string(data.get(index).map_err(engine_error)?)
    }

    fn output(&mut self, value: Value<'_>, depth: usize) -> Result<Bson> {
        self.charge(4)?;
        if depth > DEPTH {
            return Err(depth_limit());
        }
        if let Some(number) = value.as_number() {
            return Ok(Bson::Double(number));
        }
        if let Some(boolean) = value.as_bool() {
            return Ok(Bson::Boolean(boolean));
        }
        if value.is_null() || value.is_undefined() {
            return Ok(Bson::Null);
        }
        if let Some(s) = value.as_string() {
            return self.string(s.clone()).map(Bson::String);
        }
        let data = value
            .as_array()
            .ok_or_else(|| failure("Invalid JavaScript result"))?;
        let tag = self.text(data, 0)?;
        Ok(match tag.as_str() {
            "array" => {
                let mut values = Vec::new();
                for i in 1..data.len() {
                    values.push(self.output(data.get(i).map_err(engine_error)?, depth + 1)?);
                }
                Bson::Array(values)
            }
            "object" => {
                let mut doc = Document::new();
                for i in (1..data.len()).step_by(2) {
                    let field = self.text(data, i)?;
                    if field.contains('\0') {
                        return Err(Error::bad_value("Field names cannot contain NUL bytes"));
                    }
                    let child = self.output(data.get(i + 1).map_err(engine_error)?, depth + 1)?;
                    doc.insert(field, child);
                }
                Bson::Document(doc)
            }
            "int" => Bson::Int32(data.get(1).map_err(engine_error)?),
            "long" => Bson::Int64(
                self.text(data, 1)?
                    .parse()
                    .map_err(|_| failure("Invalid NumberLong"))?,
            ),
            "decimal" => Bson::Decimal128(
                self.text(data, 1)?
                    .parse()
                    .map_err(|_| failure("Invalid NumberDecimal"))?,
            ),
            "date" => Bson::DateTime(DateTime::from_millis(
                data.get::<f64>(1).map_err(engine_error)? as i64,
            )),
            "code" => Bson::JavaScriptCode(self.text(data, 1)?),
            "regex" => Bson::RegularExpression(Regex {
                pattern: self.text(data, 1)?,
                options: self.text(data, 2)?,
            }),
            "oid" => Bson::ObjectId(
                ObjectId::parse_str(self.text(data, 1)?)
                    .map_err(|_| failure("Invalid ObjectId"))?,
            ),
            "timestamp" => Bson::Timestamp(Timestamp {
                time: data.get(1).map_err(engine_error)?,
                increment: data.get(2).map_err(engine_error)?,
            }),
            "binary" => Bson::Binary(Binary {
                subtype: data.get::<u8>(1).map_err(engine_error)?.into(),
                bytes: STANDARD
                    .decode(self.text(data, 2)?)
                    .map_err(|_| failure("Invalid BinData"))?,
            }),
            "min" => Bson::MinKey,
            "max" => Bson::MaxKey,
            _ => return Err(failure("Invalid JavaScript result")),
        })
    }
}

pub(super) fn reply(packet: Array<'_>) -> Result<Bson> {
    let mut budget = Budget(crate::expression::MAX_RESULT_BYTES);
    let code: i32 = packet.get(0).map_err(engine_error)?;
    match code {
        0 => budget.output(packet.get(1).map_err(engine_error)?, 0),
        2 => Err(Error::bad_value(budget.text(&packet, 1)?)),
        8 => Err(Error::new(8, "UnknownError", budget.text(&packet, 1)?)),
        31220 => Err(Error::new(31220, "Location31220", budget.text(&packet, 1)?)),
        17279 => Err(depth_limit()),
        10334 => Err(overflow()),
        _ => Err(failure(budget.text(&packet, 1)?)),
    }
}
