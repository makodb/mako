//! Join collection and routing metadata in one read transaction, including
//! when an admin request spans multiple databases.
use super::*;
use crate::{collection_stats::parse_flag, ddl_request::unknown};

pub(crate) const NAME: &str = "$listClusterCatalog";
pub(crate) const EXPANDED: &str = "$_internalListCollections";

#[derive(Default)]
pub(crate) struct Request {
    shards: bool,
    tracked: bool,
    balancing: bool,
}

impl Request {
    pub(crate) fn parse(operand: &Bson, collection: bool, strict: bool) -> Result<Self> {
        if strict {
            return Err(Error::new(
                323,
                "APIStrictError",
                "$listClusterCatalog is not allowed with 'apiStrict: true' in API Version 1",
            ));
        }
        if collection {
            return Err(Error::new(
                9621301,
                "Location9621301",
                "The $listClusterCatalog stage must run on a database, not a collection.",
            ));
        }
        let Some(options) = operand.as_document() else {
            let mut message =
                b"$listClusterCatalog must take an object but found: $listClusterCatalog: "
                    .to_vec();
            crate::bson_diagnostic::value(&mut message, operand)?;
            return Err(Error::from_bytes(9621302, "Location9621302", message));
        };
        let mut request = Self::default();
        for (key, value) in options {
            match key.as_str() {
                Some("shards") => request.shards = parse_flag(key, value)?,
                Some("tracked") => request.tracked = parse_flag(key, value)?,
                Some("balancingConfiguration") => request.balancing = parse_flag(key, value)?,
                _ => return Err(unknown(NAME, key)),
            }
        }
        Ok(request)
    }

    pub(crate) fn split(stages: &[Bson], collection: bool, strict: bool) -> Result<Option<Self>> {
        let mut source = None;
        for (index, stage) in stages.iter().enumerate() {
            let Some(value) = stage.as_document().unwrap().get(NAME) else {
                continue;
            };
            let request = Self::parse(value, collection, strict)?;
            if index != 0 {
                let first = stages[0].as_document().unwrap().keys().next().unwrap();
                if first != NAME && first != "$documents" && first != "$listLocalSessions" {
                    return Err(Error::new(73,"InvalidNamespace",format!("{{aggregate: 1}} is not valid for '{first}'; a collection is required.")));
                }
                return Err(Self::placement());
            }
            source = Some(request);
        }
        Ok(source)
    }

    pub(crate) fn placement() -> Error {
        Error::new(
            40602,
            "Location40602",
            format!("{EXPANDED} is only valid as the first stage in a pipeline"),
        )
    }

    fn push(
        &self,
        writer: &mut SnapshotWriter,
        database: &str,
        mut information: Document,
        placement: Option<&Document>,
    ) -> Result<()> {
        let name = information
            .get_str("name")
            .expect("name from collection or view");
        let mut row = doc! {"ns":format!("{database}.{name}"), "db":database};
        information.remove("name");
        row.extend(information);
        let sharded = placement.filter(|p| p.get_bool("unsplittable") != Ok(true));
        row.insert("sharded", sharded.is_some());
        if self.tracked {
            row.insert("tracked", placement.is_some());
        }
        if self.shards {
            // All tracked ranges of the embedded router share the config shard.
            let owners = placement
                .map(|_| Bson::from("config"))
                .into_iter()
                .collect();
            row.insert("shards", Bson::Array(owners));
        }
        if let Some(p) = sharded {
            let key = p.get_document("key").map_err(|_| routing::invalid())?;
            row.insert("shardKey", key.clone());
            if self.balancing {
                row.extend(routing::catalog_balancing(p));
            }
        }
        writer.push(&row)
    }

    fn database(
        &self,
        tx: &mut DocumentTransaction<'_>,
        writer: &mut SnapshotWriter,
        database: &str,
    ) -> Result<()> {
        let _binary = crate::collation::Collation::default().enter();
        tx.visit_collections(database, |tx, name, metadata| {
            let placement = tx.routing_entry(database, name)?;
            if placement
                .as_ref()
                .is_some_and(|p| p.get("uuid") != Some(&Bson::from(metadata.uuid)))
            {
                return Err(routing::invalid());
            }
            self.push(
                writer,
                database,
                metadata.information(name),
                placement.as_ref(),
            )
        })?;
        for view in tx.view_definitions(database)?.values() {
            crate::session_cache::check_interrupt()?;
            self.push(writer, database, tx.view_information(database, view)?, None)?;
        }
        Ok(())
    }

    pub(crate) fn open(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
    ) -> Result<Snapshot> {
        let mut writer = SnapshotWriter::new()?;
        if database == "admin" {
            let mut start = vec![0];
            while let Some(name) = tx.next_catalog_database(&start)? {
                crate::session_cache::check_interrupt()?;
                self.database(tx, &mut writer, &name)?;
                start = prefix_successor(&catalog_prefix(&name)?);
            }
        } else {
            self.database(tx, &mut writer, database)?;
        }
        writer.finish()
    }
}

impl Store {
    pub(crate) fn catalog_counts(&self, worker: &mut Worker) -> Result<Document> {
        self.read_transaction(worker, |tx| {
            let mut collections = 0_i32;
            let mut internal = 0_i32;
            let mut internal_views = 0_i32;
            let mut views = 0_i32;
            let mut profile = 0_i32;
            let mut capped = 0;
            let mut clustered = 0;
            let mut timeseries = 0;
            let mut start = vec![0];
            while let Some(database) = tx.next_catalog_database(&start)? {
                crate::session_cache::check_interrupt()?;
                let system = matches!(database.as_str(), "admin" | "config" | "local");
                tx.visit_collections(&database, |_, name, metadata| {
                    if name == "system.profile" {
                        profile += 1;
                    }
                    if system || name.starts_with("system.") {
                        internal += 1;
                    } else {
                        collections += 1;
                        capped += i32::from(metadata.capped());
                        clustered += i32::from(metadata.clustered());
                    }
                    Ok(())
                })?;
                for view in tx.view_definitions(&database)?.values() {
                    if system {
                        internal_views += 1;
                    } else if tx.bucket_for_view(&database, view)?.is_some() {
                        timeseries += 1;
                    } else {
                        views += 1;
                    }
                }
                start = prefix_successor(&catalog_prefix(&database)?);
            }
            Ok(
                doc! {"collections":collections,"capped":capped,"clustered":clustered,"timeseries":timeseries,
                "views":views,"internalCollections":internal,"internalViews":internal_views,
                "csfle":0,"queryableEncryption":0,"systemProfile":profile},
            )
        })
    }
}
