//! Parsing and exact distances shared by $near, $nearSphere and $geoNear.
//! Spherical distances are calculated in meters. Legacy nearSphere requests
//! convert back to radians after measuring the closest stored geometry.
use super::parse::{elements, json_point, pair, text};
mod distance;
mod explain;
pub(crate) use explain::Proximity;
mod search;
use super::Pair;
use crate::arithmetic::as_double;
use crate::bson_diagnostic::{self, stream_double};
use crate::error::{Error, Result};
use bson::{Bson, Document, FieldName};
use s2rst::s2::Point;

const EARTH_RADIUS: f64 = 6_378_100.;

#[derive(Clone, Copy)]
enum Units {
    Planar,
    Radians(Point),
    Meters(Point),
}

pub(crate) struct Near {
    pub source: Document,
    center: Pair,
    units: Units,
    near_sphere: bool,
    min: f64,
    max: f64,
}

pub(crate) fn prohibited() -> Error {
    Error::new(5626500, "Location5626500", "$geoNear, $near, and $nearSphere are not allowed in this context, as these operators require sorting geospatial data. If you do not need sort, consider using $geoWithin instead. Check out https://dochub.mongodb.org/core/near-sort-operation and https://dochub.mongodb.org/core/nearSphere-sort-operationfor more details.")
}

fn document(item: &Bson) -> Document {
    match item {
        Bson::Document(d) => d.clone(),
        Bson::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (FieldName::from(i.to_string()), v.clone()))
            .collect(),
        _ => Document::new(),
    }
}

fn as_json(value: &Bson) -> Result<Pair> {
    if let Ok(name) = value.as_document().unwrap().get_str("type") {
        if name != "Point" {
            let kind = match name {
                "LineString" | "Polygon" | "MultiPoint" | "MultiLineString" | "MultiPolygon"
                | "GeometryCollection" => name,
                _ => "unknown",
            };
            return Err(Error::bad_value(format!(
                "Expected geojson geometry with type Point, but got type {kind}"
            )));
        }
    }
    json_point(value)
}

fn distance_option(name: &FieldName, item: &Bson, inner: bool) -> Result<f64> {
    let min = name == "$minDistance";
    let v = as_double(item);
    if let Some(x) = v {
        if x >= 0. && (!inner || x.is_finite()) {
            return Ok(x);
        }
    }
    let (code, location) = match (inner, min, v.is_some()) {
        (true, _, _) => (2, "BadValue"),
        (_, true, false) => (16893, "Location16893"),
        (_, true, true) => (16894, "Location16894"),
        (_, false, false) => (16895, "Location16895"),
        (_, false, true) => (16896, "Location16896"),
    };
    let what = if v.is_some() {
        "non-negative"
    } else {
        "a number"
    };
    Err(Error::new(code, location, format!("{name} must be {what}")))
}

fn geojson_arg(arg: &Bson) -> Result<Pair> {
    let value = Bson::Document(document(arg));
    if pair(Some(&value), true).is_ok() {
        return Err(Error::bad_value(format!(
            "$near requires geojson point, given {}",
            text(&value)?
        )));
    }
    as_json(&value).map_err(|e| {
        let mut msg = b"invalid point in geo near query $geometry argument: ".to_vec();
        if let Err(error) = bson_diagnostic::value(&mut msg, &value) {
            return error;
        }
        msg.extend_from_slice(b"  ");
        msg.extend_from_slice(&e.message);
        Error::from_bytes(2, "BadValue", msg)
    })
}

impl Near {
    // A spherical lower bound is an upper bound around the antipode. The
    // distance stage still checks both bounds on each matching measurement.
    pub(super) fn inner_region(&self) -> Option<Document> {
        let min = match self.units {
            Units::Planar => return None,
            Units::Radians(_) => self.min,
            Units::Meters(_) => self.min / EARTH_RADIUS,
        };
        if min <= 0.0 || min > std::f64::consts::PI {
            return None;
        }
        let x = self.center.x;
        let opposite = if x < 0.0 { x + 180.0 } else { x - 180.0 };
        Some(bson::doc! {"$centerSphere":[[opposite,-self.center.y],std::f64::consts::PI-min]})
    }

    pub(super) fn metric_center(&self) -> (Document, Document) {
        let x = self.center.x;
        let y = self.center.y;
        let center = if matches!(self.units, Units::Meters(_)) {
            bson::doc! {"type":"Point","coordinates":[x,y]}
        } else {
            bson::doc! {"0":x,"1":y}
        };
        let within = match self.units {
            Units::Planar => bson::doc! {"$center":[[x,y],self.max]},
            Units::Radians(_) => bson::doc! {"$centerSphere":[[x,y],self.max]},
            Units::Meters(_) => bson::doc! {"$centerSphere":[[x,y],self.max/EARTH_RADIUS]},
        };
        (center, within)
    }

    pub(crate) fn parse(source: &Document, op: &str, value: &Bson) -> Result<Self> {
        if source.keys().next().and_then(FieldName::as_str) != Some(op)
            || !matches!(value, Bson::Array(_) | Bson::Document(_))
        {
            return Err(Error::bad_value(format!(
                "near must be first in: {}",
                text(&Bson::Document(source.clone()))?
            )));
        }
        let mut min = 0.;
        let mut max = f64::MAX;
        let mut near_sphere = op == "$nearSphere";
        let geojson;
        let legacy = match pair(Some(value), false) {
            Ok(point) => {
                let mut fields = elements(value).skip(2);
                match (fields.next(), fields.next()) {
                    (None, _) => Some(point),
                    (Some(item), None) => {
                        if let Some(d) = as_double(item) {
                            if d < 0. || d.is_nan() {
                                return Err(Error::new(
                                    18522,
                                    "Location18522",
                                    "max distance must be non-negative",
                                ));
                            }
                            max = d;
                            Some(point)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let direct = value.as_document().and_then(|_| as_json(value).ok());
        let center = if let Some(point) = legacy.or(direct) {
            geojson = legacy.is_none();
            for (name, arg) in source.iter().skip(1) {
                match name.as_str() {
                    Some("$minDistance") => min = distance_option(name, arg, false)?,
                    Some("$maxDistance") => max = distance_option(name, arg, false)?,
                    Some("$uniqueDocs") => (),
                    _ => {
                        return Err(Error::new(
                            34413,
                            "Location34413",
                            format!("invalid argument in geo near query: {name}"),
                        ))
                    }
                }
            }
            point
        } else {
            if let Some((key, item)) = source.iter().nth(1) {
                return Err(Error::bad_value(format!("geo near accepts just one argument when querying for a GeoJSON point. Extra field found: {key}: {}",text(item)?)));
            }
            let mut point = None;
            geojson = true;
            near_sphere = false;
            for (key, arg) in &document(value) {
                match key.as_str() {
                    Some("$geometry") => {
                        if matches!(arg, Bson::Document(_) | Bson::Array(_)) {
                            point = Some(geojson_arg(arg)?);
                        }
                    }
                    Some("$minDistance") => min = distance_option(key, arg, true)?,
                    Some("$maxDistance") => max = distance_option(key, arg, true)?,
                    _ => {
                        return Err(Error::bad_value(format!(
                            "invalid argument in geo near query: {key}"
                        )))
                    }
                }
            }
            point.ok_or_else(|| Error::bad_value("$geometry is required for geo near query"))?
        };
        let units = if geojson {
            Units::Meters(center.spherical().expect("checked GeoJSON point"))
        } else if near_sphere {
            Units::Radians(center.spherical().ok_or_else(|| {
                Error::bad_value("Legacy point is out of bounds for spherical query")
            })?)
        } else {
            Units::Planar
        };
        Ok(Self {
            source: source.clone(),
            center,
            units,
            near_sphere,
            min,
            max,
        })
    }

    pub(crate) fn diagnostic(&self, path: &[u8], output: &mut Vec<u8>) {
        output.extend_from_slice(b"GEONEAR  field=");
        output.extend_from_slice(path);
        output.extend_from_slice(
            format!(
                " maxdist={} isNearSphere={}",
                stream_double(self.max),
                u8::from(self.near_sphere)
            )
            .as_bytes(),
        );
    }

    pub(crate) fn supports(&self, direction: &Bson) -> bool {
        match direction.as_str() {
            Some("2d") => !matches!(self.units, Units::Meters(_)),
            Some("2dsphere") => !matches!(self.units, Units::Planar),
            _ => false,
        }
    }
}

mod scan;
pub(crate) use scan::{ordered, ordered_references, visit};

impl Near {
    pub(crate) fn bounds(&self, kind: super::index::Kind) -> Result<crate::index_bounds::Bounds> {
        use super::index::Kind;
        use crate::index_bounds::Bounds;
        if self.max == f64::MAX || !self.max.is_finite() {
            return Ok(Bounds::all());
        }
        let shape = match (kind, self.units) {
            (Kind::Plane(_), Units::Planar) => super::Shape::Circle(self.center, self.max),
            (Kind::Sphere(s), Units::Meters(point)) if s.version == 3 => {
                super::Shape::Cap(point, self.max / EARTH_RADIUS)
            }
            (Kind::Sphere(s), Units::Radians(point)) if s.version == 3 => {
                super::Shape::Cap(point, self.max)
            }
            _ => return Ok(Bounds::all()),
        };
        shape.bounds(kind)
    }
}
