//! Bounded affine threads. Native registrations belong to the OS thread, while
//! each attempt still creates and destroys its own client and storage worker.
use super::{
    io_error, lane, Arc, Error, JoinHandle, Mutex, Receiver, Result, Shared, SyncSender,
    TransactionId, Work,
};
use std::{sync::mpsc, thread};

struct Attempt {
    shared: Arc<Shared>,
    index: usize,
    receive: Receiver<Work>,
    ready: SyncSender<Result<(TransactionId, Option<u64>)>>,
    done: SyncSender<()>,
}

struct Worker {
    send: SyncSender<Attempt>,
    thread: JoinHandle<()>,
}

pub(super) struct Workers(Mutex<Vec<Option<Worker>>>);

impl Workers {
    pub(super) fn new(count: usize) -> Self {
        Self(Mutex::new((0..count).map(|_| None).collect()))
    }

    // The caller has already reserved this lane. No other caller may dispatch
    // to it until the attempt's completion has been received and published.
    pub(super) fn start(
        &self,
        shared: Arc<Shared>,
        index: usize,
        receive: Receiver<Work>,
        ready: SyncSender<Result<(TransactionId, Option<u64>)>>,
    ) -> Result<Receiver<()>> {
        let send = {
            let mut workers = self.0.lock().expect("coordinator workers");
            if workers[index].is_none() {
                let (send, tasks) = mpsc::sync_channel::<Attempt>(1);
                let thread = thread::Builder::new()
                    .name(format!("mako-kv-{index}"))
                    .spawn(move || {
                        while let Ok(attempt) = tasks.recv() {
                            let Attempt {
                                shared,
                                index,
                                receive,
                                ready,
                                done,
                            } = attempt;
                            lane(shared, index, receive, ready);
                            // lane has dropped its affine worker and client. An
                            // idle thread holds no strong runtime reference.
                            let _ = done.send(());
                        }
                    })
                    .map_err(io_error)?;
                workers[index] = Some(Worker { send, thread });
            }
            workers[index].as_ref().unwrap().send.clone()
        };
        let (done, finished) = mpsc::sync_channel(1);
        if send
            .send(Attempt {
                shared,
                index,
                receive,
                ready,
                done,
            })
            .is_err()
        {
            self.reap(index);
            return Err(Error::new(
                super::ErrorKind::IOError,
                "coordinator worker stopped before initialization",
            ));
        }
        Ok(finished)
    }

    pub(super) fn finish(&self, index: usize, done: Receiver<()>) -> bool {
        if done.recv().is_ok() {
            true
        } else {
            // A disconnect can precede the end of stack unwinding. Join before
            // exposing Pending to recovery or allowing a replacement thread.
            self.reap(index);
            false
        }
    }

    fn reap(&self, index: usize) {
        let worker = self.0.lock().expect("coordinator workers")[index].take();
        if let Some(Worker { send, thread }) = worker {
            drop(send);
            let _ = thread.join();
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        let mut threads = Vec::new();
        for worker in self.0.get_mut().expect("coordinator workers").iter_mut() {
            if let Some(Worker { send, thread }) = worker.take() {
                drop(send);
                threads.push(thread);
            }
        }
        for thread in threads {
            // An abandoned caller can leave the attempt holding the final
            // Shared reference. Its native worker/client have already dropped;
            // the closed task channel will end this thread after lane returns.
            if thread.thread().id() != thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}
