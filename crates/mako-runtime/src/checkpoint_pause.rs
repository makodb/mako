//! Controlled topology changes, absent from production builds.
use crate::wire::{Error, ErrorCode, Result};
use std::sync::{
    mpsc::{self, Receiver, SyncSender},
    Mutex,
};
use std::time::Duration;

struct Hook {
    owner: u32,
    reached: SyncSender<(Option<u64>, Vec<u32>)>,
    resume: Receiver<()>,
}
static HOOK: Mutex<Option<Hook>> = Mutex::new(None);
pub struct Pause {
    owner: u32,
    reached: Receiver<(Option<u64>, Vec<u32>)>,
    resume: SyncSender<()>,
}
pub fn arm(owner: u32) -> Result<Pause> {
    let mut slot = HOOK.lock().expect("checkpoint pause");
    if slot.is_some() {
        return Err(Error::new(ErrorCode::Busy, "checkpoint pause occupied"));
    }
    let (reached, waiting) = mpsc::sync_channel(1);
    let (resume, paused) = mpsc::sync_channel(1);
    *slot = Some(Hook {
        owner,
        reached,
        resume: paused,
    });
    Ok(Pause {
        owner,
        reached: waiting,
        resume,
    })
}
impl Pause {
    pub fn wait_reached(&self) -> (Option<u64>, Vec<u32>) {
        self.reached
            .recv_timeout(Duration::from_secs(10))
            .expect("checkpoint did not reach topology capture")
    }
}
impl Drop for Pause {
    fn drop(&mut self) {
        let mut slot = HOOK.lock().expect("checkpoint pause");
        if slot.as_ref().is_some_and(|hook| hook.owner == self.owner) {
            slot.take();
        }
        let _ = self.resume.try_send(());
    }
}
pub(super) fn after_capture(owner: u32, version: Option<u64>, owners: Vec<u32>) {
    let hook = {
        let mut slot = HOOK.lock().expect("checkpoint pause");
        if slot.as_ref().is_some_and(|hook| hook.owner == owner) {
            slot.take()
        } else {
            None
        }
    };
    if let Some(hook) = hook {
        hook.reached
            .send((version, owners))
            .expect("checkpoint observer dropped");
        hook.resume
            .recv_timeout(Duration::from_secs(10))
            .expect("checkpoint pause release deadline");
    }
}
