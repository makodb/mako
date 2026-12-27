//! User-defined accumulator expressions. Buffer a bounded batch of arguments
//! for the interpreter. Spill files contain only unfinalized BSON state.
use super::{Bson, Context, Data, Error, Expression, Result, Value};
use crate::{command::bson_type_name, expression::MAX_RESULT_BYTES, javascript};
use std::sync::Arc;

pub(super) struct Scripts {
    initialize: String,
    accumulate: String,
    merge: String,
    finalize: Option<String>,
}

fn body(name: &str, value: &Bson, context: &Context) -> Result<String> {
    match Expression::parse(value, context)?.optimize()? {
        Expression::Constant(value) => match value.data() {
            Data::Scalar(Bson::String(body) | Bson::JavaScriptCode(body)) => Ok(body.clone()),
            _ => Err(Error::new(
                4544702,
                "Location4544702",
                format!("$accumulator '{name}' must be a String or Code"),
            )),
        },
        _ => Err(Error::new(
            4544701,
            "Location4544701",
            format!("$accumulator '{name}' must be a constant expression"),
        )),
    }
}

impl Scripts {
    pub(super) fn describe(&self, init: Bson, args: Bson) -> Bson {
        let mut spec = bson::doc! {"init":&self.initialize, "initArgs":init,
        "accumulate":&self.accumulate, "accumulateArgs":args, "merge":&self.merge};
        if let Some(finalize) = &self.finalize {
            spec.insert("finalize", finalize);
        }
        spec.insert("lang", "js");
        Bson::Document(spec)
    }

    pub(super) fn parse(
        value: &Bson,
        context: &Context,
    ) -> Result<(Arc<Self>, Expression, Expression)> {
        let spec = value.as_document().ok_or_else(|| {
            Error::new(
                4544703,
                "Location4544703",
                format!(
                    "$accumulator expects an object as an argument; found: {}",
                    bson_type_name(value)
                ),
            )
        })?;
        let mut initialize = String::new();
        let mut accumulate = String::new();
        let mut merge = String::new();
        let mut finalize = None;
        let mut first = Expression::Constant(Value::array(Vec::new()));
        let mut input = None;
        for (key, v) in spec {
            match key.as_str() {
                Some("init") => initialize = body("init", v, context)?,
                Some("accumulate") => accumulate = body("accumulate", v, context)?,
                Some("merge") => merge = body("merge", v, context)?,
                Some("finalize") => finalize = Some(body("finalize", v, context)?),
                Some("initArgs") => first = Expression::parse(v, context)?,
                Some("accumulateArgs") => input = Some(Expression::parse(v, context)?),
                Some("lang") => match v.as_str() {
                    Some("js") => (),
                    Some(_) => {
                        return Err(Error::new(
                            4544705,
                            "Location4544705",
                            "$accumulator only supports lang: 'js'",
                        ))
                    }
                    None => {
                        return Err(Error::new(
                            4544704,
                            "Location4544704",
                            format!(
                                "$accumulator lang must be a string; found: {}",
                                bson_type_name(v)
                            ),
                        ))
                    }
                },
                _ => {
                    return Err(Error::from_bytes(
                        4544706,
                        "Location4544706",
                        [
                            b"$accumulator got an unexpected field: ".as_slice(),
                            key.as_bytes(),
                        ]
                        .concat(),
                    ))
                }
            }
        }
        for (item, name, code, location) in [
            (&initialize, "init", 4544707, "Location4544707"),
            (&accumulate, "accumulate", 4544708, "Location4544708"),
            (&merge, "merge", 4544709, "Location4544709"),
        ] {
            if item.is_empty() {
                return Err(Error::new(
                    code,
                    location,
                    format!("$accumulator missing required argument '{name}'"),
                ));
            }
        }
        let input = input.ok_or_else(|| {
            Error::new(
                4544710,
                "Location4544710",
                "$accumulator missing required argument 'accumulateArgs'",
            )
        })?;
        Ok((
            Arc::new(Self {
                initialize,
                accumulate,
                merge,
                finalize,
            }),
            first,
            input,
        ))
    }
}

fn arguments(value: Option<Value>, init: bool) -> Result<Value> {
    let value = value.unwrap_or_else(Value::missing);
    value.check_size(Some(MAX_RESULT_BYTES))?;
    if matches!(value.data(), Data::Array(_)) {
        return Ok(value);
    }
    let (code, name, field) = if init {
        (4544711, "Location4544711", "initArgs")
    } else {
        (4544712, "Location4544712", "accumulateArgs")
    };
    let mut message = format!("$accumulator {field} must evaluate to an array: ").into_bytes();
    crate::bson_diagnostic::shared(&mut message, &value, true)?;
    Err(Error::from_bytes(code, name, message))
}

pub(in super::super) struct Group {
    scripts: Arc<Scripts>,
    state: Value,
    pending: Vec<Value>,
    bytes: usize,
    merging: bool,
}

impl Group {
    pub(super) fn new(
        scripts: &Arc<Scripts>,
        initializer: &Expression,
        key: &Value,
    ) -> Result<Self> {
        let empty = Value::object(Vec::new());
        let root = if matches!(key.data(), Data::Object { .. }) {
            key
        } else {
            &empty
        };
        let init = arguments(initializer.evaluate(root, None)?, true)?;
        let Bson::Array(args) = init.materialize(MAX_RESULT_BYTES)? else {
            unreachable!()
        };
        let state = Value::from_bson(javascript::call(&scripts.initialize, &args)?)?;
        Ok(Self {
            scripts: scripts.clone(),
            state,
            pending: Vec::new(),
            bytes: 0,
            merging: false,
        })
    }

    pub(super) fn memory(&self) -> usize {
        std::mem::size_of::<Self>() + self.state.memory().saturating_add(self.bytes)
    }

    pub(super) fn add(&mut self, value: Option<Value>) -> Result<()> {
        self.push(arguments(value, false)?, false)
    }

    pub(super) fn merge(&mut self, value: &Value) -> Result<()> {
        self.push(value.clone(), true)
    }

    fn push(&mut self, value: Value, merging: bool) -> Result<()> {
        let size = value.memory().max(value.bytes());
        if !self.pending.is_empty()
            && (merging != self.merging
                || self.pending.len() >= 256
                || self.bytes.saturating_add(size) > 512 * 1024)
        {
            self.state = self.partial()?;
            self.pending.clear();
            self.bytes = 0;
        }
        self.merging = merging;
        self.bytes = self.bytes.saturating_add(size);
        self.pending.push(value);
        Ok(())
    }

    pub(super) fn partial(&self) -> Result<Value> {
        if self.pending.is_empty() {
            return Ok(self.state.clone());
        }
        let mut args = Vec::with_capacity(self.pending.len() + 1);
        args.push(self.state.materialize(MAX_RESULT_BYTES)?);
        for value in &self.pending {
            args.push(value.materialize(MAX_RESULT_BYTES)?);
        }
        let body = if self.merging {
            &self.scripts.merge
        } else {
            &self.scripts.accumulate
        };
        Value::from_bson(javascript::fold(body, &args, self.merging)?)
    }

    pub(super) fn value(self) -> Result<Value> {
        let state = self.partial()?;
        match self.scripts.finalize.as_deref() {
            Some(body) => Value::from_bson(javascript::call(
                body,
                &[state.materialize(MAX_RESULT_BYTES)?],
            )?),
            None => Ok(state),
        }
    }
}
