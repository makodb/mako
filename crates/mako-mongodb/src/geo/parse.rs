use super::{polygon, Pair, Part, Predicate, Shape};
use crate::arithmetic::as_double;
use crate::bson_diagnostic::{document, stream_double, value};
use crate::command::bson_type_name;
use crate::error::{Error, Result};
use bson::{Bson, Document, FieldName};
use s2rst::s2::{polyline::Polyline, Point};

pub(super) fn text(item: &Bson) -> Result<String> {
    let mut buf = Vec::new();
    value(&mut buf, item)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn field(prefix: &str, key: &FieldName, item: &Bson) -> Result<Error> {
    let mut buf = prefix.as_bytes().to_vec();
    buf.extend_from_slice(key.as_bytes());
    buf.extend_from_slice(b": ");
    value(&mut buf, item)?;
    Ok(Error::from_bytes(2, "BadValue", buf))
}

fn unsupported(reason: &str, source: &Document) -> Result<Error> {
    let mut buf = reason.as_bytes().to_vec();
    document(&mut buf, source)?;
    Ok(Error::from_bytes(2, "BadValue", buf))
}

fn kind(item: Option<&Bson>) -> &'static str {
    item.map_or("missing", bson_type_name)
}

pub(super) fn elements(item: &Bson) -> impl Iterator<Item = &Bson> {
    item.as_array()
        .into_iter()
        .flatten()
        .chain(item.as_document().into_iter().flat_map(Document::values))
}

pub(super) fn pair(item: Option<&Bson>, exact: bool) -> Result<Pair> {
    let Some(item @ (Bson::Array(_) | Bson::Document(_))) = item else {
        return Err(Error::bad_value(format!(
            "Point must be an array or object, instead got type {}",
            kind(item)
        )));
    };
    let mut fields = elements(item);
    let mut number = || {
        let v = fields.next();
        v.and_then(as_double).ok_or_else(|| {
            Error::bad_value(format!(
                "Point must only contain numeric elements, instead got type {}",
                kind(v)
            ))
        })
    };
    let point = Pair {
        x: number()?,
        y: number()?,
    };
    if exact && fields.next().is_some() {
        return Err(Error::bad_value(
            "Point must only contain two numeric elements",
        ));
    }
    if !point.finite() {
        return Err(Error::bad_value("Point coordinates must be finite numbers"));
    }
    Ok(point)
}

fn spherical(p: Pair) -> Result<Point> {
    p.spherical().ok_or_else(|| {
        Error::bad_value(format!(
            "Longitude/latitude is out of bounds, lng: {} lat: {}",
            stream_double(p.x),
            stream_double(p.y)
        ))
    })
}

impl Predicate {
    pub(crate) fn parse(source: &Document, op: &str, operand: &Bson) -> Result<Self> {
        if let Some((key, arg)) = source.iter().nth(1) {
            return Err(field("can't parse extra field: ", key, arg)?);
        }
        let spec = operand
            .as_document()
            .ok_or_else(|| Error::bad_value("geometry must be an object"))?;
        let intersects = op == "$geoIntersects";
        let mut shape = None;
        let mut projectable = true;
        for (key, arg) in spec {
            if op == "$geoWithin" && shape.is_some() {
                return Err(field(
                    "$geoWithin doesn't accept multiple shapes ",
                    &op.into(),
                    operand,
                )?);
            }
            if key.as_str() == Some("$uniqueDocs") {
                continue;
            }
            if !matches!(arg, Bson::Array(_) | Bson::Document(_)) {
                return Err(field("unknown geo specifier: ", key, arg)?);
            }
            let mut items = elements(arg);
            projectable = true;
            shape = Some(match key.as_str() {
                Some("$box") => Shape::Box(pair(items.next(), true)?, pair(items.next(), true)?),
                Some("$polygon") => {
                    let mut ring = Vec::new();
                    for (i, point) in items.enumerate() {
                        if i % 1024 == 0 {
                            crate::session_cache::check_interrupt()?;
                        }
                        ring.push(pair(Some(point), true)?);
                    }
                    if ring.len() < 3 {
                        return Err(Error::bad_value(format!(
                            "Polygon must have at least 3 points, instead got {} vertices",
                            ring.len()
                        )));
                    }
                    Shape::Polygon(ring)
                }
                Some("$center" | "$centerSphere") => {
                    let center = pair(items.next(), true)?;
                    let size = items.next();
                    let Some(radius) = size.and_then(as_double).filter(|v| *v >= 0.) else {
                        let repr = match size {
                            Some(v) => text(v)?,
                            None => "EOO".to_string(),
                        };
                        return Err(Error::bad_value(format!(
                            "Radius must be a non-negative number: {repr}"
                        )));
                    };
                    if items.next().is_some() {
                        return Err(Error::bad_value(
                            "Only 2 fields allowed for circular region, but more were provided",
                        ));
                    }
                    if key.as_str() == Some("$center") {
                        Shape::Circle(center, radius)
                    } else {
                        Shape::Cap(spherical(center)?, radius)
                    }
                }
                Some("$geometry")
                    if matches!(arg, Bson::Array(_))
                        || items.next().and_then(as_double).is_some() =>
                {
                    let point = pair(Some(arg), true)?;
                    let projected = point.spherical();
                    projectable = projected.is_some();
                    Shape::Geometry(projected.into_iter().map(Part::Point).collect())
                }
                Some("$geometry") => Shape::Geometry(geometry(arg, false)?),
                _ => return Err(field("unknown geo specifier: ", key, arg)?),
            });
        }
        let shape = shape.ok_or_else(|| Error::bad_value("geo query doesn't have any geometry"))?;
        if intersects {
            if !projectable || !matches!(shape, Shape::Geometry(_) | Shape::Cap(..)) {
                return Err(unsupported(
                    "$geoIntersect not supported with provided geometry: ",
                    source,
                )?);
            }
        } else if matches!(&shape,Shape::Geometry(parts) if !parts.iter().any(|p| matches!(p,Part::Area{..})))
        {
            return Err(unsupported(
                "$within not supported with provided geometry: ",
                source,
            )?);
        }
        Ok(Self {
            source: source.clone(),
            bucket: false,
            shape,
            intersects,
        })
    }
}

const STRICT: &str = "urn:x-mongodb:crs:strictwinding:EPSG:4326";

fn crs(doc: &Document, polygon: bool) -> Result<bool> {
    let Some(item) = doc.get("crs") else {
        return Ok(false);
    };
    if !matches!(item, Bson::Document(_) | Bson::Array(_)) {
        return Err(Error::bad_value(format!(
            "GeoJSON CRS must be an object, instead got type {}",
            bson_type_name(item)
        )));
    }
    let object = item.as_document();
    if object.and_then(|d| d.get_str("type").ok()) != Some("name") {
        return Err(Error::bad_value(
            r#"GeoJSON CRS must have field "type": "name""#,
        ));
    }
    let props = object.and_then(|d| d.get("properties"));
    let Some(Bson::Document(props)) = props else {
        return Err(Error::bad_value(format!(
            r#"CRS must have field "properties" which is an object, instead got type {}"#,
            kind(props)
        )));
    };
    let name = props.get("name");
    match name.and_then(Bson::as_str) {
        Some(STRICT) if polygon => Ok(true),
        Some(STRICT) => Err(Error::bad_value(
            "Strict winding order CRS is only supported by polygon",
        )),
        Some("EPSG:4326" | "urn:ogc:def:crs:OGC:1.3:CRS84") => Ok(false),
        Some(other) => Err(Error::bad_value(format!("Unknown CRS name: {other}"))),
        None => Err(Error::bad_value(format!(
            r#"In CRS, "properties.name" must be a string, instead got type {}"#,
            kind(name)
        ))),
    }
}

pub(super) fn array<'a>(coords: Option<&'a Bson>, subject: &str) -> Result<&'a [Bson]> {
    match coords {
        Some(Bson::Array(items)) => Ok(items),
        _ => Err(Error::bad_value(format!(
            "{subject}, instead got type {}",
            kind(coords)
        ))),
    }
}

pub(super) fn vertices(coords: Option<&Bson>, dedup: bool) -> Result<Vec<Point>> {
    let items = array(
        coords,
        "GeoJSON coordinates must be an array of coordinates",
    )?;
    let mut points = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        if i % 1024 == 0 {
            crate::session_cache::check_interrupt()?;
        }
        array(Some(item), "GeoJSON coordinates must be an array")?;
        let p = spherical(pair(Some(item), false)?)?;
        if !dedup || points.last() != Some(&p) {
            points.push(p);
        }
    }
    Ok(points)
}

fn line(coords: Option<&Bson>) -> Result<Part> {
    let points = vertices(coords, true)?;
    if points.len() < 2 {
        return Err(Error::bad_value(format!(
            "GeoJSON LineString must have at least 2 vertices, instead got {} vertices: {}",
            points.len(),
            text(coords.unwrap())?
        )));
    }
    let line = Polyline::new(points);
    if let Err(message) = line.validate() {
        return Err(Error::bad_value(format!("Invalid LineString: {message}")));
    }
    Ok(Part::Line(line))
}

pub(super) fn json_point(item: &Bson) -> Result<Pair> {
    let doc = item.as_document().expect("GeoJSON object");
    crs(doc, false)?;
    let p = pair(doc.get("coordinates"), false)?;
    let _ = spherical(p)?;
    Ok(p)
}

pub(super) fn geometry(item: &Bson, stored: bool) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    append(item, stored, false, &mut parts)?;
    Ok(parts)
}

fn append(item: &Bson, stored: bool, nested: bool, parts: &mut Vec<Part>) -> Result<()> {
    let object = item.as_document().expect("GeoJSON object");
    let coords = object.get("coordinates");
    match object.get_str("type").unwrap_or("") {
        "Point" => parts.push(Part::Point(spherical(json_point(item)?)?)),
        "LineString" => {
            crs(object, false)?;
            parts.push(line(coords)?);
        }
        "Polygon" => {
            let strict = crs(object, true)?;
            if strict && stored {
                return Err(Error::bad_value(
                    "Strict winding order is only supported for queries",
                ));
            }
            parts.push(polygon::parse(coords, strict)?);
        }
        "MultiPoint" => {
            crs(object, false)?;
            let points = vertices(coords, false)?;
            if points.is_empty() {
                return Err(Error::bad_value(
                    "MultiPoint coordinates must have at least 1 element",
                ));
            }
            parts.extend(points.into_iter().map(Part::Point));
        }
        name @ ("MultiLineString" | "MultiPolygon" | "GeometryCollection") => {
            if nested && name == "GeometryCollection" {
                return Err(Error::bad_value(format!(
                    "GeometryCollections cannot be nested: {}",
                    text(item)?
                )));
            }
            crs(object, false)?;
            let field = if name == "GeometryCollection" {
                "geometries"
            } else {
                "coordinates"
            };
            let items = array(
                object.get(field),
                &format!("{name} {field} must be an array"),
            )?;
            if items.is_empty() {
                return Err(Error::bad_value(format!(
                    "{name} {field} must have at least 1 element"
                )));
            }
            for (i, item) in items.iter().enumerate() {
                crate::session_cache::check_interrupt()?;
                match name {
                    "MultiLineString" => parts.push(line(Some(item))?),
                    "MultiPolygon" => parts.push(polygon::parse(Some(item), false)?),
                    _ => {
                        if !matches!(item, Bson::Document(_)) {
                            return Err(Error::bad_value(format!("Element {i} of \"geometries\" must be an object, instead got type {}: {}",bson_type_name(item),text(item)?)));
                        }
                        append(item, stored, true, parts)?;
                    }
                }
            }
        }
        _ => {
            let error = if nested {
                "Unknown GeoJSON type: "
            } else {
                "unknown GeoJSON type: "
            };
            return Err(unsupported(error, object)?);
        }
    }
    Ok(())
}
