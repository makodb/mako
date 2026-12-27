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

impl Settings {
    pub fn for_router(&self) -> Self {
        Self {
            enabled: self.enabled,
            localhost: self.localhost,
            mechanisms: self.mechanisms.clone(),
            metrics: Default::default(),
            sha1: AtomicI32::new(self.sha1.load(Relaxed)),
            sha256: AtomicI32::new(self.sha256.load(Relaxed)),
        }
    }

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
        let count = crate::parameters::integer(name, value)?;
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
