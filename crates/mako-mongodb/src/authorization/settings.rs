//! Authentication policy belongs to an engine. Password changes sample the
//! current iteration counts. Existing verifiers carry their own counts.
use super::{credentials::Mechanism, *};
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

pub(super) const METHODS: [&str; 3] = ["MONGODB-X509", "SCRAM-SHA-1", "SCRAM-SHA-256"];
const SHA1: &str = "scramIterationCount";
const SHA256: &str = "scramSHA256IterationCount";
const MINIMUM: i32 = 5000;

pub(crate) struct Settings {
    pub enabled: bool,
    pub localhost: bool,
    pub(super) mechanisms: Vec<&'static str>,
    pub(super) metrics: super::metrics::Counters,
    sha1: AtomicI32,
    sha256: AtomicI32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            localhost: true,
            mechanisms: METHODS.to_vec(),
            metrics: Default::default(),
            sha1: AtomicI32::new(10000),
            sha256: AtomicI32::new(15000),
        }
    }
}

fn integer(name: &str, value: &Bson) -> Result<i32> {
    let problem = |text: &str| Error::bad_value(format!("Failed validating {name}: {text}"));
    let nonfinite = || problem("Unable to coerce NaN/Inf to integral type");
    let bounds = || problem("Out of bounds coercing to integral value");
    match value {
        Bson::Boolean(b) => return Ok(i32::from(*b)),
        Bson::Double(d) if !d.is_finite() => return Err(nonfinite()),
        Bson::Double(d) if *d < f64::from(i32::MIN) || *d > f64::from(i32::MAX) => {
            return Err(bounds())
        }
        Bson::Decimal128(d) if (u128::from_le_bytes(d.bytes()) >> 122 & 31) >= 30 => {
            return Err(nonfinite())
        }
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => (),
        _ => return Err(problem("Unable to coerce value to integral type")),
    }
    crate::key::numeric_truncated_integer(value)?
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(bounds)
}

impl Settings {
    pub fn startup(&mut self, name: &str, value: &str) -> std::result::Result<bool, String> {
        match name {
            "authenticationMechanisms" => {
                let mut methods = Vec::new();
                for word in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let method = METHODS
                        .iter()
                        .find(|m| **m == word)
                        .ok_or_else(|| format!("unsupported authentication mechanism {word}"))?;
                    methods.push(*method);
                }
                self.mechanisms = methods;
            }
            "enableLocalhostAuthBypass" => {
                self.localhost = match value {
                    "true" | "1" => true,
                    "false" | "0" => false,
                    _ => return Err("enableLocalhostAuthBypass must be boolean".into()),
                };
            }
            SHA1 | SHA256 => {
                let count = value
                    .parse::<i32>()
                    .map_err(|_| format!("{name} requires an integer"))?;
                self.set(name, &Bson::Int32(count))
                    .map_err(|e| e.to_string())?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn supports(&self, name: &str) -> bool {
        self.mechanisms.contains(&name)
    }

    pub(super) fn iterations(&self, method: Mechanism) -> u32 {
        let count = match method {
            Mechanism::Sha1 => &self.sha1,
            Mechanism::Sha256 => &self.sha256,
        };
        count.load(Relaxed) as u32
    }

    pub fn get(&self, name: &str) -> Bson {
        match name {
            "authenticationMechanisms" => self.mechanisms.clone().into(),
            "enableLocalhostAuthBypass" => self.localhost.into(),
            SHA1 => self.sha1.load(Relaxed).into(),
            SHA256 => self.sha256.load(Relaxed).into(),
            _ => unreachable!(),
        }
    }

    pub fn set(&self, name: &str, value: &Bson) -> Result<Document> {
        let count = integer(name, value)?;
        if count < MINIMUM {
            return Err(Error::bad_value(format!("Invalid value for parameter {name}: {count} is not greater than or equal to {MINIMUM}")));
        }
        let field = match name {
            SHA1 => &self.sha1,
            SHA256 => &self.sha256,
            _ => unreachable!(),
        };
        Ok(doc! {"was":field.swap(count,Relaxed),"ok":1.0})
    }

    pub fn status(&self) -> Document {
        self.metrics.snapshot(self)
    }
}
