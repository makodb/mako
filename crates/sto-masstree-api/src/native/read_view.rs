use super::*;
use std::sync::mpsc;
use std::thread;
use sto_masstree::rows::ReadCut;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadViewFacts {
    pub captured_generation: u64,
    pub current_generation: u64,
    pub captured_epoch: u64,
    pub current_epoch: u64,
    pub writers: u64,
}

pub(super) fn row_error(e: masstree::Error) -> Error {
    error(
        match e {
            masstree::Error::Native(masstree::NativeStatus::Busy) => ErrorKind::Conflict,
            masstree::Error::Native(
                masstree::NativeStatus::OutOfMemory | masstree::NativeStatus::ThreadLimit,
            ) => ErrorKind::Capacity,
            masstree::Error::Native(masstree::NativeStatus::Poisoned) => ErrorKind::Fatal,
            _ => ErrorKind::InvalidUse,
        },
        e,
    )
}
impl Database {
    /// Capture another immutable physical base without attaching a worker on
    /// the caller's thread or changing an active participant. Distributed
    /// certification and routing authority remain the caller's responsibility.
    pub fn capture_read_view(&self) -> Result<Arc<OwnedReadView>> {
        self.check_view_lifetime()?;
        let cut = self.inner.budget.capture().map_err(row_error)?;
        let view = OwnedReadView::new(self.clone(), cut)?;
        view.check_lifetime()?;
        Ok(view)
    }

    pub(super) fn check_view_lifetime(&self) -> Result<()> {
        if self.inner.core.health() != sto_core::RuntimeHealth::Healthy
            || self.inner.native.health().map_err(row_error)? != masstree::RuntimeHealth::Healthy
        {
            return Err(error(
                ErrorKind::Fatal,
                "Masstree read-view owner is fenced",
            ));
        }
        Ok(())
    }
    pub fn fence(&self) {
        self.inner.budget.fence();
    }
    fn read_lane(&self) -> Result<Arc<ReadLane>> {
        let mut lane = self
            .inner
            .read_lane
            .lock()
            .map_err(|_| error(ErrorKind::Fatal, "read lane poisoned"))?;
        if let Some(lane) = &*lane {
            return Ok(Arc::clone(lane));
        }
        let created = Arc::new(ReadLane::new(self.inner.native.clone())?);
        *lane = Some(Arc::clone(&created));
        Ok(created)
    }
    pub(super) fn view_facts(&self, cut: &ReadCut) -> Result<ReadViewFacts> {
        self.check_view_lifetime()?;
        let (captured_generation, current_generation, writers) = cut.facts().map_err(row_error)?;
        self.check_view_lifetime()?;
        // A native Database owns one immutable physical root. Replacement uses
        // a new Database identity; routing authority remains the caller's job.
        Ok(ReadViewFacts {
            captured_generation,
            current_generation,
            captured_epoch: 1,
            current_epoch: 1,
            writers,
        })
    }
}

type Work = Box<dyn FnOnce(&masstree::Worker) + Send>;
pub(super) struct ReadLane {
    sender: Option<mpsc::SyncSender<Work>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl ReadLane {
    fn new(runtime: masstree::Runtime) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Work>(128);
        let (started, ready) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("mako-mtree-views".into())
            .spawn(move || {
                let worker = match runtime.attach() {
                    Ok(worker) => worker,
                    Err(e) => {
                        let _ = started.send(Err(row_error(e)));
                        return;
                    }
                };
                if started.send(Ok(())).is_err() {
                    return;
                }
                while let Ok(work) = receiver.recv() {
                    work(&worker);
                }
            })
            .map_err(|e| error(ErrorKind::Fatal, e))?;
        let started = ready
            .recv()
            .unwrap_or_else(|_| Err(error(ErrorKind::Fatal, "read lane failed to start")));
        if let Err(error) = started {
            drop(sender);
            let _ = thread.join();
            return Err(error);
        }
        Ok(Self {
            sender: Some(sender),
            thread: Some(thread),
        })
    }
    fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&masstree::Worker) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = mpsc::sync_channel(1);
        self.sender
            .as_ref()
            .expect("live lane")
            .send(Box::new(move |worker| {
                let _ = reply.send(work(worker));
            }))
            .map_err(|_| error(ErrorKind::Fatal, "read lane stopped"))?;
        result
            .recv()
            .map_err(|_| error(ErrorKind::Fatal, "read lane lost result"))?
    }
}
impl Drop for ReadLane {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// An immutable exported base. The shared lane keeps native workers affine.
pub struct OwnedReadView {
    database: Database,
    cut: ReadCut,
    lane: Arc<ReadLane>,
}
impl OwnedReadView {
    pub(super) fn cut(&self) -> &ReadCut {
        &self.cut
    }
    pub(super) fn new(database: Database, cut: ReadCut) -> Result<Arc<Self>> {
        let lane = database.read_lane()?;
        Ok(Arc::new(Self {
            database,
            cut,
            lane,
        }))
    }
    pub fn check_lifetime(&self) -> Result<()> {
        self.database.view_facts(&self.cut).map(|_| ())
    }
    pub fn read_view_facts(&self) -> Result<ReadViewFacts> {
        self.database.view_facts(&self.cut)
    }
    fn table(&self, table: &Table) -> Result<sto_masstree::Table> {
        self.check_lifetime()?;
        if !table.belongs_to(&self.database) {
            return Err(invalid("foreign database table"));
        }
        Ok(table.inner.clone())
    }
    pub fn get(&self, table: &Table, key: &[u8]) -> Result<VersionedValue> {
        if key.len() > sto_core::limits::MAX_KEY {
            return Err(error(ErrorKind::Capacity, "read-view key limit"));
        }
        let table = self.table(table)?;
        let key = key.to_vec();
        let cut = self.cut.clone();
        let result = self.lane.call(move |worker| {
            let row = table.snapshot_get(worker, &key, &cut).map_err(access)?;
            Ok(VersionedValue {
                value: row.value.map(|v| v.as_ref().to_vec()),
                commit_time: row.metadata.unwrap_or_default(),
            })
        })?;
        self.check_lifetime()?;
        Ok(result)
    }
    pub fn scan(
        &self,
        table: &Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<VersionedRow>> {
        let own = |bound: Bound<&[u8]>| -> Result<Bound<Vec<u8>>> {
            Ok(match bound {
                Bound::Unbounded => Bound::Unbounded,
                Bound::Included(key) | Bound::Excluded(key)
                    if key.len() > sto_core::limits::MAX_KEY =>
                {
                    return Err(error(ErrorKind::Capacity, "read-view bound limit"))
                }
                Bound::Included(key) => Bound::Included(key.to_vec()),
                Bound::Excluded(key) => Bound::Excluded(key.to_vec()),
            })
        };
        if limit > 4096 {
            return Err(error(ErrorKind::Capacity, "read-view row limit"));
        }
        let table = self.table(table)?;
        let (lower, upper) = (own(lower)?, own(upper)?);
        let cut = self.cut.clone();
        let result = self.lane.call(move |worker| {
            fn borrow(bound: &Bound<Vec<u8>>) -> Bound<&[u8]> {
                match bound {
                    Bound::Unbounded => Bound::Unbounded,
                    Bound::Included(key) => Bound::Included(key.as_slice()),
                    Bound::Excluded(key) => Bound::Excluded(key.as_slice()),
                }
            }
            table
                .snapshot_scan(
                    worker,
                    request(borrow(&lower), borrow(&upper), reverse, limit),
                    &cut,
                )
                .map_err(access)
                .map(|rows| {
                    rows.into_iter()
                        .map(|row| VersionedRow {
                            key: row.key,
                            value: row.value.as_ref().to_vec(),
                            commit_time: row.metadata.unwrap_or_default(),
                        })
                        .collect()
                })
        })?;
        self.check_lifetime()?;
        Ok(result)
    }
}
