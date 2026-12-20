//! checkMetadataConsistency supports database, collection, and cluster
//! scopes. A zero-sized first batch still establishes a command cursor.
use super::*;
use crate::ddl_request::{unknown, wrong_types};

pub(crate) const NAME: &str = "checkMetadataConsistency";

pub(crate) struct Check<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub batch_size: usize,
    pub indexes: bool,
}

impl<'a> Check<'a> {
    pub fn parse(request: &'a Request<'_>) -> Result<Self> {
        let mut batch_size = 101;
        let mut indexes = false;
        for field in &request.fields.0 {
            if field.is_null() {
                continue;
            }
            let value = field.value.as_ref();
            match field.name.as_str() {
                Some("checkIndexes") => {
                    indexes = match value {
                        Bson::Boolean(flag) => *flag,
                        Bson::Double(_) | Bson::Decimal128(_) | Bson::Int32(_) | Bson::Int64(_) => {
                            !crate::compare::compare(value, &Bson::Int32(0))?.is_eq()
                        }
                        _ => {
                            return Err(wrong_types(
                                "checkMetadataConsistency.checkIndexes",
                                value,
                                "long, int, double, bool, decimal",
                            ))
                        }
                    };
                }
                Some("cursor") => {
                    let path = "checkMetadataConsistency.cursor";
                    let fields = field.document(path)?;
                    let mut seen = std::collections::HashSet::new();
                    for entry in &fields.0 {
                        if entry.name != "batchSize" {
                            return Err(unknown(path, &entry.name));
                        }
                        entry.check_duplicate(&mut seen, path)?;
                        if entry.is_null() {
                            continue;
                        }
                        let n = crate::key::numeric_i64(&entry.value)?.ok_or_else(|| {
                            wrong_types(
                                "checkMetadataConsistency.cursor.batchSize",
                                &entry.value,
                                "double, decimal, long, int",
                            )
                        })?;
                        batch_size = usize::try_from(n).map_err(|_| {
                            Error::bad_value(format!(
                                "BSON field 'batchSize' value must be >= 0, actual value '{n}'"
                            ))
                        })?;
                    }
                }
                _ => (),
            }
        }
        let database = request
            .metadata
            .command
            .get_str("$db")
            .map_err(|_| missing("$db"))?;
        let target = request.fields.0[0].value.as_ref();
        let collection = if matches!(
            target,
            Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
        ) {
            if crate::key::numeric_integer(target)? != Some(1) {
                return Err(Error::bad_value("Invalid command format: the 'checkMetadataConsistency' field must specify a collection name or 1"));
            }
            "$cmd.aggregate"
        } else {
            request.collection()?.1
        };
        Ok(Self {
            database,
            collection,
            batch_size,
            indexes,
        })
    }

    pub fn scope(&self) -> Result<Option<&str>> {
        if self.database == "local" {
            return Err(super::local_error());
        }
        if self.collection.starts_with("$cmd.") {
            return Ok(None);
        }
        if self.database == "admin" {
            return Err(Error::new(73,"InvalidNamespace",format!("checkMetadataConsistency command on admin database can only be run without collection name. Found unexpected collection name: {}",self.collection)));
        }
        Ok(Some(self.collection))
    }
}
