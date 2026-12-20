//! Time-series $geoNear over a measurement evaluates the region and the
//! closest distance after unpacking. A metadata path can use the ordinary
//! proximity cursor on buckets before the unpack stage.
use super::*;
use crate::geo::near::Near;
use crate::timeseries::index::meta_path;
use bson::{doc, FieldPath};

pub(crate) struct Distance {
    path: Vec<FieldName>,
    target: Vec<FieldName>,
    multiplier: f64,
    region: Query,
    pub(crate) buckets: Query,
    near: Near,
    explanation: Document,
}

impl Source {
    pub(crate) fn allow_disk(&self) -> bool {
        self.allow_disk
    }

    pub(crate) fn metadata_path(&self, meta: Option<&str>) -> Option<FieldName> {
        meta_path(meta, self.key.as_ref()?)
    }

    pub(crate) fn for_series(&mut self, meta: Option<&str>) -> Result<Option<Distance>> {
        let key = self.key.as_ref().ok_or_else(|| {
            Error::new(
                5892921,
                "Location5892921",
                "Must specify 'key' option for $geoNear on a time-series collection",
            )
        })?;
        if self.explicit_filter {
            return Err(Error::new(1938439,"Location1938439",
                "Must not specify 'query' for $geoNear on a time-series collection; use $match instead"));
        }
        if let Some(physical) = self.metadata_path(meta) {
            self.key = Some(physical);
            return Ok(None);
        }
        if self.location.is_some() {
            return Err(Error::new(
                5860208,
                "Location5860208",
                "$geoNear 'includeLocs' is not supported on time-series metrics",
            ));
        }
        let predicate = self.predicate()?;
        let (op, value) = predicate.iter().next().expect("a near predicate");
        let near = Near::parse(&predicate, op.as_str().unwrap(), value).map_err(|e| {
            let mut message = b"Unable to parse geoNear query: ".to_vec();
            message.extend_from_slice(&e.message);
            Error::from_bytes(6330900, "Location6330900", message)
        })?;
        let (center, region) = near.metric_center();
        let mut buckets = Query::bucket_region(key, "$geoWithin", &region)?;
        if let Some(inner) = near.inner_region() {
            buckets = buckets.and(Query::bucket_region(key, "$geoWithin", &inner)?);
        }
        let region = Query::parse(&doc! {key.clone():{"$geoWithin":region}})?;
        let field = self.distance.join_names(".");
        let explanation = doc! {"$_internalComputeGeoNearDistance":{
            "near":center,"key":key.clone(),"distanceField":field,"distanceMultiplier":self.multiplier
        }};
        Ok(Some(Distance {
            path: key.split('.').collect(),
            target: self.distance.clone(),
            multiplier: self.multiplier,
            region,
            buckets,
            near,
            explanation,
        }))
    }
}

impl Distance {
    pub(crate) fn explain(&self) -> Document {
        self.explanation.clone()
    }

    pub(crate) fn order(&self) -> Bson {
        Bson::Document(doc! {self.target.join_names("."):1})
    }

    pub(crate) fn apply(&self, value: Value) -> Result<Option<Value>> {
        if !self.region.matches(&value)? {
            return Ok(None);
        }
        let Bson::Document(row) = value.materialize(crate::expression::MAX_RESULT_BYTES)? else {
            return Ok(None);
        };
        let Some(distance) = self.near.measurement_distance(&row, &self.path)? else {
            return Ok(None);
        };
        let scaled = Value::from_bson(Bson::Double(distance * self.multiplier))?;
        Ok(Some(assign(&value, &self.target, scaled)))
    }
}
