//! MongoDB's legacy coordinate-pair and GeoJSON predicates.
//! Parse the request once. Match stored objects as a single geometry, leaving
//! traversal of arrays of separate geometries to the shared query walker.
mod bounds;
mod cover;
pub(crate) mod index;
pub(crate) mod keys;
pub(crate) mod near;
mod parse;
mod polygon;
mod sphere;
pub(crate) mod stage;

use crate::arithmetic::as_double;
use crate::error::Result;
use crate::expression_value::Data;
use crate::value_view::ValueView;
use bson::{Bson, Document};
use s2rst::s2::{LatLng, Point};
use sphere::Part;

pub(crate) struct Predicate {
    pub(crate) source: Document,
    pub(crate) bucket: bool,
    shape: Shape,
    intersects: bool,
}

enum Shape {
    Box(Pair, Pair),
    Circle(Pair, f64),
    Polygon(Vec<Pair>),
    Cap(Point, f64),
    Geometry(Vec<Part>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Pair {
    x: f64,
    y: f64,
}

impl Pair {
    fn finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    fn spherical(self) -> Option<Point> {
        (self.x.abs() <= 180. && self.y.abs() <= 90.)
            .then(|| LatLng::from_degrees(self.y, self.x).to_point())
    }

    fn distance(self, other: Self) -> f64 {
        let x = self.x - other.x;
        let y = self.y - other.y;
        (x * x + y * y).sqrt()
    }

    fn in_box(self, a: Self, b: Self) -> bool {
        self.x >= a.x.min(b.x)
            && self.x <= a.x.max(b.x)
            && self.y >= a.y.min(b.y)
            && self.y <= a.y.max(b.y)
    }

    fn in_polygon(self, ring: &[Self]) -> Result<bool> {
        // The query polygon need not be closed. Count upward and downward
        // crossings with one endpoint open so vertices are counted once.
        let mut prev = ring[ring.len() - 1];
        let mut inside = false;
        for (index, &next) in ring.iter().enumerate() {
            if index % 1024 == 0 {
                crate::session_cache::check_interrupt()?;
            }
            if self == next || ((next.x == prev.x || next.y == prev.y) && self.in_box(prev, next)) {
                return Ok(true);
            }
            if (prev.y >= self.y) != (next.y >= self.y) {
                let x = prev.x + (self.y - prev.y) * (next.x - prev.x) / (next.y - prev.y);
                if self.x <= x {
                    inside = !inside;
                }
            }
            prev = next;
        }
        Ok(inside)
    }
}

// A stored pair can have trailing elements or named coordinates. Read
// only the first two fields in BSON order, even in an intermediate row.
fn stored_pair(value: ValueView<'_>) -> Option<Pair> {
    fn pair<'a>(mut values: impl Iterator<Item = ValueView<'a>>) -> Option<Pair> {
        Some(Pair {
            x: as_double(values.next()?.scalar()?)?,
            y: as_double(values.next()?.scalar()?)?,
        })
    }
    if let Some(array) = value.array() {
        return pair(array.iter());
    }
    match value {
        ValueView::Bson(Bson::Document(doc)) => pair(doc.values().map(ValueView::Bson)),
        ValueView::Shared(value) => match value.data() {
            Data::Object { fields, .. } => pair(
                fields
                    .iter()
                    .filter(|(_, v)| !v.is_missing())
                    .map(|(_, v)| ValueView::Shared(v)),
            ),
            _ => None,
        },
        _ => None,
    }
}

impl Predicate {
    pub(crate) fn matches(&self, value: ValueView<'_>) -> Result<bool> {
        if let Some(pair) = stored_pair(value).filter(|pair| pair.finite()) {
            return self.matches_pair(pair);
        }
        let Some(object) = value.document() else {
            return Ok(false);
        };
        let Some(name) = object
            .get("type")
            .and_then(ValueView::scalar)
            .and_then(Bson::as_str)
        else {
            return Ok(false);
        };
        // A stored Point can be projected onto the plane. Lines, areas and
        // collections still require a spherical predicate.
        if name != "Point" && !matches!(self.shape, Shape::Cap(..) | Shape::Geometry(_)) {
            return Ok(false);
        }
        if name == "Point" && object.get("crs").is_none() {
            return match object.get("coordinates").and_then(stored_pair) {
                Some(p) if p.spherical().is_some() => self.matches_pair(p),
                _ => Ok(false),
            };
        }
        if !matches!(
            name,
            "Point"
                | "MultiPoint"
                | "LineString"
                | "MultiLineString"
                | "Polygon"
                | "MultiPolygon"
                | "GeometryCollection"
        ) {
            return Ok(false);
        }
        let materialized;
        let value = match value {
            ValueView::Bson(value) => value,
            ValueView::Shared(value) => {
                materialized = value.materialize(crate::MAX_BSON_BYTES)?;
                &materialized
            }
        };
        if name == "Point" {
            if let Ok(pair) = parse::json_point(value) {
                return self.matches_pair(pair);
            }
            return Ok(false);
        }
        match parse::geometry(value, true) {
            Ok(parts) => self.matches_parts(&parts),
            Err(error) if error.code == 2 => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn matches_pair(&self, pair: Pair) -> Result<bool> {
        match &self.shape {
            Shape::Box(a, b) => Ok(pair.in_box(*a, *b)),
            Shape::Circle(center, radius) => Ok(pair.distance(*center) <= *radius),
            Shape::Polygon(ring) => pair.in_polygon(ring),
            Shape::Cap(..) | Shape::Geometry(_) => match pair.spherical() {
                Some(point) => self.matches_parts(&[Part::Point(point)]),
                None => Ok(false),
            },
        }
    }

    fn matches_parts(&self, parts: &[Part]) -> Result<bool> {
        for part in parts {
            crate::session_cache::check_interrupt()?;
            let matched = match &self.shape {
                Shape::Cap(center, radius) => !self.intersects && part.inside_cap(*center, *radius),
                Shape::Geometry(queries) => {
                    let mut hit = false;
                    for query in queries {
                        crate::session_cache::check_interrupt()?;
                        let matches = if self.intersects {
                            query.intersects(part)
                        } else {
                            query.contains(part)
                        };
                        if matches {
                            hit = true;
                            break;
                        }
                    }
                    hit
                }
                _ => false,
            };
            // Intersection requires one hit. Containment requires every part.
            if matched == self.intersects {
                return Ok(matched);
            }
        }
        Ok(!self.intersects && !parts.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression_value::Value;
    use bson::{bson, doc};

    #[test]
    fn planar_regions_read_stored_points_in_bson_and_pipeline_rows() {
        for shape in [
            bson!({"$box": [[12, -9], [18, -3]]}),
            bson!({"$center": [[15, -6], 3]}),
            bson!({"$polygon": [[10, -10], [20, -10], [15, 0]]}),
        ] {
            let source = doc! {"$geoWithin": &shape};
            let predicate = Predicate::parse(&source, "$geoWithin", &shape).unwrap();
            for (location, expected) in [
                (bson!([15, -7]), true),
                (bson!({"type": "Point", "coordinates": [15, -7, 40]}), true),
                (
                    bson!({"type": "Point", "coordinates": [15, -7],
                        "crs": {"type": "name", "properties": {"name": "EPSG:4326"}}}),
                    true,
                ),
                (bson!({"type": "Point", "coordinates": [15, -27]}), false),
                (bson!({"type": "Point", "coordinates": [15]}), false),
                (
                    bson!({"type": "Point", "coordinates": [15, -7], "crs": {}}),
                    false,
                ),
                (
                    bson!({"type": "MultiPoint", "coordinates": [[15, -7]]}),
                    false,
                ),
            ] {
                let row = Value::from_bson(location.clone()).unwrap();
                for view in [ValueView::Bson(&location), ValueView::Shared(&row)] {
                    assert_eq!(
                        predicate.matches(view).unwrap(),
                        expected,
                        "{shape:?} {location:?}"
                    );
                }
            }
        }
        let invalid = bson!({"$box": [{"type":"Point","coordinates":[15,-7]},[20,3]]});
        assert!(Predicate::parse(&doc! {"$geoWithin": &invalid}, "$geoWithin", &invalid).is_err());
    }
}
