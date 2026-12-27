use crate::codec::{Input, Node, ROOT};
use crate::verified::{self, RootKey};
use crate::{atomic, Error, Id, Read, Result, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Table,
    Index,
}
/// SQL concurrency policy persisted with the database header. This is not a
/// physical journal format; the transactional KV provider owns durability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalPolicy {
    Wal,
    Rollback,
}
/// Reclamation policy for logical allocation units, independent of KV compaction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum AutoVacuum {
    #[default]
    None = 0,
    Full = 1,
    Incremental = 2,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportTree {
    pub id: i64,
    pub kind: Kind,
    pub records: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct ImportFormat {
    pub page_size: u32,
    pub auto_vacuum: AutoVacuum,
    /// Preserve this total allocation, including free units. None compacts it.
    pub allocated_pages: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Database {
    namespace: [u8; 16],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tree {
    pub(crate) database: Database,
    pub(crate) id: i64,
}
pub(crate) struct Root {
    pub format: u8,
    pub tree: Tree,
    pub kind: Kind,
    pub generation: Id,
    pub bytes: u64,
}

struct Header {
    policy: JournalPolicy,
    page_size: Option<u32>,
    auto_vacuum: AutoVacuum,
}

impl Database {
    pub fn new(namespace: [u8; 16]) -> Self {
        Self { namespace }
    }
    pub fn namespace(&self) -> [u8; 16] {
        self.namespace
    }
    pub fn tree(&self, id: i64) -> Tree {
        Tree {
            database: *self,
            id,
        }
    }
    pub fn catalog(&self) -> Tree {
        self.tree(1)
    }
    /// All catalog, table, index and garbage-collection keys for this database.
    pub fn scope_prefix(&self) -> Vec<u8> {
        let mut out = b"MKSQL\x01".to_vec();
        out.extend(self.namespace);
        out
    }
    pub(crate) fn prefix(&self, kind: u8) -> Vec<u8> {
        let mut out = self.scope_prefix();
        out.push(kind);
        out
    }
    fn control(&self, tag: u8) -> Vec<u8> {
        let mut key = self.prefix(0);
        key.push(tag);
        key
    }
    fn cookie(&self, id: u32) -> Vec<u8> {
        let mut key = self.control(2);
        key.extend(id.to_be_bytes());
        key
    }
    fn check<S: Read>(&self, s: &mut S) -> Result<(), S::Error> {
        self.journal_policy(s).map(|_| ())
    }
    /// Read the SQL concurrency policy from the current format header.
    pub fn journal_policy<S: Read>(&self, s: &mut S) -> Result<JournalPolicy, S::Error> {
        Ok(self.header(s)?.policy)
    }
    /// SQL page geometry also sets the logical allocation unit. Nodes keep
    /// their own layout and can span units. None means
    /// that SQL has not materialized its first database header yet. Keeping an
    /// explicit state distinguishes a new database from a dropped last table.
    pub fn page_size<S: Read>(&self, s: &mut S) -> Result<Option<u32>, S::Error> {
        Ok(self.header(s)?.page_size)
    }
    pub fn auto_vacuum<S: Read>(&self, s: &mut S) -> Result<AutoVacuum, S::Error> {
        Ok(self.header(s)?.auto_vacuum)
    }

    /// Replace every live tree, format field and SQL cookie in the caller's
    /// transaction. Preserve destination journal policy and all retired reader
    /// generations. Tree identities and record order come from the source;
    /// comparisons and SQL callbacks are not invoked. The source must remain
    /// stable for this entire call. No commit or source replay occurs here.
    pub fn replace_contents<S: Write>(
        &self,
        store: &mut S,
        trees: &[ImportTree],
        format: ImportFormat,
        cookies: &[(u32, i64)],
        mut source: impl FnMut(i64, &mut S) -> Result<Option<crate::Record>, S::Error>,
    ) -> Result<(), S::Error> {
        let mut writer = self.begin_replace_contents(store, trees, format, cookies)?;
        let result = (|| {
            for tree in trees {
                for _ in 0..tree.records {
                    let record = source(tree.id, store)?.ok_or(Error::Invalid(
                        "record source is shorter than its declared count",
                    ))?;
                    writer.push(store, tree.id, record)?;
                }
                if source(tree.id, store)?.is_some() {
                    return Err(Error::Invalid("record source exceeds its declared count"));
                }
                writer.finish_tree(store, tree.id)?;
            }
            writer.finish(store)
        })();
        result.map_err(|error| writer.fail(store, error))
    }

    pub(crate) fn prepare_replace_contents<S: Write>(
        &self,
        store: &mut S,
        trees: &[ImportTree],
        format: ImportFormat,
        cookies: &[(u32, i64)],
    ) -> Result<(), S::Error> {
        if !valid_page_size(format.page_size) {
            return Err(Error::Invalid("SQLite format page size"));
        }
        let mut ids = std::collections::BTreeSet::new();
        for tree in trees {
            if tree.id < 1 || tree.id == i64::MAX || !ids.insert(tree.id) {
                return Err(Error::Invalid("import tree identity"));
            }
            if tree.id == 1 && tree.kind != Kind::Table {
                return Err(Error::Invalid("import catalog kind"));
            }
        }
        if !ids.contains(&1) {
            return Err(Error::Invalid("import requires a catalog tree"));
        }
        atomic(store, |store| {
            let mut header = self.header(store)?;
            let next = verified::next_root(self.next_id(store)?, *ids.last().expect("catalog"))
                .ok_or(Error::Limit("tree identities exhausted"))?;
            let prefix = self.prefix(1);
            let mut after = None;
            loop {
                let rows = store
                    .scan_prefix_after(&prefix, after.as_deref(), 16)
                    .map_err(Error::Backend)?;
                if rows.len() > 16 {
                    return Err(Error::Corrupt("import metadata scan limit"));
                }
                for (key, _) in &rows {
                    if key.len() != prefix.len() + 8
                        || !key.starts_with(&prefix)
                        || after.as_ref().is_some_and(|old| key <= old)
                    {
                        return Err(Error::Corrupt("import metadata scan key"));
                    }
                    let tree = self.tree(integer(&key[prefix.len()..])?);
                    let old = tree.load(store)?;
                    tree.retire(store, &old)?;
                    store.delete(key).map_err(Error::Backend)?;
                    after = Some(key.clone());
                }
                if rows.len() < 16 {
                    break;
                }
            }
            // The old cookies belong to the replaced image, including cookies
            // omitted by the source. Old snapshots retain their own values.
            let prefix = self.control(2);
            loop {
                let rows = scan(store, &prefix, 16)?;
                for (key, _) in &rows {
                    if key.len() != prefix.len() + 4 {
                        return Err(Error::Corrupt("import cookie key"));
                    }
                    store.delete(key).map_err(Error::Backend)?;
                }
                if rows.len() < 16 {
                    break;
                }
            }
            header.page_size = Some(format.page_size);
            header.auto_vacuum = format.auto_vacuum;
            self.put_header(store, &header)?;
            self.store_allocation(store, crate::capacity::Allocation::default())?;
            store
                .put(&self.control(1), &next.to_be_bytes())
                .map_err(Error::Backend)?;
            for tree in trees {
                self.tree(tree.id).create(store, tree.kind)?;
            }
            for &(cookie, value) in cookies {
                self.write_cookie(store, cookie, value)?;
            }
            self.rebase_allocation(store, format.page_size, store.maximum_pages())
        })
    }

    /// Enumerate live roots in the caller's stable read view, without parsing
    /// SQL or comparing index keys. Counts include internal-node records.
    /// Retired generations are excluded. No storage effects are staged.
    pub fn export_trees<S: Read>(&self, store: &mut S) -> Result<Vec<ImportTree>, S::Error> {
        self.header(store)?;
        let next = self.next_id(store)?;
        let prefix = self.prefix(1);
        let mut after = None;
        let mut trees = Vec::new();
        loop {
            let rows = store
                .scan_prefix_after(&prefix, after.as_deref(), 16)
                .map_err(Error::Backend)?;
            if rows.len() > 16 {
                return Err(Error::Corrupt("export metadata scan limit"));
            }
            trees
                .try_reserve(rows.len())
                .map_err(|_| Error::OutOfMemory)?;
            for (key, _) in &rows {
                if key.len() != prefix.len() + 8
                    || !key.starts_with(&prefix)
                    || after.as_ref().is_some_and(|old| key <= old)
                {
                    return Err(Error::Corrupt("export metadata scan key"));
                }
                let id = integer(&key[prefix.len()..])?;
                if id < 1 || id >= next {
                    return Err(Error::Corrupt("export tree identity"));
                }
                let tree = self.tree(id);
                let kind = tree.kind(store)?;
                if id == 1 && kind != Kind::Table {
                    return Err(Error::Corrupt("export catalog kind"));
                }
                trees.push(ImportTree {
                    id,
                    kind,
                    records: tree.count(store)?,
                });
                after = Some(key.clone());
            }
            if rows.len() < 16 {
                break;
            }
        }
        if trees.first().is_none_or(|tree| tree.id != 1) {
            return Err(Error::Corrupt("export requires a catalog tree"));
        }
        Ok(trees)
    }

    /// Rebuild every live tree, apply format choices and discard free allocation
    /// units in one private undo mark. Preserve catalog entries, cookies and tree
    /// identities. The caller owns SQL admission, schema invalidation, permitted
    /// page-size transitions and completion of the enclosing KV transaction.
    ///
    /// `trees` must describe the complete live schema, including the catalog.
    /// The source integrity check rejects missing, extra or corrupt objects.
    /// Retained generations remain queued for transactional GC. Validation uses
    /// the integrity check's reference budget; KV write limits still apply.
    pub fn vacuum<S: Write>(
        &self,
        store: &mut S,
        trees: &[(i64, Kind)],
        page_size: u32,
        auto_vacuum: AutoVacuum,
        compare: impl FnMut(i64, &[u8], &[u8]) -> Result<std::cmp::Ordering, S::Error>,
    ) -> Result<crate::PageUsage, S::Error> {
        self.vacuum_with_validation(store, trees, page_size, auto_vacuum, compare, |_, _| Ok(()))
    }

    /// Rebuild as in [Self::vacuum], checking each source record against
    /// the frontend's schema during the complete database integrity pass.
    /// No generation is replaced until all checks have succeeded.
    pub fn vacuum_with_validation<S: Write>(
        &self,
        store: &mut S,
        trees: &[(i64, Kind)],
        page_size: u32,
        auto_vacuum: AutoVacuum,
        compare: impl FnMut(i64, &[u8], &[u8]) -> Result<std::cmp::Ordering, S::Error>,
        mut validate: impl FnMut(i64, &crate::Record) -> Result<(), S::Error>,
    ) -> Result<crate::PageUsage, S::Error> {
        if !valid_page_size(page_size) {
            return Err(Error::Invalid("SQLite format page size"));
        }
        atomic(store, |store| {
            let mut counts = std::collections::BTreeMap::<i64, u64>::new();
            self.integrity_check(store, trees, compare, |id, record| {
                validate(id, record)?;
                let count = counts.entry(id).or_default();
                *count = count.checked_add(1).ok_or(Error::Limit("row count"))?;
                Ok(())
            })?;
            // Integrity established disjoint generations and checked every
            // live object in this view. Earlier replacements only write new
            // generations and their own metadata, leaving later sources intact.
            for &(id, _) in trees {
                let tree = self.tree(id);
                let old = tree.load(store)?;
                tree.rebuild_validated(store, &old, counts.remove(&id).unwrap_or(0))?;
            }
            let mut header = self.header(store)?;
            header.page_size = Some(page_size);
            header.auto_vacuum = auto_vacuum;
            self.put_header(store, &header)?;
            // SQLite permits VACUUM to increase page count beyond the previous
            // connection ceiling when geometry changes. The frontend refreshes
            // that ceiling from the resulting image. KV staging limits remain.
            self.rebase_allocation(store, page_size, crate::MAX_PAGE_COUNT)?;
            self.page_usage(store)
        })
    }

    /// Update persistent policy inside the caller's admitted transaction.
    /// SQL owns capability transitions, deferred VACUUM choices and prepare-time
    /// caching. This operation does not reclaim pages or commit the transaction.
    pub fn set_auto_vacuum<S: Write>(&self, s: &mut S, mode: AutoVacuum) -> Result<(), S::Error> {
        atomic(s, |s| {
            let mut header = self.header(s)?;
            if header.auto_vacuum != mode {
                header.auto_vacuum = mode;
                self.put_header(s, &header)?;
            }
            Ok(())
        })
    }
    /// Choose the initial format in the caller's admitted SQL transaction.
    /// An existing choice wins. SQL owns the rule that first materialization
    /// survives rollback-to while a full rollback discards it.
    pub fn materialize_page_size<S: Write>(
        &self,
        s: &mut S,
        requested: u32,
    ) -> Result<u32, S::Error> {
        if !valid_page_size(requested) {
            return Err(Error::Invalid("SQLite format page size"));
        }
        atomic(s, |s| {
            let mut header = self.header(s)?;
            if let Some(size) = header.page_size {
                return Ok(size);
            }
            header.page_size = Some(requested);
            self.materialize_allocation(s, requested)?;
            self.put_header(s, &header)?;
            Ok(requested)
        })
    }
    /// Key of the format metadata needed before a connection admits SQL reads.
    pub fn header_key(&self) -> Vec<u8> {
        self.control(0)
    }
    /// Decode a separately certified opening metadata observation.
    pub fn page_size_from_header<E>(bytes: Option<&[u8]>) -> Result<Option<u32>, E> {
        Ok(Self::decode_header(bytes)?.page_size)
    }
    /// Decode policy from the same certified header observation as page size.
    pub fn auto_vacuum_from_header<E>(bytes: Option<&[u8]>) -> Result<AutoVacuum, E> {
        Ok(Self::decode_header(bytes)?.auto_vacuum)
    }
    fn header<S: Read>(&self, s: &mut S) -> Result<Header, S::Error> {
        let bytes = s.get(&self.header_key()).map_err(Error::Backend)?;
        Self::decode_header(bytes.as_deref())
    }
    fn decode_header<E>(bytes: Option<&[u8]>) -> Result<Header, E> {
        let bytes = bytes.ok_or(Error::Corrupt("uninitialized SQL database"))?;
        // Format 5 includes vacuum policy in the atomic format observation.
        // Reject older headers instead of inferring or upgrading their layout.
        let [5, policy @ (0 | 1), mode @ (0..=2), a, b, c, d] = bytes else {
            return Err(Error::Corrupt("database format"));
        };
        let size = u32::from_be_bytes([*a, *b, *c, *d]);
        if size != 0 && !valid_page_size(size) {
            return Err(Error::Corrupt("SQLite format page size"));
        }
        Ok(Header {
            policy: if *policy == 1 {
                JournalPolicy::Wal
            } else {
                JournalPolicy::Rollback
            },
            page_size: (size != 0).then_some(size),
            auto_vacuum: match mode {
                0 => AutoVacuum::None,
                1 => AutoVacuum::Full,
                2 => AutoVacuum::Incremental,
                _ => unreachable!("validated vacuum mode"),
            },
        })
    }
    fn put_header<S: Write>(&self, s: &mut S, header: &Header) -> Result<(), S::Error> {
        let mut bytes = [0; 7];
        bytes[0] = 5;
        bytes[1] = u8::from(header.policy == JournalPolicy::Wal);
        bytes[2] = header.auto_vacuum as u8;
        bytes[3..].copy_from_slice(&header.page_size.unwrap_or(0).to_be_bytes());
        s.put(&self.control(0), &bytes).map_err(Error::Backend)
    }
    /// Stage the header in the same transaction as catalog and row effects.
    /// The caller must own SQL writer and reader/connection exclusion before
    /// changing classes. This storage layer does not provide that admission.
    pub fn set_journal_policy<S: Write>(
        &self,
        s: &mut S,
        policy: JournalPolicy,
    ) -> Result<(), S::Error> {
        atomic(s, |s| {
            let mut header = self.header(s)?;
            if header.policy != policy {
                header.policy = policy;
                self.put_header(s, &header)?;
            }
            Ok(())
        })
    }
    /// Transactional and idempotent. Concurrent first creators are certified by
    /// the provider's absent-key/range dependencies at transaction completion.
    pub fn initialize<S: Write>(&self, s: &mut S) -> Result<(), S::Error> {
        self.initialize_policy(s, None)
    }
    /// Create with the requested policy or verify an existing database has it.
    /// This never changes the policy of an existing database. Default
    /// initialization preserves either existing policy and creates WAL if absent.
    pub fn initialize_with_policy<S: Write>(
        &self,
        s: &mut S,
        policy: JournalPolicy,
    ) -> Result<(), S::Error> {
        self.initialize_policy(s, Some(policy))
    }
    fn initialize_policy<S: Write>(
        &self,
        s: &mut S,
        policy: Option<JournalPolicy>,
    ) -> Result<(), S::Error> {
        atomic(s, |s| {
            if s.get(&self.control(0)).map_err(Error::Backend)?.is_some() {
                let actual = self.journal_policy(s)?;
                if policy.is_some_and(|requested| requested != actual) {
                    return Err(Error::Invalid("database journal policy differs"));
                }
                if self.catalog().load(s)?.kind != Kind::Table {
                    return Err(Error::Corrupt("catalog kind"));
                }
                self.next_id(s)?;
                self.allocation(s)?;
                return Ok(());
            }
            let mut prefix = self.prefix(0);
            prefix.pop();
            if !scan(s, &prefix, 1)?.is_empty() {
                return Err(Error::Corrupt("rows without database header"));
            }
            self.put_header(
                s,
                &Header {
                    policy: policy.unwrap_or(JournalPolicy::Wal),
                    page_size: None,
                    auto_vacuum: AutoVacuum::None,
                },
            )?;
            self.store_allocation(s, crate::capacity::Allocation::default())?;
            self.catalog().create(s, Kind::Table)?;
            s.put(&self.control(1), &2i64.to_be_bytes())
                .map_err(Error::Backend)
        })
    }
    pub(crate) fn next_id<S: Read>(&self, s: &mut S) -> Result<i64, S::Error> {
        let bytes = s
            .get(&self.control(1))
            .map_err(Error::Backend)?
            .ok_or(Error::Corrupt("missing tree allocator"))?;
        let next = integer(&bytes)?;
        if next < 2 {
            return Err(Error::Corrupt("tree allocator"));
        }
        Ok(next)
    }
    pub fn create_tree<S: Write>(&self, s: &mut S, kind: Kind) -> Result<Tree, S::Error> {
        atomic(s, |s| {
            self.check(s)?;
            let id = self.next_id(s)?;
            let next =
                verified::next_root(id, id).ok_or(Error::Limit("tree identities exhausted"))?;
            let tree = self.tree(id);
            tree.create(s, kind)?;
            s.put(&self.control(1), &next.to_be_bytes())
                .map_err(Error::Backend)?;
            Ok(tree)
        })
    }
    pub fn read_cookie<S: Read>(&self, s: &mut S, cookie: u32) -> Result<i64, S::Error> {
        self.check(s)?;
        s.get(&self.cookie(cookie))
            .map_err(Error::Backend)?
            .map_or(Ok(0), |v| integer(&v))
    }
    pub fn write_cookie<S: Write>(
        &self,
        s: &mut S,
        cookie: u32,
        value: i64,
    ) -> Result<(), S::Error> {
        atomic(s, |s| {
            self.check(s)?;
            s.put(&self.cookie(cookie), &value.to_be_bytes())
                .map_err(Error::Backend)
        })
    }
    /// Reclaim at most `limit` objects from one retired generation. The caller
    /// commits each batch as an ordinary transaction. Retained engine snapshots
    /// still own old values; this never edits the current generation's objects.
    /// Returns true when no queued generation remains in this transaction view.
    pub fn collect<S: Write>(&self, s: &mut S, limit: usize) -> Result<bool, S::Error> {
        if limit == 0 || limit > 4096 {
            return Err(Error::Invalid("GC batch size"));
        }
        atomic(s, |s| {
            self.check(s)?;
            let prefix = self.prefix(3);
            let jobs = scan(s, &prefix, 1)?;
            let Some((key, value)) = jobs.first() else {
                return Ok(true);
            };
            if !value.is_empty() || key.len() != prefix.len() + 40 {
                return Err(Error::Corrupt("GC job"));
            }
            let id = integer(&key[prefix.len()..prefix.len() + 8])?;
            if id < 1 {
                return Err(Error::Corrupt("GC tree identity"));
            }
            let generation: Id = key[prefix.len() + 8..].try_into().expect("checked length");
            if generation == ROOT {
                return Err(Error::Corrupt("GC generation"));
            }
            let tree = self.tree(id);
            match tree.load(s) {
                Ok(root) if root.generation == generation => {
                    return Err(Error::Corrupt("GC targets live generation"))
                }
                Ok(_) | Err(Error::MissingTree) => (),
                Err(e) => return Err(e),
            }
            let old = Root {
                format: 2, // Retired objects are reclaimed without decoding.
                tree,
                kind: Kind::Table,
                generation,
                bytes: 0, // Retired objects are outside the live allocation ledger.
            };
            let rows = scan(s, &old.prefix(), limit)?;
            for (key, _) in &rows {
                s.delete(key).map_err(Error::Backend)?;
            }
            if rows.len() < limit {
                s.delete(key).map_err(Error::Backend)?;
            }
            Ok(scan(s, &prefix, 1)?.is_empty())
        })
    }
}

fn valid_page_size(size: u32) -> bool {
    size.is_power_of_two() && (512..=65536).contains(&size)
}

impl Tree {
    pub fn id(&self) -> i64 {
        self.id
    }
    pub(crate) fn metadata(&self) -> Vec<u8> {
        verified::catalog_key(
            self.database.scope_prefix(),
            self.id.to_be_bytes(),
            RootKey::Metadata,
        )
    }
    pub fn kind<S: Read>(&self, s: &mut S) -> Result<Kind, S::Error> {
        Ok(self.load(s)?.kind)
    }
    pub(crate) fn load<S: Read>(&self, s: &mut S) -> Result<Root, S::Error> {
        if self.id < 1 {
            return Err(Error::Invalid("tree identity"));
        }
        let value = s
            .get(&self.metadata())
            .map_err(Error::Backend)?
            .ok_or(Error::MissingTree)?;
        let mut input = Input(&value);
        let format = input.byte()?;
        if !matches!(format, 2 | 3) {
            return Err(Error::Corrupt("tree format"));
        }
        let kind = match input.byte()? {
            0 => Kind::Table,
            1 => Kind::Index,
            _ => return Err(Error::Corrupt("tree kind")),
        };
        let generation = input.id()?;
        if generation == ROOT {
            return Err(Error::Corrupt("tree generation"));
        }
        let bytes = u64::from_be_bytes(input.take(8)?.try_into().expect("checked length"));
        input.end()?;
        Ok(Root {
            format,
            tree: *self,
            kind,
            generation,
            bytes,
        })
    }
    fn create<S: Write>(&self, s: &mut S, kind: Kind) -> Result<(), S::Error> {
        if s.get(&self.metadata()).map_err(Error::Backend)?.is_some() {
            return Err(Error::Corrupt("tree identity already allocated"));
        }
        self.replace(s, kind)
    }
    fn replace<S: Write>(&self, s: &mut S, kind: Kind) -> Result<(), S::Error> {
        let before = match self.load(s) {
            Ok(root) => {
                crate::capacity::pages(root.bytes, self.database.page_size(s)?.unwrap_or(4096))?
            }
            Err(Error::MissingTree) => 0,
            Err(error) => return Err(error),
        };
        let generation = fresh(s)?;
        let empty = Node::default().encode()?;
        let root = Root {
            format: 2,
            tree: *self,
            kind,
            generation,
            bytes: empty.len() as u64,
        };
        self.database.resize_allocation(s, before, 1)?;
        root.store_metadata(s)?;
        // The complete replacement is charged above, including its empty root.
        s.put(&root.object(0, ROOT), &empty).map_err(Error::Backend)
    }
    pub(crate) fn retire<S: Write>(&self, s: &mut S, root: &Root) -> Result<(), S::Error> {
        let key = verified::catalog_key(
            self.database.scope_prefix(),
            self.id.to_be_bytes(),
            RootKey::Retired(root.generation),
        );
        s.put(&key, &[]).map_err(Error::Backend)
    }
    pub fn clear<S: Write>(&self, s: &mut S) -> Result<u64, S::Error> {
        atomic(s, |s| {
            let root = self.load(s)?;
            let count = root.count(s)?;
            self.replace(s, root.kind)?;
            self.retire(s, &root)?;
            Ok(count)
        })
    }
    pub fn destroy<S: Write>(&self, s: &mut S) -> Result<(), S::Error> {
        if self.id == 1 {
            return Err(Error::Invalid("cannot destroy SQL catalog"));
        }
        atomic(s, |s| {
            let root = self.load(s)?;
            self.retire(s, &root)?;
            let size = self.database.page_size(s)?.unwrap_or(4096);
            self.database
                .resize_allocation(s, crate::capacity::pages(root.bytes, size)?, 0)?;
            s.delete(&self.metadata()).map_err(Error::Backend)
        })
    }
}

impl Root {
    pub fn prefix(&self) -> Vec<u8> {
        verified::catalog_key(
            self.tree.database.scope_prefix(),
            self.tree.id.to_be_bytes(),
            RootKey::Live(self.generation),
        )
    }
    pub fn object(&self, kind: u8, id: Id) -> Vec<u8> {
        let mut key = self.prefix();
        key.push(kind);
        key.extend(id);
        key
    }
    pub fn node<S: Read>(&self, s: &mut S, id: Id) -> Result<Node, S::Error> {
        let value = s
            .get(&self.object(0, id))
            .map_err(Error::Backend)?
            .ok_or(Error::Corrupt("missing node"))?;
        let node = Node::decode(&value)?;
        if id != ROOT && node.entries.len() < crate::codec::DEGREE - 1 {
            return Err(Error::Corrupt("underfull node"));
        }
        if id == ROOT && !node.leaf() && node.entries.is_empty() {
            return Err(Error::Corrupt("empty internal root"));
        }
        Ok(node)
    }
    pub fn put_node<S: Write>(&self, s: &mut S, id: Id, node: &Node) -> Result<(), S::Error> {
        self.put_object(s, 0, id, &node.encode()?)
    }
}

pub(crate) fn fresh<S: Write>(s: &mut S) -> Result<Id, S::Error> {
    let id = s.allocate_id().map_err(Error::Backend)?;
    if id == ROOT {
        return Err(Error::Corrupt("allocator returned reserved identity"));
    }
    Ok(id)
}
fn integer<E>(bytes: &[u8]) -> Result<i64, E> {
    Ok(i64::from_be_bytes(
        bytes
            .try_into()
            .map_err(|_| Error::Corrupt("integer length"))?,
    ))
}
fn scan<S: Read>(s: &mut S, prefix: &[u8], limit: usize) -> Result<crate::Rows, S::Error> {
    let rows = s.scan_prefix(prefix, limit).map_err(Error::Backend)?;
    if rows.len() > limit
        || rows.iter().any(|(k, _)| !k.starts_with(prefix))
        || rows.windows(2).any(|w| w[0].0 >= w[1].0)
    {
        return Err(Error::Corrupt("invalid prefix scan"));
    }
    Ok(rows)
}
