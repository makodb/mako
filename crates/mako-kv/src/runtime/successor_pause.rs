//! Controlled successor schedules, absent from production builds.
use super::{mpsc, Duration, Error, ErrorKind, Mutex, Receiver, Result, SyncSender, TransactionId};

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Point {
    BeforeCapture,
    AfterAdmission,
    BeforeAliasCapture,
    BeforeAliasAdmission,
}
struct Hook {
    source: TransactionId,
    point: Point,
    reached: SyncSender<TransactionId>,
    resume: Receiver<()>,
}
static HOOK: Mutex<Option<Hook>> = Mutex::new(None);
pub struct Pause {
    source: TransactionId,
    point: Point,
    reached: Receiver<TransactionId>,
    resume: SyncSender<()>,
}
pub fn arm(source: TransactionId, point: Point) -> Result<Pause> {
    let mut slot = HOOK.lock().expect("successor pause");
    if slot.is_some() {
        return Err(Error::new(ErrorKind::Busy, "successor pause occupied"));
    }
    let (reached, wait) = mpsc::sync_channel(1);
    let (resume, paused) = mpsc::sync_channel(1);
    *slot = Some(Hook {
        source,
        point,
        reached,
        resume: paused,
    });
    Ok(Pause {
        source,
        point,
        reached: wait,
        resume,
    })
}
impl Pause {
    pub fn wait_reached(&self) -> TransactionId {
        self.reached
            .recv_timeout(Duration::from_secs(10))
            .expect("successor did not reach pause")
    }
}
impl Drop for Pause {
    fn drop(&mut self) {
        let mut slot = HOOK.lock().expect("successor pause");
        if slot
            .as_ref()
            .is_some_and(|hook| hook.source == self.source && hook.point == self.point)
        {
            slot.take();
        }
        let _ = self.resume.try_send(());
    }
}
pub(super) fn at(source: TransactionId, candidate: TransactionId, point: Point) {
    let hook = {
        let mut slot = HOOK.lock().expect("successor pause");
        if slot
            .as_ref()
            .is_some_and(|hook| hook.source == source && hook.point == point)
        {
            slot.take()
        } else {
            None
        }
    };
    if let Some(hook) = hook {
        hook.reached
            .send(candidate)
            .expect("successor observer dropped");
        hook.resume
            .recv_timeout(Duration::from_secs(10))
            .expect("successor pause release deadline");
    }
}
