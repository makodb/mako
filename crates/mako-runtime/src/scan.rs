//! Adapt the existing checked scan cursor/page implementation to native SRPC.
//! Page bounds, ordering, continuation and completion remain in full_scan_core.
use crate::{
    client::Target,
    storage::{engine, shard_error, Protection, Store},
    wire::*,
};
use mako_sharding::{
    full_scan_core::{self as core, BoundRequest, FullScan, Page, ScanIdentity},
    types::{Grant, TxnId, NO_SNAPSHOT},
};
use mako_storage_api as sto;
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::MakoTimestamp;

const _: () = assert!(core::PAGE_CAPACITY >= MAX_VALUE + MAX_KEY + 40);
const _: () = assert!(core::PAGE_CAPACITY + 256 < MAX_BYTES);

/// Normalize bounds only. Continuation cursors always retain the exact last
/// binary key and exclude it; appending a byte to a cursor would skip keys.
pub fn bounds(lower: Bound, upper: Bound) -> (Vec<u8>, Option<Vec<u8>>) {
    let lower = match lower {
        Bound::Unbounded => Vec::new(),
        Bound::Included(key) => key,
        Bound::Excluded(mut key) => {
            key.push(0);
            key
        }
    };
    let upper = match upper {
        Bound::Unbounded => None,
        Bound::Excluded(key) => Some(key),
        Bound::Included(mut key) => {
            key.push(0);
            Some(key)
        }
    };
    (lower, upper)
}
fn identity(target: &Target, identity: Identity) -> ScanIdentity {
    ScanIdentity {
        transaction: TxnId {
            client: identity.incarnation,
            sequence: identity.attempt,
        },
        grant: Grant {
            owner: target.owner,
            ownership_version: target
                .access
                .route
                .map_or(0, |route| route.ownership_version),
        },
        snapshot_version: target
            .access
            .route
            .map_or(NO_SNAPSHOT, |route| route.snapshot_version),
        table: target.access.table.table,
        fixed_coordinate: target.access.table.warehouse != 0,
        coordinate: if target.access.table.warehouse != 0 {
            target.access.table.warehouse.to_be_bytes().to_vec()
        } else {
            Vec::new()
        },
    }
}
pub struct Driver(FullScan);
impl Driver {
    pub fn new(
        target: &Target,
        transaction: Identity,
        lower: Vec<u8>,
        upper: Option<Vec<u8>>,
        reverse: bool,
    ) -> Result<Self> {
        let request = BoundRequest {
            identity: identity(target, transaction),
            bounds: core::Request {
                lo: lower,
                hi: upper,
                cursor: None,
                reverse,
            },
        };
        if !request.bounds.valid() {
            return Err(Error::new(ErrorCode::Invalid, "invalid scan range"));
        }
        Ok(Self(FullScan::new(request)))
    }
    pub fn request(&self) -> Result<Vec<u8>> {
        let request = &self.0.request;
        let length = 84usize
            .saturating_add(request.identity.coordinate.len())
            .saturating_add(request.bounds.lo.len())
            .saturating_add(request.bounds.hi.as_ref().map_or(0, Vec::len))
            .saturating_add(request.bounds.cursor.as_ref().map_or(0, Vec::len));
        if length > core::REQUEST_CAPACITY {
            return Err(Error::new(
                ErrorCode::Capacity,
                "scan bounds exceed request capacity",
            ));
        }
        let mut bytes = vec![0; length];
        let length = self.0.request.encode(&mut bytes).map_err(shard_error)?;
        bytes.truncate(length);
        Ok(bytes)
    }
    pub fn consume(&mut self, bytes: &[u8], output: &mut Vec<Row>, limit: usize) -> Result<bool> {
        let mut used = output
            .iter()
            .map(|row| row.key.len() + row.value.len())
            .sum::<usize>();
        let mut page = self.0.begin_page(bytes).map_err(shard_error)?;
        while let Some((key, value)) = page.next().map_err(shard_error)? {
            let timestamp: [u8; CommitTime::ENCODED_LEN] = value
                .get(..CommitTime::ENCODED_LEN)
                .ok_or_else(|| Error::new(ErrorCode::Transport, "scan row has no version"))?
                .try_into()
                .expect("fixed-width commit metadata");
            used = used
                .saturating_add(key.len())
                .saturating_add(value.len() - CommitTime::ENCODED_LEN);
            if used > sto_core::limits::MAX_TRANSACTION_BYTES {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "scan exceeds 32 MiB; use narrower bounds",
                ));
            }
            output.push(Row {
                key: key.to_vec(),
                value: value[CommitTime::ENCODED_LEN..].to_vec(),
                commit_time: CommitTime::from_be_bytes(timestamp)
                    .ok_or_else(|| Error::new(ErrorCode::Transport, "invalid scan HLC"))?,
            });
            if output.len() == limit {
                page.stop();
                break;
            }
        }
        self.0.finish_page(&page).map_err(shard_error)
    }
}

pub enum Source<'a, 'tx> {
    Current(&'a mut sto::Participant<'tx>),
    History(MakoTimestamp),
}

pub fn produce(
    store: &Store,
    protection: &Protection,
    mut source: Source<'_, '_>,
    transaction: Identity,
    access: &Access,
    bytes: &[u8],
) -> Result<Value> {
    let request = BoundRequest::decode(bytes).map_err(shard_error)?;
    let expected = identity(
        &Target {
            owner: store.owner,
            access: access.clone(),
            log_id: 0,
        },
        transaction,
    );
    if !request.identity.matches(
        expected.transaction,
        expected.grant,
        expected.snapshot_version,
        expected.table,
        expected.fixed_coordinate,
        &expected.coordinate,
    ) {
        return Err(Error::new(
            ErrorCode::Invalid,
            "scan page identity differs from participant request",
        ));
    }
    // Authorize the complete captured range on every page, not merely its
    // current cursor. A stale or cross-owner range cannot become a partial scan.
    let range_lower = Bound::Included(request.bounds.lo.clone());
    let range_upper = request
        .bounds
        .hi
        .clone()
        .map_or(Bound::Unbounded, Bound::Excluded);
    protection.range(access, &range_lower, &range_upper)?;
    if let Source::History(timestamp) = source {
        store.history.check_route(access, timestamp)?;
    }
    let mut lower = if !request.bounds.reverse {
        request
            .bounds
            .cursor
            .clone()
            .map_or(range_lower, Bound::Excluded)
    } else {
        range_lower
    };
    let mut upper = if request.bounds.reverse {
        request
            .bounds
            .cursor
            .clone()
            .map_or(range_upper, Bound::Excluded)
    } else {
        range_upper
    };
    let table = store.table(access.table)?;
    let reverse = request.bounds.reverse;
    let mut page = Page::new(request).map_err(shard_error)?;
    let mut dependency = MakoTimestamp::ZERO;
    // One lookahead row bounds memory even if every row is 16 MiB. Preserve
    // the same range dependencies and exclusive binary continuation keys.
    loop {
        let rows = match &mut source {
            Source::History(at) => sto::VersionedScan {
                rows: store
                    .log
                    .snapshot_scan(table.log_id, lower.clone(), upper.clone(), reverse, 1, *at)?
                    .into_iter()
                    .map(|row| sto::VersionedRow {
                        key: row.key,
                        value: row.value,
                        commit_time: row.commit_time,
                    })
                    .collect(),
                read_dependency: MakoTimestamp::ZERO,
            },
            Source::Current(participant) => participant
                .scan(&table.tree, lower.as_ref(), upper.as_ref(), reverse, 1)
                .map_err(engine)?,
        };
        dependency = dependency.max(rows.read_dependency);
        let Some(row) = rows.rows.into_iter().next() else {
            break;
        };
        let mut value = Vec::with_capacity(row.value.len() + CommitTime::ENCODED_LEN);
        value.extend_from_slice(&row.commit_time.to_be_bytes());
        value.extend_from_slice(&row.value);
        if !page.add(&row.key, &value).map_err(shard_error)? {
            break;
        }
        if reverse {
            upper = Bound::Excluded(row.key);
        } else {
            lower = Bound::Excluded(row.key);
        }
    }
    let mut bytes = vec![0; page.encoded_len()];
    let length = page.finish(&mut bytes).map_err(shard_error)?;
    bytes.truncate(length);
    if let Source::History(timestamp) = source {
        store.check_snapshot_time(timestamp)?;
    }
    Ok(Value::Page {
        bytes,
        read_dependency: dependency,
    })
}
