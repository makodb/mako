//! Internal reducer used by mapReduce. Values are consumed in reverse
//! arrival order. A large group can feed partial reductions back as input.
use super::{Bson, Context, Data, Error, Expression, Result, Value};
use crate::{bson_diagnostic, command::bson_type_name, expression::MAX_RESULT_BYTES, javascript};
use std::sync::Arc;

pub(super) fn parse(value: &Bson, context: &Context) -> Result<(Arc<str>, Expression)> {
    let spec = value.as_document().ok_or_else(|| {
        Error::new(
            31326,
            "Location31326",
            format!(
                "$_internalJsReduce requires a document argument, but found {}",
                bson_type_name(value)
            ),
        )
    })?;
    let mut function = None;
    let mut input = None;
    for (key, v) in spec {
        match key.as_str(){
            Some("eval")=>match v {
                Bson::String(text)|Bson::JavaScriptCode(text)=>function=Some(Arc::from(text.as_str())),
                _=>return Err(Error::new(31244,"Location31244",format!("$_internalJsReduce requires the 'eval' argument to be of type string, or code but found {}",bson_type_name(v)))),
            },
            Some("data")=>input=Some(Expression::parse(v,context)?),
            _=>{
                let mut message=b"Invalid argument specified to $_internalJsReduce: ".to_vec();
                message.extend_from_slice(key.as_bytes());
                message.extend_from_slice(b": ");
                bson_diagnostic::value(&mut message,v)?;
                return Err(Error::from_bytes(31243,"Location31243",message));
            }
        }
    }
    let (Some(body), Some(input)) = (function.as_ref(), input) else {
        let (field, code, name) = if function.is_none() {
            ("eval", 31245, "Location31245")
        } else {
            ("data", 31349, "Location31349")
        };
        let mut message =
            format!("$_internalJsReduce requires '{field}' argument, received input: ")
                .into_bytes();
        bson_diagnostic::document(&mut message, spec)?;
        return Err(Error::from_bytes(code, name, message));
    };
    Ok((Arc::clone(body), input))
}

pub(in super::super) struct Reducer {
    body: Arc<str>,
    key: Value,
    values: Vec<Value>,
    bytes: usize,
}

impl Reducer {
    pub(super) fn new(body: Arc<str>) -> Self {
        Self {
            body,
            key: Value::null(),
            values: Vec::new(),
            bytes: 0,
        }
    }

    pub(super) fn memory(&self) -> usize {
        self.bytes
            .saturating_add(self.key.memory())
            .saturating_add(std::mem::size_of::<Self>())
    }

    pub(super) fn add(&mut self, value: Option<&Value>) -> Result<()> {
        let Some(pair) = value.filter(|v| !v.is_missing()) else {
            return Ok(());
        };
        let Some(fields) = pair.fields() else {
            let kind = match pair.data() {
                Data::Array(_) => "array",
                Data::Scalar(v) => bson_type_name(v),
                _ => "missing",
            };
            return Err(Error::new(
                31242,
                "Location31242",
                format!("$_internalJsReduce requires a document argument, but found {kind}"),
            ));
        };
        let (2, Some(key), Some(v)) = (fields.len(), pair.get("k"), pair.get("v")) else {
            pair.check_size(Some(MAX_RESULT_BYTES))?;
            let mut message=b"$_internalJsReduce requires the 'data' argument to have a 'k' and 'v' field. Instead found".to_vec();
            bson_diagnostic::shared(&mut message, pair, true)?;
            return Err(Error::from_bytes(31251, "Location31251", message));
        };
        self.key = key.clone();
        self.bytes = self.bytes.saturating_add(v.memory().max(v.bytes()));
        self.values.push(v.clone());
        if self.bytes > MAX_RESULT_BYTES && self.values.len() > 1 {
            let reduced = self.value()?;
            self.bytes = reduced.memory().max(reduced.bytes());
            self.values.clear();
            self.values.push(reduced);
        }
        Ok(())
    }

    pub(super) fn value(&self) -> Result<Value> {
        if self.values.is_empty() {
            return Ok(Value::null());
        }
        let key = self.key.materialize(MAX_RESULT_BYTES)?;
        let mut input = Vec::with_capacity(self.values.len());
        let mut size = self.key.bytes();
        for value in self.values.iter().rev() {
            size = size.saturating_add(value.bytes());
            if size > 2 * MAX_RESULT_BYTES {
                return Err(Error::new(
                    10334,
                    "BSONObjectTooLarge",
                    "MapReduce values exceed the BSON intermediate result limit",
                ));
            }
            input.push(value.materialize(MAX_RESULT_BYTES)?);
        }
        Value::from_bson(javascript::call(&self.body, &[key, Bson::Array(input)])?)
    }

    pub(super) fn partial(&self) -> Result<Value> {
        if self.values.is_empty() {
            return Ok(Value::null());
        }
        Ok(Value::object(vec![
            ("k".into(), self.key.clone()),
            ("v".into(), self.value()?),
        ]))
    }
}
