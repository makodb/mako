//! One owned maintenance worker for all exported readers of an embedded backend.
use super::*;
use mako_runtime::retained_client::RetainedReadView;
use mako_runtime::retained_connection::RetainedConnection;

pub(super) struct NativeConnection {
    pub inner: Arc<RetainedConnection>,
    pub shared: Arc<Shared>,
    pub access: TableScope,
    pub _maintenance: Arc<ReadMaintenance>,
    pub _cleanup: Arc<Cleanup>,
    pub id: TransactionId,
}
impl ConnectionLease for NativeConnection {
    fn begin_session(&self) -> Result<Box<dyn Session>> {
        self.check()?;
        let mut candidate = begin_access(
            &self.shared,
            &self._cleanup,
            &self._maintenance,
            self.access.clone(),
        )?;
        let id = candidate.id();
        let bound = candidate.capture_read_view().and_then(|()| {
            let Response::Unit =
                candidate.call(Command::BindConnectionSource(self.inner.clone()))?
            else {
                unreachable!("connection binding result")
            };
            Ok(())
        });
        match bound {
            Ok(()) => Ok(candidate),
            Err(operation) => match candidate.rollback() {
                Ok(()) => Err(operation),
                Err(cleanup) => Err(Error::new(
                    cleanup.kind(),
                    format!("connection candidate failed: {operation}; cleanup failed: {cleanup}"),
                )
                .with_transaction(id)),
            },
        }
    }
    fn check(&self) -> Result<()> {
        self.inner
            .check()
            .map_err(|e| convert(e).with_transaction(self.id))
    }
    fn outcome(&self) -> Result<Outcome> {
        self.inner
            .outcome()
            .map_err(|e| convert(e).with_transaction(self.id))
    }
}

enum Maintained {
    View(Arc<RetainedReadView>),
    Connection(Arc<RetainedConnection>),
}
impl Maintained {
    fn maintain(&self, deadline: Instant) -> w::Result<()> {
        match self {
            Self::View(view) => view.maintain(deadline),
            Self::Connection(connection) => connection.maintain(deadline),
        }
    }
}

#[derive(Clone)]
pub(super) struct NativeReadView {
    // Release the remote handles before dropping the last runtime owner.
    pub inner: Arc<RetainedReadView>,
    pub shared: Arc<Shared>,
    pub _maintenance: Arc<ReadMaintenance>,
    pub _cleanup: Arc<Cleanup>,
    pub id: TransactionId,
    pub access: TableScope,
    pub alias: bool,
    // Inherited data keeps its old physical reader. Only this exporting
    // attempt's acknowledged completion activates the new owned handle.
    pub completion: Option<Arc<super::alias_completion::AliasCompletion>>,
}
pub(super) struct Publication {
    pub base: crate::CatalogSnapshot,
    pub reader: Arc<NativeReadView>,
}
impl crate::CatalogPublication for Publication {
    fn base(&self) -> &crate::CatalogSnapshot { &self.base }
    fn committed(&self) -> Result<Option<crate::CatalogSnapshot>> {
        self.reader.check()?;
        self.reader.inner.catalog_publication()
            .map_err(|error| convert(error).with_transaction(self.reader.id))?
            .map(|facts| self.base.published(&facts))
            .transpose()
    }
}
impl ReadView for NativeReadView {
    fn begin_alias_session(&self) -> Result<Box<dyn Session>> {
        self.check()?;
        if !matches!(self.access, TableScope::Sql(_)) {
            return Err(Error::unsupported("joint aliases require SQL scopes").with_transaction(self.id));
        }
        begin_access(&self.shared, &self._cleanup, &self._maintenance, self.access.clone())
            .map(|session| session as Box<dyn Session>)
    }
    fn begin_successor(&self) -> Result<Box<dyn Session>> {
        self.begin_successor_mode(WriteMode::Shared)
    }
    fn begin_successor_mode(&self, mode: WriteMode) -> Result<Box<dyn Session>> {
        if self.alias {
            return Err(Error::unsupported("alias successors require joint catalog admission")
                .with_transaction(self.id));
        }
        self.successor(|candidate| candidate.admit_write_mode(mode))
    }
    fn begin_successor_catalogs(&self, modes: SqlWriteModes) -> Result<Box<dyn Session>> {
        if self.alias {
            return Err(Error::unsupported("alias successors require joint catalog admission")
                .with_transaction(self.id));
        }
        let TableScope::Sql(scopes) = &self.access else {
            return Err(Error::unsupported("catalog successors require SQL scopes")
                .with_transaction(self.id));
        };
        modes.check_scopes(scopes).map_err(|e| e.with_transaction(self.id))?;
        self.successor(|candidate| candidate.admit_catalog_writes(modes))
    }
    fn outcome(&self) -> Result<Outcome> {
        self.check()?;
        if let Some(completion) = &self.completion { return completion.outcome(); }
        self.inner
            .outcome()
            .map_err(|e| convert(e).with_transaction(self.id))
    }
    fn check(&self) -> Result<()> {
        if let Some(completion) = &self.completion { completion.outcome()?; }
        self.inner
            .check()
            .map_err(|e| convert(e).with_transaction(self.id))
    }
    fn get(&self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.access.point(&self.shared, table, key, self.id)?;
        self.check()?;
        self.inner
            .get_routed(
                &self.shared.node.schema,
                w::TableKey {
                    table,
                    warehouse: 0,
                },
                key,
            )
            .map_err(|e| convert(e).with_transaction(self.id))
    }
    fn scan(
        &self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.access
            .range(&self.shared, table, &lower, &upper, self.id)?;
        self.check()?;
        self.inner
            .scan_routed(
                &self.shared.node.schema,
                w::TableKey {
                    table,
                    warehouse: 0,
                },
                lower,
                upper,
                reverse,
                limit,
            )
            .map_err(|e| {
                let error = if e.code == w::ErrorCode::Capacity {
                    Error::new(ErrorKind::Incomplete, e.to_string())
                } else {
                    convert(e)
                };
                error.with_transaction(self.id)
            })
    }
}

impl NativeReadView {
    pub(super) fn invalidate(&self, error: w::Error) {
        if let Some(completion) = &self.completion { completion.invalidate(convert(error).with_transaction(self.id)); }
        else { self.inner.invalidate(error); }
    }
    pub(super) fn confirm_inherited(&self, outcome: Outcome) {
        if let Some(completion) = &self.completion { completion.confirm(outcome); }
    }
    fn successor(&self, admit: impl FnOnce(&mut NativeSession) -> Result<WriteAdmission>)
        -> Result<Box<dyn Session>>
    {
        self.require_successor()?;
        // The source is confirmed complete before this capture. Checking its
        // exact publication count again after candidate admission establishes
        // that the new base includes only that source's committed effects.
        // Later foreign writes still face the candidate's ordinary OCC checks.
        let mut candidate = begin_access(
            &self.shared,
            &self._cleanup,
            &self._maintenance,
            self.access.clone(),
        )
        .map_err(|error| transient_admission(error, self.id))?;
        let id = candidate.id();
        #[cfg(feature = "test-hooks")]
        successor_pause::at(self.id, id, successor_pause::Point::BeforeCapture);
        let admitted = candidate
            .capture_read_view()
            .and_then(|()| admit(&mut candidate));
        #[cfg(feature = "test-hooks")]
        if matches!(admitted, Ok(WriteAdmission::Admitted)) {
            successor_pause::at(self.id, id, successor_pause::Point::AfterAdmission);
        }
        let checked = match admitted {
            Ok(admitted) => self.require_successor().and_then(|()| {
                // The original raw bool API conflates a pending physical writer
                // with a changed generation. A current old source keeps that
                // candidate refusal transient, as before scoped admission.
                if matches!(self.access, TableScope::Raw)
                    && admitted == WriteAdmission::SnapshotChanged
                {
                    Err(Error::new(
                        ErrorKind::TryAgain,
                        "candidate view could not admit a writer",
                    )
                    .with_transaction(id))
                } else {
                    crate::scope::admission_result(admitted).map_err(|e| e.with_transaction(id))
                }
            }),
            // A writer may start between the first old-view check and capture.
            // Recheck the original facts to distinguish staleness from contention.
            Err(error) if error.kind() == ErrorKind::Busy => self
                .require_successor()
                .and(Err(transient_admission(error, id))),
            Err(error) => Err(error),
        };
        let checked = checked.and_then(|()| {
            if matches!(self.access, TableScope::Sql(_)) {
                let Response::Unit =
                    candidate.call(Command::BindExclusionSource(self.inner.clone()))?
                else {
                    unreachable!("source binding result")
                };
            }
            Ok(())
        });
        match checked {
            Ok(()) => Ok(candidate),
            Err(operation) => match candidate.rollback() {
                Ok(()) => Err(operation),
                Err(cleanup) => Err(Error::new(
                    cleanup.kind(),
                    format!("successor admission failed: {operation}; cleanup failed: {cleanup}"),
                )
                .with_transaction(id)),
            },
        }
    }
    fn require_successor(&self) -> Result<()> {
        use sto_core::protocol::remote::SuccessorState;
        match self
            .inner
            .successor_state()
            .map_err(|e| convert(e).with_transaction(self.id))?
        {
            SuccessorState::Current => Ok(()),
            SuccessorState::WriterPending => Err(Error::new(
                ErrorKind::TryAgain,
                "a writer is pending on the retained view",
            )
            .with_transaction(self.id)),
            SuccessorState::Changed => Err(Error::new(
                ErrorKind::Busy,
                "foreign publications changed the retained view",
            )
            .with_transaction(self.id)),
        }
    }
}

fn transient_admission(error: Error, id: TransactionId) -> Error {
    if error.kind() == ErrorKind::Busy {
        Error::new(ErrorKind::TryAgain, error.to_string()).with_transaction(id)
    } else {
        error
    }
}

pub(super) struct ReadMaintenance {
    views: Arc<Mutex<Vec<Weak<RetainedReadView>>>>,
    connections: Arc<Mutex<Vec<Weak<RetainedConnection>>>>,
    stop: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}
impl ReadMaintenance {
    #[cfg(feature = "test-hooks")]
    pub fn test_maintain(&self, deadline: Instant) -> Vec<Result<()>> {
        let mut handles: Vec<_> = self.views.lock().expect("retained readers")
            .iter().filter_map(Weak::upgrade).map(Maintained::View).collect();
        handles.extend(self.connections.lock().expect("retained connections")
            .iter().filter_map(Weak::upgrade).map(Maintained::Connection));
        handles.iter().map(|handle| handle.maintain(deadline).map_err(convert)).collect()
    }

    pub fn start() -> Result<Arc<Self>> {
        let views: Arc<Mutex<Vec<Weak<RetainedReadView>>>> = Arc::new(Mutex::new(Vec::new()));
        let retained = views.clone();
        let connections: Arc<Mutex<Vec<Weak<RetainedConnection>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let retained_connections = connections.clone();
        let (stop, stopped) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("mako-kv-readers".into())
            .spawn(move || {
                let mut cursor = 0usize;
                while matches!(
                    stopped.recv_timeout(Duration::from_secs(5)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    let mut views = {
                        let mut registered = retained.lock().expect("retained readers");
                        registered.retain(|view| view.strong_count() != 0);
                        registered
                            .iter()
                            .filter_map(Weak::upgrade)
                            .map(Maintained::View)
                            .collect::<Vec<_>>()
                    };
                    {
                        let mut registered =
                            retained_connections.lock().expect("retained connections");
                        registered.retain(|connection| connection.strong_count() != 0);
                        views.extend(
                            registered
                                .iter()
                                .filter_map(Weak::upgrade)
                                .map(Maintained::Connection),
                        );
                    }
                    let deadline = Instant::now() + Duration::from_secs(5);
                    let count = views.len();
                    let start = cursor;
                    for offset in 0..count {
                        if Instant::now() >= deadline {
                            break;
                        }
                        let index = (start + offset) % count;
                        let _ = views[index].maintain(deadline);
                        cursor = (index + 1) % count;
                    }
                }
            })
            .map_err(io_error)?;
        Ok(Arc::new(Self {
            views,
            connections,
            stop,
            thread: Some(thread),
        }))
    }
    pub fn register(&self, view: &Arc<RetainedReadView>) -> Result<()> {
        let mut views = self.views.lock().expect("retained readers");
        views.retain(|view| view.strong_count() != 0);
        if views.len() >= sto_core::protocol::read_lease::MAX_READ_LEASES {
            return Err(Error::new(
                ErrorKind::Busy,
                "retained reader maintenance capacity reached",
            ));
        }
        views.push(Arc::downgrade(view));
        Ok(())
    }
    pub fn register_connection(&self, connection: &Arc<RetainedConnection>) -> Result<()> {
        let mut connections = self.connections.lock().expect("retained connections");
        connections.retain(|connection| connection.strong_count() != 0);
        if connections.len() >= sto_core::protocol::read_lease::MAX_READ_LEASES {
            return Err(Error::new(
                ErrorKind::Busy,
                "connection maintenance capacity reached",
            ));
        }
        connections.push(Arc::downgrade(connection));
        Ok(())
    }
}
impl Drop for ReadMaintenance {
    fn drop(&mut self) {
        let _ = self.stop.try_send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
