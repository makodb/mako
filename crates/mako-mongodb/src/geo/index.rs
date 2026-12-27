//! Options shared by the durable index catalog and geographic key generation.
use crate::arithmetic::as_double;
use crate::bson_diagnostic::{stream_double, value};
use crate::error::{Error, Result};
use bson::{Bson, Document};

pub(crate) const VERSION: &str = "2dsphereIndexVersion";
pub(crate) const COARSEST: &str = "coarsestIndexedLevel";
pub(crate) const FINEST: &str = "finestIndexedLevel";
pub(crate) const OPTIONS: [&str; 6] = ["bits", "min", "max", VERSION, COARSEST, FINEST];

#[derive(Clone, Copy)]
pub(crate) struct Grid {
    pub bits: u32,
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Plane(Grid),
    Sphere(Sphere),
}

#[derive(Clone, Copy)]
pub(crate) struct Sphere {
    pub version: u8,
    pub coarsest: u8,
    pub finest: u8,
}

impl Sphere {
    fn parse(spec: &Document, version: u8) -> Result<Self> {
        let level = |name: &str, default| {
            let Some(value) = spec.get(name) else {
                return Ok(default);
            };
            as_double(value)
                .filter(|n| (0.0..=30.0).contains(n) && n.fract() == 0.0)
                .map(|n| n as u8)
                .ok_or_else(|| Error::bad_value(format!("{name} must be an integer from 0 to 30")))
        };
        let (min, max) = if version == 3 { (2, 16) } else { (7, 14) };
        let coarsest = level(COARSEST, min)?;
        let finest = level(FINEST, max)?;
        if coarsest > finest {
            return Err(Error::bad_value(format!(
                "{COARSEST} must not exceed {FINEST}"
            )));
        }
        Ok(Self {
            version,
            coarsest,
            finest,
        })
    }
}

pub(crate) fn geographic(spec: &Document) -> bool {
    spec.get_document("key")
        .is_ok_and(|key| key.values().any(geographic_direction))
}

pub(crate) fn geographic_direction(direction: &Bson) -> bool {
    matches!(
        direction.as_str(),
        Some("2d" | "2dsphere" | "2dsphere_bucket")
    )
}

pub(crate) fn measurement_error(code: i32) -> bool {
    matches!(code, 183493 | 183934 | 167551)
}

fn parameter(spec: &Document, name: &str, default: f64) -> f64 {
    spec.get(name).and_then(as_double).unwrap_or(default)
}

impl Kind {
    pub(crate) fn parse(spec: &Document) -> Result<Option<Self>> {
        let key = spec.get_document("key").expect("validated index pattern");
        match key
            .values()
            .find(|item| geographic_direction(item))
            .and_then(Bson::as_str)
        {
            Some("2d") => {
                if key
                    .values()
                    .filter(|kind| kind.as_str() == Some("2d"))
                    .count()
                    > 1
                {
                    return Err(Error::new(
                        16800,
                        "Location16800",
                        "can't have 2 geo fields",
                    ));
                }
                if key.values().next().and_then(Bson::as_str) != Some("2d") {
                    return Err(Error::new(
                        16801,
                        "Location16801",
                        "2d has to be first in index",
                    ));
                }
                let bits = parameter(spec, "bits", 26.) as i32;
                if !(1..=32).contains(&bits) {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        format!(
                            "bits for hash must be > 0 and <= 32, but {bits} bits were specified"
                        ),
                    ));
                }
                let min = parameter(spec, "min", -180.);
                let max = parameter(spec, "max", 180.);
                if !min.is_finite() || !max.is_finite() || max <= min {
                    return Err(Error::new(72,"InvalidOptions",format!("region for hash must be valid and have positive area, but [{}, {}] was specified",stream_double(min),stream_double(max))));
                }
                Ok(Some(Self::Plane(Grid {
                    bits: bits as u32,
                    min,
                    max,
                })))
            }
            Some("2dsphere" | "2dsphere_bucket") => {
                let version = parameter(spec, VERSION, 3.);
                if !(1..=3).contains(&(version as i32)) || version.fract() != 0. {
                    let mut msg=format!("Expected field \"{VERSION}\" to have a value exactly representable as a 64-bit integer, but found {VERSION}: ").into_bytes();
                    value(&mut msg, &spec[VERSION])?;
                    return Err(Error::from_bytes(2, "BadValue", msg));
                }
                Ok(Some(Self::Sphere(Sphere::parse(spec, version as u8)?)))
            }
            _ => Ok(None),
        }
    }
}

// Preserve the original numeric BSON types and field order in the catalog.
// getMore serializes this representation. The first batch passes through a
// typed index descriptor and uses the converted numeric options instead.
pub(crate) fn catalog(input: &Document, output: Document) -> Result<Document> {
    if !geographic(&output) {
        return Ok(output);
    }
    let pattern = output.get_document("key").unwrap();
    let bucket = pattern
        .values()
        .any(|v| v.as_str() == Some("2dsphere_bucket"));
    let spherical = bucket || pattern.values().any(|v| v.as_str() == Some("2dsphere"));
    if spherical {
        if let Some(v) = input.get(VERSION) {
            let version = as_double(v).expect("checked numeric option");
            if !(1..=3).contains(&(version as i32)) || bucket && version as i32 != 3 {
                let mut context = input.clone();
                if let Ok(original) = context.get_document_mut("originalSpec") {
                    if !original.contains_key("v") {
                        original.insert("v", 2);
                    }
                }
                if !context.contains_key("v") {
                    context.insert("v", 2);
                }
                let reason = if version.is_finite() {
                    "unsupported geo index version"
                } else {
                    "Invalid value for geo index version"
                };
                let mut msg = format!("{reason} {{ {VERSION} : {VERSION}: ").into_bytes();
                value(&mut msg, v)?;
                msg.extend_from_slice(if bucket {
                    b" }, only versions: [3] are supported for timeseries"
                } else {
                    b" }, only versions: [1,2,3] are supported"
                });
                return Err(crate::index_spec::specification_context(
                    &context,
                    Error::from_bytes(67, "CannotCreateIndex", msg),
                ));
            }
        }
    }
    let mut raw = Document::new();
    for name in ["v", "key", "name", "unique", "hidden", "prepareUnique"] {
        if let Some(v) = output.get(name) {
            raw.insert(name, v.clone());
        }
    }
    for (key, v) in input {
        if raw.contains_key(key) {
            continue;
        }
        if key.as_str().is_some_and(|name| OPTIONS.contains(&name)) {
            raw.insert(key, v.clone());
        } else if let Some(v) = output.get(key) {
            raw.insert(key, v.clone());
        }
    }
    if !raw.contains_key("collation") {
        if let Some(locale) = output.get("collation") {
            raw.insert("collation", locale.clone());
        }
    }
    if spherical && !raw.contains_key(VERSION) {
        raw.insert(VERSION, 3);
    }
    Ok(raw)
}

pub(crate) fn first_batch(spec: &mut Document) -> Result<()> {
    if !geographic(spec) {
        return Ok(());
    }
    let mut output = Document::new();
    for name in [
        "v",
        "key",
        "name",
        "background",
        "unique",
        "hidden",
        "partialFilterExpression",
        "sparse",
        "expireAfterSeconds",
    ] {
        if let Some(v) = spec.get(name) {
            output.insert(name, v.clone());
        }
    }
    match Kind::parse(spec)? {
        Some(Kind::Plane(grid)) => {
            // The typed descriptor clamps Decimal128 bounds to the range
            // [DBL_MIN, DBL_MAX]. Key generation reads the actual value.
            let bound = |name: &str, value: f64| {
                if matches!(spec.get(name), Some(Bson::Decimal128(_))) {
                    value.max(f64::MIN_POSITIVE)
                } else {
                    value
                }
            };
            if spec.contains_key("bits") {
                output.insert("bits", grid.bits as i32);
            }
            if spec.contains_key("min") {
                output.insert("min", bound("min", grid.min));
            }
            if spec.contains_key("max") {
                output.insert("max", bound("max", grid.max));
            }
        }
        Some(Kind::Sphere(sphere)) => {
            output.insert(VERSION, i32::from(sphere.version));
            for (name, level) in [(COARSEST, sphere.coarsest), (FINEST, sphere.finest)] {
                if spec.contains_key(name) {
                    output.insert(name, i32::from(level));
                }
            }
        }
        None => return Ok(()),
    }
    if let Some(value) = spec.get("collation") {
        output.insert("collation", value.clone());
    }
    if let Some(value) = spec.remove("originalSpec") {
        output.insert("originalSpec", value);
    }
    if let Some(value) = spec.get("prepareUnique") {
        output.insert("prepareUnique", value.clone());
    }
    *spec = output;
    Ok(())
}
