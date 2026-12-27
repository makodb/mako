use super::*;
use crate::plan_cache::filters::Policy;

fn killed() -> Error {
    Error::new(
        175,
        "QueryPlanKilled",
        "the index used by this cursor was dropped",
    )
}

impl DocumentTransaction<'_> {
    /// An explicit $merge key requires a unique index under the aggregation's
    /// collation. A hidden index still proves uniqueness. Only return a scan
    /// hint if that same index is visible and matches the destination default.
    pub(crate) fn merge_index(
        &mut self,
        database: &str,
        collection: &str,
        fields: &BTreeSet<String>,
    ) -> Result<crate::hint::Hint> {
        use crate::hint::Hint;
        let missing = || {
            Error::new(
                51183,
                "Location51183",
                "Cannot find index to verify that join fields will be unique",
            )
        };
        let by_id = fields.len() == 1 && fields.contains("_id");
        // A view has no physical uniqueness constraint. For _id, defer
        // rejection until a write actually reaches the view.
        let target = match self.lookup_collection(database, collection) {
            Err(error) if error.code == 166 => None,
            result => result?,
        };
        let Some(metadata) = target else {
            return if by_id {
                Ok(Hint::None)
            } else {
                Err(missing())
            };
        };
        if by_id && crate::collation::matches_index(&metadata.identifier_spec()) {
            return Ok(Hint::None);
        }
        for entry in &metadata.indexes {
            let spec = &entry.spec;
            if entry.build.is_some()
                || spec.get_bool("unique") != Ok(true)
                || spec.contains_key("partialFilterExpression")
                || !crate::collation::matches_index(spec)
            {
                continue;
            }
            let pattern = spec.get_document("key").expect("normalized index");
            if pattern.len() == fields.len()
                && pattern
                    .keys()
                    .all(|k| k.as_str().is_some_and(|name| fields.contains(name)))
            {
                if spec.get_bool("hidden").unwrap_or(false)
                    || spec.get_document("collation").ok() != metadata.collation()
                {
                    return Ok(Hint::None);
                }
                return Ok(Hint::Index(
                    spec.get("name").expect("catalog index name").clone(),
                ));
            }
        }
        Err(missing())
    }

    /// Planner diagnostics consider indexes rejected before scan selection,
    /// including hidden indexes. Only look them up on the error path.
    pub(crate) fn mismatched_indexes(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Vec<Document>> {
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return Ok(Vec::new());
        };
        let mut result = Vec::new();
        if !metadata.clustered() && !crate::collation::matches_identifier() {
            result.push(crate::collation::identifier_spec());
        }
        result.extend(metadata.indexes.into_iter().filter_map(|index| {
            (index.build.is_none() && !crate::collation::matches_index(&index.spec))
                .then_some(index.spec)
        }));
        Ok(result)
    }

    pub(crate) fn text_entry(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<crate::catalog::Index> {
        let missing = || {
            Error::new(27,"IndexNotFound",
            format!("text index required for $text query (no such collection '{database}.{collection}')"))
        };
        let metadata = match self.lookup_collection(database, collection) {
            Ok(Some(metadata)) => metadata,
            Ok(None) => return Err(missing()),
            Err(err) if err.code == 166 => return Err(missing()),
            Err(err) => return Err(err),
        };
        metadata
            .indexes
            .into_iter()
            .find(|entry| {
                entry.build.is_none() && crate::text_search::catalog::is_text(&entry.spec)
            })
            .ok_or_else(|| Error::new(27, "IndexNotFound", "text index required for $text query"))
    }

    pub(crate) fn text_index(
        &mut self,
        database: &str,
        collection: &str,
        query: &mut crate::query::Query,
        policy: &Policy,
        options: crate::text_search::Options,
    ) -> Result<(crate::secondary_scan::Index, crate::text_search::Scan)> {
        use crate::text_search::{planning, Alternative};
        let entry = self.text_entry(database, collection)?;
        query.bind_text(&entry.spec)?;
        if options.natural_sort {
            return Err(Error::bad_value(
                "text expression not allowed with $natural sort order",
            ));
        }
        if options.hinted {
            return Err(Error::bad_value("text and hint not allowed in same query"));
        }
        if options.min_max {
            return Err(planning(
                "When using min()/max() a hint of which index to use must be provided",
            ));
        }
        let empty = query.trivially_false();
        if !empty
            && (options.strict
                || entry.spec.get_bool("hidden").unwrap_or(false)
                || !policy.secondary(&entry.spec)?)
        {
            return Err(planning("need exactly one text index for $text query"));
        }
        let no_prefix = || {
            planning("failed to use text index to satisfy $text query (if text index is compound, are equality predicates given for all prefix fields?)")
        };
        let prefix = if empty {
            Vec::new()
        } else {
            query.text_prefix(&entry.spec)?.ok_or_else(no_prefix)?
        };
        let mut tree = Tree::secondary(&mut self.inner, self.table, entry.id, &entry.spec, true)?;
        if !tree.root()?.is_some_and(|root| root.ready) {
            return Err(killed());
        }
        let index = crate::secondary_scan::Index {
            wildcard: None,
            id: entry.id,
            spec: entry.spec,
            paths: tree.multikey_paths()?,
        };
        let mut alternatives = std::collections::VecDeque::new();
        let siblings = query.text_alternatives();
        let mut competition = None;
        for sibling in &siblings {
            if policy.identifier() {
                if let Some(bounds) = sibling.identifier_bounds()? {
                    if bounds.is_point()
                        && siblings.len() == 1
                        && query.text_root_or()
                        && crate::collation::matches_identifier()
                    {
                        competition =
                            self.text_competition(database, collection, sibling, policy)?;
                    }
                    alternatives
                        .push_back(Alternative::Primary(crate::index_scan::Scan::new(bounds)));
                    continue;
                }
            }
            let Some(other) =
                self.automatic_read_index(database, collection, sibling, false, policy)?
            else {
                return Err(planning(if query.text_root_or() {
                    "Failed to produce a solution for TEXT under OR - other non-TEXT clauses under OR have to be indexed as well."
                } else {
                    "No query solutions"
                }));
            };
            let plan = crate::secondary_bounds::Plan::new(&other, sibling)?;
            let scan = crate::secondary_step::Scan::new(plan, false, false, 0);
            alternatives.push_back(Alternative::Secondary(other, Box::new(scan)));
        }
        let mut scan = crate::text_search::Scan::new(query, &index, prefix, alternatives)?;
        scan.competition = competition;
        Ok((index, scan))
    }

    // A score dependency can force whole-query planning even when the
    // ordinary branch has a unique point lookup. Keep the other eligible
    // point scan for both cursor trials and allPlansExecution.
    fn text_competition(
        &mut self,
        database: &str,
        collection: &str,
        query: &crate::query::Query,
        policy: &Policy,
    ) -> Result<Option<Box<[crate::secondary_scan::Index; 2]>>> {
        let residual = query.identifier_residual();
        if residual.match_all() {
            return Ok(None);
        }
        let Some(other) =
            self.automatic_read_index(database, collection, &residual, false, policy)?
        else {
            return Ok(None);
        };
        if other.dedup()
            || other.wildcard.is_some()
            || !other
                .spec
                .get_document("key")
                .is_ok_and(|k| k.len() == 1 && k.values().all(|v| v.as_str().is_none()))
            || !residual
                .secondary_index_bounds(&other, 0)?
                .bounds
                .is_some_and(|b| b.is_point())
            || self.record_layout(database, collection)?.1
        {
            return Ok(None);
        }
        let Some((_, id)) = self.collection_scan_identity(database, collection)? else {
            return Ok(None);
        };
        let primary = crate::secondary_scan::Index {
            id,
            spec: crate::collation::identifier_spec(),
            paths: Some(vec![Default::default()]),
            wildcard: None,
        };
        Ok(Some(Box::new([primary, other])))
    }

    pub(crate) fn geographic_read_index(
        &mut self,
        database: &str,
        collection: &str,
        query: &crate::query::Query,
        api_strict: bool,
        policy: &Policy,
    ) -> Result<Option<crate::secondary_scan::Index>> {
        use bson::FieldPath;
        let near = query.near();
        let region = query.geographic_predicate();
        let path = if let Some((path, _)) = near {
            path
        } else if let Some((path, _)) = region {
            if query.identifier_bounds()?.is_some() {
                return Ok(None);
            }
            path
        } else {
            return Ok(None);
        };
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return Ok(None);
        };
        let field = path.join_names(".");
        for entry in metadata.indexes {
            if entry.build.is_some()
                || entry.spec.get_bool("hidden").unwrap_or(false)
                || api_strict && entry.spec.get_bool("sparse").unwrap_or(false)
                || !entry
                    .spec
                    .get_document("key")
                    .unwrap()
                    .get(&field)
                    .is_some_and(|v| match near {
                        Some((_, request)) => request.supports(v),
                        None => region.unwrap().1.supports(v),
                    })
                || !policy.secondary(&entry.spec)?
                || !query.permits_partial_index(&entry.spec)?
                || near.is_some() && !query.proximity_prefix(&entry.spec)?
            {
                continue;
            }
            let mut tree =
                Tree::secondary(&mut self.inner, self.table, entry.id, &entry.spec, true)?;
            if tree.root()?.is_some_and(|root| root.ready) {
                return Ok(Some(crate::secondary_scan::Index {
                    wildcard: None,
                    id: entry.id,
                    spec: entry.spec,
                    paths: tree.multikey_paths()?,
                }));
            }
        }
        Ok(None)
    }

    /// Unqualified $geoNear chooses the sole 2d index, falling back to
    /// 2dsphere only if no 2d index is available.
    pub(crate) fn geo_near_field(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<bson::FieldName> {
        let metadata = self
            .lookup_collection(database, collection)?
            .expect("existing collection");
        for kind in ["2d", "2dsphere"] {
            let mut candidates = metadata
                .indexes
                .iter()
                .filter(|index| index.build.is_none())
                .filter_map(|index| {
                    index
                        .spec
                        .get_document("key")
                        .unwrap()
                        .iter()
                        .find(|(_, value)| value.as_str() == Some(kind))
                });
            if let Some((field, _)) = candidates.next() {
                if candidates.next().is_some() {
                    return Err(Error::new(27, "IndexNotFound",
                        format!("There is more than one {kind} index on {database}.{collection}; unsure which to use for $geoNear")));
                }
                return Ok(field.clone());
            }
        }
        Err(Error::new(
            27,
            "IndexNotFound",
            "$geoNear requires a 2d or 2dsphere index, but none were found",
        ))
    }

    pub(crate) fn proximity_index(
        &mut self,
        database: &str,
        collection: &str,
        query: &crate::query::Query,
        hint: &crate::hint::Hint,
        api_strict: bool,
        policy: &Policy,
    ) -> Result<Option<crate::secondary_scan::Index>> {
        use crate::hint::Hint;
        use bson::FieldPath;
        if self.lookup_collection(database, collection)?.is_none() {
            return Ok(None);
        }
        let (path, near) = query.near().expect("proximity query");
        if hint.natural_direction()?.is_some() {
            return Err(
                Error::bad_value("geoNear expression not allowed with $natural hint")
                    .before_execution(),
            );
        }
        let index = match hint {
            Hint::None => {
                self.geographic_read_index(database, collection, query, api_strict, policy)?
            }
            Hint::Index(value) if hint.secondary() => self
                .resolve_secondary_hint(database, collection, value, api_strict)?
                .filter(|index| {
                    index
                        .spec
                        .get_document("key")
                        .unwrap()
                        .get(path.join_names("."))
                        .is_some_and(|v| near.supports(v))
                }),
            _ => None,
        };
        if let Some(index) = index {
            if query.permits_partial_index(&index.spec)? {
                return Ok(Some(index));
            }
        }
        Err(Error::new(
            291,
            "NoQueryExecutionPlans",
            "unable to find index for $geoNear query",
        )
        .planning())
    }

    pub(crate) fn has_secondary_indexes(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<bool> {
        Ok(self
            .lookup_collection(database, collection)?
            .is_some_and(|m| !m.indexes.is_empty()))
    }

    pub(crate) fn has_wildcard_index(&mut self, database: &str, collection: &str) -> Result<bool> {
        Ok(self
            .lookup_collection(database, collection)?
            .is_some_and(|metadata| {
                metadata
                    .indexes
                    .iter()
                    .any(|entry| crate::wildcard::is_wildcard(&entry.spec))
            }))
    }

    pub(crate) fn ordered_read_indexes(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Vec<crate::secondary_scan::Index>> {
        self.filtered_read_indexes(database, collection, &Policy::default())
    }

    pub(crate) fn filtered_read_indexes(
        &mut self,
        database: &str,
        collection: &str,
        policy: &Policy,
    ) -> Result<Vec<crate::secondary_scan::Index>> {
        self.read_candidates(database, collection, policy, None)
    }

    pub(crate) fn read_candidates(
        &mut self,
        database: &str,
        collection: &str,
        policy: &Policy,
        sorted: Option<&crate::query::Query>,
    ) -> Result<Vec<crate::secondary_scan::Index>> {
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return Ok(Vec::new());
        };
        let mut indexes = Vec::new();
        for entry in metadata.indexes {
            let same_order = crate::collation::matches_index(&entry.spec);
            if entry.build.is_some()
                || sorted.is_none() && !same_order
                || sorted.is_some_and(|q| q.regex_needs_binary_index(&entry.spec))
                || crate::geo::index::geographic(&entry.spec)
                || crate::text_search::catalog::is_text(&entry.spec)
                // Matching wildcard scans already have a dedicated planner
                // that derives residual filters from projected index keys.
                // Only add otherwise skipped, differently ordered path scans
                // to the sort trial for collation-independent predicates.
                || (same_order || sorted.is_none()) && crate::wildcard::is_wildcard(&entry.spec)
                || entry.spec.get_bool("hidden").unwrap_or(false)
                || entry.spec.contains_key("partialFilterExpression")
                || !policy.secondary(&entry.spec)?
            {
                continue;
            }
            let mut tree =
                Tree::secondary(&mut self.inner, self.table, entry.id, &entry.spec, true)?;
            if tree.root()?.is_some_and(|root| root.ready) {
                let index = crate::secondary_scan::Index {
                    wildcard: None,
                    id: entry.id,
                    spec: entry.spec,
                    paths: tree.multikey_paths()?,
                };
                if let Some(query) = sorted {
                    if let Some(index) = query.expand_wildcard(index, &mut tree, false)? {
                        indexes.push(index);
                    }
                } else {
                    indexes.push(index);
                }
            }
        }
        Ok(indexes)
    }

    /// Existing one-index callers defer competition to their own planners.
    pub(crate) fn automatic_read_index(
        &mut self,
        database: &str,
        collection: &str,
        query: &crate::query::Query,
        api_strict: bool,
        policy: &Policy,
    ) -> Result<Option<crate::secondary_scan::Index>> {
        let mut indexes =
            self.bounded_read_indexes(database, collection, query, api_strict, policy, 2)?;
        Ok(if indexes.len() == 1 {
            indexes.pop()
        } else {
            None
        })
    }

    /// Enumerate eligible scans in catalog order. A caller interested only
    /// in an unambiguous single index can stop as soon as two qualify.
    pub(crate) fn bounded_read_indexes(
        &mut self,
        database: &str,
        collection: &str,
        query: &crate::query::Query,
        api_strict: bool,
        policy: &Policy,
        maximum: usize,
    ) -> Result<Vec<crate::secondary_scan::Index>> {
        if query.trivially_false() || policy.identifier() && query.identifier_bounds()?.is_some() {
            return Ok(Vec::new());
        }
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return Ok(Vec::new());
        };
        let mut selected = Vec::new();
        for entry in metadata.indexes {
            crate::session_cache::check_interrupt()?;
            if entry.build.is_some()
                || !query.usable_ordering(&entry.spec)
                || query.regex_needs_binary_index(&entry.spec)
                || crate::geo::index::geographic(&entry.spec)
                || crate::text_search::catalog::is_text(&entry.spec)
                || entry.spec.get_bool("hidden").unwrap_or(false)
                || !policy.secondary(&entry.spec)?
                || !query.permits_partial_index(&entry.spec)?
                || api_strict && entry.spec.get_bool("sparse").unwrap_or(false)
            {
                continue;
            }
            let mut tree =
                Tree::secondary(&mut self.inner, self.table, entry.id, &entry.spec, true)?;
            if !tree.root()?.is_some_and(|root| root.ready) {
                continue;
            }
            let index = crate::secondary_scan::Index {
                wildcard: None,
                id: entry.id,
                spec: entry.spec,
                paths: tree.multikey_paths()?,
            };
            let Some(index) = query.expand_wildcard(index, &mut tree, false)? else {
                continue;
            };
            if query.secondary_index_bounds(&index, 0)?.bounds.is_none() {
                continue;
            }
            selected.push(index);
            if selected.len() >= maximum {
                break;
            }
        }
        Ok(selected)
    }

    /// Resolve one eligible index for a sorted read. Its bounded and ordered
    /// alternatives share the trial executor. Multiple indexes and identifier
    /// competition retain their existing planner.
    pub(crate) fn automatic_sort_index(
        &mut self,
        database: &str,
        collection: &str,
        query: &crate::query::Query,
        sort: &crate::sort::Sort,
        api_strict: bool,
        policy: &Policy,
    ) -> Result<Option<crate::secondary_scan::Index>> {
        if policy.identifier()
            && ((crate::collation::matches_identifier() && sort.sorts_identifier())
                || query.identifier_bounds()?.is_some())
        {
            return Ok(None);
        }
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return Ok(None);
        };
        let mut selected = None;
        let mut candidates = 0;
        for entry in metadata.indexes {
            if entry.build.is_some()
                || !query.usable_ordering(&entry.spec)
                || query.regex_needs_binary_index(&entry.spec)
                || crate::geo::index::geographic(&entry.spec)
                || crate::text_search::catalog::is_text(&entry.spec)
                || entry.spec.get_bool("hidden").unwrap_or(false)
                || !policy.secondary(&entry.spec)?
                || !query.permits_partial_index(&entry.spec)?
                || api_strict && entry.spec.get_bool("sparse").unwrap_or(false)
            {
                continue;
            }
            let mut tree =
                Tree::secondary(&mut self.inner, self.table, entry.id, &entry.spec, true)?;
            if !tree.root()?.is_some_and(|root| root.ready) {
                continue;
            }
            let index = crate::secondary_scan::Index {
                wildcard: None,
                id: entry.id,
                spec: entry.spec,
                paths: tree.multikey_paths()?,
            };
            let Some(index) = query.expand_wildcard(index, &mut tree, false)? else {
                continue;
            };
            let bounded = query.secondary_index_bounds(&index, 0)?.bounds.is_some();
            // Sparse indexes enter planning through a compatible leading
            // predicate. They do not supply a whole-index sort fallback.
            if index.spec.get_bool("sparse").unwrap_or(false) && !bounded {
                continue;
            }
            let plan = crate::secondary_bounds::Plan::new(&index, query)?;
            let ordered = crate::secondary_scan::index_order(&index, sort, &plan)?.is_some()
                || crate::secondary_merge::Merge::plan(&index, &plan, sort).is_some();
            let fallback =
                bounded && crate::secondary_sort_trial::fallback(&index, query, sort)?.is_some();
            if bounded || ordered || fallback {
                candidates += 1;
                if candidates > 1 {
                    return Ok(None);
                }
            }
            if bounded || ordered || fallback {
                selected = Some(index);
            }
        }
        Ok(selected)
    }

    pub(crate) fn fetch_secondary_reference(
        &mut self,
        index: &crate::secondary_scan::Index,
        key: &[u8],
        record: &RecordRef,
    ) -> Result<Option<Document>> {
        // A buffered IXSCAN head is valid only while its original key remains
        // in the index. Unindexed updates are visible at FETCH; a moved key is
        // discarded even when the record's incarnation has not changed.
        if !Tree::secondary(
            &mut self.inner,
            self.table,
            index.id,
            index.catalog_spec(),
            true,
        )?
        .contains(key)?
        {
            return Ok(None);
        }
        self.fetch_reference(record)
    }

    pub(crate) fn first_secondary_entry(
        &mut self,
        index: &crate::secondary_scan::Index,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
    ) -> Result<Option<(Vec<u8>, RecordRef)>> {
        let candidate = Tree::secondary(
            &mut self.inner,
            self.table,
            index.id,
            index.catalog_spec(),
            true,
        )?
        .first_reference(bounds, after, reverse)?;
        candidate
            .map(|(key, record)| self.record_reference(record).map(|record| (key, record)))
            .transpose()
    }

    pub(crate) fn resolve_query_hint(
        &mut self,
        database: &str,
        collection: &str,
        value: &Bson,
        api_strict: bool,
        query: &crate::query::Query,
    ) -> Result<Option<crate::secondary_scan::Index>> {
        let Some(index) = self.resolve_secondary_hint(database, collection, value, api_strict)?
        else {
            return Ok(None);
        };
        if !crate::wildcard::is_wildcard(&index.spec) {
            return Ok(Some(index));
        }
        let mut tree = Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?;
        query.expand_wildcard(index, &mut tree, true)
    }

    pub(crate) fn resolve_secondary_hint(
        &mut self,
        database: &str,
        collection: &str,
        value: &Bson,
        api_strict: bool,
    ) -> Result<Option<crate::secondary_scan::Index>> {
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return Ok(None);
        };
        let mut matching = Vec::new();
        for index in metadata.indexes {
            if index.build.is_some()
                || index.spec.get_bool("hidden").unwrap_or(false)
                || api_strict && crate::index_spec::excluded_by_strict_api(&index.spec)
            {
                continue;
            }
            let matches = match value {
                Bson::String(name) => index.spec.get_str("name") == Ok(name.as_str()),
                Bson::Document(_) => {
                    crate::compare::compare(
                        index.spec.get("key").expect("normalized index"),
                        value,
                    )? == std::cmp::Ordering::Equal
                }
                _ => false,
            };
            if matches {
                matching.push(index);
            }
        }
        match matching.len() {
            0 => Err(
                Error::bad_value("hint provided does not correspond to an existing index")
                    .planning(),
            ),
            1 => {
                let index = matching.remove(0);
                let mut tree =
                    Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?;
                if !tree.root()?.is_some_and(|root| root.ready) {
                    return Err(Error::new(
                        1,
                        "InternalError",
                        "secondary index is not ready",
                    ));
                }
                let paths = tree.multikey_paths()?;
                Ok(Some(crate::secondary_scan::Index {
                    wildcard: None,
                    id: index.id,
                    spec: index.spec,
                    paths,
                }))
            }
            _ => {
                let mut reason =
                    b"Hint matched multiple indexes, must hint by index name. Matched: ".to_vec();
                for (position, index) in matching.iter().take(2).enumerate() {
                    if position != 0 {
                        reason.extend_from_slice(b" and ");
                    }
                    reason.extend_from_slice(b"kp: ");
                    crate::bson_diagnostic::document(
                        &mut reason,
                        index.spec.get_document("key").expect("normalized index"),
                    )?;
                    let paths =
                        Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?
                            .multikey_paths()?;
                    if paths.is_none_or(|paths| paths.iter().any(|path| !path.is_empty())) {
                        reason.extend_from_slice(b" multikey");
                    }
                    if index.spec.get_bool("sparse").unwrap_or(false) {
                        reason.extend_from_slice(b" sparse");
                    }
                    if index.spec.get_bool("unique").unwrap_or(false) {
                        reason.extend_from_slice(b" unique");
                    }
                    reason.extend_from_slice(b" name: '(");
                    reason.extend_from_slice(
                        index
                            .spec
                            .get_str("name")
                            .expect("normalized index")
                            .as_bytes(),
                    );
                    reason.extend_from_slice(b", )'");
                    if let Ok(filter) = index.spec.get_document("partialFilterExpression") {
                        reason.extend_from_slice(b" filterExpr: ");
                        crate::query::Query::parse_partial(filter)?
                            .describe_partial(&mut reason)?;
                    }
                    reason.extend_from_slice(b" io: ");
                    let mut info =
                        bson::doc! { "v": index.spec.get("v").expect("normalized index").clone() };
                    if let Some(unique) = index.spec.get("unique") {
                        info.insert("unique", unique.clone());
                    }
                    info.extend(
                        index
                            .spec
                            .iter()
                            .filter(|(field, _)| {
                                !matches!(field.as_str(), Some("v") | Some("unique"))
                            })
                            .map(|(field, value)| (field.clone(), value.clone())),
                    );
                    crate::bson_diagnostic::document(&mut reason, &info)?;
                }
                Err(Error::from_bytes(27, "IndexNotFound", reason).planning())
            }
        }
    }

    pub(crate) fn validate_secondary_cursor(
        &mut self,
        database: &str,
        collection: &str,
        id: &[u8; 12],
    ) -> Result<()> {
        let metadata = self
            .lookup_collection(database, collection)?
            .ok_or_else(killed)?;
        if !metadata
            .indexes
            .iter()
            .any(|index| index.id == *id && index.build.is_none())
        {
            return Err(killed());
        }
        Ok(())
    }
}

impl DocumentTransaction<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn count_index_bounds(
        &mut self,
        database: &str,
        collection: &str,
        index: Option<&crate::secondary_scan::Index>,
        bounds: &crate::index_bounds::Bounds,
        skip: u64,
        limit: Option<u64>,
    ) -> Result<u64> {
        let mut tree = match index {
            Some(index) => Tree::secondary(
                &mut self.inner,
                self.table,
                index.id,
                index.catalog_spec(),
                true,
            )?,
            None => {
                let Some(metadata) = self.metadata(database, collection, false)? else {
                    return Ok(0);
                };
                Tree::primary(&mut self.inner, self.table, &metadata, true)?
            }
        };
        let deduplicate = index.is_some_and(crate::secondary_scan::Index::dedup);
        tree.count_bounds(bounds, skip, limit, deduplicate)
    }
}
