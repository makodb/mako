//! Atomic index groups with durable progress and final uniqueness validation.
use super::*;
use crate::catalog::{Index, IndexBuild};
use bson::Uuid;

struct ScanProgress {
    started: std::time::Instant,
    records: u64,
    last_bucket: Option<ObjectId>,
}

impl ScanProgress {
    fn new() -> Self {
        Self {
            started: std::time::Instant::now(),
            records: 0,
            last_bucket: None,
        }
    }

    fn stopped(&self, error: Error) -> Error {
        // Bucket RecordIds are BSON ObjectId key strings, with type byte 100.
        let last = self.last_bucket.map_or_else(
            || "(None)".to_owned(),
            |id| format!("RecordId(64{})", id.to_hex()),
        );
        error.with_context(&format!(
            "collection scan stopped. totalRecords: {}; durationMillis: {}ms; phase: collection scan; collectionScanPosition: {last}; readSource: kNoTimestamp",
            self.records, self.started.elapsed().as_millis()
        ))
    }
}

#[derive(Clone)]
struct Build {
    collection: [u8; 12],
    collection_uuid: Uuid,
    uuid: Uuid,
    indexes: Vec<[u8; 12]>,
    joined: bool,
}

struct Started {
    response: Document,
    builds: Vec<Build>,
}

enum Batch {
    More,
    AwaitVotes(Bson),
    Published(usize),
}

impl Batch {
    // Internal placement indexes run inside a transaction and cannot
    // wait for peer application while holding the storage gate.
    fn local_completion(self) -> Result<bool> {
        match self {
            Self::More => Ok(false),
            Self::Published(_) => Ok(true),
            Self::AwaitVotes(_) => Err(Error::new(
                12587,
                "BackgroundOperationInProgressForNamespace",
                "cannot join a voting index build in this operation",
            )),
        }
    }
}

fn aborted() -> Error {
    Error::new(276, "IndexBuildAborted", "index build was aborted")
}

fn group(metadata: &Collection, uuid: Uuid) -> Build {
    Build {
        collection: metadata.id,
        collection_uuid: metadata.uuid,
        uuid,
        joined: false,
        indexes: metadata
            .indexes
            .iter()
            .filter(|index| index.build.as_ref().is_some_and(|build| build.uuid == uuid))
            .map(|index| index.id)
            .collect(),
    }
}

fn same_signature(left: &Document, right: &Document) -> Result<bool> {
    if left.get("collation") != right.get("collation") {
        return Ok(false);
    }
    Ok(crate::compare::compare(
        left.get("key").expect("normalized index"),
        right.get("key").expect("normalized index"),
    )? == std::cmp::Ordering::Equal
        && crate::wildcard::same_projection(left, right)?
        && match (
            left.get_document("partialFilterExpression").ok(),
            right.get_document("partialFilterExpression").ok(),
        ) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                let _scope = crate::collation::Collation::for_index(left)?.enter();
                crate::query::Query::partial_equivalent(a, b)?
            }
            _ => false,
        }
        && ["unique", "sparse"].iter().all(|field| {
            left.get_bool(field).unwrap_or(false) == right.get_bool(field).unwrap_or(false)
        }))
}

fn conflict(code: i32, prefix: &str, requested: &Document, existing: &Document) -> Result<Error> {
    let mut message = prefix.as_bytes().to_vec();
    message.extend_from_slice(b" Requested index: ");
    crate::bson_diagnostic::document(&mut message, &crate::index_spec::information(requested))?;
    message.extend_from_slice(b", existing index: ");
    crate::bson_diagnostic::document(&mut message, existing)?;
    Ok(Error::from_bytes(
        code,
        if code == 86 {
            "IndexKeySpecsConflict"
        } else {
            "IndexOptionsConflict"
        },
        message,
    ))
}

// Pre-existing definitions fail at selection. Conflicts within the
// requested group are reported as failures of the new build.
fn grouped_error(
    error: Error,
    metadata: Option<&Collection>,
    database: &str,
    collection: &str,
    populated: bool,
    new: bool,
) -> Error {
    let Some(metadata) = metadata.filter(|m| new && m.options.contains_key("timeseries")) else {
        return error;
    };
    let uuid = Uuid::new();
    let error = if populated {
        error
    } else {
        error.with_context(&format!("index build on empty collection failed: {uuid}"))
    };
    error.with_context(&format!(
        "Index build failed: {uuid}: Collection {database}.{collection} ( {} )",
        metadata.uuid
    ))
}

impl Store {
    pub(crate) fn create_indexes(
        &self,
        worker: &mut Worker,
        database: &str,
        collection: &str,
        specs: &[Document],
    ) -> Result<Document> {
        let started =
            self.transaction(worker, |tx| tx.start_indexes(database, collection, specs))?;
        self.finish_started_indexes(worker, database, collection, started, specs.len())
    }

    pub(crate) fn create_indexes_command(
        &self,
        worker: &mut Worker,
        database: &str,
        request: &crate::index_command::Create,
    ) -> Result<Document> {
        let quorum = match self.replica.get() {
            Some(node) => node.index_quorum(database, request.quorum.as_ref())?,
            None => None,
        };
        let (collection, started) = self.transaction(worker, |tx| {
            // The same transaction resolves views, chooses validation order,
            // and installs the pending definitions. No catalog state is cached.
            let name = &request.collection;
            let bucket = if tx.has_clustered.load(AtomicOrdering::Acquire) {
                tx.index_bucket(database, name)?
            } else {
                None
            };
            let (collection, metadata, specs) = if let Some(bucket) = bucket {
                let specs = bucket.series.index_specs(request)?;
                (
                    format!("{}{name}", crate::timeseries::PREFIX),
                    Some(bucket.metadata),
                    specs,
                )
            } else {
                let specs = request.ordinary()?;
                (name.clone(), tx.metadata(database, name, false)?, specs)
            };
            let default = metadata.as_ref().and_then(Collection::collation);
            let normalized = specs
                .iter()
                .map(|spec| {
                    let normalized = spec.finish_catalog(metadata.is_some(), default)?;
                    spec.check_clustered(&normalized, metadata.as_ref())?;
                    Ok(normalized)
                })
                .collect::<Result<Vec<_>>>()?;
            let started = tx.start_indexes_from(
                database,
                &collection,
                &normalized,
                Some(&specs),
                quorum.as_ref().filter(|_| self.group().is_some()),
            )?;
            Ok((collection, started))
        })?;
        let mut reply = self.finish_started_indexes(
            worker,
            database,
            &collection,
            started,
            request.specs.len(),
        )?;
        if let Some(quorum) = quorum {
            reply.insert("commitQuorum", quorum);
        }
        Ok(reply)
    }

    fn finish_started_indexes(
        &self,
        worker: &mut Worker,
        database: &str,
        collection: &str,
        mut started: Started,
        count: usize,
    ) -> Result<Document> {
        let mut builds = started.builds.into_iter();
        while let Some(build) = builds.next() {
            let after = match self.finish_index_build(worker, database, collection, &build) {
                Ok(after) => after,
                Err(error) => {
                    // A command joining an older build can also have started
                    // its own group atomically. Retire any unvisited group it
                    // owns if the earlier build fails.
                    for pending in builds.filter(|group| !group.joined) {
                        self.retire_build(worker, database, collection, &pending)?;
                    }
                    return Err(error);
                }
            };
            let before = started.response.get_i32("numIndexesBefore").unwrap() as usize;
            started.response.insert("numIndexesAfter", after as i32);
            started.response.remove("note");
            if after == before {
                started.response.insert("note", "all indexes already exist");
            } else if after < before + count {
                started.response.insert("note", "index already exists");
            }
            started.response.remove("ok");
            started.response.insert("ok", 1.0);
        }
        Ok(started.response)
    }

    fn retire_build(
        &self,
        worker: &mut Worker,
        database: &str,
        collection: &str,
        build: &Build,
    ) -> Result<()> {
        crate::session_cache::maintenance_cleanup(|| {
            self.transaction(worker, |tx| {
                tx.abort_index_build(database, collection, build)
            })
        })
    }

    fn finish_index_build(
        &self,
        worker: &mut Worker,
        database: &str,
        collection: &str,
        build: &Build,
    ) -> Result<usize> {
        let mut progress = ScanProgress::new();
        let mut approved = None;
        let mut position = None;
        loop {
            let scanned = self.transaction(worker, |tx| {
                tx.scan_secondary_batch(
                    database,
                    collection,
                    build,
                    &mut progress,
                    approved.as_ref(),
                )
            });
            // Waiting under the write gate would prevent a new quorum,
            // drop or concurrent insert from ever being applied.
            match scanned.and_then(|step| {
                match step {
                    Batch::Published(count) => return Ok(Some(count)),
                    Batch::More => {
                        approved = None;
                        position = None;
                    }
                    Batch::AwaitVotes(quorum) => {
                        let node = self.replica.get().ok_or_else(aborted)?;
                        approved = node
                            .index_votes_ready(self, &quorum, &mut position)?
                            .then_some(quorum);
                    }
                }
                Ok(None)
            }) {
                Ok(Some(count)) => return Ok(count),
                Ok(None) => std::thread::yield_now(),
                Err(error) => {
                    if build.joined && matches!(error.code, 50 | 237 | 11600 | 11601) {
                        return Err(error);
                    }
                    self.retire_build(worker, database, collection, build)?;
                    if error.code == 50 {
                        return Err(error.with_context(&format!(
                            "Index build failed: {}: Collection {database}.{collection} ( {} )",
                            build.uuid, build.collection_uuid
                        )));
                    }
                    return Err(error);
                }
            }
        }
    }

    pub(super) fn prepare_secondary_indexes(&self) -> Result<()> {
        let mut worker = self.attach_worker()?;
        let mut start = vec![0];
        loop {
            let next = self.transaction(&mut worker, |tx| {
                let Some((key, value)) = tx.inner.scan(tx.table, &start, Some(&[1]), 1)?.pop()
                else {
                    return Ok(None);
                };
                let metadata = Collection::decode(&value)?;
                let split =
                    key[1..].iter().position(|byte| *byte == 0).ok_or_else(|| {
                        Error::new(1, "InternalError", "invalid catalog namespace")
                    })? + 1;
                let database = std::str::from_utf8(&key[1..split])
                    .map_err(|_| Error::new(1, "InternalError", "invalid catalog database"))?
                    .to_owned();
                let collection = std::str::from_utf8(&key[split + 1..])
                    .map_err(|_| Error::new(1, "InternalError", "invalid catalog collection"))?
                    .to_owned();
                let mut builds = Vec::<Build>::new();
                if metadata.database_epoch == tx.database_epoch(&database)? {
                    for index in &metadata.indexes {
                        if let Some(build) = &index.build {
                            if !builds.iter().any(|other| other.uuid == build.uuid) {
                                builds.push(group(&metadata, build.uuid));
                            }
                        }
                    }
                }
                Ok(Some((key, database, collection, builds)))
            })?;
            let Some((key, database, collection, builds)) = next else {
                break;
            };
            start = exclusive_after(&key);
            for build in builds {
                if let Err(error) =
                    self.finish_index_build(&mut worker, &database, &collection, &build)
                {
                    // A failed constraint must remove its pending group without
                    // preventing the rest of the database from reopening.
                    if !matches!(error.code, 11000 | 171 | 115 | 10334 | 276 | 16766) {
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn change_index_quorum(
        &mut self,
        database: &str,
        collection: &str,
        names: &[Vec<u8>],
        quorum: &Bson,
    ) -> Result<()> {
        self.writable(database, collection)?;
        // This command can only address an existing build. Resolve the
        // catalog entry using lookup rules, including absent long names.
        let mut metadata = self
            .lookup_collection(database, collection)?
            .ok_or_else(|| {
                Error::new(
                    26,
                    "NamespaceNotFound",
                    format!("Collection '{database}.{collection}' was not found."),
                )
            })?;
        let missing = || {
            Error::new(
                27,
                "IndexNotFound",
                format!("Cannot find an index build on collection '{database}.{collection}' with the provided index names"),
            )
        };
        let requested: BTreeSet<&[u8]> = names.iter().map(Vec::as_slice).collect();
        if requested.is_empty() || requested.len() != names.len() {
            return Err(missing());
        }
        let name = |index: &Index| {
            index
                .spec
                .get_str("name")
                .ok()
                .is_some_and(|s| requested.contains(s.as_bytes()))
        };
        let uuid = metadata
            .indexes
            .iter()
            .find(|i| name(i))
            .and_then(|i| i.build.as_ref())
            .ok_or_else(missing)?
            .uuid;
        let mut count = 0;
        for index in &metadata.indexes {
            if let Some(build) = index.build.as_ref().filter(|b| b.uuid == uuid) {
                if !name(index) || build.quorum.is_none() {
                    return Err(missing());
                }
                if build.quorum == Some(Bson::Int32(0)) || *quorum == Bson::Int32(0) {
                    return Err(Error::bad_value(
                        "cannot enable or disable voting during an index build",
                    ));
                }
                count += 1;
            }
        }
        if count != requested.len() {
            return Err(missing());
        }
        for index in &mut metadata.indexes {
            if let Some(build) = index.build.as_mut().filter(|b| b.uuid == uuid) {
                build.quorum = Some(quorum.clone());
            }
        }
        self.inner.put(
            self.table,
            &catalog_key(database, collection)?,
            &metadata.encode()?,
        )?;
        Ok(())
    }

    pub(crate) fn output_catalog(
        &mut self,
        database: &str,
        target: &str,
    ) -> Result<Option<Vec<u8>>> {
        if target.contains('$') {
            return Err(Error::new(
                20,
                "IllegalOperation",
                format!("error with target namespace: Invalid collection name: {target}"),
            ));
        }
        let destination = self.metadata(database, target, false)?;
        if self.routing_entry(database, target)?.is_some() {
            return Err(Error::new(28769,"NamespaceCannotBeSharded",format!("{database}.{target} cannot be sharded: $out to a sharded collection is not allowed")));
        }
        if destination.as_ref().is_some_and(Collection::capped) {
            return Err(Error::new(
                17152,
                "Location17152",
                format!("namespace '{database}.{target}' is capped so it can't be used for $out"),
            ));
        }
        destination.as_ref().map(Collection::encode).transpose()
    }

    /// Create an empty replacement with new identifiers and the target's
    /// validation options and indexes. The enclosing transaction publishes
    /// it only after every output document has passed validation.
    pub(crate) fn start_output(
        &mut self,
        database: &str,
        target: &str,
        original: Option<Vec<u8>>,
    ) -> Result<String> {
        self.writable_namespace(database, target)?;
        let destination = self.metadata(database, target, false)?;
        if destination.as_ref().map(Collection::encode).transpose()? != original {
            return Err(Error::new(
                125,
                "CommandFailed",
                "$out target collection or indexes changed during aggregation",
            ));
        }
        let temporary = format!("tmp.agg_out.{}", Uuid::new());
        if self.metadata(database, &temporary, false)?.is_some() {
            return Err(Error::new(
                48,
                "NamespaceExists",
                "temporary output collection already exists",
            ));
        }
        let mut metadata = self
            .metadata(database, &temporary, true)?
            .expect("new output collection");
        if let Some(destination) = destination {
            if destination
                .indexes
                .iter()
                .any(|index| index.build.is_some())
            {
                return Err(Error::new(
                    12587,
                    "BackgroundOperationInProgressForNamespace",
                    "an index build is currently running for the collection",
                ));
            }
            metadata.options = destination.options;
            self.inner.put(
                self.table,
                &catalog_key(database, &temporary)?,
                &metadata.encode()?,
            )?;
            let specs: Vec<_> = destination
                .indexes
                .into_iter()
                .map(|index| index.spec)
                .collect();
            self.create_empty_indexes(database, &temporary, &specs)?;
        }
        Ok(temporary)
    }

    /// The old placement has been removed in this transaction. Build the
    /// supporting index against the final contents before publishing the
    /// new UUID. An error rolls back every batch along with the catalog.
    pub(super) fn build_placement_index(
        &mut self,
        db: &str,
        name: &str,
        spec: &Document,
    ) -> Result<()> {
        let started = self.start_indexes(db, name, std::slice::from_ref(spec))?;
        for build in started.builds {
            let mut progress = ScanProgress::new();
            while !self
                .scan_secondary_batch(db, name, &build, &mut progress, None)?
                .local_completion()?
            {
                crate::session_cache::check_interrupt()?;
            }
        }
        Ok(())
    }

    pub(super) fn create_empty_indexes(
        &mut self,
        database: &str,
        collection: &str,
        specs: &[Document],
    ) -> Result<()> {
        if !specs.is_empty()
            && !self
                .start_indexes(database, collection, specs)?
                .builds
                .is_empty()
        {
            return Err(Error::new(
                1,
                "InternalError",
                "unexpected nonempty staging collection",
            ));
        }
        Ok(())
    }

    pub(crate) fn insert_output(
        &mut self,
        database: &str,
        collection: &str,
        row: &Document,
    ) -> Result<()> {
        let prepared = crate::insert::prepare(row, &self.clock, false)?;
        self.insert_prepared(database, collection, &prepared)?;
        Ok(())
    }

    fn start_indexes(
        &mut self,
        database: &str,
        collection: &str,
        specs: &[Document],
    ) -> Result<Started> {
        self.start_indexes_from(database, collection, specs, None, None)
    }

    fn start_indexes_from(
        &mut self,
        database: &str,
        collection: &str,
        specs: &[Document],
        requested: Option<&[crate::index_spec::CommandSpec]>,
        quorum: Option<&Bson>,
    ) -> Result<Started> {
        self.writable(database, collection)?;
        let metadata = self.metadata(database, collection, false)?;
        let created = metadata.is_none();
        let populated = if let Some(metadata) = &metadata {
            let (start, upper) = scan_range(&metadata.id, None)?;
            !self
                .inner
                .scan(self.table, &start, Some(&upper), 1)?
                .is_empty()
        } else {
            false
        };
        let primary = metadata.as_ref().map_or_else(
            Collection::identifier_index_spec,
            Collection::identifier_spec,
        );
        let mut existing = vec![primary.clone()];
        if let Some(metadata) = &metadata {
            existing.extend(metadata.indexes.iter().map(|index| index.spec.clone()));
        }
        let mut information = vec![primary];
        if let Some(metadata) = &metadata {
            information.extend(metadata.indexes.iter().map(Index::information));
        }
        let before = existing.len();
        // createIndexes counts physical indexes. The clustered key still
        // participates in name and signature checks and catalog listings.
        let reported_before = metadata
            .as_ref()
            .map_or(1, |meta| meta.index_count(collection));
        // Slot zero participates in position arithmetic even when the
        // key consumes no separate secondary index slot.
        let clustered = usize::from(metadata.as_ref().is_some_and(Collection::clustered));
        let mut reused = 0;
        let mut joining = Vec::new();
        let grouped = |error, pos| {
            grouped_error(
                error,
                metadata.as_ref(),
                database,
                collection,
                populated,
                pos >= before,
            )
        };
        for (ordinal, spec) in specs.iter().enumerate() {
            self.check_unique_prefix(database, collection, spec)?;
            let name = spec.get_str("name").expect("normalized index");
            if clustered != 0 && name == "_id_" {
                reused += 1;
                continue;
            }
            let mut equivalent = None;
            for (position, other) in existing.iter().enumerate() {
                let same = same_signature(spec, other)?;
                if other.get_str("name") == Ok(name) && !same {
                    return Err(grouped(conflict(86, "An existing index has the same name as the requested index. When index names are not specified, they are auto generated and can cause conflicts. Please refer to our documentation.", spec, &information[position])?, position));
                }
                if same {
                    equivalent = Some(position);
                }
            }
            if let Some(position) = equivalent {
                let other = &existing[position];
                let different_name = other.get_str("name") != Ok(name);
                let different_options = ["hidden", "prepareUnique"].iter().any(|field| {
                    other.get_bool(field).unwrap_or(false) != spec.get_bool(field).unwrap_or(false)
                }) || other.get("expireAfterSeconds")
                    != spec.get("expireAfterSeconds")
                    || match (other.get("originalSpec"), spec.get("originalSpec")) {
                        (Some(a), Some(b)) => !crate::compare::compare(a, b)?.is_eq(),
                        (None, None) => false,
                        _ => true,
                    }
                    || crate::geo::index::OPTIONS
                        .iter()
                        .chain(crate::text_search::catalog::OPTIONS.iter())
                        .any(|field| other.get(field) != spec.get(field));
                if different_options {
                    let prefix = if different_name {
                        "An equivalent index already exists with a different name and options."
                    } else {
                        "An equivalent index already exists with the same name but different options."
                    };
                    return Err(grouped(
                        conflict(85, prefix, spec, &information[position])?,
                        position,
                    ));
                }
                if different_name {
                    return Err(grouped(
                        Error::new(
                            85,
                            "IndexOptionsConflict",
                            format!(
                                "Index already exists with a different name: {}",
                                other.get_str("name").unwrap()
                            ),
                        ),
                        position,
                    ));
                }
                if position >= before {
                    return Err(grouped(
                        if populated {
                            Error::new(96, "OperationFailed", "Cannot build two identical indexes. Try again without duplicate indexes.")
                        } else {
                            Error::new(
                                68,
                                "IndexAlreadyExists",
                                format!("Identical index already exists: {name}"),
                            )
                        },
                        position,
                    ));
                }
                reused += 1;
                if position != 0 {
                    if let Some(build) = &metadata.as_ref().unwrap().indexes[position - 1].build {
                        if !joining.contains(&build.uuid) {
                            joining.push(build.uuid);
                        }
                    }
                }
            } else {
                if crate::text_search::catalog::is_text(spec) {
                    if let Some(current) = existing
                        .iter()
                        .find(|index| crate::text_search::catalog::is_text(index))
                    {
                        let name = current.get_str("name").unwrap();
                        return Err(Error::new(67,"CannotCreateIndex",format!("only one text index per collection allowed, found existing text index \"{name}\"")));
                    }
                }
                existing.push(spec.clone());
                information.push(match requested {
                    Some(requests) => requests[ordinal].information(spec),
                    None => crate::index_spec::information(spec),
                });
            }
        }
        // Only a ready, matching index is an existence check. A session
        // transaction may build indexes only on a new, still-empty target.
        // Reject the whole group before installing any definitions.
        if self.touched.is_some()
            && (!joining.is_empty()
                || existing.len() > before
                    && (populated || self.existed_before(database, collection)?))
        {
            return Err(Error::new(
                263,
                "OperationNotSupportedInTransaction",
                format!("Cannot build indexes on {database}.{collection} in a transaction unless the collection is new and empty."),
            ));
        }
        if existing.len() > before
            && self
                .routing_entry(database, collection)?
                .is_some_and(|row| row.contains_key("reshardingFields"))
        {
            return Err(Error::new(
                338,
                "ReshardCollectionInProgress",
                format!("reshardCollection is in progress for namespace {database}.{collection}"),
            ));
        }
        if existing.len() - clustered > 64 {
            let mut message =
                format!("add index fails, too many indexes for {database}.{collection} key:")
                    .into_bytes();
            crate::bson_diagnostic::document(
                &mut message,
                existing[64 + clustered]
                    .get_document("key")
                    .expect("validated index"),
            )?;
            return Err(Error::from_bytes(67, "CannotCreateIndex", message));
        }
        let mut metadata = match metadata {
            Some(metadata) => metadata,
            None => self.metadata(database, collection, true)?.unwrap(),
        };
        let mut builds: Vec<_> = joining
            .into_iter()
            .map(|uuid| Build {
                joined: true,
                ..group(&metadata, uuid)
            })
            .collect();
        if existing.len() > before {
            let uuid = Uuid::new();
            for (spec, descriptor) in existing[before..].iter().zip(&information[before..]) {
                crate::index_spec::validate_plugin(spec).map_err(|error| {
                    if created {
                        return error;
                    }
                    let error = if populated {
                        let mut context = format!("Caught exception during index builder ((None)) initialization on namespace{database}.{collection} ({}). {} index specs provided. First index spec: ", metadata.uuid, existing.len() - before).into_bytes();
                        if let Err(error) = crate::bson_diagnostic::document(&mut context, &information[before]) {
                            return error;
                        }
                        error.with_context_bytes(&context)
                    } else {
                        error.with_context(&format!("index build on empty collection failed: {uuid}"))
                    };
                    error.with_context(&format!("Index build failed: {uuid}: Collection {database}.{collection} ( {} )", metadata.uuid))
                })?;
                let index = Index {
                    id: ObjectId::new().bytes(),
                    spec: spec.clone(),
                    information: Some(descriptor.clone()),
                    build: populated.then(|| IndexBuild {
                        uuid,
                        after: None,
                        quorum: quorum.cloned(),
                    }),
                };
                Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?
                    .initialize(!populated)?;
                if !populated {
                    self.index_changes
                        .push(index_stats::Change::Register(database.into(), index.id));
                }
                metadata.indexes.push(index);
            }
            metadata.order = crate::catalog::CatalogOrder::Updated;
            self.inner.put(
                self.table,
                &catalog_key(database, collection)?,
                &metadata.encode()?,
            )?;
            self.cache_invalidations
                .push(crate::plan_cache::Invalidation::Collection(
                    database.into(),
                    collection.into(),
                ));
            if populated {
                builds.push(group(&metadata, uuid));
            }
            if self.journal.enabled(database, collection) {
                if populated {
                    self.journal.command(database,&metadata,doc!{"startIndexBuild":collection,"indexBuildUUID":uuid,"indexes":information[before..].to_vec()});
                } else {
                    for info in &information[before..] {
                        let mut event = doc! {"createIndexes":collection};
                        event.extend(info.clone());
                        self.journal.command(database, &metadata, event);
                    }
                }
            }
        }
        let mut response = doc! {
            "numIndexesBefore": reported_before as i32,
            "numIndexesAfter": (reported_before + (existing.len() - before)) as i32,
        };
        if created || existing.len() > before {
            response.insert("createdCollectionAutomatically", created);
        }
        if reused != 0 {
            response.insert(
                "note",
                if existing.len() == before {
                    "all indexes already exist"
                } else {
                    "index already exists"
                },
            );
        }
        response.insert("ok", 1.0);
        Ok(Started { response, builds })
    }

    #[cfg(test)]
    fn build_secondary_batch(
        &mut self,
        database: &str,
        collection: &str,
        build: &Build,
    ) -> Result<bool> {
        self.scan_secondary_batch(database, collection, build, &mut ScanProgress::new(), None)?
            .local_completion()
    }

    fn scan_secondary_batch(
        &mut self,
        database: &str,
        collection: &str,
        build: &Build,
        scan: &mut ScanProgress,
        approved: Option<&Bson>,
    ) -> Result<Batch> {
        let mut metadata = self
            .metadata(database, collection, false)?
            .filter(|metadata| metadata.id == build.collection)
            .ok_or_else(aborted)?;
        let positions = build
            .indexes
            .iter()
            .map(|id| {
                metadata
                    .indexes
                    .iter()
                    .position(|index| index.id == *id)
                    .ok_or_else(aborted)
            })
            .collect::<Result<Vec<_>>>()?;
        if positions
            .iter()
            .all(|position| metadata.indexes[*position].build.is_none())
        {
            return Ok(Batch::Published(metadata.index_count(collection)));
        }
        let progress = metadata.indexes[positions[0]]
            .build
            .as_ref()
            .ok_or_else(aborted)?;
        let mut after = progress.after.clone();
        let quorum = progress.quorum.as_ref();
        for position in &positions {
            let progress = metadata.indexes[*position]
                .build
                .as_ref()
                .ok_or_else(aborted)?;
            if progress.uuid != build.uuid
                || progress.after != after
                || progress.quorum.as_ref() != quorum
            {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "inconsistent index build progress",
                ));
            }
        }
        let (mut start, upper) = scan_range(&metadata.id, after.as_deref())?;
        for count in 0..4 {
            let next = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop();
            let Some((record, value)) = next else {
                if count != 0 {
                    break;
                }
                // Recheck the persisted setting under the same gate as
                // publication. A concurrent threshold change invalidates
                // an earlier vote check, even for a joined command.
                if let Some(setting) = quorum {
                    if setting != &Bson::Int32(0) && approved != Some(setting) {
                        return Ok(Batch::AwaitVotes(setting.clone()));
                    }
                }
                // Check all unique members before publishing any ready member.
                // No keys have been written in this transaction, so snapshot
                // reads can stream the whole group with bounded observations.
                for position in &positions {
                    let index = &metadata.indexes[*position];
                    if index.spec.get_bool("unique").unwrap_or(false) {
                        Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?
                            .validate_unique().map_err(|error| error.with_duplicate_context(database, collection, &index.spec).with_context(&format!("Index build failed: {}: Collection {database}.{collection} ( {} )", build.uuid, metadata.uuid)))?;
                    }
                }
                for position in &positions {
                    let index = &mut metadata.indexes[*position];
                    let mut tree =
                        Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?;
                    let mut root = tree.root()?.ok_or_else(|| {
                        Error::new(1, "InternalError", "missing pending index root")
                    })?;
                    root.ready = true;
                    tree.save_root(&root)?;
                    index.build = None;
                    self.index_changes
                        .push(index_stats::Change::Register(database.into(), index.id));
                }
                if self.journal.enabled(database, collection) {
                    let specs = positions
                        .iter()
                        .map(|i| metadata.indexes[*i].information())
                        .collect::<Vec<_>>();
                    self.journal.command(database,&metadata,doc!{"commitIndexBuild":collection,"indexBuildUUID":build.uuid,"indexes":specs});
                }
                self.inner.put(
                    self.table,
                    &catalog_key(database, collection)?,
                    &metadata.encode()?,
                )?;
                self.cache_invalidations
                    .push(crate::plan_cache::Invalidation::Collection(
                        database.into(),
                        collection.into(),
                    ));
                return Ok(Batch::Published(metadata.index_count(collection)));
            };
            let document = decode_document(value)?;
            let mut locator = self.record_locator(&record, true)?.unwrap();
            record_address::order_locator(&metadata, &record, &document, &mut locator)?;
            for position in &positions {
                let index = &metadata.indexes[*position];
                Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?
                    .insert_secondary(&document, &locator, false)
                    .map_err(|error| {
                        let bucket = error.code == 5930501
                            || crate::geo::index::measurement_error(error.code);
                        if error.code == 16766 || bucket {
                            let error = if bucket { scan.stopped(error) } else { error };
                            error.with_context(&format!(
                                "Index build failed: {}: Collection {database}.{collection} ( {} )",
                                build.uuid, metadata.uuid
                            ))
                        } else {
                            error
                        }
                    })?;
            }
            scan.records += 1;
            if metadata.options.contains_key("timeseries") {
                scan.last_bucket = document.get_object_id("_id").ok();
            }
            start = exclusive_after(&record);
            after = Some(record);
        }
        for position in positions {
            metadata.indexes[position].build.as_mut().unwrap().after = after.clone();
        }
        self.inner.put(
            self.table,
            &catalog_key(database, collection)?,
            &metadata.encode()?,
        )?;
        Ok(Batch::More)
    }

    fn abort_index_build(&mut self, database: &str, collection: &str, build: &Build) -> Result<()> {
        let Some(mut metadata) = self
            .metadata(database, collection, false)?
            .filter(|metadata| metadata.id == build.collection)
        else {
            return Ok(());
        };
        if self.journal.enabled(database, collection) {
            let specs = metadata
                .indexes
                .iter()
                .filter(|i| i.build.as_ref().is_some_and(|b| b.uuid == build.uuid))
                .map(Index::information)
                .collect::<Vec<_>>();
            if !specs.is_empty() {
                self.journal.command(
                    database,
                    &metadata,
                    doc! {"abortIndexBuild":collection,"indexBuildUUID":build.uuid,"indexes":specs},
                );
            }
        }
        let mut retained = Vec::new();
        for index in metadata.indexes.drain(..) {
            if index
                .build
                .as_ref()
                .is_some_and(|pending| pending.uuid == build.uuid)
            {
                self.queue_cleanup(&index.id)?;
            } else {
                retained.push(index);
            }
        }
        metadata.indexes = retained;
        self.inner.put(
            self.table,
            &catalog_key(database, collection)?,
            &metadata.encode()?,
        )?;
        self.cache_invalidations
            .push(crate::plan_cache::Invalidation::Collection(
                database.into(),
                collection.into(),
            ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(values: Vec<Document>) -> Vec<Document> {
        values
            .iter()
            .map(|spec| crate::index_spec::normalize(spec).unwrap())
            .collect()
    }

    fn rows(tx: &mut DocumentTransaction<'_>, name: &str) -> Result<Vec<Document>> {
        let metadata = tx.metadata("build", "rows", false)?.unwrap();
        let index = metadata
            .indexes
            .iter()
            .find(|index| index.spec.get_str("name") == Ok(name))
            .unwrap();
        let mut rows = Vec::new();
        Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, true)?.visit(
            None,
            false,
            |_, document| {
                rows.push(document);
                Ok(true)
            },
        )?;
        Ok(rows)
    }

    #[test]
    fn clustered_build_counts_physical_indexes_and_lists_the_clustered_key() {
        // clustered.count / clustered.physical distinguish a separate index
        // build from the clustered key listed by listIndexes and collStats.
        use crate::document::{Context, Engine};
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut cx = Context::new(Engine::new(store)).unwrap();
        let mut run = |mut command: Document| {
            command.insert("$db", "build");
            let reply = cx.execute(&command, 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
            assert!(!reply.contains_key("writeErrors"));
            reply
        };
        for name in ["empty", "populated"] {
            run(
                doc! {"create":name,"clusteredIndex":{"key":{"_id":1},"unique":true,"name":"primary"}},
            );
            if name == "populated" {
                run(doc! {"insert":name,"documents":[{"_id":2,"n":3},{"_id":1,"n":2}]});
            }
            for before in [0, 1] {
                let reply = run(doc! {
                    "createIndexes":name, "indexes":[{"key":{"n":-1},"name":"by_n"}],
                });
                assert_eq!(reply.get_i32("numIndexesBefore"), Ok(before));
                assert_eq!(reply.get_i32("numIndexesAfter"), Ok(1));
                let list = run(doc! {"listIndexes":name});
                let indexes = list
                    .get_document("cursor")
                    .unwrap()
                    .get_array("firstBatch")
                    .unwrap();
                assert_eq!(indexes.len(), 2);
                assert_eq!(
                    indexes[0].as_document().unwrap().get_str("name"),
                    Ok("primary")
                );
                assert_eq!(
                    indexes[1].as_document().unwrap().get_str("name"),
                    Ok("by_n")
                );
                assert_eq!(run(doc! {"collStats":name}).get_i32("nindexes"), Ok(2));
            }
            run(doc! {"dropIndexes":name,"index":"by_n"});
            assert_eq!(run(doc! {"collStats":name}).get_i32("nindexes"), Ok(1));
        }
    }

    #[test]
    fn live_index_quorum_requires_the_entire_unchanged_group_before_publication() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let initial = Bson::Int32(2);
        let all = Bson::String("votingMembers".into());
        let definitions = specs(vec![
            doc! {"key":{"a":1},"name":"a","unique":true},
            doc! {"key":{"b":1},"name":"b"},
        ]);
        let build = store
            .transaction(&mut worker, |tx| {
                tx.insert("build", "rows", &doc! {"_id":1, "a":1, "b":2})?;
                tx.start_indexes_from("build", "rows", &definitions, None, Some(&initial))
            })
            .unwrap()
            .builds
            .remove(0);
        let batch = |worker: &mut Worker, approved: Option<&Bson>| {
            store
                .transaction(worker, |tx| {
                    tx.scan_secondary_batch(
                        "build",
                        "rows",
                        &build,
                        &mut ScanProgress::new(),
                        approved,
                    )
                })
                .unwrap()
        };
        let change = |worker: &mut Worker, names: &[&str], requested: &Bson| {
            let names = names
                .iter()
                .map(|s| s.as_bytes().to_vec())
                .collect::<Vec<_>>();
            store.transaction(worker, |tx| {
                tx.change_index_quorum("build", "rows", &names, requested)
            })
        };
        assert!(matches!(batch(&mut worker, None), Batch::More));
        for names in [&["a"][..], &["a", "a"], &["a", "b", "other"]] {
            assert_eq!(change(&mut worker, names, &all).unwrap_err().code, 27);
        }
        assert!(change(&mut worker, &["a", "b"], &Bson::Int32(0)).is_err());
        assert!(matches!(batch(&mut worker, None), Batch::AwaitVotes(q) if q == initial));
        change(&mut worker, &["b", "a"], &all).unwrap();
        assert!(matches!(batch(&mut worker, Some(&initial)), Batch::AwaitVotes(q) if q == all));
        assert!(matches!(
            batch(&mut worker, Some(&all)),
            Batch::Published(3)
        ));
        assert_eq!(
            change(&mut worker, &["a", "b"], &initial).unwrap_err().code,
            27
        );
    }

    #[test]
    fn interrupted_builds_retire_only_owned_groups_and_stay_gone_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in 0..9 {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("build", "rows", &doc! {"_id":id,"a":id,"b":id})
                })
                .unwrap();
        }
        let indexes = specs(vec![
            doc! {"key":{"a":1},"name":"a"},
            doc! {"key":{"b":1},"name":"b"},
        ]);
        let first = store
            .transaction(&mut worker, |tx| {
                tx.start_indexes("build", "rows", &indexes[..1])
            })
            .unwrap();
        let build = &first.builds[0];
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .build_secondary_batch("build", "rows", build))
            .unwrap());
        let joined = store
            .transaction(&mut worker, |tx| {
                tx.start_indexes("build", "rows", &indexes)
            })
            .unwrap();
        assert_eq!(joined.builds.len(), 2);
        let command = doc! {"createIndexes":"rows","$db":"build"};
        {
            let _operation = crate::operation::Scope::ensure(&command, 1).unwrap();
            let token = crate::operation::current_token().unwrap();
            crate::session_cache::mark_interrupted(&token, 11601);
            let error = store
                .finish_started_indexes(&mut worker, "build", "rows", joined, 2)
                .unwrap_err();
            assert_eq!(error.code, 11601);
            assert_eq!(
                crate::session_cache::check_interrupt().unwrap_err().code,
                11601
            );
        }
        let remaining = store
            .transaction(&mut worker, |tx| tx.metadata("build", "rows", false))
            .unwrap()
            .unwrap();
        assert_eq!(remaining.indexes.len(), 1);
        assert_eq!(
            remaining.indexes[0].build.as_ref().unwrap().uuid,
            build.uuid
        );
        {
            let _operation = crate::operation::Scope::ensure(&command, 1).unwrap();
            crate::operation::set_deadline(Some(std::time::Instant::now()));
            let error = store
                .finish_index_build(&mut worker, "build", "rows", build)
                .unwrap_err();
            assert_eq!(error.code, 50);
            assert_eq!(error.message,format!("Index build failed: {}: Collection build.rows ( {} ) :: caused by :: operation exceeded time limit",build.uuid,remaining.uuid).as_bytes());
            assert_eq!(
                crate::session_cache::check_interrupt().unwrap_err().code,
                50
            );
        }
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert!(tx
                    .metadata("build", "rows", false)?
                    .unwrap()
                    .indexes
                    .is_empty());
                Ok(())
            })
            .unwrap();
        store
            .create_indexes(&mut worker, "build", "rows", &indexes)
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(rows(tx, "a")?.len(), 9);
                assert_eq!(rows(tx, "b")?.len(), 9);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn index_groups_commit_progress_atomically_and_resume_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in 0..21 {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("build", "rows", &doc! {"_id":id,"a":id,"b":id%3})
                })
                .unwrap();
        }
        let specs = specs(vec![
            doc! {"key":{"a":1},"name":"a","unique":true},
            doc! {"key":{"b":-1},"name":"b"},
        ]);
        let build = store
            .transaction(&mut worker, |tx| tx.start_indexes("build", "rows", &specs))
            .unwrap()
            .builds
            .remove(0);
        assert_eq!(build.indexes.len(), 2);
        store
            .transaction(&mut worker, |tx| {
                for info in [false, true] {
                    let (_, mut snapshot, _) = tx.list_indexes(
                        "build",
                        &crate::index_catalog::Target::Name("rows".into()),
                        info,
                    )?;
                    assert_eq!(snapshot.page(100)?.0.len(), 3);
                }
                Ok(())
            })
            .unwrap();
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .build_secondary_batch("build", "rows", &build))
            .unwrap());
        let checkpoint = store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("build", "rows", false)?.unwrap();
                for index in &metadata.indexes {
                    assert_eq!(
                        Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, true)?
                            .record_count()?,
                        4
                    );
                }
                metadata.encode()
            })
            .unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.build_secondary_batch("build", "rows", &build)?;
            Err(Error::bad_value("roll back build progress"))
        });
        assert!(aborted.is_err());
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.metadata("build", "rows", false)?.unwrap().encode()?,
                    checkpoint
                );
                let update =
                    Update::parse(&Bson::Document(doc! {"$set":{"a":1001,"b":3}}), false, &[])?;
                tx.update_next(
                    "build",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id":1})?,
                    &update,
                    false,
                )?;
                tx.delete("build", "rows", &Bson::Int32(18))?;
                tx.insert("build", "rows", &doc! {"_id":99,"a":99,"b":5})?;
                Ok(())
            })
            .unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("build", "rows", false)?.unwrap();
                assert!(metadata.indexes.iter().all(|index| index.build.is_none()));
                for name in ["a", "b"] {
                    let rows = rows(tx, name)?;
                    assert_eq!(rows.len(), 21);
                    assert!(!rows.iter().any(|row| row.get_i32("_id") == Ok(18)));
                    assert_eq!(
                        rows.iter()
                            .filter(|row| row.get_i32("_id") == Ok(1))
                            .count(),
                        1
                    );
                }
                assert_eq!(rows(tx, "a")?.last().unwrap().get_i32("a"), Ok(1001));
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.insert(
                    "build",
                    "rows",
                    &doc! {"_id":100,"a":1001}
                ))
                .unwrap_err()
                .code,
            11000
        );
    }

    #[test]
    fn temporary_duplicates_are_checked_only_when_the_group_commits() {
        for repair in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            for id in 1..=2 {
                store
                    .transaction(&mut worker, |tx| {
                        tx.insert("build", "rows", &doc! {"_id":id,"a":id,"b":id,"c":id})
                    })
                    .unwrap();
            }
            let specs = specs(vec![
                doc! {"key":{"a":1},"name":"a","unique":true},
                doc! {"key":{"b":1,"c":1},"name":"bc"},
            ]);
            let build = store
                .transaction(&mut worker, |tx| tx.start_indexes("build", "rows", &specs))
                .unwrap()
                .builds
                .remove(0);
            assert!(!store
                .transaction(&mut worker, |tx| tx
                    .build_secondary_batch("build", "rows", &build))
                .unwrap());
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("build", "rows", &doc! {"_id":3,"a":1})
                })
                .unwrap();
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.insert(
                        "build",
                        "rows",
                        &doc! {"_id":4,"a":4,"b":[1,2],"c":[3,4]}
                    ))
                    .unwrap_err()
                    .code,
                171
            );
            if repair {
                store
                    .transaction(&mut worker, |tx| {
                        tx.delete("build", "rows", &Bson::Int32(3))
                    })
                    .unwrap();
                for a in [1, 2] {
                    let update =
                        Update::parse(&Bson::Document(doc! {"$set":{"a":a}}), false, &[]).unwrap();
                    store
                        .transaction(&mut worker, |tx| {
                            tx.update_next(
                                "build",
                                "rows",
                                None,
                                &Query::parse(&doc! {"_id":2})?,
                                &update,
                                false,
                            )
                        })
                        .unwrap();
                }
            }
            let result = store.finish_index_build(&mut worker, "build", "rows", &build);
            if repair {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().code, 11000);
            }
            store
                .transaction(&mut worker, |tx| {
                    let metadata = tx.metadata("build", "rows", false)?.unwrap();
                    assert_eq!(metadata.indexes.len(), if repair { 2 } else { 0 });
                    assert!(metadata.indexes.iter().all(|index| index.build.is_none()));
                    assert!(tx.get("build", "rows", &Bson::Int32(4))?.is_none());
                    if repair {
                        assert_eq!(rows(tx, "a")?.len(), 2);
                    }
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    fn failing_group_is_reclaimed_and_startup_preserves_existing_indexes() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in 0..9 {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("build", "rows", &doc! {"_id":id,"a":id%2,"b":id})
                })
                .unwrap();
        }
        store
            .create_indexes(
                &mut worker,
                "build",
                "rows",
                &specs(vec![doc! {"key":{"b":1},"name":"existing"}]),
            )
            .unwrap();
        let building = specs(vec![
            doc! {"key":{"a":1},"name":"unique","unique":true},
            doc! {"key":{"c":1},"name":"other"},
        ]);
        let build = store
            .transaction(&mut worker, |tx| {
                tx.start_indexes("build", "rows", &building)
            })
            .unwrap()
            .builds
            .remove(0);
        assert!(!store
            .transaction(&mut worker, |tx| tx
                .build_secondary_batch("build", "rows", &build))
            .unwrap());
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("build", "rows", false)?.unwrap();
                assert_eq!(metadata.indexes.len(), 1);
                assert_eq!(metadata.indexes[0].spec.get_str("name"), Ok("existing"));
                assert_eq!(rows(tx, "existing")?.len(), 9);
                Ok(())
            })
            .unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        store
            .transaction(&mut worker, |tx| {
                for id in &build.indexes {
                    for kind in [identifier_index::NODE_KIND, identifier_index::ENTRY_KIND] {
                        let prefix = identifier_index::prefix(kind, id);
                        assert!(tx
                            .inner
                            .scan(tx.table, &prefix, Some(&prefix_successor(&prefix)), 1)?
                            .is_empty());
                    }
                }
                tx.insert("build", "rows", &doc! {"_id":99,"a":1,"b":99})?;
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn catalog_changes_reject_rename_or_abort_only_the_dropped_build() {
        for operation in [
            "source",
            "source_existing",
            "target",
            "target_exists",
            "cross",
            "drop",
            "database",
        ] {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("build", "rows", &doc! {"_id":1,"a":1})?;
                    tx.insert("build", "other", &doc! {"_id":2,"a":2})?;
                    Ok(())
                })
                .unwrap();
            let definitions = specs(vec![
                doc! {"key":{"a":1},"name":"a"},
                doc! {"key":{"b":1},"name":"b"},
            ]);
            let build = store
                .transaction(&mut worker, |tx| {
                    tx.start_indexes("build", "rows", &definitions)
                })
                .unwrap()
                .builds
                .remove(0);
            if matches!(
                operation,
                "source" | "source_existing" | "target" | "target_exists" | "cross"
            ) {
                let result = store.transaction(&mut worker, |tx| match operation {
                    "source" => tx.rename_collection(("build", "rows"), ("build", "next"), false),
                    "source_existing" => {
                        tx.rename_collection(("build", "rows"), ("build", "other"), false)
                    }
                    "target_exists" => {
                        tx.rename_collection(("build", "other"), ("build", "rows"), false)
                    }
                    "target" => tx.rename_collection(("build", "other"), ("build", "rows"), true),
                    _ => tx.rename_collection(("build", "rows"), ("other", "next"), false),
                });
                assert_eq!(
                    result.unwrap_err().code,
                    if operation == "target_exists" {
                        48
                    } else {
                        12587
                    }
                );
                store
                    .finish_index_build(&mut worker, "build", "rows", &build)
                    .unwrap();
                store
                    .transaction(&mut worker, |tx| {
                        assert_eq!(rows(tx, "a")?.len(), 1);
                        tx.rename_collection(("build", "rows"), ("build", "next"), false)
                    })
                    .unwrap();
            } else {
                store
                    .transaction(&mut worker, |tx| {
                        if operation == "drop" {
                            assert_eq!(tx.drop_collection_index_count("build", "rows")?, Some(3));
                        } else {
                            tx.drop_database("build")?;
                        }
                        tx.insert("build", "rows", &doc! {"_id":99,"a":99})?;
                        Ok(())
                    })
                    .unwrap();
                store
                    .create_indexes(
                        &mut worker,
                        "build",
                        "rows",
                        &specs(vec![doc! {"key":{"a":1},"name":"survivor"}]),
                    )
                    .unwrap();
                assert_eq!(
                    store
                        .finish_index_build(&mut worker, "build", "rows", &build)
                        .unwrap_err()
                        .code,
                    276
                );
                while store.reclaim_batch(&mut worker).unwrap() {}
                store
                    .transaction(&mut worker, |tx| {
                        assert_eq!(rows(tx, "survivor")?[0].get_i32("_id"), Ok(99));
                        Ok(())
                    })
                    .unwrap();
            }
        }
    }

    #[test]
    fn drop_indexes_matches_whole_builds_and_preserves_abort_on_later_error() {
        use crate::index_command::Selection;
        let cases = [
            (Selection::Name("ready".into()), None, false, false),
            (Selection::Name("a".into()), Some(27), false, true),
            (
                Selection::Names(vec!["b".into(), "a".into()]),
                None,
                true,
                true,
            ),
            (Selection::Name("*".into()), None, true, false),
            (
                Selection::Names(vec!["a".into(), "missing".into()]),
                Some(27),
                false,
                true,
            ),
            (
                Selection::Names(vec!["a".into(), "_id_".into()]),
                Some(27),
                false,
                true,
            ),
            (Selection::Key(doc! {"a":1}), Some(27), false, true),
            (
                Selection::Names(vec!["a".into(), "a".into()]),
                Some(27),
                false,
                true,
            ),
            (
                Selection::Names(vec!["*".into(), "missing".into()]),
                None,
                true,
                true,
            ),
            (
                Selection::Names(vec!["*".into(), "_id_".into()]),
                Some(72),
                true,
                true,
            ),
        ];
        for (selection, error, cancelled, ready_retained) in cases {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            for id in 0..9 {
                store
                    .transaction(&mut worker, |tx| {
                        tx.insert("build", "rows", &doc! {"_id":id,"a":id,"b":id})
                    })
                    .unwrap();
            }
            store
                .create_indexes(
                    &mut worker,
                    "build",
                    "rows",
                    &specs(vec![doc! {"key":{"c":1},"name":"ready"}]),
                )
                .unwrap();
            let build = store
                .transaction(&mut worker, |tx| {
                    tx.start_indexes(
                        "build",
                        "rows",
                        &specs(vec![
                            doc! {"key":{"a":1},"name":"a"},
                            doc! {"key":{"b":1},"name":"b"},
                        ]),
                    )
                })
                .unwrap()
                .builds
                .remove(0);
            assert!(!store
                .transaction(&mut worker, |tx| tx
                    .build_secondary_batch("build", "rows", &build))
                .unwrap());
            let response = store
                .transaction(&mut worker, |tx| {
                    tx.drop_indexes("build", "rows", &selection)
                })
                .unwrap();
            if let Some(code) = error {
                assert_eq!(response.unwrap_err().code, code);
            } else {
                let response = response.unwrap();
                assert_eq!(response.get_i32("nIndexesWas"), Ok(4));
                assert_eq!(
                    response.contains_key("msg"),
                    matches!(selection, Selection::Name(ref name) if name == "*")
                );
            }
            let finished = store.finish_index_build(&mut worker, "build", "rows", &build);
            if cancelled {
                assert_eq!(finished.unwrap_err().code, 276);
            } else {
                assert_eq!(finished.unwrap(), if ready_retained { 4 } else { 3 });
            }
            drop(worker);
            drop(store);
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            while store.reclaim_batch(&mut worker).unwrap() {}
            store
                .transaction(&mut worker, |tx| {
                    let metadata = tx.metadata("build", "rows", false)?.unwrap();
                    assert_eq!(
                        metadata.indexes.len(),
                        usize::from(ready_retained) + if cancelled { 0 } else { 2 }
                    );
                    assert_eq!(
                        metadata
                            .indexes
                            .iter()
                            .any(|index| index.spec.get_str("name") == Ok("ready")),
                        ready_retained
                    );
                    assert!(tx.get("build", "rows", &Bson::Int32(8))?.is_some());
                    for id in &build.indexes {
                        for kind in [identifier_index::NODE_KIND, identifier_index::ENTRY_KIND] {
                            let prefix = identifier_index::prefix(kind, id);
                            let records = tx.inner.scan(
                                tx.table,
                                &prefix,
                                Some(&prefix_successor(&prefix)),
                                1,
                            )?;
                            assert_eq!(records.is_empty(), cancelled);
                        }
                    }
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    fn dropping_one_build_commits_its_abort_before_reporting_another_active_build() {
        use crate::index_command::Selection;
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("build", "rows", &doc! {"_id":1,"a":1,"b":1})
            })
            .unwrap();
        let mut builds = Vec::new();
        for field in ["a", "b"] {
            builds.push(
                store
                    .transaction(&mut worker, |tx| {
                        tx.start_indexes(
                            "build",
                            "rows",
                            &specs(vec![doc! {"key":{field:1},"name":field}]),
                        )
                    })
                    .unwrap()
                    .builds
                    .remove(0),
            );
        }
        let response = store
            .transaction(&mut worker, |tx| {
                tx.drop_indexes("build", "rows", &Selection::Name("a".into()))
            })
            .unwrap();
        assert_eq!(response.unwrap_err().code, 12587);
        assert_eq!(
            store
                .finish_index_build(&mut worker, "build", "rows", &builds[0])
                .unwrap_err()
                .code,
            276
        );
        assert_eq!(
            store
                .finish_index_build(&mut worker, "build", "rows", &builds[1])
                .unwrap(),
            2
        );
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(rows(tx, "b")?.len(), 1);
                Ok(())
            })
            .unwrap();
    }
}
