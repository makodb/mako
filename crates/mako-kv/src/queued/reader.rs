//! Resumable reads after the writer's owned command lane has completed.
use super::*;
use crate::staged::RetainedSession;

type Read = Box<dyn FnOnce(&mut RetainedSession) + Send>;

pub struct QueuedReader {
    identity: Identity,
    sequence: u64,
    send: Option<mpsc::SyncSender<Read>>,
    thread: Option<JoinHandle<()>>,
}
impl QueuedReader {
    /// Move the already completed reader into one owned command worker. This
    /// does not begin a transaction, capture a snapshot, or reopen the runtime.
    pub fn new(mut reader: RetainedSession) -> Result<Self> {
        let identity = Arc::new(Mutex::new(Some(reader.id())));
        let (send, receive) = mpsc::sync_channel::<Read>(1);
        let thread = thread::Builder::new()
            .name("mako-kv-reader-commands".into())
            .spawn(move || {
                while let Ok(operation) = receive.recv() {
                    operation(&mut reader);
                }
            })
            .map_err(|e| Error::new(ErrorKind::IOError, e.to_string()))?;
        Ok(Self {
            identity,
            sequence: 0,
            send: Some(send),
            thread: Some(thread),
        })
    }
    pub fn transaction_id(&self) -> TransactionId {
        self.identity
            .lock()
            .expect("retained identity")
            .expect("known completed transaction")
    }
    fn operation<T: Send + 'static>(
        &mut self,
        operation: impl FnOnce(&mut RetainedSession) -> Result<T> + Send + 'static,
    ) -> Result<Ticket<T>> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| Error::invalid("reader operation identities exhausted"))?;
        let (reply, mut ticket) = ticket(self.sequence, &self.identity);
        ticket.disconnect_kind = ErrorKind::IOError;
        let work: Read = Box::new(move |reader| reply.complete(operation(reader)));
        match self
            .send
            .as_ref()
            .expect("live reader owner")
            .try_send(work)
        {
            Ok(()) => Ok(ticket),
            Err(mpsc::TrySendError::Full(_)) => Err(Error::new(
                ErrorKind::Busy,
                "reader queue is full; nothing submitted",
            )),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(ticket.disconnected()),
        }
    }
    pub fn check(&mut self) -> Result<Ticket<()>> {
        self.operation(RetainedSession::check)
    }
    pub fn get(&mut self, table: u64, key: Vec<u8>) -> Result<Ticket<Option<Vec<u8>>>> {
        valid_key(&key)?;
        self.operation(move |reader| reader.get(table, &key))
    }
    pub fn cursor(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Ticket<Cursor>> {
        for bound in [&lower, &upper] {
            if let Bound::Included(key) | Bound::Excluded(key) = bound {
                valid_key(key)?;
            }
        }
        self.operation(move |reader| reader.cursor(table, lower, upper, reverse))
    }
    pub fn page(
        &mut self,
        cursor: &mut Option<Cursor>,
        limits: PageLimits,
    ) -> Result<Ticket<(Cursor, Result<Page>)>> {
        let held =
            Arc::new(Mutex::new(Some(cursor.take().ok_or_else(|| {
                Error::invalid("cursor already has a pending page")
            })?)));
        let owned = held.clone();
        let result = self.operation(move |reader| {
            let mut cursor = owned
                .lock()
                .expect("retained cursor")
                .take()
                .expect("owned cursor");
            let result = reader.page(&mut cursor, limits);
            Ok((cursor, result))
        });
        if result.is_err() {
            *cursor = held.lock().expect("retained cursor").take();
        }
        result
    }
}
impl Drop for QueuedReader {
    fn drop(&mut self) {
        self.send.take();
        if let Some(thread) = self.thread.take() {
            if thread.thread().id() != thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}
