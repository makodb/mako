//! $function parses a constant body and a dynamic argument expression.
//! Compilation is deferred until a document actually reaches the function.
use super::{Context, Expression, Scope, MAX_RESULT_BYTES};
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Function {
    pub body: String,
    pub args: Expression,
    pub emit: bool,
}

impl Function {
    pub fn parse(value: &Bson, context: &Context) -> Result<Self> {
        let spec = value.as_document().ok_or_else(|| {
            Error::new(
                31260,
                "Location31260",
                format!(
                    "$function requires an object as an argument, found: {}",
                    bson_type_name(value)
                ),
            )
        })?;
        let body = spec.get("body").ok_or_else(|| {
            Error::new(
                31261,
                "Location31261",
                "The body function must be specified.",
            )
        })?;
        let body = match Expression::parse(body, context)? {
            Expression::Constant(value) => match value.data() {
                Data::Scalar(Bson::String(text) | Bson::JavaScriptCode(text)) => Some(text.clone()),
                _ => None,
            },
            Expression::Object { fields, .. } if fields.is_empty() => None,
            _ => {
                return Err(Error::new(
                    31432,
                    "Location31432",
                    "The body function must be a constant expression",
                ))
            }
        }
        .ok_or_else(|| {
            Error::new(
                31262,
                "Location31262",
                "The body function must evaluate to type string or code",
            )
        })?;
        let args = spec.get("args").ok_or_else(|| {
            Error::new(31263, "Location31263", "The args field must be specified.")
        })?;
        let args = Expression::parse(args, context)?;
        let lang = spec.get("lang").ok_or_else(|| {
            Error::new(31418, "Location31418", "The lang field must be specified.")
        })?;
        if lang.as_str() != Some("js") {
            return Err(Error::new(
                31419,
                "Location31419",
                "Currently the only supported language specifier is 'js'.",
            ));
        }
        Ok(Self {
            body,
            args,
            emit: false,
        })
    }

    pub fn parse_emit(value: &Bson, context: &Context) -> Result<Self> {
        let spec = value.as_document().ok_or_else(|| {
            Error::new(
                31221,
                "Location31221",
                format!(
                    "$_internalJsEmit requires an object as an argument, found: {}",
                    bson_type_name(value)
                ),
            )
        })?;
        let body = spec.get("eval").ok_or_else(|| {
            Error::new(
                31222,
                "Location31222",
                "The map function must be specified.",
            )
        })?;
        let (Bson::String(body) | Bson::JavaScriptCode(body)) = body else {
            return Err(Error::new(
                31224,
                "Location31224",
                "The map function must be of type string or code",
            ));
        };
        let this = spec.get("this").ok_or_else(|| {
            Error::new(
                31223,
                "Location31223",
                "$_internalJsEmit requires 'this' to be specified",
            )
        })?;
        Ok(Self {
            body: body.clone(),
            args: Expression::parse(this, context)?,
            emit: true,
        })
    }

    pub(super) fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let args = self.args.eval(root, None)?;
        if self.emit {
            let Some(receiver) = args.filter(|v| v.fields().is_some()) else {
                return Err(Error::new(
                    31225,
                    "Location31225",
                    "'this' must be an object.",
                ));
            };
            let Bson::Document(doc) = receiver.materialize(MAX_RESULT_BYTES)? else {
                unreachable!()
            };
            return Value::from_bson(crate::javascript::emit(&self.body, &doc)?);
        }
        let Some(args) = args.filter(|v| matches!(v.data(), Data::Array(_))) else {
            return Err(Error::new(
                31266,
                "Location31266",
                "The args field must be of type array",
            ));
        };
        let Bson::Array(values) = args.materialize(MAX_RESULT_BYTES)? else {
            unreachable!()
        };
        Value::from_bson(crate::javascript::call(&self.body, &values)?)
    }
}
