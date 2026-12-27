//! Parsed query predicates shared by reads and writes. Parsing visits every
//! branch before execution, including branches that could short-circuit.
use crate::compare::{compare, is_nan, rank};
use crate::error::{Error, Result};
use crate::expression::{Context, Expression as Computation};
use crate::expression_value::Value;
use crate::key::numeric_integer;
use crate::predicate::{Bits, Modulo, Types};
use crate::regex::Regex;
use crate::value_view::{DocumentView, ValueView};
use bson::{Bson, Document};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

#[path = "query_bounds.rs"]
pub(crate) mod bounds;
#[path = "query_cache.rs"]
mod cache;
#[path = "query_clustered.rs"]
pub(crate) mod clustered;
#[path = "query_diagnostic.rs"]
mod diagnostic;
#[path = "query_explain.rs"]
mod explain;
#[path = "query_explain_index.rs"]
mod explain_index;
pub(crate) use diagnostic::{PlanContext, ProjectionSpec};
#[path = "query_membership.rs"]
mod membership;
#[path = "query_near.rs"]
mod near;
#[path = "query_partial_implication.rs"]
mod partial_implication;
#[path = "query_paths.rs"]
mod paths;
#[path = "query_point.rs"]
mod point;
#[path = "query_redaction.rs"]
mod redaction;
#[path = "query_secondary.rs"]
mod secondary;
#[path = "query_secondary_assignments.rs"]
mod secondary_assignments;
#[path = "query_secondary_filter.rs"]
mod secondary_filter;
#[path = "query_secondary_trials.rs"]
mod secondary_trials;
#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
#[path = "query_text.rs"]
mod text;
#[path = "query_wildcard.rs"]
mod wildcard;
pub(crate) use wildcard::Access as WildcardAccess;

#[derive(Clone)]
pub(crate) struct Query {
    root: Expression,
    // Aggregation's legacy identifier shortcut also depends on the original
    // filter shape. Split or renamed matches use a serialized predicate.
    pub literal_id: bool,
    // Keep parse-time expression compatibility after predicate folding.
    classic_group: bool,
}

#[derive(Clone)]
pub(crate) struct ElementMatcher {
    condition: Condition,
}

#[derive(Clone, Copy)]
enum ParseMode<'a> {
    Query(&'a Context),
    Catalog(&'a Context),
    CatalogNested(bool),
    Nested,
    Upsert,
    Restricted,
    Partial,
    ArrayFilter,
}

impl ParseMode<'_> {
    fn validator(self) -> bool {
        match self {
            Self::Catalog(context) => context.is_validator(),
            Self::CatalogNested(validator) => validator,
            _ => false,
        }
    }

    fn nested(self) -> Self {
        match self {
            Self::Query(_) | Self::Upsert => Self::Nested,
            Self::Catalog(context) => Self::CatalogNested(context.is_validator()),
            other => other,
        }
    }
}

pub(crate) struct ArrayFilter {
    root: Expression,
}

impl ArrayFilter {
    pub fn parse_all(values: &[Bson]) -> Result<BTreeMap<bson::FieldName, Self>> {
        let mut filters = BTreeMap::new();
        for value in values {
            if matches!(value, Bson::Null) {
                continue;
            }
            let document = value
                .as_document()
                .ok_or_else(|| Error::new(14, "TypeMismatch", "array filter must be an object"))?;
            let root = parse_expression(document, 0, ParseMode::ArrayFilter)?;
            let mut name = None;
            root.filter_identifier(&mut name)?;
            let name = name.ok_or_else(|| {
                Error::new(
                    9,
                    "FailedToParse",
                    "Cannot use an expression without a top-level field name in arrayFilters",
                )
            })?;
            if !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                || !name.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                return Err(Error::bad_value("invalid array filter identifier"));
            }
            if filters.insert(name.to_owned(), Self { root }).is_some() {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "duplicate array filter identifier",
                ));
            }
        }
        Ok(filters)
    }

    pub fn matches(&self, value: &Bson) -> Result<bool> {
        self.root.matches_binding(value)
    }
}

pub(crate) struct PullMatcher {
    condition: PullKind,
}

enum PullKind {
    Literal(Bson),
    Object(Expression),
    Value(Condition),
}

impl PullMatcher {
    pub fn parse(value: &Bson) -> Result<Self> {
        let condition = match value {
            Bson::Document(document) => {
                let value_operator = document.keys().next().is_some_and(|name| {
                    matches!(
                        name.as_str(),
                        Some("$eq")
                            | Some("$ne")
                            | Some("$lt")
                            | Some("$lte")
                            | Some("$gt")
                            | Some("$gte")
                            | Some("$in")
                            | Some("$nin")
                            | Some("$all")
                            | Some("$exists")
                            | Some("$type")
                            | Some("$mod")
                            | Some("$size")
                            | Some("$elemMatch")
                            | Some("$regex")
                            | Some("$options")
                            | Some("$bitsAllSet")
                            | Some("$bitsAllClear")
                            | Some("$bitsAnySet")
                            | Some("$bitsAnyClear")
                            | Some("$geoWithin")
                            | Some("$within")
                            | Some("$geoIntersects")
                            | Some("$near")
                            | Some("$nearSphere")
                    )
                });
                if value_operator {
                    PullKind::Value(parse_condition(value, 0, ParseMode::Restricted, "")?)
                } else {
                    PullKind::Object(parse_expression(document, 0, ParseMode::Restricted)?)
                }
            }
            value if crate::legacy_value::is_regex(value) => {
                PullKind::Value(parse_condition(value, 0, ParseMode::Restricted, "")?)
            }
            value => PullKind::Literal(value.clone()),
        };
        Ok(Self { condition })
    }

    pub fn matches(&self, value: &Bson) -> Result<bool> {
        match &self.condition {
            PullKind::Literal(operand) => Ok(compare(value, operand)? == Ordering::Equal),
            PullKind::Object(expression) => match value {
                Bson::Document(document) => expression.matches(document.into()),
                _ => Ok(false),
            },
            PullKind::Value(condition) => condition.matches_value(ValueView::Bson(value)),
        }
    }
}

impl ElementMatcher {
    pub fn parse(document: &Document) -> Result<Self> {
        let expression = bson::doc! { "$elemMatch": document.clone() };
        let Condition::And(mut conditions) =
            parse_operators(&expression, 0, ParseMode::Nested, "")?
        else {
            unreachable!()
        };
        Ok(Self {
            condition: conditions.pop().unwrap(),
        })
    }

    pub fn first<'a>(&self, values: &'a [Value]) -> Result<Option<&'a Value>> {
        for value in values {
            if self.condition.matches_element(ValueView::Shared(value))? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
}

#[derive(Clone)]
enum Expression {
    And(Vec<Expression>),
    Or(Vec<Expression>),
    Nor(Vec<Expression>),
    Field(Arc<[bson::FieldName]>, Condition),
    Computed(Computation),
    Where(Arc<str>),
    Text(Arc<crate::text_search::Request>),
    Schema(Arc<crate::collection_validator::schema::Schema>),
    Always(bool),
}

#[derive(Clone)]
enum Condition {
    And(Vec<Condition>),
    Not(Box<Condition>),
    Compare(Comparison, Bson),
    // Bucket predicates use expression ordering across BSON types and
    // conservatively retain arrays at any step of the path.
    Internal(Comparison, Bson),
    In(Vec<Condition>),
    Regex(Box<Regex>),
    Exists,
    Types(Types),
    Modulo(Modulo),
    Bits(Bits),
    Geo(Arc<crate::geo::Predicate>),
    Near(Arc<crate::geo::near::Near>),
    Size(usize),
    ElemObject(Box<Expression>),
    ElemValue(Box<Condition>),
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Eq,
    Lt,
    Lte,
    Gt,
    Gte,
}

impl Comparison {
    fn internal_name(self) -> &'static str {
        match self {
            Self::Eq => "$_internalExprEq",
            Self::Lt => "$_internalExprLt",
            Self::Lte => "$_internalExprLte",
            Self::Gt => "$_internalExprGt",
            Self::Gte => "$_internalExprGte",
        }
    }

    fn accepts(self, order: Ordering) -> bool {
        match self {
            Self::Eq => order == Ordering::Equal,
            Self::Lt => order == Ordering::Less,
            Self::Lte => order != Ordering::Greater,
            Self::Gt => order == Ordering::Greater,
            Self::Gte => order != Ordering::Less,
        }
    }
}

impl Query {
    /// A coarse S2 scan must retain the row predicate after unpacking.
    /// An unindexed scan checks the presence of the source column here.
    pub(crate) fn bucket_region(
        key: &bson::FieldName,
        op: &str,
        region: &Document,
    ) -> Result<Self> {
        let spec =
            bson::doc! {"$_internalBucketGeoWithin":{"withinRegion":region,"field":key.clone()}};
        let mut predicate =
            crate::geo::Predicate::parse(&spec, op, &Bson::Document(region.clone()))?;
        predicate.bucket = true;
        let path: Vec<bson::FieldName> = std::iter::once("data".into())
            .chain(key.split('.'))
            .collect();
        Self::from_root(
            &spec,
            Expression::Field(path.into(), Condition::Geo(Arc::new(predicate))),
        )
    }

    pub fn parse(document: &Document) -> Result<Self> {
        Self::parse_with_context(document, &Context::default().for_query(), false)
    }

    pub fn parse_with_context(
        document: &Document,
        context: &Context,
        upsert: bool,
    ) -> Result<Self> {
        let mode = if upsert {
            ParseMode::Upsert
        } else {
            ParseMode::Query(context)
        };
        let root = parse_expression(document, 0, mode)?;
        let mut query = Self::from_root(document, root)?;
        query.optimize()?;
        query.clear_expression_caches();
        Ok(query)
    }

    pub fn validate_unoptimized(document: &Document, context: &Context) -> Result<()> {
        parse_expression(document, 0, ParseMode::Query(context))?;
        Ok(())
    }

    pub fn parse_unoptimized(document: &Document, context: &Context) -> Result<Self> {
        Self::from_root(
            document,
            parse_expression(document, 0, ParseMode::Query(context))?,
        )
    }

    /// Catalog matching allows expressions but not text search or JavaScript.
    /// It evaluates the supplied metadata without query-plan optimization.
    pub fn parse_catalog(document: &Document, context: &Context) -> Result<Self> {
        parse_expression(document, 0, ParseMode::Catalog(context))
            .and_then(|root| Self::from_root(document, root))
            .map_err(|mut error| {
                if error.code == 51091 {
                    if let Some(message) = std::str::from_utf8(&error.message).ok()
                        .and_then(|message| message.strip_prefix("regular expression is invalid: PCRE2: error compiling pattern at offset "))
                        .and_then(|message| message.split_once(": ").map(|(_, reason)| format!("Regular expression is invalid: {reason}"))) {
                        error.message = message.into_bytes();
                    }
                }
                error
            })
    }

    fn from_root(document: &Document, root: Expression) -> Result<Self> {
        near::validate(&root)?;
        text::validate(&root)?;
        let literal_id = document.len() == 1 && document.get("_id").is_some_and(|value| {
            !matches!(value, Bson::Document(fields) if fields.keys().any(|key| key.starts_with('$')))
        });
        let mut query = Self {
            root,
            literal_id,
            classic_group: false,
        };
        query.classic_group = query.parsed_classic_group();
        Ok(query)
    }

    pub fn optimize(&mut self) -> Result<()> {
        let computed = self.root.has_computation();
        let root = std::mem::replace(&mut self.root, Expression::Always(false)).optimize()?;
        self.root = if computed { root.normalize() } else { root };
        Ok(())
    }

    pub fn clear_expression_caches(&mut self) {
        self.visit_computations(&mut Computation::clear_query_caches);
    }

    pub fn validate_native_builtins(&mut self) -> Result<()> {
        let mut result = Ok(());
        self.visit_computations(&mut |expression| {
            if result.is_ok() {
                result = expression.validate_native_builtins();
            }
        });
        result
    }

    pub fn validate_expression_serialization(&mut self) -> Result<()> {
        let mut result = Ok(());
        self.visit_computations(&mut |expression| {
            if result.is_ok() {
                result = expression.validate_serialization();
            }
        });
        result
    }

    /// Plans clone filters through BSON. Bounded index planning also populates
    /// the constant containers' field caches while comparing filter trees.
    pub fn prepare_expression_constants(&mut self, bounded: bool) {
        self.visit_computations(&mut |expression| {
            expression.reparse_constants();
            if bounded {
                expression.cache_constant_fields();
            }
        });
    }

    pub fn prepare_secondary_expression_constants(
        &mut self,
        index: &crate::secondary_scan::Index,
    ) -> Result<()> {
        if self.uses_expression() {
            let bounded = self.secondary_index_bounds(index, 0)?.bounds.is_some();
            self.prepare_expression_constants(bounded);
        }
        Ok(())
    }

    fn visit_computations(&mut self, visitor: &mut impl FnMut(&mut Computation)) {
        fn visit(expression: &mut Expression, visitor: &mut impl FnMut(&mut Computation)) {
            match expression {
                Expression::Computed(expression) => visitor(expression),
                Expression::And(children)
                | Expression::Or(children)
                | Expression::Nor(children) => {
                    for child in children {
                        visit(child, visitor);
                    }
                }
                _ => (),
            }
        }
        visit(&mut self.root, visitor);
    }

    pub fn matches<'a>(&self, document: impl Into<DocumentView<'a>>) -> Result<bool> {
        self.root.matches(document.into())
    }

    pub fn uses_expression(&self) -> bool {
        self.root.has_computation()
    }

    pub fn parsed_classic_group(&self) -> bool {
        fn visit(expression: &Expression) -> bool {
            match expression {
                Expression::Computed(value) => value.parsed_classic_group(),
                Expression::Where(_) => true,
                Expression::And(children)
                | Expression::Or(children)
                | Expression::Nor(children) => children.iter().any(visit),
                _ => false,
            }
        }
        self.classic_group || visit(&self.root)
    }

    /// Normalize predicates for positional matching and upsert equality extraction.
    /// Ordinary filtering does not need these rewrites.
    pub fn normalize(&mut self) {
        self.root = std::mem::replace(&mut self.root, Expression::And(Vec::new())).normalize();
    }

    pub fn position(&self, document: &Document) -> Result<Option<usize>> {
        let mut position = None;
        self.root.record_position(document, &mut position)?;
        Ok(position)
    }

    pub fn equalities(&self) -> Vec<(&[bson::FieldName], &Bson)> {
        let mut result = Vec::new();
        self.root.equalities(&mut result);
        result
    }

    pub fn point_id(&self) -> Option<&Bson> {
        if !crate::collation::matches_identifier() {
            return None;
        }
        self.indexable_id()
    }

    fn indexable_id(&self) -> Option<&Bson> {
        let mut root = &self.root;
        while let Expression::And(expressions) = root {
            if expressions.len() != 1 {
                return None;
            }
            root = &expressions[0];
        }
        let Expression::Field(path, condition) = root else {
            return None;
        };
        if path.as_ref() != ["_id"] {
            return None;
        }
        let condition = match condition {
            Condition::And(conditions) if conditions.len() == 1 => &conditions[0],
            condition => condition,
        };
        match condition {
            Condition::Compare(Comparison::Eq, value)
                if crate::collation::matches_identifier() || secondary::independent(condition) =>
            {
                Some(value)
            }
            _ => None,
        }
    }

    /// Shortcut plans require a value that produces exact index bounds. Null,
    /// arrays, symbols and DBPointers still use an ordinary query plan, even
    /// when the identifier lookup itself can find at most one stored document.
    pub fn fast_point_id(&self) -> Option<&Bson> {
        self.point_id().filter(|value| point::eligible(value))
    }

    /// An unprojected and unsorted read can use an ordinary _id index
    /// across collations if the equality is independent of the collator.
    /// Count, writes and clustered scans have separate shortcut rules.
    pub fn express_point_id(&self) -> Option<&Bson> {
        self.indexable_id().filter(|value| point::eligible(value))
    }
}

fn depth_limit(depth: usize) -> Result<()> {
    if depth > 128 {
        return Err(Error::bad_value("query nesting exceeds the decoder limit"));
    }
    Ok(())
}

fn constant_predicate(name: &bson::FieldName, value: &Bson) -> Result<Expression> {
    let numeric = matches!(
        value,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
    );
    let integer = if numeric {
        numeric_integer(value)?
    } else {
        None
    };
    if integer == Some(1) {
        return Ok(Expression::Always(name == "$alwaysTrue"));
    }
    if integer.is_some() {
        return Err(Error::new(
            9,
            "FailedToParse",
            format!("{name} must be an integer value of 1"),
        ));
    }
    let prefix = if !numeric {
        "Expected a number in: "
    } else if matches!(value, Bson::Double(number) if number.is_nan()) {
        "Expected an integer, but found NaN in: "
    } else if matches!(value, Bson::Decimal128(_))
        || matches!(value, Bson::Double(number) if !number.is_finite() || *number < i64::MIN as f64 || *number >= -(i64::MIN as f64))
    {
        "Cannot represent as a 64-bit integer: "
    } else {
        "Expected an integer: "
    };
    let mut message = prefix.as_bytes().to_vec();
    message.extend_from_slice(name.as_bytes());
    message.extend_from_slice(b": ");
    crate::bson_diagnostic::value(&mut message, value)?;
    Err(Error::from_bytes(9, "FailedToParse", message))
}

fn parse_expression(document: &Document, depth: usize, mode: ParseMode) -> Result<Expression> {
    depth_limit(depth)?;
    let mut expressions = Vec::new();
    for (name, value) in document {
        if name.starts_with('$')
            && !matches!(name.as_str(), Some("$ref") | Some("$id") | Some("$db"))
        {
            match name.as_str() {
                Some("$and") | Some("$or") | Some("$nor") => {
                    let clauses = value.as_array().ok_or_else(||
                        Error::bad_value(format!("{name} argument must be an array")))?;
                    if clauses.is_empty() {
                        return Err(Error::bad_value(format!("{name} argument must be a non-empty array")));
                    }
                    let children = clauses
                        .iter()
                        .map(|clause| {
                            parse_expression(
                                clause.as_document().ok_or_else(|| {
                                    Error::bad_value(format!("{name} argument's entries must be objects"))
                                })?,
                                depth + 1,
                                mode,
                            )
                        })
                        .collect::<Result<Vec<_>>>()?;
                    expressions.push(match name.as_str() {
                        Some("$and") => Expression::And(children),
                        Some("$or") => Expression::Or(children),
                        _ => Expression::Nor(children),
                    });
                }
                Some("$comment") => (),
                Some("$not") => {
                    return Err(Error::bad_value("unknown top level operator: $not. If you are trying to negate an entire expression, use $nor."));
                }
                Some("$alwaysFalse") | Some("$alwaysTrue") => {
                    expressions.push(constant_predicate(name, value)?);
                }
                Some("$expr") if matches!(mode, ParseMode::Partial) => {
                    return Err(Error::new(224, "QueryFeatureNotAllowed", "$expr is not allowed in this context"))
                }
                Some("$expr") if matches!(mode, ParseMode::Restricted | ParseMode::ArrayFilter | ParseMode::Upsert) => {
                    return Err(Error::new(
                        224,
                        "QueryFeatureNotAllowed",
                        "$expr is not allowed in this match context",
                    ))
                }
                Some("$expr") => {
                    let (ParseMode::Query(context) | ParseMode::Catalog(context)) = mode else {
                        return Err(Error::bad_value(
                            "$expr is only allowed at the query's top level",
                        ));
                    };
                    expressions.push(Expression::Computed(Computation::parse(value, context)?));
                }
                Some("$where") | Some("$text") if matches!(mode, ParseMode::Restricted | ParseMode::ArrayFilter) => {
                    return Err(Error::bad_value(
                        "special query operator is not allowed in this match context",
                    ))
                }
                Some("$where") | Some("$text")
                    if matches!(mode, ParseMode::Catalog(_) | ParseMode::CatalogNested(_) | ParseMode::Partial) =>
                {
                    return Err(Error::bad_value(format!(
                        "{name} is not allowed in this context"
                    )))
                }
                Some("$jsonSchema") => {
                    if matches!(mode,ParseMode::Restricted|ParseMode::ArrayFilter|ParseMode::Partial) {
                        let error=Error::new(224,"QueryFeatureNotAllowed","$jsonSchema is not allowed in this context");
                        return Err(if matches!(mode,ParseMode::ArrayFilter) {error.with_context("Error parsing array filter")}else{error});
                    }
                    expressions.push(Expression::Schema(Arc::new(crate::collection_validator::schema::Schema::parse(value, depth+1)?)));
                }
                Some("$text") if matches!(mode, ParseMode::Nested) => {
                    return Err(Error::bad_value("$text can only be applied to the top-level document"));
                }
                Some("$text") => {
                    expressions.push(Expression::Text(Arc::new(crate::text_search::Request::parse(value)?)));
                }
                Some("$where") if matches!(mode,ParseMode::Nested) => {
                    return Err(Error::bad_value("$where can only be applied to the top-level document"));
                }
                Some("$where") if matches!(mode,ParseMode::Query(context) if !context.allows_where()) => {
                    return Err(Error::bad_value("$where is not allowed in this context"));
                }
                Some("$where") => expressions.push(Expression::Where(crate::javascript::predicate(value)?.into())),
                _ => {
                    return Err(Error::from_bytes(2, "BadValue", [b"unknown top level operator: ".as_slice(), name.as_bytes(), b". If you have a field name that starts with a '$' symbol, consider using $getField or $setField."].concat()))
                }
            }
        } else {
            let path: Vec<_> = name.split('.').collect();
            depth_limit(path.len())?;
            expressions.push(Expression::Field(
                path.into(),
                if matches!(name.as_str(), Some("$ref") | Some("$id") | Some("$db")) {
                    Condition::Compare(Comparison::Eq, value.clone())
                } else {
                    parse_condition(value, depth + 1, mode, name)?
                },
            ));
        }
    }
    // A document with one predicate contributes no implicit conjunction node.
    // Explicit $and/$or/$nor nodes remain, including single-child operators.
    Ok(if expressions.len() == 1 {
        expressions.pop().unwrap()
    } else {
        Expression::And(expressions)
    })
}

pub(crate) fn is_expression(document: &Document) -> bool {
    !(document.contains_key("$ref") && document.contains_key("$id"))
        && document
            .keys()
            .next()
            .is_some_and(|key| key.starts_with('$'))
}

fn parse_condition(
    value: &Bson,
    depth: usize,
    mode: ParseMode,
    path: impl AsRef<[u8]>,
) -> Result<Condition> {
    let path = path.as_ref();
    depth_limit(depth)?;
    if let Bson::Document(document) = value {
        if is_expression(document) {
            return parse_operators(document, depth, mode, path);
        }
    }
    if crate::legacy_value::is_regex(value) {
        return Ok(Condition::Regex(Box::new(Regex::parse(
            &bson::doc! {"$regex":value.clone()},
        )?)));
    }
    Ok(Condition::Compare(Comparison::Eq, value.clone()))
}

fn parse_operators(
    document: &Document,
    depth: usize,
    mode: ParseMode,
    path: impl AsRef<[u8]>,
) -> Result<Condition> {
    let path = path.as_ref();
    depth_limit(depth)?;
    let mut conditions = Vec::new();
    for (operator, value) in document {
        if matches!(mode, ParseMode::Partial) && operator.starts_with("$_internalExpr") {
            if let Some(op) = [
                Comparison::Eq,
                Comparison::Lt,
                Comparison::Lte,
                Comparison::Gt,
                Comparison::Gte,
            ]
            .into_iter()
            .find(|op| operator == op.internal_name())
            {
                conditions.push(Condition::Internal(op, value.clone()));
                continue;
            }
        }
        if crate::legacy_value::is_regex(value)
            && matches!(
                operator.as_str(),
                Some("$lt") | Some("$lte") | Some("$gt") | Some("$gte") | Some("$ne")
            )
        {
            return Err(Error::from_bytes(
                2,
                "BadValue",
                [
                    b"Can't have RegEx as arg to non-equality predicate over field '".as_slice(),
                    path,
                    b"'.",
                ]
                .concat(),
            ));
        }
        let condition = match operator.as_str() {
            Some("$where") => return Err(Error::bad_value("$where cannot be applied to a field")),
            Some("$eq") => Condition::Compare(Comparison::Eq, value.clone()),
            Some("$lt") => Condition::Compare(Comparison::Lt, value.clone()),
            Some("$lte") => Condition::Compare(Comparison::Lte, value.clone()),
            Some("$gt") => Condition::Compare(Comparison::Gt, value.clone()),
            Some("$gte") => Condition::Compare(Comparison::Gte, value.clone()),
            Some("$ne") => {
                Condition::Not(Box::new(Condition::Compare(Comparison::Eq, value.clone())))
            }
            Some("$in") | Some("$nin") | Some("$all") => {
                let values = value
                    .as_array()
                    .ok_or_else(|| Error::bad_value(format!("{operator} needs an array")))?;
                if operator == "$all" {
                    let element_matches = values
                        .iter()
                        .filter(|value| {
                            value
                                .as_document()
                                .is_some_and(|document| document.contains_key("$elemMatch"))
                        })
                        .count();
                    if element_matches != 0 && element_matches != values.len() {
                        return Err(Error::bad_value(
                            "$all cannot mix $elemMatch clauses and literal values",
                        ));
                    }
                }
                let mut items = Vec::new();
                for item in values {
                    if item.as_document().is_some_and(is_expression) {
                        if operator == "$all"
                            && item.as_document().unwrap().len() == 1
                            && item.as_document().unwrap().contains_key("$elemMatch")
                        {
                            items.push(parse_condition(item, depth + 1, mode, path)?);
                        } else {
                            return Err(Error::bad_value(
                                "cannot nest query operators in this array",
                            ));
                        }
                    } else {
                        items.push(parse_condition(item, depth + 1, mode, path)?);
                    }
                }
                if operator == "$all" {
                    if items.is_empty() {
                        Condition::Never
                    } else {
                        Condition::And(items)
                    }
                } else {
                    let included = Condition::In(items);
                    if operator == "$nin" {
                        Condition::Not(Box::new(included))
                    } else {
                        included
                    }
                }
            }
            Some("$exists") => {
                let truthy = match value {
                    Bson::Boolean(value) => *value,
                    Bson::Null | Bson::Undefined => false,
                    value if rank(value) == 10 => {
                        compare(value, &Bson::Int32(0))? != Ordering::Equal
                    }
                    _ => true,
                };
                if truthy {
                    Condition::Exists
                } else {
                    Condition::Not(Box::new(Condition::Exists))
                }
            }
            Some("$not") => {
                if crate::legacy_value::is_regex(value) {
                    conditions.push(Condition::Not(Box::new(parse_condition(
                        value,
                        depth + 1,
                        mode,
                        path,
                    )?)));
                    continue;
                }
                let operators = value
                    .as_document()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| Error::bad_value("$not needs a nonempty operator object"))?;
                Condition::Not(Box::new(parse_operators(operators, depth + 1, mode, path)?))
            }
            Some("$size") => {
                let number = numeric_integer(value)?
                    .filter(|value| (0..=i64::from(i32::MAX)).contains(value))
                    .ok_or_else(|| Error::bad_value("$size needs a nonnegative 32-bit integer"))?;
                Condition::Size(
                    usize::try_from(number)
                        .map_err(|_| Error::bad_value("$size needs a nonnegative integer"))?,
                )
            }
            Some("$elemMatch") => {
                let expression = value
                    .as_document()
                    .ok_or_else(|| Error::bad_value("$elemMatch needs an object"))?;
                if is_expression(expression)
                    && !expression.keys().next().is_some_and(|name| {
                        matches!(
                            name.as_str(),
                            Some("$and")
                                | Some("$or")
                                | Some("$nor")
                                | Some("$jsonSchema")
                                | Some("$where")
                                | Some("$text")
                        )
                    })
                {
                    Condition::ElemValue(Box::new(parse_operators(
                        expression,
                        depth + 1,
                        mode,
                        "",
                    )?))
                } else {
                    Condition::ElemObject(Box::new(parse_expression(
                        expression,
                        depth + 1,
                        mode.nested(),
                    )?))
                }
            }
            Some("$type") => Condition::Types(Types::parse(value)?),
            Some("$mod") => Condition::Modulo(Modulo::parse(value)?),
            Some("$bitsAllSet")
            | Some("$bitsAllClear")
            | Some("$bitsAnySet")
            | Some("$bitsAnyClear") => Condition::Bits(Bits::parse(
                operator.as_str().expect("recognized bit operator"),
                value,
            )?),
            Some("$regex") => Condition::Regex(Box::new(Regex::parse(document)?)),
            Some("$options") => {
                if !document.contains_key("$regex") {
                    return Err(Error::bad_value("$options needs a $regex"));
                }
                continue;
            }
            Some(op @ ("$geoWithin" | "$within" | "$geoIntersects")) => {
                Condition::Geo(Arc::new(crate::geo::Predicate::parse(document, op, value)?))
            }
            Some(op @ ("$near" | "$nearSphere" | "$geoNear")) => {
                if mode.validator()
                    || matches!(
                        mode,
                        ParseMode::Partial | ParseMode::Restricted | ParseMode::ArrayFilter
                    )
                {
                    return Err(crate::geo::near::prohibited());
                }
                return Ok(Condition::Near(Arc::new(crate::geo::near::Near::parse(
                    document, op, value,
                )?)));
            }
            _ => {
                return Err(Error::from_bytes(
                    2,
                    "BadValue",
                    [b"unknown operator: ".as_slice(), operator.as_bytes()].concat(),
                ))
            }
        };
        conditions.push(condition);
    }
    Ok(Condition::And(conditions))
}

impl Expression {
    fn has_computation(&self) -> bool {
        match self {
            Self::Computed(_) | Self::Where(_) => true,
            Self::And(children) | Self::Or(children) | Self::Nor(children) => {
                children.iter().any(Self::has_computation)
            }
            _ => false,
        }
    }

    fn optimize(self) -> Result<Self> {
        self.optimize_inner()
            .map_err(|error| error.with_context("Failed to optimize expression"))
    }

    fn optimize_inner(self) -> Result<Self> {
        Ok(match self {
            Self::Computed(expression) => {
                let expression = expression.optimize()?;
                if expression.is_constant()
                    && expression.evaluate_bool(&Value::object(Vec::new()))?
                {
                    Self::Always(true)
                } else {
                    Self::Computed(expression)
                }
            }
            Self::And(children) => Self::optimize_list(children, 0)?,
            Self::Or(children) => Self::optimize_list(children, 1)?,
            Self::Nor(children) => Self::optimize_list(children, 2)?,
            other => other,
        })
    }

    fn optimize_list(children: Vec<Self>, operator: u8) -> Result<Self> {
        let children = children
            .into_iter()
            .map(Self::optimize)
            .collect::<Result<Vec<_>>>()?;
        let mut kept = Vec::new();
        for child in children {
            if let Self::Always(value) = child {
                if operator == 0 && !value {
                    return Ok(Self::Always(false));
                }
                if operator != 0 && value {
                    return Ok(Self::Always(operator == 1));
                }
            } else {
                kept.push(child);
            }
        }
        if kept.is_empty() {
            return Ok(Self::Always(operator != 1));
        }
        Ok(match operator {
            0 => Self::And(kept),
            1 => Self::Or(kept),
            _ => Self::Nor(kept),
        })
    }

    fn filter_identifier<'a>(&'a self, name: &mut Option<&'a bson::FieldName>) -> Result<()> {
        match self {
            Self::And(children) | Self::Or(children) | Self::Nor(children) => {
                for child in children {
                    child.filter_identifier(name)?;
                }
            }
            Self::Field(path, _) => {
                if name.is_some_and(|name| name != &path[0]) {
                    return Err(Error::new(
                        9,
                        "FailedToParse",
                        "array filter has multiple identifiers",
                    ));
                }
                *name = Some(&path[0]);
            }
            Self::Computed(_)
            | Self::Schema(_)
            | Self::Text(_)
            | Self::Where(_)
            | Self::Always(_) => (),
        }
        Ok(())
    }

    fn matches_binding(&self, value: &Bson) -> Result<bool> {
        match self {
            Self::And(children) => {
                for child in children {
                    if !child.matches_binding(value)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Or(children) | Self::Nor(children) => {
                let negate = matches!(self, Self::Nor(_));
                for child in children {
                    if child.matches_binding(value)? {
                        return Ok(!negate);
                    }
                }
                Ok(negate)
            }
            Self::Field(path, condition) => {
                condition.matches_relative(ValueView::Bson(value), &path[1..])
            }
            Self::Always(value) => Ok(*value),
            Self::Computed(_) | Self::Text(_) | Self::Where(_) => {
                unreachable!("array filters reject expressions")
            }
            Self::Schema(schema) => Ok(schema.failures(value)?.is_empty()),
        }
    }

    fn equalities<'a>(&'a self, output: &mut Vec<(&'a [bson::FieldName], &'a Bson)>) {
        match self {
            Self::And(children) => {
                for child in children {
                    child.equalities(output);
                }
            }
            Self::Field(path, Condition::Compare(Comparison::Eq, value)) => {
                output.push((path, value))
            }
            _ => (),
        }
    }

    fn normalize(self) -> Self {
        match self {
            Self::Field(path, Condition::And(conditions)) => Self::And(
                conditions
                    .into_iter()
                    .map(|condition| Self::Field(path.clone(), condition))
                    .collect(),
            )
            .normalize(),
            Self::Field(path, Condition::In(mut conditions)) if conditions.len() == 1 => {
                Self::Field(path, conditions.pop().unwrap())
            }
            Self::And(children) => Self::normalize_list(children, false),
            Self::Or(children) => Self::normalize_list(children, true),
            Self::Nor(children) => Self::Nor(children.into_iter().map(Self::normalize).collect()),
            other => other,
        }
    }

    fn normalize_list(children: Vec<Self>, disjunction: bool) -> Self {
        let mut output = Vec::new();
        for child in children {
            let child = child.normalize();
            match child {
                Self::And(children) if !disjunction => output.extend(children),
                Self::Or(children) if disjunction => output.extend(children),
                child => output.push(child),
            }
        }
        if output.len() == 1 {
            return output.pop().unwrap();
        }
        if disjunction {
            let path = match output.first() {
                Some(Self::Field(path, _)) => Some(path),
                _ => None,
            };
            if let Some(path) = path.filter(|path| {
                output.iter().all(|child| {
                    matches!(child, Self::Field(child_path, condition)
                        if child_path == *path && condition.can_join_membership())
                })
            }) {
                let path = path.clone();
                let conditions = output
                    .into_iter()
                    .map(|child| match child {
                        Self::Field(_, condition) => condition,
                        _ => unreachable!(),
                    })
                    .collect();
                return Self::Field(path, Condition::In(conditions));
            }
            Self::Or(output)
        } else {
            output.sort_by(|left, right| match (left, right) {
                (Self::Computed(_), Self::Computed(_)) => Ordering::Equal,
                (Self::Computed(_), _) => Ordering::Greater,
                (_, Self::Computed(_)) => Ordering::Less,
                (Self::Where(_), Self::Where(_)) => Ordering::Equal,
                (Self::Where(_), _) => Ordering::Greater,
                (_, Self::Where(_)) => Ordering::Less,
                (Self::Field(left_path, left), Self::Field(right_path, right)) => left
                    .position_order()
                    .cmp(&right.position_order())
                    .then_with(|| {
                        if Arc::ptr_eq(left_path, right_path) {
                            Ordering::Equal
                        } else {
                            path_bytes(left_path).cmp(path_bytes(right_path))
                        }
                    }),
                (Self::Field(_, condition), _) => condition.position_order().cmp(&0),
                (_, Self::Field(_, condition)) => 0.cmp(&condition.position_order()),
                _ => Ordering::Equal,
            });
            Self::And(output)
        }
    }

    fn record_position(&self, document: &Document, position: &mut Option<usize>) -> Result<()> {
        match self {
            Self::And(children) => {
                for child in children {
                    child.record_position(document, position)?;
                }
            }
            Self::Field(path, condition) if !matches!(condition, Condition::Not(_)) => {
                visit_document(document.into(), path, None, &mut |value, expand, outer| {
                    let matched = condition.leaf_position(value, expand)?;
                    if let Some(inner) = matched {
                        if let Some(index) = outer.or(inner) {
                            *position = Some(index);
                        }
                    }
                    Ok(matched.is_some())
                })?;
            }
            // Negation and multi-branch OR do not expose a matching offset.
            _ => (),
        }
        Ok(())
    }

    fn matches(&self, document: DocumentView<'_>) -> Result<bool> {
        self.matches_cached(document, &mut None)
    }

    fn matches_cached(
        &self,
        document: DocumentView<'_>,
        value: &mut Option<Value>,
    ) -> Result<bool> {
        crate::session_cache::check_interrupt()?;
        match self {
            Self::Always(value) => Ok(*value),
            Self::Where(body) => match document {
                DocumentView::Bson(doc) => crate::javascript::matches(body, doc),
                _ => {
                    let doc = document.to_value()?.materialize(crate::MAX_BSON_BYTES)?;
                    match doc.as_document() {
                        Some(doc) => crate::javascript::matches(body, doc),
                        None => Ok(false),
                    }
                }
            },
            Self::Text(request) => match document {
                DocumentView::Bson(doc) => Ok(request.score(doc)?.is_some()),
                _ => {
                    let raw = document.to_value()?.materialize(crate::MAX_BSON_BYTES)?;
                    match raw.as_document() {
                        Some(doc) => Ok(request.score(doc)?.is_some()),
                        None => Ok(false),
                    }
                }
            },
            Self::Schema(schema) => {
                let document = document.to_value()?.materialize(crate::MAX_BSON_BYTES)?;
                Ok(schema.failures(&document)?.is_empty())
            }
            Self::Computed(expression) => {
                if value.is_none() {
                    *value = Some(document.to_value()?);
                }
                expression.evaluate_bool(value.as_ref().unwrap())
            }
            Self::And(children) => {
                for child in children {
                    if !child.matches_cached(document, value)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Or(children) | Self::Nor(children) => {
                let negate = matches!(self, Self::Nor(_));
                for child in children {
                    if child.matches_cached(document, value)? {
                        return Ok(!negate);
                    }
                }
                Ok(negate)
            }
            Self::Field(path, condition) => condition.matches_path(document, path),
        }
    }
}

fn path_bytes(path: &[bson::FieldName]) -> impl Iterator<Item = u8> + '_ {
    path.iter()
        .enumerate()
        .flat_map(|(index, part)| (index != 0).then_some(b'.').into_iter().chain(part.bytes()))
}

impl Condition {
    fn matches_relative(&self, value: ValueView<'_>, path: &[bson::FieldName]) -> Result<bool> {
        if path.is_empty() {
            return self.matches_value(value);
        }
        match self {
            Self::And(conditions) => {
                for condition in conditions {
                    if !condition.matches_relative(value, path)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Not(condition) => Ok(!condition.matches_relative(value, path)?),
            _ => visit_value(value, path, None, &mut |value, expand, _| {
                self.matches_leaf(value, expand)
            }),
        }
    }

    fn matches_value(&self, value: ValueView<'_>) -> Result<bool> {
        match self {
            Self::And(conditions) => {
                for condition in conditions {
                    if !condition.matches_value(value)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Not(condition) => Ok(!condition.matches_value(value)?),
            _ => self.matches_leaf(Some(value), true),
        }
    }

    fn can_join_membership(&self) -> bool {
        matches!(self, Self::Regex(_))
            || matches!(self, Self::Compare(Comparison::Eq, value) if !crate::legacy_value::is_regex(value))
    }

    fn position_order(&self) -> u8 {
        match self {
            Self::ElemObject(_) => 2,
            Self::ElemValue(_) => 3,
            Self::Size(_) => 4,
            Self::Compare(Comparison::Eq, _) => 5,
            Self::Compare(Comparison::Lte, _) => 6,
            Self::Compare(Comparison::Lt, _) => 7,
            Self::Compare(Comparison::Gt, _) => 8,
            Self::Compare(Comparison::Gte, _) => 9,
            Self::Regex(_) => 10,
            Self::Modulo(_) => 11,
            Self::Exists => 12,
            Self::In(_) => 13,
            Self::Bits(bits) => 14 + bits.position_order(),
            Self::Geo(_) => 19,
            Self::Near(_) => 21,
            Self::Types(_) => 20,
            Self::Internal(Comparison::Eq, _) => 47,
            Self::Internal(Comparison::Gt, _) => 48,
            Self::Internal(Comparison::Gte, _) => 49,
            Self::Internal(Comparison::Lt, _) => 50,
            Self::Internal(Comparison::Lte, _) => 51,
            _ => 0,
        }
    }

    // The outer Option records whether a candidate matched; the inner one
    // records whether that match identified an array element.
    fn leaf_position(
        &self,
        value: Option<ValueView<'_>>,
        expand: bool,
    ) -> Result<Option<Option<usize>>> {
        if let Some(values) = value.and_then(ValueView::array) {
            if matches!(self, Self::ElemValue(_) | Self::ElemObject(_)) {
                for (index, value) in values.iter().enumerate() {
                    if self.matches_element(value)? {
                        return Ok(Some(Some(index)));
                    }
                }
                return Ok(None);
            }
            let expand = expand && !matches!(self, Self::Size(_));
            if expand {
                for (index, value) in values.iter().enumerate() {
                    if self.matches_single(Some(value))? {
                        return Ok(Some(Some(index)));
                    }
                }
            }
        }
        Ok(self.matches_single(value)?.then_some(None))
    }
    fn matches_path(&self, document: DocumentView<'_>, path: &[bson::FieldName]) -> Result<bool> {
        match self {
            Self::Geo(p) if p.bucket => Ok(document
                .get("data")
                .and_then(ValueView::document)
                .is_some_and(|data| data.get(&path[1]).is_some())),
            Self::And(conditions) => {
                for condition in conditions {
                    if !condition.matches_path(document, path)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Not(condition) => Ok(!condition.matches_path(document, path)?),
            Self::Internal(..) => {
                let mut node = Some(document);
                let mut value = None;
                for part in path {
                    value = node.and_then(|doc| doc.get(part));
                    if value.and_then(ValueView::array).is_some() {
                        return Ok(true);
                    }
                    node = value.and_then(ValueView::document);
                }
                self.matches_single(value)
            }
            _ => visit_document(document, path, None, &mut |value, expand, _| {
                self.matches_leaf(value, expand)
            }),
        }
    }

    fn matches_leaf(&self, value: Option<ValueView<'_>>, expand: bool) -> Result<bool> {
        if self.matches_single(value)? {
            return Ok(true);
        }
        if expand
            && matches!(
                self,
                Self::Compare(..)
                    | Self::In(_)
                    | Self::Regex(_)
                    | Self::Types(_)
                    | Self::Modulo(_)
                    | Self::Bits(_)
                    | Self::Geo(_)
            )
        {
            if let Some(values) = value.and_then(ValueView::array) {
                for value in values.iter() {
                    if self.matches_single(Some(value))? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn matches_single(&self, value: Option<ValueView<'_>>) -> Result<bool> {
        crate::session_cache::check_interrupt()?;
        match self {
            Self::Compare(operator, operand) => compare_predicate(value, *operator, operand),
            Self::Internal(operator, operand) => match value {
                None => Ok(operator.accepts(0.cmp(&rank(operand)))),
                Some(v) => Ok(v.array().is_some() || operator.accepts(v.compare_bson(operand)?)),
            },
            Self::In(operands) => {
                for operand in operands {
                    if operand.matches_single(value)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::Exists => Ok(value.is_some()),
            Self::Regex(regex) => match value.and_then(ValueView::scalar) {
                Some(value) => regex.matches(value),
                None => Ok(false),
            },
            Self::Types(types) => {
                Ok(value.is_some_and(|value| types.matches_code(value.type_code())))
            }
            Self::Modulo(modulo) => match value.and_then(ValueView::scalar) {
                Some(value) => modulo.matches(value),
                None => Ok(false),
            },
            Self::Bits(bits) => match value.and_then(ValueView::scalar) {
                Some(value) => bits.matches(value),
                None => Ok(false),
            },
            Self::Geo(predicate) => match value {
                Some(value) => predicate.matches(value),
                None => Ok(false),
            },
            Self::Near(_) => Err(crate::geo::near::prohibited()),
            Self::Size(size) => Ok(value
                .and_then(ValueView::array)
                .is_some_and(|values| values.len() == *size)),
            Self::Never => Ok(false),
            Self::And(conditions) => {
                for condition in conditions {
                    if !condition.matches_single(value)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Not(condition) => Ok(!condition.matches_single(value)?),
            Self::ElemValue(_) | Self::ElemObject(_) => {
                if let Some(values) = value.and_then(ValueView::array) {
                    for value in values.iter() {
                        if self.matches_element(value)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
        }
    }

    fn matches_element(&self, value: ValueView<'_>) -> Result<bool> {
        match self {
            Self::ElemValue(condition) => condition.matches_single(Some(value)),
            Self::ElemObject(expression) => match value
                .document()
                .or_else(|| value.array().map(DocumentView::Indexed))
            {
                Some(document) => expression.matches(document),
                None => Ok(false),
            },
            _ => unreachable!(),
        }
    }
}

fn compare_predicate(
    value: Option<ValueView<'_>>,
    operator: Comparison,
    operand: &Bson,
) -> Result<bool> {
    let missing = Bson::Null;
    let value = value.unwrap_or(ValueView::Bson(&missing));
    if value.rank() != rank(operand) && !matches!(operand, Bson::MinKey | Bson::MaxKey) {
        return Ok(false);
    }
    let value_nan = value.scalar().is_some_and(is_nan);
    if rank(operand) == 10 && (value_nan || is_nan(operand)) {
        return Ok(value_nan
            && is_nan(operand)
            && matches!(operator, Comparison::Eq | Comparison::Lte | Comparison::Gte));
    }
    Ok(operator.accepts(value.compare_bson(operand)?))
}

fn visit_document(
    document: DocumentView<'_>,
    path: &[bson::FieldName],
    position: Option<usize>,
    visitor: &mut impl FnMut(Option<ValueView<'_>>, bool, Option<usize>) -> Result<bool>,
) -> Result<bool> {
    let Some(value) = document.get(&path[0]) else {
        return visitor(None, false, position);
    };
    if path.len() == 1 {
        visitor(Some(value), true, position)
    } else {
        visit_value(value, &path[1..], position, visitor)
    }
}

fn visit_value(
    value: ValueView<'_>,
    path: &[bson::FieldName],
    outer: Option<usize>,
    visitor: &mut impl FnMut(Option<ValueView<'_>>, bool, Option<usize>) -> Result<bool>,
) -> Result<bool> {
    if let Some(document) = value.document() {
        visit_document(document, path, outer, visitor)
    } else if let Some(values) = value.array() {
        let index = path[0]
            .parse::<usize>()
            .ok()
            .filter(|index| index.to_string() == path[0]);
        for (position, value) in values.iter().enumerate() {
            if let Some(document) = value.document() {
                if visit_document(document, path, outer.or(Some(position)), visitor)? {
                    return Ok(true);
                }
            }
            if index == Some(position) {
                if path.len() == 1 {
                    if visitor(Some(value), false, outer)? {
                        return Ok(true);
                    }
                } else if (value.document().is_some() || value.array().is_some())
                    && visit_value(value, &path[1..], outer, visitor)?
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    } else {
        visitor(None, false, outer)
    }
}

pub(crate) fn validation_values(
    document: &Document,
    field: &bson::FieldName,
    expand: bool,
) -> Result<(bool, Vec<Bson>)> {
    let path: Vec<bson::FieldName> = field
        .as_bytes()
        .split(|byte| *byte == b'.')
        .map(Into::into)
        .collect();
    let mut present = false;
    let mut values = Vec::new();
    visit_document(document.into(), &path, None, &mut |value, _, _| {
        if let Some(value) = value {
            present = true;
            if expand {
                if let Some(array) = value.array() {
                    for value in array.iter() {
                        values.push(value.to_value()?.materialize(crate::MAX_BSON_BYTES)?);
                    }
                    return Ok(false);
                }
            }
            values.push(value.to_value()?.materialize(crate::MAX_BSON_BYTES)?);
        }
        Ok(false)
    })?;
    Ok((present, values))
}
