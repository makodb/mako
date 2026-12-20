//! A time-series spherical key covers the points in one bucket together.
//! The physical index stores S2 cells with the bucket's record locator.
use super::*;
use s2rst::s2::Point;

fn parse(item: &Bson, name: Option<&FieldName>) -> Result<Point> {
    if matches!(item, Bson::Array(_)) || elements(item).next().and_then(as_double).is_some() {
        let p = pair(Some(item), false)?;
        return p.spherical().ok_or_else(|| {
            Error::new(
                167551,
                "Location167551",
                format!(
                    "Can't extract geo keys: Longitude/latitude is out of bounds, lng: {} lat: {}",
                    stream_double(p.x),
                    stream_double(p.y)
                ),
            )
        });
    }
    let Some(doc) = item.as_document() else {
        let mut error = b"geo element must be an array or object: ".to_vec();
        if let Some(name) = name {
            error.extend_from_slice(name.as_bytes());
        }
        error.extend_from_slice(b": ");
        bson_diagnostic::value(&mut error, item)?;
        return Err(Error::from_bytes(2, "BadValue", error));
    };
    let shape = geometry(item, true)?;
    if doc.get_str("type") == Ok("Point") {
        if let [Part::Point(p)] = shape.as_slice() {
            return Ok(*p);
        }
    }
    Err(Error::new(
        183493,
        "Location183493",
        "Time-series collections '2dsphere' indexes only support point data",
    ))
}

pub(super) fn covering(
    doc: &Document,
    path: &[FieldName],
    arrays: &mut BTreeSet<usize>,
) -> Result<Vec<CellId>> {
    let [data, field, rest @ ..] = path else {
        return Ok(Vec::new());
    };
    let Some(column) = doc.get_document(data).ok().and_then(|data| data.get(field)) else {
        return Ok(Vec::new());
    };
    let mut cells = BTreeSet::new();
    let mut add = |item: &Bson| -> Result<()> {
        if empty_location(item) {
            return Ok(());
        }
        let point = parse(item, rest.last()).map_err(|e| {
            if e.code != 2 {
                return e;
            }
            let mut text = b"Can't extract geo keys: ".to_vec();
            text.extend_from_slice(&e.message);
            Error::from_bytes(183934, "Location183934", text)
        })?;
        cells.insert(CellId::from_point(&point));
        if cells.len() > 100_000 {
            return Err(Error::new(
                16755,
                "Location16755",
                "Too many keys generated for geographic index",
            ));
        }
        Ok(())
    };
    crate::timeseries::unpack::visit_column(column, |value| {
        if rest.is_empty() {
            return add(value);
        }
        let mut found = Vec::new();
        let mut offsets = BTreeSet::new();
        if let Some(doc) = value.as_document() {
            collect(doc, rest, 0, &mut offsets, &mut found)?;
        } else if let Some(children) = value.as_array() {
            arrays.insert(1);
            for doc in children.iter().filter_map(Bson::as_document) {
                collect(doc, rest, 0, &mut offsets, &mut found)?;
            }
        }
        arrays.extend(offsets.into_iter().map(|i| i + 2));
        for item in found {
            add(item)?;
        }
        Ok(())
    })?;
    if cells.len() <= 1 {
        return Ok(cells.into_iter().collect());
    }
    let regions = cells
        .into_iter()
        .map(|id| Box::new(Cell::from(id)) as Box<dyn Region>)
        .collect();
    crate::geo::cover::keys(&RegionUnion::from_regions(regions), &coverer(3))
}
