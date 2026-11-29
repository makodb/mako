//! Owned commands and resumable results for a single staged transaction.
//!
//! Construct at first storage access. Retain each ticket across an I/O yield;
//! polling never resubmits its command. Connecting a SQL client or executing
//! BEGIN DEFERRED must not by itself construct this transaction.
use crate::{
    staged::{Cursor, Limits, Page, PageLimits, RetainedCompletion, Savepoint, StagedSession},
    Backend, Bound, Error, ErrorKind, Outcome, Result, TransactionId,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{mpsc, Arc, Mutex},
    task::{Context, Poll, Waker},
    thread::{self, JoinHandle},
};
mod reader;
pub use reader::QueuedReader;

type Identity = Arc<Mutex<Option<TransactionId>>>;
type State = Result<StagedSession>;
type Operation = Box<dyn FnOnce(&mut State) + Send>;
type Terminal = Box<dyn FnOnce(State) + Send>;
enum Work {
    Operation(Operation),
    Terminal(Terminal),
}

/// Exactly one submitted operation. A completed ticket cannot be polled again
/// to replay its effects. Dropping a ticket discards its result, not its command.
/// Cancel the enclosing transaction with rollback if its effects are unwanted.
pub struct Ticket<T> {
    sequence: u64,
    identity: Identity,
    receive: mpsc::Receiver<Result<T>>,
    wake: Arc<Mutex<Option<Waker>>>,
    finished: bool,
    disconnect_kind: ErrorKind,
}
// Values remain in the channel until returned; Ticket never pins a T in place.
impl<T> Unpin for Ticket<T> {}
impl<T> Ticket<T> {
    fn disconnected(&self) -> Error {
        let error = disconnected(&self.identity);
        if self.disconnect_kind == ErrorKind::UnknownCommit {
            return error;
        }
        let mut failure = Error::new(
            self.disconnect_kind,
            "completed reader command owner stopped",
        );
        if let Some(id) = error.transaction_id() {
            failure = failure.with_transaction(id);
        }
        failure
    }
    pub fn operation_id(&self) -> u64 {
        self.sequence
    }
    /// Published before capture, so even an uncertain startup has an identity.
    pub fn transaction_id(&self) -> Option<TransactionId> {
        *self.identity.lock().expect("queued transaction identity")
    }
    pub fn try_poll(&mut self) -> Poll<Result<T>> {
        if self.finished {
            self.wake.lock().expect("queued completion waker").take();
            return Poll::Ready(Err(Error::invalid("operation ticket already consumed")));
        }
        let result = match self.receive.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Poll::Pending,
            Err(mpsc::TryRecvError::Disconnected) => Err(self.disconnected()),
        };
        self.finished = true;
        self.wake.lock().expect("queued completion waker").take();
        Poll::Ready(result)
    }
    /// For synchronous lifecycle callbacks. This waits for the same command;
    /// it does not submit another operation or retry a transaction body.
    pub fn wait(mut self) -> Result<T> {
        if self.finished {
            return Err(Error::invalid("operation ticket already consumed"));
        }
        self.finished = true;
        self.receive
            .recv()
            .unwrap_or_else(|_| Err(self.disconnected()))
    }
}
impl<T> Future for Ticket<T> {
    type Output = Result<T>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        // Register first: a reply racing this poll must either be observed by
        // try_recv or wake the registered task. Wake always runs outside locks.
        *this.wake.lock().expect("queued completion waker") = Some(cx.waker().clone());
        this.try_poll()
    }
}
struct Reply<T> {
    send: Option<mpsc::SyncSender<Result<T>>>,
    wake: Arc<Mutex<Option<Waker>>>,
}
impl<T> Reply<T> {
    fn complete(mut self, result: Result<T>) {
        let _ = self.send.take().expect("one queued reply").send(result);
    }
}
impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        // Disconnect before waking, including on worker unwind. Otherwise a
        // poll from wake could see Empty with no later notification.
        self.send.take();
        let wake = self.wake.lock().expect("queued completion waker").take();
        if let Some(wake) = wake {
            wake.wake();
        }
    }
}
fn ticket<T>(sequence: u64, identity: &Identity) -> (Reply<T>, Ticket<T>) {
    let (send, receive) = mpsc::sync_channel(1);
    let wake = Arc::new(Mutex::new(None));
    (
        Reply {
            send: Some(send),
            wake: wake.clone(),
        },
        Ticket {
            sequence,
            identity: identity.clone(),
            receive,
            wake,
            finished: false,
            disconnect_kind: ErrorKind::UnknownCommit,
        },
    )
}
fn disconnected(identity: &Identity) -> Error {
    match *identity.lock().expect("queued transaction identity") {
        Some(id) => Error::new(
            ErrorKind::UnknownCommit,
            "transaction owner stopped; resolve its identity",
        )
        .with_transaction(id),
        None => Error::new(
            ErrorKind::IOError,
            "transaction owner stopped before publishing an identity",
        ),
    }
}

pub struct QueuedSession {
    backend: Arc<dyn Backend>,
    send: Option<mpsc::SyncSender<Work>>,
    thread: Option<JoinHandle<()>>,
    identity: Identity,
    sequence: u64,
    generation: u64,
    terminal: bool,
}
impl QueuedSession {
    /// Start one owner thread and return its capture ticket. At most one command
    /// may wait behind the executing command. Full means no command was queued.
    pub fn begin(
        backend: Arc<dyn Backend>,
        limits: Limits,
    ) -> Result<(Self, Ticket<TransactionId>)> {
        let identity = Arc::new(Mutex::new(None));
        let (ready, started) = ticket(0, &identity);
        let published = identity.clone();
        let worker_backend = backend.clone();
        let (send, receive) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("mako-kv-commands".into())
            .spawn(move || {
                let mut state = worker_backend.begin().and_then(|inner| {
                    *published.lock().expect("queued transaction identity") = Some(inner.id());
                    StagedSession::capture(inner, limits)
                });
                if let Err(error) = &state {
                    let mut id = published.lock().expect("queued transaction identity");
                    if id.is_none() {
                        *id = error.transaction_id();
                    }
                }
                ready.complete(state.as_ref().map(StagedSession::id).map_err(Clone::clone));
                while let Ok(work) = receive.recv() {
                    match work {
                        Work::Operation(operation) => operation(&mut state),
                        Work::Terminal(terminal) => {
                            terminal(state);
                            return;
                        }
                    }
                }
                // StagedSession::drop aborts uncommitted work. The native backend
                // retains unresolved cleanup ownership even when every ticket drops.
            })
            .map_err(|error| Error::new(ErrorKind::IOError, error.to_string()))?;
        Ok((
            Self {
                backend,
                send: Some(send),
                thread: Some(thread),
                identity,
                sequence: 0,
                generation: 0,
                terminal: false,
            },
            started,
        ))
    }
    pub fn transaction_id(&self) -> Option<TransactionId> {
        *self.identity.lock().expect("queued transaction identity")
    }
    /// Changes before submitting each write attempt, even if the queue refuses
    /// it. Statement cancellation can conservatively detect attempted effects.
    pub fn write_generation(&self) -> u64 {
        self.generation
    }
    fn advance(&mut self) -> Result<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::invalid("queued write generation exhausted"))?;
        Ok(())
    }
    fn next<T>(&mut self) -> Result<(Reply<T>, Ticket<T>)> {
        if self.terminal {
            return Err(Error::invalid("transaction completion already submitted"));
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| Error::invalid("operation identities exhausted"))?;
        Ok(ticket(self.sequence, &self.identity))
    }
    fn submit(&self, work: Work) -> Result<()> {
        match self
            .send
            .as_ref()
            .expect("live command owner")
            .try_send(work)
        {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => Err(Error::new(
                ErrorKind::Busy,
                "transaction command queue is full; nothing submitted",
            )),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(disconnected(&self.identity)),
        }
    }
    fn operation<T: Send + 'static>(
        &mut self,
        operation: impl FnOnce(&mut StagedSession) -> Result<T> + Send + 'static,
    ) -> Result<Ticket<T>> {
        let (reply, ticket) = self.next()?;
        self.submit(Work::Operation(Box::new(move |state| {
            reply.complete(
                state
                    .as_mut()
                    .map_err(|error| error.clone())
                    .and_then(operation),
            );
        })))?;
        Ok(ticket)
    }
    pub fn get(&mut self, table: u64, key: Vec<u8>) -> Result<Ticket<Option<Vec<u8>>>> {
        valid_key(&key)?;
        self.operation(move |state| state.get(table, &key))
    }
    pub fn put(&mut self, table: u64, key: Vec<u8>, value: Vec<u8>) -> Result<Ticket<()>> {
        self.advance()?;
        valid_key(&key)?;
        if value.len() > sto_core::limits::MAX_VALUE {
            return Err(Error::invalid("queued value exceeds native limit"));
        }
        self.operation(move |state| state.put(table, &key, &value))
    }
    pub fn delete(&mut self, table: u64, key: Vec<u8>) -> Result<Ticket<()>> {
        self.advance()?;
        valid_key(&key)?;
        self.operation(move |state| state.delete(table, &key))
    }
    pub fn savepoint(&mut self) -> Result<Ticket<Savepoint>> {
        self.operation(StagedSession::savepoint)
    }
    pub fn rollback_to(&mut self, mark: Savepoint) -> Result<Ticket<()>> {
        self.advance()?;
        self.operation(move |state| state.rollback_to(mark))
    }
    pub fn release(&mut self, mark: Savepoint) -> Result<Ticket<()>> {
        self.operation(move |state| state.release(mark))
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
        self.operation(move |state| state.cursor(table, lower, upper, reverse))
    }
    /// Ownership moves into an accepted operation across every yield. Queue
    /// refusal restores the caller's cursor so retry cannot lose its position.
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
        let result = self.operation(move |state| {
            let mut cursor = owned
                .lock()
                .expect("queued cursor")
                .take()
                .expect("owned cursor");
            let result = state.page(&mut cursor, limits);
            // Return the unchanged cursor on a recoverable budget refusal.
            Ok((cursor, result))
        });
        if result.is_err() {
            *cursor = held.lock().expect("queued cursor").take();
        }
        result
    }
    fn finish(&mut self, commit: bool) -> Result<Ticket<()>> {
        let (reply, ticket) = self.next()?;
        self.submit(Work::Terminal(Box::new(move |state| {
            reply.complete(state.and_then(|state| {
                if commit {
                    state.commit()
                } else {
                    state.rollback()
                }
            }));
        })))?;
        self.terminal = true;
        Ok(ticket)
    }
    pub fn commit(&mut self) -> Result<Ticket<()>> {
        self.finish(true)
    }
    pub fn rollback(&mut self) -> Result<Ticket<()>> {
        self.finish(false)
    }
    fn finish_retaining(&mut self, commit: bool) -> Result<Ticket<RetainedCompletion>> {
        let (reply, ticket) = self.next()?;
        self.submit(Work::Terminal(Box::new(move |state| {
            reply.complete(state.map(|state| {
                if commit {
                    state.commit_retaining()
                } else {
                    state.rollback_retaining()
                }
            }));
        })))?;
        self.terminal = true;
        Ok(ticket)
    }
    pub fn commit_retaining(&mut self) -> Result<Ticket<RetainedCompletion>> {
        self.finish_retaining(true)
    }
    pub fn rollback_retaining(&mut self) -> Result<Ticket<RetainedCompletion>> {
        self.finish_retaining(false)
    }
    /// Resolve the original attempt through its backend. A still-running
    /// completion may return Busy; resolution never submits the body again.
    pub fn resolve(&self) -> Result<Outcome> {
        if !self.terminal {
            return Err(Error::new(
                ErrorKind::Busy,
                "transaction completion has not been submitted",
            ));
        }
        let id = self
            .transaction_id()
            .ok_or_else(|| Error::invalid("transaction has no published identity"))?;
        self.backend.resolve(id)
    }
}
impl Drop for QueuedSession {
    fn drop(&mut self) {
        self.send.take();
        if let Some(thread) = self.thread.take() {
            // A user waker may run inline on the completing owner thread.
            if thread.thread().id() != thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}
fn valid_key(key: &[u8]) -> Result<()> {
    if key.len() > sto_core::limits::MAX_KEY {
        Err(Error::invalid("queued key exceeds native limit"))
    } else {
        Ok(())
    }
}
