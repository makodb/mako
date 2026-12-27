//! Schema evaluation retains the individual failing rules for error code 121.
use super::{compare, numeric, size, Dependency, Schema};
use crate::{command::bson_type_name, error::Result, value_view::ValueView};
use bson::{doc, Bson, Document, FieldName};
use std::cmp::Ordering;
fn name(value: &FieldName) -> Bson {
    Bson::from_string_bytes(value.as_bytes().to_vec())
}
impl Schema {
    fn specified(&self, field: &str) -> Document {
        doc! {field:self.source.get(field).unwrap()}
    }
    fn failure(&self, field: &str, reason: &str, value: &Bson) -> Document {
        doc! {"operatorName":field,"specifiedAs":self.specified(field),"reason":reason,"consideredValue":value}
    }
    pub fn failures(&self, value: &Bson) -> Result<Vec<Document>> {
        crate::session_cache::check_interrupt()?;
        if let Some(failure) = self.constant_failure() {
            return Ok(vec![failure]);
        }
        let mut failures = Vec::new();
        for (field, schemas) in &self.groups {
            let mut rejected = Vec::new();
            let mut matched = Vec::new();
            for (index, schema) in schemas.iter().enumerate() {
                let details = schema.failures(value)?;
                if details.is_empty() {
                    matched.push(index as i32);
                } else {
                    let mut failure = doc! {"index":index as i32};
                    schema.annotate(&mut failure);
                    failure.insert(
                        "details",
                        schema.constant_failure().map_or_else(
                            || Bson::Array(details.into_iter().map(Bson::Document).collect()),
                            Bson::Document,
                        ),
                    );
                    rejected.push(failure);
                }
            }
            match field.as_str() {
                "not"=>if !matched.is_empty(){failures.push(doc!{"operatorName":"not","reason":"child expression matched"});},
                "oneOf" if matched.len()>1=>failures.push(doc!{"operatorName":"oneOf","reason":"more than one subschema matched","matchingSchemaIndexes":matched}),
                "allOf" if !rejected.is_empty()=>failures.push(doc!{"operatorName":field,"schemasNotSatisfied":rejected}),
                "anyOf"|"oneOf" if matched.is_empty()=>failures.push(doc!{"operatorName":field,"schemasNotSatisfied":rejected}),
                _=>(),
            }
        }

        if self.source.contains_key("enum")
            && !self.enum_keys.contains(&super::equality::key(value)?)
        {
            failures.push(self.failure("enum", "value was not found in enum", value));
        }
        if let Some((field, types)) = &self.types {
            if !types.matches_code(ValueView::Bson(value).type_code()) {
                let mut failure = self.failure(field, "type did not match", value);
                failure.insert("consideredType", bson_type_name(value));
                failures.push(failure);
            }
        }
        if numeric(value) && self.numeric_allowed() {
            for (field, exclusive) in [
                ("maximum", "exclusiveMaximum"),
                ("minimum", "exclusiveMinimum"),
            ] {
                if let Some(bound) = self.source.get(field) {
                    let comparison = compare(value, bound)?;
                    let excluded = self.source.get_bool(exclusive).unwrap_or(false);
                    let valid = if crate::compare::is_nan(value) || crate::compare::is_nan(bound) {
                        !excluded && crate::compare::is_nan(value) && crate::compare::is_nan(bound)
                    } else if field == "minimum" {
                        comparison == Ordering::Greater
                            || (!excluded && comparison == Ordering::Equal)
                    } else {
                        comparison == Ordering::Less || (!excluded && comparison == Ordering::Equal)
                    };
                    if !valid {
                        let mut specified = self.specified(field);
                        if let Some(value) = self.source.get(exclusive) {
                            specified.insert(exclusive, value.clone());
                        }
                        let mut failure = self.failure(field, "comparison failed", value);
                        failure.insert("specifiedAs", specified);
                        failures.push(failure);
                    }
                }
            }
            if let Some(divisor) = self.source.get("multipleOf") {
                let left = Bson::Decimal128(crate::arithmetic::cast_decimal(value));
                let right = Bson::Decimal128(crate::arithmetic::cast_decimal(divisor));
                let remainder = crate::arithmetic::Binary::Modulo.apply(&left, &right, true)?;
                if crate::compare::is_nan(&remainder)
                    || compare(&remainder, &Bson::Int32(0))? != Ordering::Equal
                {
                    failures.push(self.failure(
                        "multipleOf",
                        "considered value is not a multiple of the specified value",
                        value,
                    ));
                }
            }
        }
        if let Some(text) = value.as_str().filter(|_| self.accepts(2)) {
            if let Some(pattern) = &self.pattern {
                if !pattern.matches(value)? {
                    failures.push(self.failure(
                        "pattern",
                        "regular expression did not match",
                        value,
                    ));
                }
            }
            for field in ["maxLength", "minLength"] {
                if let Some(bound) = self.source.get(field) {
                    let count = text.chars().count() as i64;
                    let limit = size(field, bound)?;
                    if if field == "minLength" {
                        count < limit
                    } else {
                        count > limit
                    } {
                        failures.push(self.failure(
                            field,
                            "specified string length was not satisfied",
                            value,
                        ));
                    }
                }
            }
        }
        if let Some(values) = value.as_array().filter(|_| self.accepts(4)) {
            for field in ["maxItems", "minItems"] {
                if let Some(bound) = self.source.get(field) {
                    let count = values.len() as i64;
                    let limit = size(field, bound)?;
                    if if field == "minItems" {
                        count < limit
                    } else {
                        count > limit
                    } {
                        let mut failure =
                            self.failure(field, "array did not match specified length", value);
                        failure.insert("numberOfItems", count as i32);
                        failures.push(failure);
                    }
                }
            }
            if self.source.get_bool("uniqueItems").unwrap_or(false) {
                let mut seen = std::collections::BTreeSet::new();
                for item in values {
                    if !seen.insert(super::equality::key(item)?) {
                        let mut failure =
                            self.failure("uniqueItems", "found a duplicate item", value);
                        failure.insert("duplicatedValue", item.clone());
                        failures.push(failure);
                        break;
                    }
                }
            }
            let mut items = Vec::new();
            for (index, item) in values.iter().enumerate() {
                let schema = if self.tuple {
                    self.items.get(index)
                } else {
                    self.items.first()
                };
                if let Some(schema) = schema {
                    let details = schema.failures(item)?;
                    if !details.is_empty() {
                        if self.tuple {
                            let mut failure = doc! {"itemIndex":index as i64};
                            failure.insert("details", details);
                            items.push(failure);
                        } else {
                            let mut failure = doc! {"operatorName":"items"};
                            schema.annotate(&mut failure);
                            failure
                                .insert("reason", "At least one item did not match the sub-schema");
                            failure.insert("itemIndex", index as i32);
                            failure.insert("details", details);
                            failures.push(failure);
                            break;
                        }
                    }
                }
            }
            if !items.is_empty() {
                failures.push(doc! {"operatorName":"items","details":items});
            }
            if self.tuple && values.len() > self.items.len() {
                if self.source.get_bool("additionalItems") == Ok(false) {
                    failures.push(doc!{"operatorName":"additionalItems","specifiedAs":self.specified("additionalItems"),"reason":"found additional items","additionalItems":values[self.items.len()..].to_vec()});
                } else if let Some(schema) = &self.additional_items {
                    for (index, item) in values.iter().enumerate().skip(self.items.len()) {
                        let details = schema.failures(item)?;
                        if !details.is_empty() {
                            failures.push(doc!{"operatorName":"additionalItems","reason":"At least one additional item did not match the sub-schema","itemIndex":index as i32,"details":details});
                            break;
                        }
                    }
                }
            }
        }
        if let Some(document) = value.as_document().filter(|_| self.accepts(3)) {
            let mut properties = Vec::new();
            for (field, schema) in &self.properties {
                if let Some(value) = document.get(field) {
                    let details = schema.failures(value)?;
                    if !details.is_empty() {
                        let mut failure = doc! {"propertyName":name(field)};
                        schema.annotate(&mut failure);
                        failure.insert("details", details);
                        properties.push(failure);
                    }
                }
            }
            if !properties.is_empty() {
                failures
                    .push(doc! {"operatorName":"properties","propertiesNotSatisfied":properties});
            }
            let mut patterns = Vec::new();
            let mut additional = Vec::new();
            for (text, pattern, schema) in &self.patterns {
                for (field, value) in document {
                    if pattern.matches(&name(field))? {
                        let details = schema.failures(value)?;
                        if !details.is_empty() {
                            let mut failure = doc! {"propertyName":name(field)};
                            schema.annotate(&mut failure);
                            failure.insert("regexMatched", name(text));
                            failure.insert("details", details);
                            patterns.push(failure);
                            break;
                        }
                    }
                }
            }
            for (field, value) in document {
                crate::session_cache::check_interrupt()?;
                let mut matched = self.properties.contains_key(field);
                for (_, pattern, _) in &self.patterns {
                    matched |= pattern.matches(&name(field))?;
                }
                if !matched {
                    additional.push((field, value));
                }
            }
            if !additional.is_empty() {
                if self.source.get_bool("additionalProperties") == Ok(false) {
                    failures.push(doc!{"operatorName":"additionalProperties","specifiedAs":self.specified("additionalProperties"),"additionalProperties":additional.iter().map(|(field,_)|name(field)).collect::<Vec<_>>()});
                } else if let Some(schema) = &self.additional_properties {
                    for (field, value) in additional {
                        let details = schema.failures(value)?;
                        if !details.is_empty() {
                            let mut failure = doc! {"operatorName":"additionalProperties"};
                            schema.annotate(&mut failure);
                            failure.insert(
                                "reason",
                                "at least one additional property did not match the subschema",
                            );
                            failure.insert("failingProperty", name(field));
                            failure.insert("details", details);
                            failures.push(failure);
                            break;
                        }
                    }
                }
            }
            if !patterns.is_empty() {
                failures.push(doc! {"operatorName":"patternProperties","details":patterns});
            }
            let missing: Vec<_> = self
                .required
                .iter()
                .filter(|field| !document.contains_key(field.as_str()))
                .cloned()
                .collect();
            if !missing.is_empty() {
                failures.push(doc!{"operatorName":"required","specifiedAs":self.specified("required"),"missingProperties":missing});
            }
            for field in ["maxProperties", "minProperties"] {
                if let Some(bound) = self.source.get(field) {
                    let count = document.len() as i64;
                    let limit = size(field, bound)?;
                    if if field == "minProperties" {
                        count < limit
                    } else {
                        count > limit
                    } {
                        failures.push(doc!{"operatorName":field,"specifiedAs":self.specified(field),"reason":"specified number of properties was not satisfied","numberOfProperties":count as i32});
                    }
                }
            }
            let mut dependencies = Vec::new();
            for (field, dependency) in &self.dependencies {
                if !document.contains_key(field) {
                    continue;
                }
                let mut failure = doc! {"conditionalProperty":name(field)};
                match dependency {
                    Dependency::Names(names) => {
                        let missing: Vec<_> = names
                            .iter()
                            .filter(|field| !document.contains_key(field.as_str()))
                            .cloned()
                            .collect();
                        if missing.is_empty() {
                            continue;
                        }
                        failure.insert("missingProperties", missing);
                    }
                    Dependency::Schema(schema) => {
                        let details = schema.failures(value)?;
                        if details.is_empty() {
                            continue;
                        }
                        failure.insert("details", details);
                    }
                }
                dependencies.push(failure);
            }
            if !dependencies.is_empty() {
                failures
                    .push(doc! {"operatorName":"dependencies","failingDependencies":dependencies});
            }
        }
        Ok(failures)
    }
}
