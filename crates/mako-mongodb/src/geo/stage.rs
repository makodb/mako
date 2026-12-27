//! $geoNear is an indexed collection source. It supplies the closest
//! location and the unscaled distance to downstream $meta expressions.
use crate::arithmetic::as_double;
use crate::command::bson_type_name;
use crate::error::{Error, Result};
use crate::expression::{field_path, Context, Expression};
use crate::expression_value::Value;
use crate::hint::Hint;
use crate::query::{PlanContext, Query};
use crate::secondary_scan::Index;
use crate::sort::Sorted;
use crate::storage::DocumentTransaction;
use bson::{Bson, Document, FieldName};

#[path = "measurement.rs"]
mod measurement;
pub(crate) use measurement::Distance;

pub(crate) struct Source {
    center: Expression,
    options: Vec<(FieldName, Expression)>,
    spherical: bool,
    filter: Query,
    explicit_filter: bool,
    key: Option<FieldName>,
    distance: Vec<FieldName>,
    location: Option<Vec<FieldName>>,
    multiplier: f64,
    allow_disk: bool,
    top: Option<usize>,
    point: bool,
    index: Option<Index>,
    rows: Option<Sorted>,
}

pub(crate) fn placement() -> Error {
    Error::new(40603,"Location40603","$geoNear was not the first stage in the pipeline after optimization. Is optimization disabled or inhibited?")
}

fn numeric(name: &str, item: &Bson) -> Result<f64> {
    let n = as_double(item).ok_or_else(|| {
        let message = if name == "distanceMultiplier" {
            "distanceMultiplier must be a number".to_owned()
        } else {
            format!("$geoNear requires ${name} to evaluate to a number")
        };
        Error::new(14, "TypeMismatch", message)
    })?;
    if n.is_nan() || n < 0. {
        return Err(Error::bad_value(format!("{name} must be nonnegative")));
    }
    Ok(n)
}

fn constant(name: &str, expression: &Expression) -> Result<Bson> {
    let expression = expression
        .clone()
        .optimize()
        .map_err(|e| e.with_context("Failed to optimize pipeline"))?;
    if !expression.is_constant() {
        return Err(match name {
            "near" => Error::new(
                5860402,
                "Location5860402",
                "$geoNear requires a constant near argument",
            ),
            "maxDistance" => Error::new(
                7555702,
                "Location7555702",
                "$geoNear requires $maxDistance to evaluate to a constant number",
            ),
            _ => Error::new(
                7555701,
                "Location7555701",
                "$geoNear requires $minDistance to evaluate to a constant number",
            ),
        });
    }
    let value = expression.evaluate(&Value::object(Vec::new()), None)?;
    value
        .map(|v| v.materialize(crate::expression::MAX_RESULT_BYTES))
        .transpose()
        .map(|v| v.unwrap_or(Bson::Null))
}

impl Source {
    pub(crate) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Self> {
        let empty = Document::new();
        let spec = match operand {
            Bson::Document(d) => d,
            Bson::Array(a) if a.is_empty() => &empty,
            _ => {
                return Err(Error::new(
                    10065,
                    "Location10065",
                    "invalid parameter: expected an object ($geoNear)",
                ))
            }
        };
        let mut key = None;
        let mut spherical = false;
        let mut center = None;
        let mut distance = None;
        let mut location = None;
        let mut multiplier = 1.;
        let mut filter = &empty;
        let mut options = Vec::new();
        for (key_name, item) in spec {
            let name = key_name.as_str().unwrap_or("");
            match name {
                "near" => center = Some(Expression::parse(item,context)?),
                "distanceField" => {
                    let value = item.as_string_bytes().ok_or_else(|| Error::new(
                        16606,"Location16606","$geoNear requires a 'distanceField' option as a String"
                    ))?;
                    distance = Some(field_path(value)?);
                }
                "includeLocs" => {
                    let value = item.as_string_bytes().ok_or_else(|| Error::new(
                        16607,"Location16607","$geoNear requires that 'includeLocs' option is a String"
                    ))?;
                    location = Some(field_path(value)?);
                }
                "spherical" => spherical = crate::operation_command::truthy(item)?,
                "query" => filter = item.as_document().ok_or_else(|| {
                    Error::new(14, "TypeMismatch", "query must be an object")
                })?,
                "distanceMultiplier" => multiplier = numeric(name,item)?,
                "minDistance" | "maxDistance" => {
                    options.push((key_name.clone(), Expression::parse(item,context)?));
                }
                "key" => {
                    let value = item.as_string_bytes().ok_or_else(|| Error::new(
                        14,"TypeMismatch",format!(
                            "$geoNear parameter 'key' must be of type string but found type: {}",
                            bson_type_name(item)
                        )
                    ))?;
                    if value.is_empty() {
                        return Err(Error::bad_value("$geoNear parameter 'key' cannot be the empty string"))
                    }
                    field_path(value)?;
                    key = Some(FieldName::from(value));
                }
                "uniqueDocs" => (),
                "num" => return Err(Error::new(
                    50857,"Location50857","$geoNear no longer supports the 'num' parameter. Use a $limit stage instead."
                )),
                "limit" => return Err(Error::new(
                    50858,"Location50858","$geoNear no longer supports the 'limit' parameter. Use a $limit stage instead."
                )),
                "start" => return Err(Error::new(
                    50856,"Location50856","$geoNear no longer supports the 'start' argument."
                )),
                "collation" => return Err(Error::new(
                    40227,"Location40227","$geoNear does not accept the 'collation' parameter. Instead, specify a collation for the entire aggregation command."
                )),
                _ => return Err(Error::bad_value(format!("Unknown argument to $geoNear: {key_name}"))),
            }
        }
        let center = center.ok_or_else(|| {
            Error::new(
                5860400,
                "Location5860400",
                "$geoNear requires a 'near' argument",
            )
        })?;
        let distance = distance.ok_or_else(|| {
            Error::new(
                25278,
                "Location25278",
                "$geoNear requires a 'distanceField' argument",
            )
        })?;
        let explicit_filter = !filter.is_empty();
        let filter = Query::parse_with_context(filter, context, false)?;
        if filter.near().is_some() {
            return Err(Error::bad_value("Too many geoNear expressions"));
        }
        Ok(Self {
            center,
            options,
            spherical,
            filter,
            explicit_filter,
            key,
            distance,
            location,
            multiplier,
            allow_disk,
            top: None,
            point: true,
            index: None,
            rows: None,
        })
    }

    pub(crate) fn configure(&mut self, top: Option<usize>, point: bool) {
        self.top = top;
        self.point = point || self.location.is_some();
    }

    pub(crate) fn index_id(&self) -> Option<[u8; 12]> {
        self.index.as_ref().map(|i| i.id)
    }

    pub(crate) fn explain_input(&mut self) -> (Index, Query, bool) {
        (
            self.index.take().expect("resolved geographic index"),
            self.filter.clone(),
            self.allow_disk,
        )
    }

    fn predicate(&self) -> Result<Document> {
        // $lookup parses once to track variables, then binds them for
        // each outer document. Fold constants only on the bound pipeline.
        let center = constant("near", &self.center)?;
        if !matches!(center, Bson::Document(_) | Bson::Array(_)) {
            return Err(Error::new(
                5860401,
                "Location5860401",
                "$geoNear requires near argument to be a GeoJSON object or a legacy point(array)",
            ));
        }
        let mut predicate = Document::new();
        predicate.insert(
            if self.spherical {
                "$nearSphere"
            } else {
                "$near"
            },
            center,
        );
        for (name, expr) in &self.options {
            let name = name.as_str().expect("known distance option");
            let value = constant(name, expr)?;
            predicate.insert(format!("${name}"), numeric(name, &value)?);
        }
        Ok(predicate)
    }

    pub(crate) fn resolve(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        collection: &str,
        hint: &Hint,
        strict: bool,
    ) -> Result<()> {
        if self.index.is_some() {
            return Ok(());
        }
        let predicate = self.predicate()?;
        if tx.collection_generation(db, collection)?.is_none() {
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!(
                    "$geoNear requires a geo index to run, but {db}.{collection} does not exist"
                ),
            ));
        }
        let field = match &self.key {
            Some(key) => key.clone(),
            None => tx.geo_near_field(db, collection)?,
        };
        let mut selector = Document::new();
        selector.insert(field, predicate);
        let near = Query::parse(&selector)?;
        let query = if self.filter.match_all() {
            near
        } else {
            self.filter.clone().and(near)
        };
        if hint.natural_direction()?.is_some() {
            return Err(Error::bad_value(
                "geoNear expression not allowed with $natural hint",
            ));
        }
        let policy = tx.index_filter(db, collection, &query, None, Vec::new, hint)?;
        self.index = tx
            .proximity_index(db, collection, &query, policy.hint(hint), strict, &policy)
            .map_err(|e| {
                e.with_plan_context(|attempted| {
                    PlanContext {
                        collation: Some(&crate::collation::description()),
                        ..PlanContext::new(db, collection, &query)
                    }
                    .format_indexed(tx, attempted)
                })
            })?;
        self.filter = query;
        Ok(())
    }

    pub(crate) fn next(&mut self, tx: &mut DocumentTransaction<'_>) -> Result<Option<Value>> {
        if self.rows.is_none() {
            let index = self.index.as_ref().expect("resolved geographic index");
            if !self.filter.proximity_prefix(&index.spec)? {
                // A forced index scan can deliver a row without metadata.
                // Report the same execution error at the first such row.
                let residual = self.filter.without_near();
                let plan = crate::secondary_bounds::Plan::new(index, &residual)?;
                let mut scan = crate::secondary_step::Scan::new(plan, false, true, 0);
                let mut slots = crate::merge_slots::Slots::new(1);
                while let Some(document) =
                    crate::secondary_scan::next_document(&mut scan, &mut slots, tx, index)?
                {
                    if residual.matches(&document)? {
                        let mut message = b"Query returned a document that is unexpectedly missing the geoNear distance: ".to_vec();
                        crate::bson_diagnostic::shared(
                            &mut message,
                            &Value::from_document(document)?,
                            true,
                        )?;
                        return Err(Error::from_bytes(9911902, "Location9911902", message));
                    }
                }
                return Ok(None);
            }
            self.rows = Some(crate::geo::near::ordered(
                tx,
                index,
                &self.filter,
                self.allow_disk,
                self.top,
            )?);
        }
        let Some(document) = self.rows.as_mut().unwrap().next()? else {
            return Ok(None);
        };
        self.decorate(document).map(Some)
    }

    pub(crate) fn decorate(&self, document: Document) -> Result<Value> {
        let (path, near) = self.filter.near().expect("resolved proximity filter");
        let hit = near.closest(&document, path)?.ok_or_else(|| {
            Error::new(
                1,
                "InternalError",
                "proximity result has no matching location",
            )
        })?;
        let distance = hit.distance;
        let point = if self.point {
            Value::from_bson(hit.location.clone())?
        } else {
            Value::missing()
        };
        let doc = Value::from_document(document)?;
        let mut row = assign(
            &doc,
            &self.distance,
            Value::from_bson(Bson::Double(distance * self.multiplier))?,
        );
        if let Some(path) = &self.location {
            row = assign(&row, path, point.clone());
        }
        Ok(row.with_proximity(distance, point))
    }
}

fn assign(row: &Value, path: &[FieldName], value: Value) -> Value {
    let item = if path.len() == 1 {
        value
    } else {
        let empty = Value::object(Vec::new());
        let child = row
            .get(&path[0])
            .filter(|v| v.fields().is_some())
            .unwrap_or(&empty);
        assign(child, &path[1..], value)
    };
    row.with_literal_field(&path[0], Some(item))
}
