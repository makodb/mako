//! Collection predicates retain their source shape for document validation errors.
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    query::Query,
};
use bson::{doc, Bson, Document, FieldName};

#[path = "collection_schema.rs"]
pub(crate) mod schema;

pub(crate) struct Validator {
    root: Rule,
}

enum Rule {
    Group(&'static str, Vec<Rule>),
    Not(Box<Rule>),
    Predicate {
        query: Query,
        field: FieldName,
        operator: String,
        specified: Document,
    },
    Expression {
        expression: Expression,
        specified: Document,
    },
    Schema(Box<schema::Schema>),
}

struct Evaluation {
    matched: bool,
    details: Document,
}

impl Validator {
    pub fn parse(document: &Document, context: &Context) -> Result<Self> {
        Ok(Self {
            root: Rule::parse(document, &context.for_validator(), 0)?,
        })
    }

    pub fn check(&self, document: &Document) -> Result<()> {
        let result = self.root.evaluate(document)?;
        if result.matched {
            return Ok(());
        }
        let mut details = Document::new();
        if let Some(id) = document.get("_id") {
            details.insert("failingDocumentId", id.clone());
        }
        details.insert("details", result.details);
        Err(Error::new(
            121,
            "DocumentValidationFailure",
            "Document failed validation",
        )
        .with_details(doc! {"errInfo": details}))
    }
}

impl Rule {
    fn conjunction(mut rules: Vec<Self>) -> Self {
        if rules.len() == 1 {
            rules.pop().unwrap()
        } else {
            Self::Group("$and", rules)
        }
    }

    fn parse(document: &Document, context: &Context, depth: usize) -> Result<Self> {
        if depth > 100 {
            return Err(Error::new(
                17280,
                "Overflow",
                "validator exceeds maximum nesting depth",
            ));
        }
        let mut rules = Vec::new();
        for (field, value) in document {
            let specified = Document::from_iter([(field.clone(), value.clone())]);
            match field.as_str() {
                Some("$and" | "$or" | "$nor") => {
                    let operator = match field.as_str().unwrap() {
                        "$and" => "$and",
                        "$or" => "$or",
                        _ => "$nor",
                    };
                    let values = value
                        .as_array()
                        .ok_or_else(|| Error::bad_value(format!("{operator} must be an array")))?;
                    if values.is_empty() {
                        return Err(Error::bad_value(format!(
                            "{operator} argument must be a non-empty array"
                        )));
                    }
                    let children = values
                        .iter()
                        .map(|value| {
                            let document = value.as_document().ok_or_else(|| {
                                Error::bad_value(format!(
                                    "{operator} argument's entries must be objects"
                                ))
                            })?;
                            Self::parse(document, context, depth + 1)
                        })
                        .collect::<Result<_>>()?;
                    rules.push(Self::Group(operator, children));
                }
                Some("$expr") => rules.push(Self::Expression {
                    expression: Expression::parse(value, context)?,
                    specified,
                }),
                Some("$jsonSchema") => rules.push(Self::Schema(Box::new(schema::Schema::parse(
                    value,
                    depth + 1,
                )?))),
                _ => {
                    // The shared parser owns predicate syntax, BSON comparison,
                    // dotted array traversal and restrictions on catalog queries.
                    Query::parse_catalog(&specified, context)?;
                    if let Bson::Document(operators) = value {
                        if operators
                            .keys()
                            .next()
                            .is_some_and(|key| key.starts_with('$'))
                        {
                            for (operator, operand) in operators {
                                if operator == "$options" {
                                    continue;
                                }
                                let mut condition =
                                    Document::from_iter([(operator.clone(), operand.clone())]);
                                if operator == "$regex" {
                                    if let Some(options) = operators.get("$options") {
                                        condition.insert("$options", options.clone());
                                    }
                                }
                                if operator == "$not" {
                                    let nested =
                                        Document::from_iter([(field.clone(), operand.clone())]);
                                    rules.push(Self::Not(Box::new(Self::parse(
                                        &nested,
                                        context,
                                        depth + 1,
                                    )?)));
                                } else {
                                    let specified = Document::from_iter([(
                                        field.clone(),
                                        Bson::Document(condition),
                                    )]);
                                    rules.push(Self::predicate(
                                        field,
                                        operator.as_str().unwrap_or("$unknown"),
                                        specified,
                                        context,
                                    )?);
                                }
                            }
                            continue;
                        }
                    }
                    let operator = if crate::legacy_value::is_regex(value) {
                        "$regex"
                    } else {
                        "$eq"
                    };
                    rules.push(Self::predicate(field, operator, specified, context)?);
                }
            }
        }
        Ok(Self::conjunction(rules))
    }

    fn predicate(
        field: &FieldName,
        operator: &str,
        specified: Document,
        context: &Context,
    ) -> Result<Self> {
        Ok(Self::Predicate {
            query: Query::parse_catalog(&specified, context)?,
            field: field.clone(),
            operator: operator.into(),
            specified,
        })
    }

    fn evaluate(&self, document: &Document) -> Result<Evaluation> {
        crate::session_cache::check_interrupt()?;
        match self {
            Self::Group(operator, rules) => {
                let children = rules
                    .iter()
                    .map(|rule| rule.evaluate(document))
                    .collect::<Result<Vec<_>>>()?;
                let matched = match *operator {
                    "$and" => children.iter().all(|child| child.matched),
                    "$or" => children.iter().any(|child| child.matched),
                    "$nor" => children.iter().all(|child| !child.matched),
                    _ => unreachable!(),
                };
                let satisfied = if *operator == "$nor" {
                    !matched
                } else {
                    matched
                };
                let clauses: Vec<_> = children
                    .into_iter()
                    .enumerate()
                    .filter(|(_, child)| child.matched == satisfied)
                    .map(|(index, child)| doc! {"index": index as i32, "details": child.details})
                    .collect();
                let mut details = doc! {"operatorName": *operator};
                details.insert(
                    if satisfied {
                        "clausesSatisfied"
                    } else {
                        "clausesNotSatisfied"
                    },
                    clauses,
                );
                Ok(Evaluation { matched, details })
            }
            Self::Not(rule) => {
                let child = rule.evaluate(document)?;
                Ok(Evaluation {
                    matched: !child.matched,
                    details: doc! {"operatorName":"$not", "details": child.details},
                })
            }
            Self::Expression {
                expression,
                specified,
            } => {
                let root = Value::from_document(document.clone())?;
                let mut details = doc! {"operatorName":"$expr", "specifiedAs":specified};
                let matched = match expression.evaluate(&root, None) {
                    Ok(value) => {
                        let materialized = value
                            .as_ref()
                            .map(|value| value.materialize(crate::MAX_BSON_BYTES))
                            .transpose()?
                            .unwrap_or(Bson::Null);
                        let matched = Expression::Constant(Value::from_bson(materialized.clone())?)
                            .evaluate_bool(&root)?;
                        details.insert(
                            "reason",
                            if matched {
                                "expression did match"
                            } else {
                                "expression did not match"
                            },
                        );
                        details.insert("expressionResult", materialized);
                        matched
                    }
                    Err(error) => {
                        if matches!(error.code, 50 | 11601) {
                            return Err(error);
                        }
                        details.insert("reason", "failed to evaluate aggregation expression");
                        details.insert("details", doc! {"code":error.code, "codeName":error.name, "errmsg":Bson::from_string_bytes(error.message)});
                        false
                    }
                };
                Ok(Evaluation { matched, details })
            }
            Self::Schema(schema) => {
                let failures = schema.failures(&Bson::Document(document.clone()))?;
                let matched = failures.is_empty();
                let details = if let Some(details) = schema.constant_failure() {
                    details
                } else {
                    let mut details = doc! {"operatorName":"$jsonSchema"};
                    schema.annotate(&mut details);
                    details.insert("schemaRulesNotSatisfied", failures);
                    details
                };
                Ok(Evaluation { matched, details })
            }
            Self::Predicate {
                query,
                field,
                operator,
                specified,
            } => {
                let matched = query.matches(document)?;
                let whole = matches!(operator.as_str(), "$all" | "$size" | "$elemMatch");
                let (present, values) = crate::query::validation_values(document, field, !whole)?;
                let mut details = doc! {"operatorName": operator, "specifiedAs": specified};
                if operator == "$exists" {
                    details.insert(
                        "reason",
                        if present {
                            "path does exist"
                        } else {
                            "path does not exist"
                        },
                    );
                    return Ok(Evaluation { matched, details });
                }
                if !present {
                    details.insert("reason", "field was missing");
                    return Ok(Evaluation { matched, details });
                }
                let expected: &[&str] = match operator.as_str() {
                    "$regex" => &["regex", "string", "symbol"],
                    "$mod" => &["decimal", "double", "int", "long"],
                    "$bitsAllSet" | "$bitsAnySet" | "$bitsAllClear" | "$bitsAnyClear" => {
                        &["binData", "decimal", "double", "int", "long"]
                    }
                    "$size" | "$elemMatch" => &["array"],
                    _ => &[],
                };
                let wrong_type = !expected.is_empty()
                    && !values
                        .iter()
                        .any(|value| expected.contains(&bson_type_name(value)));
                let positive = if matches!(operator.as_str(), "$ne" | "$nin") {
                    !matched
                } else {
                    matched
                };
                let reason = if wrong_type {
                    "type did not match"
                } else {
                    match operator.as_str() {
                        "$type" => {
                            if matched {
                                "type did match"
                            } else {
                                "type did not match"
                            }
                        }
                        "$in" | "$nin" => {
                            if positive {
                                "matching value found in array"
                            } else {
                                "no matching value found in array"
                            }
                        }
                        "$regex" => {
                            if matched {
                                "regular expression did match"
                            } else {
                                "regular expression did not match"
                            }
                        }
                        "$mod" => {
                            if matched {
                                "$mod did evaluate to expected remainder"
                            } else {
                                "$mod did not evaluate to expected remainder"
                            }
                        }
                        "$size" => "array length was not equal to given size",
                        "$all" => "array did not contain all specified values",
                        "$elemMatch" => "array did not satisfy the child predicate",
                        "$bitsAllSet" | "$bitsAnySet" | "$bitsAllClear" | "$bitsAnyClear" => {
                            if matched {
                                "bitwise operator matched successfully"
                            } else {
                                "bitwise operator failed to match"
                            }
                        }
                        _ => {
                            if positive {
                                "comparison succeeded"
                            } else {
                                "comparison failed"
                            }
                        }
                    }
                };
                details.insert("reason", reason);
                if wrong_type {
                    let mut types: Vec<_> = values.iter().map(bson_type_name).collect();
                    types.sort_unstable();
                    types.dedup();
                    if types.len() == 1 {
                        details.insert("consideredType", types[0]);
                    } else if !types.is_empty() {
                        details.insert("consideredTypes", types);
                    }
                    if expected.len() == 1 {
                        details.insert("expectedType", expected[0]);
                    } else {
                        details.insert("expectedTypes", expected.to_vec());
                    }
                }
                let mut types: Vec<_> = values.iter().map(bson_type_name).collect();
                types.sort_unstable();
                types.dedup();
                if values.len() == 1 {
                    details.insert("consideredValue", values[0].clone());
                } else {
                    details.insert("consideredValues", values);
                }
                if operator == "$type" {
                    if types.len() == 1 {
                        details.insert("consideredType", types[0]);
                    } else if !types.is_empty() {
                        details.insert("consideredTypes", types);
                    }
                }
                Ok(Evaluation { matched, details })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_diagnostics_match_reference_bson() {
        let mut differences = Vec::new();
        for line in include_str!("../tests/fixtures/collection_validation_errors.hex").lines() {
            let bytes = line
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            let case = crate::codec::decode(&bytes).unwrap();
            let validator =
                Validator::parse(case.get_document("validator").unwrap(), &Context::default())
                    .unwrap();
            let result = validator.check(case.get_document("document").unwrap());
            let actual = match result {
                Ok(()) => Bson::Null,
                Err(error) => error
                    .response()
                    .get("errInfo")
                    .cloned()
                    .unwrap_or_else(|| Bson::Document(error.response())),
            };
            let expected = case.get("error").unwrap();
            if crate::codec::encode(&doc! {"value": &actual}).unwrap()
                != crate::codec::encode(&doc! {"value": expected}).unwrap()
            {
                differences.push(format!(
                    "{:?}: actual={actual:?}, expected={expected:?}",
                    case.get("case")
                ));
            }
        }
        assert!(
            differences.is_empty(),
            "{} differences:\n{}",
            differences.len(),
            differences.join("\n")
        );
    }
}
