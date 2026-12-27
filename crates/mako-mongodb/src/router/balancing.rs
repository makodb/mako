//! Per-collection balancer options. A zero chunk size restores the default.
use super::*;

pub(crate) enum Change<'a> {
    Status {
        ns: &'a str,
    },
    Configure {
        ns: &'a str,
        size: Option<i64>,
        merge: Option<bool>,
        balance: Option<bool>,
        defrag: Option<bool>,
    },
    Migrations {
        ns: &'a str,
        allow: bool,
    },
}

fn flag(cmd: &Document, name: &str, field: &str) -> Result<Option<bool>> {
    match cmd.get(field) {
        Some(Bson::Boolean(v)) => Ok(Some(*v)),
        None | Some(Bson::Null | Bson::Undefined) => Ok(None),
        Some(v) => Err(wrong_type(&format!("{name}.{field}"), v, "bool")),
    }
}

fn namespace<'a>(cmd: &'a Document, name: &str) -> Result<&'a str> {
    let value = string(cmd, name, name)?;
    Ok(match value.split_once('.') {
        Some((db, "")) => db,
        _ => value,
    })
}

impl<'a> Change<'a> {
    pub fn parse(name: &str, cmd: &'a Document) -> Result<Self> {
        if name == "balancerCollectionStatus" {
            crate::ddl_request::fields(
                cmd,
                name,
                &[name, "help", "readConcern", "writeConcern", "maxTimeMS"],
            )?;
        }
        if name == "setAllowMigrations" {
            let allow = flag(cmd, name, "allowMigrations")?
                .ok_or_else(|| missing("setAllowMigrations.allowMigrations"))?;
            let ns = namespace(cmd, name)?;
            if ns.is_empty() || ns.starts_with('.') {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    " is not a valid db name",
                ));
            }
            return Ok(Self::Migrations { ns, allow });
        }
        let ns = namespace(cmd, name)?;
        if ns
            .split_once('.')
            .is_none_or(|(db, c)| db.is_empty() || c.is_empty() || c.starts_with('.'))
        {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid namespace specified '{ns}'"),
            ));
        }
        if name == "balancerCollectionStatus" {
            return Ok(Self::Status { ns });
        }
        let size = match cmd.get("chunkSize") {
            None | Some(Bson::Null | Bson::Undefined) => None,
            Some(v) => {
                let n = crate::key::numeric_i64(v)?.ok_or_else(|| {
                    crate::ddl_request::wrong_types(
                        "configureCollectionBalancing.chunkSize",
                        v,
                        "double, int, long, decimal",
                    )
                })?;
                if !(0..=1024).contains(&n) {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        format!("Chunk size '{n}' out of range [1MB, 1GB]"),
                    ));
                }
                Some(n * 1024 * 1024)
            }
        };
        Ok(Self::Configure {
            ns,
            size,
            merge: flag(cmd, name, "enableAutoMerger")?,
            balance: flag(cmd, name, "enableBalancing")?,
            defrag: flag(cmd, name, "defragmentCollection")?,
        })
    }
}
