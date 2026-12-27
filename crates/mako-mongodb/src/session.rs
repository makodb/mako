//! Client session metadata and cursor ownership for the local standalone.
use crate::{
    ddl_request::{missing, wrong_type},
    error::{Error, Result},
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use bson::{spec::BinarySubtype, Bson, Document, Uuid};

pub(crate) const FIELDS: &[&str] = &[
    "lsid",
    "txnNumber",
    "txnRetryCounter",
    "autocommit",
    "startTransaction",
    "startOrContinueTransaction",
    "coordinator",
];

pub(crate) fn validate(command: &Document) -> Result<()> {
    Metadata::parse(command)?.validate(crate::command::command_name(command)?)
}

pub(crate) fn routing(command: &Document) -> Result<()> {
    if command
        .keys()
        .any(|key| key.as_str().is_some_and(|key| FIELDS.contains(&key)))
    {
        if let Some(value) = command.get("$readPreference") {
            crate::read_metadata::read_preference(value)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) struct Id {
    uuid: [u8; 16],
    uid: [u8; 32],
    txn_number: Option<i64>,
    txn_uuid: Option<[u8; 16]>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", message)
}

pub(crate) fn subtype(value: BinarySubtype) -> &'static str {
    match value {
        BinarySubtype::Generic => "general",
        BinarySubtype::Function => "function",
        BinarySubtype::BinaryOld => "byte(deprecated)",
        BinarySubtype::UuidOld => "UUID(deprecated)",
        BinarySubtype::Uuid => "UUID",
        BinarySubtype::Md5 => "MD5",
        BinarySubtype::Encrypted => "encrypt",
        BinarySubtype::Column => "column",
        BinarySubtype::Sensitive => "sensitive",
        BinarySubtype::Vector => "vector",
        BinarySubtype::UserDefined(128) => "Custom",
        _ => "invalid",
    }
}

pub(crate) fn binary<'a>(path: &str, value: &'a Bson, expected: BinarySubtype) -> Result<&'a [u8]> {
    let Bson::Binary(value) = value else {
        return Err(wrong_type(path, value, "binData"));
    };
    if value.subtype != expected {
        return Err(Error::new(
            14,
            "TypeMismatch",
            format!(
                "BSON field '{path}' is the wrong binData type '{}', expected type '{}'",
                subtype(value.subtype),
                subtype(expected)
            ),
        ));
    }
    Ok(&value.bytes)
}

pub(crate) fn uuid(path: &str, value: &Bson) -> Result<[u8; 16]> {
    binary(path, value, BinarySubtype::Uuid)?
        .try_into()
        .map_err(|_| {
            Error::new(
                207,
                "InvalidUUID",
                "uuid must be a 16-byte binary field with UUID (4) subtype",
            )
        })
}

impl Id {
    pub(crate) fn parse_at(value: &Bson, prefix: &str) -> Result<Self> {
        let doc = value
            .as_document()
            .ok_or_else(|| wrong_type(prefix, value, "object"))?;
        Self::parse_ordered(&crate::request_fields::Fields::borrowed(doc), prefix)
    }

    pub(crate) fn parse_ordered(
        doc: &crate::request_fields::Fields<'_>,
        prefix: &str,
    ) -> Result<Self> {
        let (mut id, mut uid, mut txn_number, mut txn_uuid) = (None, None, None, None);
        let mut seen = std::collections::HashSet::new();
        for field in &doc.0 {
            let (key, value) = (&field.name, field.value.as_ref());
            let path = format!("{prefix}.{key}");
            if !key
                .as_str()
                .is_some_and(|key| ["id", "uid", "txnNumber", "txnUUID"].contains(&key))
            {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    format!("BSON field '{path}' is an unknown field."),
                ));
            }
            if matches!(value, Bson::Null | Bson::Undefined) {
                continue;
            }
            match key.as_str() {
                Some("id") | Some("txnUUID") => {
                    binary(&path, value, BinarySubtype::Uuid)?;
                }
                Some("uid") => {
                    binary(&path, value, BinarySubtype::Generic)?;
                }
                Some("txnNumber") if !matches!(value, Bson::Int64(_)) => {
                    return Err(wrong_type(&path, value, "long"))
                }
                _ => (),
            }
            field.check_duplicate(&mut seen, prefix)?;
            match key.as_str() {
                Some("id") => id = Some(uuid(&path, value)?),
                Some("uid") => {
                    let bytes = binary(&path, value, BinarySubtype::Generic)?;
                    uid = Some(bytes.try_into().map_err(|_| {
                        Error::new(
                            12,
                            "UnsupportedFormat",
                            format!("Unsupported SHA256Block hash length: {}", bytes.len()),
                        )
                    })?);
                }
                Some("txnNumber") => {
                    txn_number = Some(
                        value
                            .as_i64()
                            .filter(|_| matches!(value, Bson::Int64(_)))
                            .ok_or_else(|| wrong_type(&path, value, "long"))?,
                    )
                }
                Some("txnUUID") => txn_uuid = Some(uuid(&path, value)?),
                _ => unreachable!(),
            }
        }
        Ok(Self {
            uuid: id.ok_or_else(|| missing(&format!("{prefix}.id")))?,
            uid: uid.unwrap_or_else(crate::authorization::access::uid),
            txn_number,
            txn_uuid,
        })
    }

    pub(crate) fn new() -> Self {
        Self {
            uuid: Uuid::new().bytes(),
            uid: crate::authorization::access::uid(),
            txn_number: None,
            txn_uuid: None,
        }
    }

    pub(crate) fn parent(&self) -> Self {
        Self {
            txn_number: None,
            txn_uuid: None,
            ..self.clone()
        }
    }

    pub(crate) fn uid(&self) -> &[u8; 32] {
        &self.uid
    }

    pub(crate) fn is_child(&self) -> bool {
        self.txn_uuid.is_some()
    }

    pub(crate) fn validate_pair(&self) -> Result<()> {
        if self.txn_number.is_some() && self.txn_uuid.is_none() {
            return Err(invalid(
                "Cannot specify txnNumber in lsid without specifying txnUUID",
            ));
        }
        Ok(())
    }

    pub(crate) fn to_document(&self) -> Document {
        let mut result = bson::doc! {"id": Uuid::from_bytes(self.uuid), "uid": bson::Binary {
            subtype: BinarySubtype::Generic, bytes: self.uid.to_vec()
        }};
        if let Some(number) = self.txn_number {
            result.insert("txnNumber", number);
        }
        if let Some(uuid) = self.txn_uuid {
            result.insert("txnUUID", Uuid::from_bytes(uuid));
        }
        result
    }

    pub(crate) fn to_client(&self) -> Document {
        bson::doc! {"id": Uuid::from_bytes(self.uuid)}
    }

    pub fn validate_continuation(
        expected: Option<&Self>,
        actual: Option<&Self>,
        cursor: i64,
    ) -> Result<()> {
        let (code, suffix) = match (expected, actual) {
            (None, Some(actual)) => (
                50736,
                format!("which was not created in a session, in session {actual}"),
            ),
            (Some(expected), None) => (
                50737,
                format!("which was created in session {expected}, without an lsid"),
            ),
            (Some(expected), Some(actual)) if expected != actual => (
                50738,
                format!("which was created in session {expected}, in session {actual}"),
            ),
            _ => return Ok(()),
        };
        let name = match code {
            50736 => "Location50736",
            50737 => "Location50737",
            _ => "Location50738",
        };
        Err(Error::new(
            code,
            name,
            format!("Cannot run getMore on cursor {cursor}, {suffix}"),
        ))
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} - {} - {} - {}",
            Uuid::from_bytes(self.uuid),
            STANDARD.encode(self.uid),
            self.txn_number.map(|n| n.to_string()).unwrap_or_default(),
            self.txn_uuid
                .map(|u| Uuid::from_bytes(u).to_string())
                .unwrap_or_default()
        )
    }
}

#[derive(Default)]
pub(crate) struct Metadata {
    pub id: Option<Id>,
    txn_number: Option<i64>,
    autocommit: Option<bool>,
    start: Option<bool>,
    start_or_continue: Option<bool>,
}

impl Metadata {
    pub fn parse(command: &Document) -> Result<Self> {
        if !command
            .keys()
            .any(|key| key.as_str().is_some_and(|key| FIELDS.contains(&key)))
        {
            return Ok(Self::default());
        }
        Self::parse_fields(command, false)
    }

    fn parse_fields(command: &Document, parse_help: bool) -> Result<Self> {
        let mut out = Self::default();
        for (key, value) in command {
            if let Some(key) = key.as_str() {
                out.parse_field(key, value, parse_help)?;
            }
        }
        Ok(out)
    }

    pub(crate) fn parse_field(&mut self, key: &str, value: &Bson, parse_help: bool) -> Result<()> {
        if matches!(value, Bson::Null | Bson::Undefined) {
            return Ok(());
        }
        let path = format!("request.{key}");
        match key {
            "lsid" => self.id = Some(Id::parse_at(value, "request.lsid")?),
            "txnNumber" => {
                self.txn_number = Some(match value {
                    Bson::Int64(number) => *number,
                    _ => return Err(wrong_type(&path, value, "long")),
                })
            }
            "txnRetryCounter" if !matches!(value, Bson::Int32(_)) => {
                return Err(wrong_type(&path, value, "int"))
            }
            "autocommit"
            | "startTransaction"
            | "startOrContinueTransaction"
            | "coordinator"
            | "apiStrict"
            | "apiDeprecationErrors" => {
                let flag = value
                    .as_bool()
                    .ok_or_else(|| wrong_type(&path, value, "bool"))?;
                match key {
                    "autocommit" => self.autocommit = Some(flag),
                    "startTransaction" => self.start = Some(flag),
                    "startOrContinueTransaction" => self.start_or_continue = Some(flag),
                    _ => (),
                }
            }
            "readConcern" if !matches!(value, Bson::Document(_)) => {
                return Err(wrong_type(&path, value, "object"))
            }
            "apiVersion"
                if !matches!(value, Bson::String(_))
                    && !(parse_help && matches!(value, Bson::RawString(_))) =>
            {
                return Err(wrong_type(&path, value, "string"))
            }
            "help" if parse_help => {
                crate::write_concern::safe_bool(
                    "request.help",
                    value,
                    "long, double, decimal, bool, int",
                )?;
            }
            _ => (),
        }
        Ok(())
    }

    fn attach(&self, name: &str) -> Result<()> {
        if let Some(id) = &self.id {
            crate::authorization::access::check_session(id.uid())?;
        }
        if matches!(
            name,
            "hello"
                | "isMaster"
                | "ismaster"
                | "ping"
                | "refreshLogicalSessionCacheNow"
                | "buildInfo"
                | "connectionStatus"
                | "listCommands"
        ) {
            if self.autocommit.is_some() {
                return Err(Error::new(
                    263,
                    "OperationNotSupportedInTransaction",
                    "This command is not supported in transactions",
                ));
            }
            if self.txn_number.is_some() {
                return Err(Error::new(
                    50889,
                    "Location50889",
                    "It is illegal to provide a txnNumber for this command",
                ));
            }
        }
        if let Some(id) = &self.id {
            if id.txn_number.is_some() && id.txn_uuid.is_none() {
                return Err(invalid(
                    "Cannot specify txnNumber in lsid without specifying txnUUID",
                ));
            }
            if matches!(
                name,
                "killSessions" | "killAllSessions" | "killAllSessionsByPattern"
            ) {
                // The command deliberately does not attach its own session,
                // so it cannot interrupt itself or vivify a supplied ID.
                return Ok(());
            }
            if id.txn_uuid.is_some()
                && !(self.txn_number.is_some() && self.autocommit == Some(false))
            {
                return Err(invalid(
                    "Internal sessions are not supported outside of transactions",
                ));
            }
            crate::session_cache::attach(id)?;
        } else if self.txn_number.is_some() {
            return Err(invalid(
                "Transaction number requires a session ID to also be specified",
            ));
        }
        Ok(())
    }

    pub(crate) fn member(&self, name: &str) -> Result<(&Id, i64)> {
        self.attach(name)?;
        let id = self.id.as_ref().ok_or_else(|| {
            invalid("Transaction number requires a session ID to also be specified")
        })?;
        let number = self
            .txn_number
            .ok_or_else(|| invalid("Missing transaction number"))?;
        if number < 0 {
            return Err(invalid("Transaction number cannot be negative"));
        }
        if self.autocommit == Some(true) {
            return Err(invalid("Specifying autocommit=true is not allowed."));
        }
        if self.autocommit.is_none() {
            self.validate_start()?;
        }
        if id.is_child() {
            return Err(Error::unsupported(
                "Internal transaction sessions are not supported",
            ));
        }
        Ok((id, number))
    }

    pub fn validate(&self, name: &str) -> Result<()> {
        self.attach(name)?;
        if matches!(
            name,
            "killSessions" | "killAllSessions" | "killAllSessionsByPattern"
        ) && self.id.is_some()
        {
            return Ok(());
        }
        if self.txn_number.is_some() {
            // This endpoint is a standalone. Never accept transaction metadata
            // as an ordinary write, which could silently duplicate mutations.
            return Err(Error::new(
                20,
                "IllegalOperation",
                "Transaction numbers are only allowed on a replica set member or mongos",
            ));
        }
        if self.autocommit.is_some() {
            return Err(invalid(
                "'autocommit' field requires a transaction number to also be specified",
            ));
        }
        self.validate_start()
    }

    fn validate_start(&self) -> Result<()> {
        if self.start.is_some() {
            return Err(invalid(
                "'startTransaction' field requires 'autocommit' field to also be specified",
            ));
        }
        if self.start_or_continue.is_some() {
            return Err(invalid("'startOrContinueTransaction' field requires 'autocommit' field to also be specified"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn decode(hex: &str) -> Document {
        let bytes: Vec<u8> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn metadata_matches_captured_standalone_responses() {
        for (index, line) in include_str!("../tests/fixtures/session_metadata.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let (command, expected) = line.split_once('\t').unwrap();
            let command = decode(command);
            let result = validate(&command);
            let actual = match result {
                Ok(()) => Document::new(),
                Err(error) => bson::doc! {"code": error.code, "codeName": error.name,
                "errmsg": String::from_utf8(error.message).unwrap()},
            };
            assert_eq!(actual, decode(expected), "fixture {index}: {command:?}");
        }
    }
}
