//! SASL wire command admission and payload encoding. Parsing precedes help
//! and conversation changes, even on an already authenticated connection.
use super::*;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use bson::{spec::BinarySubtype, Binary};
use zeroize::Zeroizing;

pub(crate) const AUTH_COMMANDS: &[&str] = &["authenticate", "saslStart", "saslContinue", "logout"];

pub(super) fn help(name: &str) -> &'static str {
    match name {
        "saslStart" => "First step in a SASL authentication conversation.",
        "saslContinue" => "Subsequent steps in a SASL authentication conversation.",
        "logout" => "de-authenticate",
        _ => "no help defined",
    }
}

pub(super) fn descriptor(name: &str) -> Document {
    let versions = if name == "logout" {
        Vec::new()
    } else {
        vec!["1"]
    };
    doc! {"help":help(name),"requiresAuth":name=="logout","secondaryOk":true,"adminOnly":false,
    "apiVersions":versions,"deprecatedApiVersions":[]}
}

#[derive(Default)]
pub(super) struct Exchange<'a> {
    pub mechanism: Option<&'a str>,
    pub user: Option<&'a str>,
    pub id: Option<i32>,
    pub payload: Zeroizing<Vec<u8>>,
    pub options: Option<&'a Document>,
    encoded: bool,
}

// Even uncompressed OP_MSG payloads can be many MiB. Bound the request
// retained by a client between the first and final SCRAM steps.
pub(super) const MAX_PAYLOAD: usize = 64 * 1024;

fn decode(value: &Bson) -> Result<(Vec<u8>, bool)> {
    match value {
        Bson::Binary(v) if v.subtype == BinarySubtype::Generic => Ok((v.bytes.clone(), false)),
        Bson::Binary(v) => Err(Error::bad_value(format!(
            "Invalid SASLPayload subtype. Expected BinDataGeneral, got: {}",
            crate::session::subtype(v.subtype)
        ))),
        Bson::String(value) => BASE64
            .decode(value)
            .map(|bytes| (bytes, true))
            .map_err(|_| {
                Error::new(
                    10270,
                    "Location10270",
                    "Failed decoding SASL payload: invalid base64",
                )
            }),
        other => Err(Error::bad_value(format!(
            "Invalid SASLPayload type. Expected Base64 or BinData, got: {}",
            crate::command::bson_type_name(other)
        ))),
    }
}

impl<'a> Exchange<'a> {
    pub fn parse(req: &'a Request<'_>, name: &str) -> Result<Self> {
        let mut exchange = Self::default();
        let mut seen = HashSet::new();
        let mut payload = false;
        for f in &req.fields.0[1..] {
            let path = || format!("{name}.{}", f.name);
            let v = f.value.as_ref();
            match f.name.as_str() {
                Some(key) if request_metadata::FIELDS.contains(&key) => continue,
                Some("mechanism") if matches!(name, "saslStart" | "authenticate") => {
                    if !f.is_null() {
                        exchange.mechanism =
                            Some(v.as_str().ok_or_else(|| wrong_type(&path(), v, "string"))?)
                    }
                }
                Some("user") if name == "authenticate" => {
                    if !f.is_null() {
                        exchange.user =
                            Some(v.as_str().ok_or_else(|| wrong_type(&path(), v, "string"))?);
                    }
                }
                Some("payload") if matches!(name, "saslStart" | "saslContinue") => {
                    let (bytes, encoded) = decode(v)?;
                    exchange.payload = Zeroizing::new(bytes);
                    exchange.encoded = encoded;
                    payload = true;
                }
                Some("options") if name == "saslStart" => {
                    if !f.is_null() {
                        exchange.options = Some(
                            v.as_document()
                                .ok_or_else(|| wrong_type(&path(), v, "object"))?,
                        )
                    }
                }
                Some("autoAuthorize") if name == "saslStart" => {
                    crate::write_concern::safe_bool(
                        &path(),
                        v,
                        "decimal, bool, long, int, double",
                    )?;
                }
                Some("conversationId") if name == "saslContinue" => {
                    if !f.is_null() {
                        exchange.id = Some(v.as_i32().ok_or_else(|| wrong_type(&path(), v, "int"))?)
                    }
                }
                _ => return Err(unknown(name, &f.name)),
            }
            f.check_duplicate(&mut seen, name)?;
        }
        if matches!(name, "saslStart" | "authenticate") && exchange.mechanism.is_none() {
            return Err(missing(&format!("{name}.mechanism")));
        }
        if name == "saslContinue" && exchange.id.is_none() {
            return Err(missing("saslContinue.conversationId"));
        }
        if matches!(name, "saslStart" | "saslContinue") && !payload {
            return Err(missing(&format!("{name}.payload")));
        }
        Ok(exchange)
    }

    pub fn reply(&self, done: bool, data: &str) -> Document {
        let payload = if self.encoded {
            Bson::String(BASE64.encode(data))
        } else {
            Bson::Binary(Binary {
                subtype: BinarySubtype::Generic,
                bytes: data.as_bytes().to_vec(),
            })
        };
        doc! {"conversationId":1,"done":done,"payload":payload}
    }
}
