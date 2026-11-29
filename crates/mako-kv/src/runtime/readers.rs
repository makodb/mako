//! One owned maintenance worker for all exported readers of an embedded backend.
use super::*;
use mako_runtime::retained_client::RetainedReadView;

pub(super) struct NativeReadView {
    // Release the remote handles before dropping the last runtime owner.
    pub inner: Arc<RetainedReadView>,
    pub shared: Arc<Shared>,
    pub _maintenance: Arc<ReadMaintenance>,
    pub id: TransactionId,
    pub access: TableScope,
}
impl ReadView for NativeReadView {
    fn outcome(&self) -> Result<Outcome> {
        self.inner
            .outcome()
            .map_err(|e| convert(e).with_transaction(self.id))
    }
    fn check(&self) -> Result<()> {
        self.inner
            .check()
            .map_err(|e| convert(e).with_transaction(self.id))
    }
    fn get(&self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.access.check(&self.shared, table, self.id)?;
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
        self.access.check(&self.shared, table, self.id)?;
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

pub(super) struct ReadMaintenance {
    views: Arc<Mutex<Vec<Weak<RetainedReadView>>>>,
    stop: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}
impl ReadMaintenance {
    pub fn start() -> Result<Arc<Self>> {
        let views: Arc<Mutex<Vec<Weak<RetainedReadView>>>> = Arc::new(Mutex::new(Vec::new()));
        let retained = views.clone();
        let (stop, stopped) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("mako-kv-readers".into())
            .spawn(move || {
                let mut cursor = 0usize;
                while matches!(
                    stopped.recv_timeout(Duration::from_secs(5)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    let views = {
                        let mut registered = retained.lock().expect("retained readers");
                        registered.retain(|view| view.strong_count() != 0);
                        registered
                            .iter()
                            .filter_map(Weak::upgrade)
                            .collect::<Vec<_>>()
                    };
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
}
impl Drop for ReadMaintenance {
    fn drop(&mut self) {
        let _ = self.stop.try_send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
