//! A multikey document contributes the closest location, including when
//! the closest geometry is a polyline, polygon, or a collection of shapes.
use super::{Near, Units, EARTH_RADIUS};
use crate::error::Result;
use crate::geo::{keys, parse, Part};
use bson::{Bson, Document, FieldName};
use s2rst::s2::{edge_distances, Point, Region};

pub(crate) struct Hit<'a> {
    pub distance: f64,
    pub location: &'a Bson,
}

impl Near {
    pub(crate) fn closest<'a>(
        &self,
        doc: &'a Document,
        path: &[FieldName],
    ) -> Result<Option<Hit<'a>>> {
        Ok(self
            .closest_location(doc, path)?
            .filter(|found| self.min <= found.distance && found.distance <= self.max))
    }

    pub(super) fn closest_location<'a>(
        &self,
        doc: &'a Document,
        path: &[FieldName],
    ) -> Result<Option<Hit<'a>>> {
        self.closest_geometry(doc, path, false)
    }

    pub(crate) fn measurement_distance(
        &self,
        doc: &Document,
        path: &[FieldName],
    ) -> Result<Option<f64>> {
        Ok(self
            .closest_geometry(doc, path, true)?
            .map(|hit| hit.distance)
            .filter(|d| self.min <= *d && *d <= self.max))
    }

    fn closest_geometry<'a>(
        &self,
        doc: &'a Document,
        path: &[FieldName],
        measurement: bool,
    ) -> Result<Option<Hit<'a>>> {
        let mut values = Vec::new();
        keys::collect(doc, path, 0, &mut Default::default(), &mut values)?;
        let mut best: Option<Hit<'_>> = None;
        for value in values {
            let mut consider = |location| -> Result<()> {
                crate::session_cache::check_interrupt()?;
                if let Some(distance) = self.measure(location, measurement)? {
                    if best.as_ref().is_none_or(|found| distance < found.distance) {
                        best = Some(Hit { distance, location });
                    }
                }
                Ok(())
            };
            if !matches!(value, Bson::Array(_) | Bson::Document(_)) {
                continue;
            }
            let many = parse::elements(value)
                .next()
                .is_some_and(|v| matches!(v, Bson::Array(_) | Bson::Document(_)))
                && value.as_document().is_none_or(|o| !o.contains_key("type"));
            if many {
                for location in parse::elements(value) {
                    consider(location)?;
                }
            } else {
                consider(value)?;
            }
        }
        Ok(best)
    }

    fn measure(&self, value: &Bson, measurement: bool) -> Result<Option<f64>> {
        let pair = parse::pair(Some(value), false).ok();
        let center = match self.units {
            Units::Planar => {
                // A measurement scan also evaluates stored GeoJSON points
                // for a planar legacy center without requiring a 2d index.
                let coords = pair.or_else(|| {
                    if measurement && value.as_document()?.get_str("type") == Ok("Point") {
                        parse::json_point(value).ok()
                    } else {
                        None
                    }
                });
                return Ok(coords.map(|p| self.center.distance(p)));
            }
            Units::Meters(p) | Units::Radians(p) => p,
        };
        let radians = if let Some(p) = pair {
            let Some(p) = p.spherical() else {
                return Ok(None);
            };
            center.distance(p).radians()
        } else if value.as_document().is_some_and(|d| d.contains_key("type")) {
            match parse::geometry(value, true) {
                Ok(parts) => parts
                    .iter()
                    .map(|p| p.distance(center))
                    .fold(f64::INFINITY, f64::min),
                Err(e) if e.code == 2 => return Ok(None),
                Err(e) => return Err(e),
            }
        } else {
            return Ok(None);
        };
        let meters = radians * EARTH_RADIUS;
        Ok(Some(if matches!(self.units, Units::Radians(_)) {
            meters / EARTH_RADIUS
        } else {
            meters
        }))
    }
}

impl Part {
    fn distance(&self, point: Point) -> f64 {
        match self {
            Self::Point(p) => point.distance(*p).radians(),
            Self::Line(line) => line
                .windows(2)
                .map(|p| edge_distances::distance_from_segment(point, p[0], p[1]).radians())
                .fold(f64::INFINITY, f64::min),
            Self::Area { polygon, .. } => {
                if polygon.contains_point(&point) {
                    0.
                } else {
                    point.distance(polygon.project_to_boundary(point)).radians()
                }
            }
        }
    }
}
