//! Validate rings before constructing a nested S2 polygon. A MongoDB polygon
//! has one exterior shell and an optional list of disjoint holes.
use super::parse::{array, text, vertices};
use super::Part;
use crate::error::{Error, Result};
use bson::Bson;
use s2rst::s2::{crossing_edge_query::CrossingType, shape_util, LatLng, Loop, Point, Polygon};
use std::collections::BTreeMap;
use std::ops::ControlFlow;

fn key(point: Point) -> [u64; 3] {
    [point.x(), point.y(), point.z()].map(|x| (x + 0.).to_bits())
}

fn position(point: Point) -> String {
    let coords = LatLng::from_point(point);
    format!("[{:.7}, {:.7}]", coords.lat.degrees(), coords.lng.degrees())
}

fn parse_ring(item: &Bson, strict: bool) -> Result<Loop> {
    let mut points = vertices(Some(item), true)?;
    if points.is_empty() {
        return Err(Error::bad_value(format!(
            "Loop has no vertices: {}",
            text(item)?
        )));
    }
    if points.first() != points.last() {
        return Err(Error::bad_value(format!(
            "Loop is not closed, first vertex does not equal last vertex: {}",
            text(item)?
        )));
    }
    points.pop();
    if points.len() < 3 {
        return Err(Error::bad_value(format!(
            "Loop must have at least 3 different vertices, {} unique vertices were provided: {}",
            points.len(),
            text(item)?
        )));
    }
    let mut seen = BTreeMap::new();
    for (i, point) in points.iter().enumerate() {
        if let Some(j) = seen.insert(key(*point), i) {
            return Err(Error::bad_value(format!(
                "Loop is not valid: {} Duplicate vertices: {j} and {i}",
                text(item)?
            )));
        }
    }
    let mut ring = Loop::new(points);
    if let Err(error) = ring.validate() {
        return Err(Error::bad_value(format!(
            "Loop is not valid: {} {error}",
            text(item)?
        )));
    }
    // Stop at the first crossing. Collecting the full set of intersections
    // can use quadratic space for a self-intersecting input.
    let mut crossing = None;
    let _ = shape_util::visit_crossing_edge_pairs(
        ring.shape_index(),
        CrossingType::Interior,
        &mut |a, b, _| {
            let x = a.id.edge_id as usize;
            let y = b.id.edge_id as usize;
            crossing = Some((x.min(y), x.max(y)));
            ControlFlow::Break(())
        },
    );
    if let Some((a, b)) = crossing {
        return Err(Error::bad_value(format!(
            "Loop is not valid: {} Edges {a} and {b} cross. Edge locations in degrees: {}-{} and {}-{}",
            text(item)?,position(ring.vertex(a)),position(ring.vertex(a+1)),
            position(ring.vertex(b)),position(ring.vertex(b+1)))));
    }
    if !strict {
        ring.normalize();
    }
    Ok(ring)
}

pub(super) fn parse(coords: Option<&Bson>, strict: bool) -> Result<Part> {
    let rows = array(coords, "Polygon coordinates must be an array")?;
    let coords = coords.expect("validated coordinates");
    if rows.is_empty() {
        return Err(Error::bad_value("Polygon has no loops."));
    }
    if strict && rows.len() != 1 {
        return Err(Error::bad_value(format!(
            "Only one simple loop is allowed in a big polygon, instead provided {} loops: {}",
            rows.len(),
            text(coords)?
        )));
    }
    let mut rings = Vec::<Loop>::with_capacity(rows.len());
    let mut edges = BTreeMap::new();
    for (i, row) in rows.iter().enumerate() {
        crate::session_cache::check_interrupt()?;
        let ring = parse_ring(row, strict)?;
        if rows.len() > 1 {
            for j in 0..ring.num_vertices() {
                let a = key(ring.vertex(j));
                let b = key(ring.vertex(j + 1));
                if let Some((k, l)) = edges.insert((a.min(b), a.max(b)), (i, j)) {
                    return Err(Error::bad_value(format!("Polygon isn't valid: Duplicate edge: loop {i}, edge {j} and loop {k}, edge {l} {}",text(coords)?)));
                }
            }
        }
        if let Some(shell) = rings.first() {
            if !shell.contains_loop(&ring) {
                return Err(Error::bad_value(format!("Secondary loops not contained by first exterior loop - secondary loops must be holes: {} first loop: {}",text(row)?,text(&rows[0])?)));
            }
        }
        rings.push(ring);
    }
    let polygon = Polygon::from_loops(rings);
    if rows.len() > 1 {
        if let Some(error) = polygon.find_validation_error() {
            return Err(Error::bad_value(format!(
                "Polygon isn't valid: {} {}",
                error.message,
                text(coords)?
            )));
        }
        if polygon.loops().iter().any(|l| l.depth() > 1) {
            return Err(Error::bad_value(format!(
                "Invalid nesting of polygon loops: {}",
                text(coords)?
            )));
        }
    }
    Ok(Part::Area {
        polygon: Box::new(polygon),
        strict,
    })
}
