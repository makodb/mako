//! $listCatalog exposes storage metadata for one namespace, or all databases
//! from admin. The storage identifiers refer to Mako's durable namespaces.
use super::*;
use bson::{spec::BinarySubtype, Binary};

pub(crate) const NAME: &str = "$listCatalog";

pub(crate) fn validate(value: &Bson, database: &str, collection: bool, strict: bool) -> Result<()> {
    if strict {
        return Err(Error::new(
            323,
            "APIStrictError",
            "$listCatalog is not allowed with 'apiStrict: true' in API Version 1",
        ));
    }
    if !value.as_document().is_some_and(Document::is_empty) {
        return Err(Error::new(
            6200600,
            "Location6200600",
            "The $listCatalog stage specification must be an empty object",
        ));
    }
    if !collection && database != "admin" {
        return Err(Error::new(73,"InvalidNamespace","Collectionless $listCatalog must be run against the 'admin' database with {aggregate: 1}"));
    }
    Ok(())
}

pub(crate) fn placement() -> Error {
    Error::new(
        40602,
        "Location40602",
        "$listCatalog is only valid as the first stage in a pipeline",
    )
}

pub(crate) fn split(
    values: &[Bson],
    database: &str,
    collection: bool,
    strict: bool,
) -> Result<bool> {
    let mut found = false;
    for (i, stage) in values.iter().enumerate() {
        if let Some(value) = stage.as_document().and_then(|s| s.get(NAME)) {
            validate(value, database, collection, strict)?;
            if i > 0 {
                if collection && values[0].as_document().unwrap().contains_key("$documents") {
                    return Err(Error::new(
                        73,
                        "InvalidNamespace",
                        "'$documents' can only be run with {aggregate: 1}",
                    ));
                }
                return Err(placement());
            }
            found = true;
        }
    }
    Ok(found)
}

fn descriptor(
    spec: Document,
    ready: bool,
    paths: &[BTreeSet<usize>],
    wildcard_multikey: bool,
) -> Document {
    let wildcard = crate::wildcard::is_wildcard(&spec);
    let multikey = wildcard_multikey || paths.iter().any(|p| !p.is_empty());
    let mut index = doc! {"spec":&spec,"ready":ready,"multikey":multikey};
    let key = spec.get_document("key").expect("validated index");
    if !wildcard
        && !crate::text_search::catalog::is_text(&spec)
        && !crate::index_spec::hashed(&spec)
        && !key.values().any(|v| v.as_str() == Some("2d"))
    {
        let mut fields = Document::new();
        for (i, field) in key.keys().enumerate() {
            let size = field.as_bytes().split(|b| *b == b'.').count();
            let bytes = (0..size)
                .map(|offset| u8::from(paths.get(i).is_some_and(|p| p.contains(&offset))))
                .collect();
            fields.insert(
                field,
                Binary {
                    subtype: BinarySubtype::Generic,
                    bytes,
                },
            );
        }
        index.insert("multikeyPaths", fields);
    }
    index.insert("head", 0_i64);
    index.insert("backgroundSecondary", false);
    index
}

fn ident(kind: &str, id: [u8; 12]) -> String {
    format!("{kind}-{}", ObjectId::from_bytes(id).to_hex())
}

fn collection_row(
    tx: &mut DocumentTransaction<'_>,
    database: &str,
    collection: &str,
    metadata: &Collection,
) -> Result<Document> {
    let ns = format!("{database}.{collection}");
    let mut options = doc! {"uuid":metadata.uuid};
    options.extend(metadata.options.clone());
    let mut indexes = Vec::new();
    let mut identifiers = Document::new();
    if !metadata.clustered() && collection != crate::profiler::COLLECTION {
        identifiers.insert("_id_", ident("index", metadata.identifier));
        indexes.push(descriptor(metadata.identifier_spec(), true, &[], false));
    }
    for index in &metadata.indexes {
        let mut tree = Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, true)?;
        let paths = tree.multikey_paths()?.unwrap_or_default();
        let wildcard =
            crate::wildcard::is_wildcard(&index.spec) && !tree.wildcard_paths()?.is_empty();
        indexes.push(descriptor(
            index.information(),
            index.build.is_none(),
            &paths,
            wildcard,
        ));
        let name = index.spec.get_str("name").expect("validated index");
        identifiers.insert(name, ident("index", index.id));
    }
    use crate::catalog::CatalogOrder;
    let mut row = doc! {"db":database,"name":collection,"type":"collection"};
    let mut md = doc! {"ns":&ns,"options":options,"indexes":indexes};
    if metadata.options.contains_key("timeseries") {
        md.get_document_mut("options")
            .expect("catalog options")
            .insert("clusteredIndex", true);
        md.insert("timeseriesBucketsMayHaveMixedSchemaData", false);
    }
    let ident = ident("collection", metadata.id);
    match metadata.order {
        CatalogOrder::Initial => row.extend(doc! {"ns":ns,"ident":ident,"md":md}),
        CatalogOrder::Updated => {
            row.extend(doc! {"md":md,"idxIdent":identifiers,"ns":ns,"ident":ident})
        }
        CatalogOrder::Renamed => {
            row.extend(doc! {"ns":ns,"md":md,"idxIdent":identifiers,"ident":ident})
        }
        CatalogOrder::RenamedWithoutIndexes => row.extend(doc! {"ns":ns,"md":md,"ident":ident}),
    }
    Ok(row)
}

pub(crate) struct Source {
    name: String,
    uuid: Option<bson::Uuid>,
}

impl Source {
    pub(crate) fn bind(
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        name: &str,
    ) -> Result<Self> {
        let (name, prefix) = tx.resolve_view(database, name)?;
        if !prefix.is_empty() {
            return Err(placement());
        }
        let uuid = tx
            .collection_read_identity(database, &name)?
            .map(|(_, uuid)| uuid);
        Ok(Self { name, uuid })
    }
}

pub(crate) fn open(
    tx: &mut DocumentTransaction<'_>,
    database: &str,
    collection: Option<&Source>,
) -> Result<Snapshot> {
    let mut writer = SnapshotWriter::new()?;
    if let Some(source) = collection {
        let metadata = tx.lookup_collection(database, &source.name)?;
        if let Some(uuid) = source.uuid {
            if !metadata.as_ref().is_some_and(|m| m.uuid == uuid) {
                let actual = tx.uuid_name(database, uuid)?;
                return Err(Error::new(361,"CollectionUUIDMismatch","Collection UUID does not match that specified")
                    .with_details(doc! {"db":database,"collectionUUID":uuid,"expectedCollection":&source.name,"actualCollection":actual}));
            }
        }
        if let Some(metadata) = metadata {
            writer.push(&collection_row(tx, database, &source.name, &metadata)?)?;
        }
    } else {
        let mut start = vec![0];
        while let Some(db) = tx.next_catalog_database(&start)? {
            crate::session_cache::check_interrupt()?;
            tx.visit_collections(&db, |tx, name, metadata| {
                writer.push(&collection_row(tx, &db, name, &metadata)?)
            })?;
            for view in tx.view_definitions(&db)?.values() {
                let kind = if tx.bucket_for_view(&db, view)?.is_some() {
                    "timeseries"
                } else {
                    "view"
                };
                let mut row =
                    doc! {"db":&db,"name":&view.name,"type":kind,"ns":format!("{db}.{}",view.name)};
                row.extend(view.document(&db));
                writer.push(&row)?;
            }
            start = prefix_successor(&catalog_prefix(&db)?);
        }
    }
    writer.finish()
}
