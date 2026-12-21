//! Geographic index entries. The normal secondary tree, transaction and
//! locator layers store these tuples just like ordinary BSON keys.
use super::index::{geographic_direction, Grid, Kind, Sphere};
use super::parse::{elements, geometry, pair, text};
use super::Part;
use crate::arithmetic::as_double;
use crate::bson_diagnostic::{self, stream_double};
use crate::error::{Error, Result};
use crate::index_key::MultikeyPaths;
use bson::{spec::BinarySubtype, Binary, Bson, Document, FieldName};
use s2rst::s2::{
    region_coverer::RegionCoverer, region_union::RegionUnion, Cell, CellId, Level, Region,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Pattern {
    kind: Kind,
    geographic: Vec<bool>,
    bucket: bool,
}

pub(super) fn collect<'a>(
    doc: &'a Document,
    path: &[FieldName],
    position: usize,
    arrays: &mut BTreeSet<usize>,
    values: &mut Vec<&'a Bson>,
) -> Result<()> {
    let Some(val) = doc.get(&path[position]) else {
        return Ok(());
    };
    if position + 1 == path.len() {
        values.push(val);
    } else {
        match val {
            Bson::Document(inner) => collect(inner, path, position + 1, arrays, values)?,
            Bson::Array(items) => {
                arrays.insert(position);
                for item in items {
                    crate::session_cache::check_interrupt()?;
                    if let Bson::Document(inner) = item {
                        collect(inner, path, position + 1, arrays, values)?;
                    }
                }
            }
            _ => (),
        }
    }
    Ok(())
}

type Values = BTreeMap<Vec<u8>, Bson>;

fn push(values: &mut Values, item: Bson) -> Result<()> {
    values
        .entry(crate::ordered_key::encode(&item)?)
        .or_insert(item);
    Ok(())
}

impl Pattern {
    pub(crate) fn new(spec: &Document) -> Result<Option<Self>> {
        let Some(kind) = Kind::parse(spec)? else {
            return Ok(None);
        };
        let geographic = spec
            .get_document("key")
            .unwrap()
            .values()
            .map(geographic_direction)
            .collect();
        let bucket = spec
            .get_document("key")
            .unwrap()
            .values()
            .any(|v| v.as_str() == Some("2dsphere_bucket"));
        Ok(Some(Self {
            kind,
            geographic,
            bucket,
        }))
    }

    pub(crate) fn columns(
        &self,
        doc: &Document,
        fields: &[(Vec<FieldName>, bool)],
        paths: &mut MultikeyPaths,
    ) -> Result<Option<Vec<Vec<Bson>>>> {
        let mut columns = Vec::new();
        let mut has_location = false;
        let mut count = 1usize;
        for (i, (path, _)) in fields.iter().enumerate() {
            let mut found = Vec::new();
            let mut values = Values::new();
            let arrays = &mut paths[i];
            let measurement = self.bucket && self.geographic[i];
            if !measurement {
                collect(doc, path, 0, arrays, &mut found)?;
            }
            let terminal = path.len() - 1;
            if self.geographic[i] {
                match self.kind {
                    Kind::Plane(grid) => {
                        arrays.clear();
                        for item in found {
                            grid.keys(doc, item, &mut values)?;
                        }
                    }
                    Kind::Sphere(sphere) if measurement => {
                        let cells = bucket::covering(doc, path, arrays, sphere)?;
                        if cells.len() > 1 {
                            arrays.insert(terminal);
                        }
                        for cell in cells {
                            push(&mut values, cell_key(cell, sphere.version))?;
                        }
                    }
                    Kind::Sphere(sphere) => {
                        if sphere.version > 1 && found.len() == 1 && empty_location(found[0]) {
                            found.clear();
                        }
                        for item in found {
                            crate::session_cache::check_interrupt()?;
                            let cells = spherical_keys(doc, &path[terminal], item, sphere)?;
                            if cells.len() > 1 {
                                arrays.insert(terminal);
                            }
                            for value in cells {
                                push(&mut values, value)?;
                            }
                        }
                    }
                }
                if !values.is_empty() {
                    has_location = true;
                    if matches!(self.kind, Kind::Plane(_)) && values.len() > 1 {
                        arrays.insert(terminal);
                    }
                }
            } else {
                for item in found {
                    match item {
                        Bson::Array(items) => {
                            if matches!(self.kind, Kind::Sphere(_)) {
                                arrays.insert(terminal);
                                if items.is_empty() {
                                    push(&mut values, Bson::Undefined)?;
                                }
                            }
                            for item in items {
                                push(&mut values, item.clone())?;
                            }
                        }
                        item => push(&mut values, item.clone())?,
                    }
                }
                // In a 2d index a trailing field contributes one key.
                // Multiple values are combined in BSON comparison order.
                if matches!(self.kind, Kind::Plane(_)) {
                    arrays.clear();
                    if values.len() > 1 {
                        let grouped = Bson::Array(values.into_values().collect());
                        values = Values::new();
                        push(&mut values, grouped)?;
                    }
                }
            }
            let column = if values.is_empty() {
                vec![Bson::Null]
            } else {
                values.into_values().collect()
            };
            count = count.saturating_mul(column.len());
            columns.push(column);
        }
        if !has_location && !matches!(self.kind, Kind::Sphere(Sphere { version: 1, .. })) {
            return Ok(None);
        }
        check_count(count)?;
        Ok(Some(columns))
    }
}

pub(super) fn check_count(count: usize) -> Result<()> {
    if count > 100_000 {
        return Err(Error::new(
            16755,
            "Location16755",
            "Too many keys generated for geographic index",
        ));
    }
    Ok(())
}

#[path = "bucket.rs"]
mod bucket;

fn empty_location(value: &Bson) -> bool {
    matches!(value, Bson::Null | Bson::Undefined)
        || matches!(value,Bson::Array(v) if v.is_empty())
        || matches!(value,Bson::Document(d) if d.is_empty())
}

impl Grid {
    fn keys(self, doc: &Document, item: &Bson, values: &mut Values) -> Result<()> {
        let Some(first) = elements(item).next() else {
            return Ok(());
        };
        if as_double(first).is_some() {
            return push(values, self.key(doc, item)?);
        }
        for position in elements(item) {
            crate::session_cache::check_interrupt()?;
            if !matches!(position, Bson::Array(_) | Bson::Document(_)) {
                return Err(Error::new(
                    16804,
                    "Location16804",
                    "location object expected, location array not in correct format",
                ));
            }
            if !empty_location(position) {
                push(values, self.key(doc, position)?)?;
            }
        }
        Ok(())
    }

    fn key(self, doc: &Document, item: &Bson) -> Result<Bson> {
        fn invalid(doc: &Document, code: i32, name: &'static str, reason: &str) -> Result<Bson> {
            let mut message = format!("{reason} :: caused by :: ").into_bytes();
            bson_diagnostic::document(&mut message, doc)?;
            Err(Error::from_bytes(code, name, message))
        }
        let mut coords = elements(item);
        let first = coords.next();
        let Some(second) = coords.next() else {
            return invalid(doc, 13068, "Location13068", "geo field only has 1 element");
        };
        let (Some(x), Some(y)) = (first.and_then(as_double), as_double(second)) else {
            return invalid(
                doc,
                13026,
                "Location13026",
                "geo values must be 'legacy coordinate pairs' for 2d indexes",
            );
        };
        if ![x, y].iter().all(|v| (self.min..=self.max).contains(v)) {
            return invalid(
                doc,
                13027,
                "Location13027",
                &format!(
                    "point not in interval of [ {}, {} ]",
                    stream_double(self.min),
                    stream_double(self.max)
                ),
            );
        }
        Ok(self.encode(x, y))
    }

    pub(super) fn coordinate(self, n: f64) -> u32 {
        let scale = 4294967296. / (self.max - self.min);
        ((n - self.min) * scale) as u32
    }

    pub(super) fn encode(self, x: f64, y: f64) -> Bson {
        Self::key_bytes(Self::prefix(
            self.coordinate(x),
            self.coordinate(y),
            self.bits,
        ))
    }

    pub(super) fn prefix(x: u32, y: u32, level: u32) -> u64 {
        let mut code = 0u64;
        for shift in (32 - level)..32 {
            code |= u64::from((x >> shift) & 1) << (2 * shift + 1);
            code |= u64::from((y >> shift) & 1) << (2 * shift);
        }
        code
    }

    pub(super) fn key_bytes(code: u64) -> Bson {
        Bson::Binary(Binary {
            subtype: BinarySubtype::UserDefined(128),
            bytes: code.to_be_bytes().to_vec(),
        })
    }
}

pub(super) fn cell_key(id: CellId, version: u8) -> Bson {
    if version == 3 {
        Bson::Int64(id.id() as i64)
    } else {
        Bson::String(id.to_debug_string().replace('/', "f"))
    }
}

fn spherical_keys(
    doc: &Document,
    path: &FieldName,
    item: &Bson,
    sphere: Sphere,
) -> Result<Vec<Bson>> {
    let result = covering(path, item, sphere);
    match result {
        Ok(cells) => Ok(cells
            .into_iter()
            .map(|id| cell_key(id, sphere.version))
            .collect()),
        Err(e) if e.code == 2 => {
            let mut message = b"Can't extract geo keys: ".to_vec();
            bson_diagnostic::document(&mut message, doc)?;
            message.extend_from_slice(b"  ");
            message.extend_from_slice(&e.message);
            Err(Error::from_bytes(16755, "Location16755", message))
        }
        Err(e) => Err(e),
    }
}

fn coverer(sphere: Sphere) -> RegionCoverer {
    RegionCoverer {
        min_level: Level::new(sphere.coarsest),
        max_level: Level::new(sphere.finest),
        max_cells: if sphere.version == 3 { 20 } else { 50 },
        ..Default::default()
    }
}

fn covering(path: &FieldName, item: &Bson, sphere: Sphere) -> Result<Vec<CellId>> {
    let version = sphere.version;
    let coverer = coverer(sphere);
    let single = |p: &s2rst::s2::Point| {
        let id = CellId::from_point(p);
        vec![if version == 3 {
            id
        } else {
            id.parent_at_level(coverer.max_level)
        }]
    };
    if matches!(item, Bson::Array(_)) || elements(item).next().and_then(as_double).is_some() {
        let p = pair(Some(item), false)?;
        let Some(p) = p.spherical() else {
            return Err(Error::bad_value(format!(
                "can't project geometry into spherical CRS: {}",
                text(item)?
            )));
        };
        return Ok(single(&p));
    }
    let Some(object) = item.as_document() else {
        let mut msg = b"geo element must be an array or object: ".to_vec();
        msg.extend_from_slice(path.as_bytes());
        msg.extend_from_slice(b": ");
        bson_diagnostic::value(&mut msg, item)?;
        return Err(Error::from_bytes(2, "BadValue", msg));
    };
    let parts = geometry(item, true)?;
    let kind = object.get_str("type").unwrap_or("");
    if kind == "Point" {
        if let [Part::Point(point)] = &parts[..] {
            return Ok(single(point));
        }
    }
    if version == 1 && !matches!(kind, "Point" | "LineString" | "Polygon") {
        return Err(Error::bad_value(
            "given geometry can't be indexed in the old index format",
        ));
    }
    let mut regions = Vec::<Box<dyn Region>>::new();
    for part in parts {
        regions.push(match part {
            Part::Point(p) => Box::new(Cell::from_point(p)),
            Part::Line(l) => Box::new(l),
            Part::Area { polygon, .. } => Box::new(super::cover::Area(polygon)),
        });
    }
    let region: Box<dyn Region> = if regions.len() == 1 {
        regions.pop().unwrap()
    } else {
        Box::new(RegionUnion::from_regions(regions))
    };
    super::cover::keys(&*region, &coverer)
}

#[cfg(test)]
mod granularity_tests {
    use super::*;
    use bson::{bson, doc};

    fn options(coarsest: i32, finest: i32) -> Sphere {
        let spec = doc! {"key":{"p":"2dsphere"},"2dsphereIndexVersion":3,
        "coarsestIndexedLevel":coarsest,"finestIndexedLevel":finest};
        let Some(Kind::Sphere(sphere)) = Kind::parse(&spec).unwrap() else {
            panic!()
        };
        sphere
    }

    #[test]
    fn sphere_granularity_preserves_leaf_points_and_limits_lines() {
        let line = bson!({"type":"LineString", "coordinates":[[1.0,1.0],[2.0,2.0]]});
        let point = bson!({"type":"Point", "coordinates":[1.0,1.0]});
        let name = FieldName::from("p");
        for level in [0, 1, 4, 8, 11] {
            let sphere = options(level, level);
            for location in [&point, &bson!([1.0, 1.0])] {
                let cells = covering(&name, location, sphere).unwrap();
                assert_eq!(cells.len(), 1);
                assert_eq!(cells[0].level().as_u8(), 30);
            }
            let cells = covering(&name, &line, sphere).unwrap();
            assert!(!cells.is_empty());
            assert!(cells.iter().all(|id| id.level().as_u8() == level as u8));
        }
    }

    #[test]
    fn sphere_granularity_rejects_invalid_level_pairs() {
        for (low, high) in [(-1., 12.), (0., 31.), (8., 7.), (2., 5.5), (f64::NAN, 30.)] {
            let spec =
                doc! {"key":{"p":"2dsphere"},"coarsestIndexedLevel":low,"finestIndexedLevel":high};
            assert!(Kind::parse(&spec).is_err());
        }
    }

    #[test]
    fn sphere_granularity_rejects_excessive_cell_expansion() {
        let result = crate::geo::cover::refine(
            [0_u8],
            30,
            20,
            |level| level,
            |level| Some((level, level == 30)),
            |level| [level + 1; 4].into_iter(),
        );
        assert_eq!(result.unwrap_err().code, 16755);
    }
}
