//! Dataset replacement and multi-resource use cases share this boundary.
//! Ordinary use cases hold a shared lease from first read through final commit.
//! Restore is exclusive. Contention fails before work starts instead of waiting
//! under an app/file lock (which would invert Profile's nested lock order).
//! Synchronous nesting and core::block_on inherit the caller's lease; spawned
//! background work must obtain its own lease. Never inherit without an owner.
use crate::error::AppError;
use std::{
    cell::Cell,
    marker::PhantomData,
    rc::Rc,
    sync::{Arc, OnceLock},
};
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

thread_local! { static ACCESS: Cell<u8> = const { Cell::new(0) }; }
tokio::task_local! { static RESTORING: (); }
static GATE: OnceLock<Arc<RwLock<()>>> = OnceLock::new();

fn gate() -> Arc<RwLock<()>> {
    GATE.get_or_init(|| Arc::new(RwLock::new(()))).clone()
}
fn busy() -> AppError {
    AppError::Conflict("配置正在修改或恢复，请稍后重试 (Configuration is being changed or restored; retry shortly)".into())
}
pub(crate) fn access() -> u8 {
    ACCESS
        .with(Cell::get)
        .max(if RESTORING.try_with(|_| ()).is_ok() {
            2
        } else {
            0
        })
}
pub(crate) fn inherit<T>(access: u8, work: impl FnOnce() -> T) -> T {
    let previous = ACCESS.with(|current| current.replace(access));
    struct Reset(u8);
    impl Drop for Reset {
        fn drop(&mut self) {
            ACCESS.with(|value| value.set(self.0));
        }
    }
    let _reset = Reset(previous);
    work()
}

pub struct Lease {
    _read: Option<OwnedRwLockReadGuard<()>>,
    _write: Option<OwnedRwLockWriteGuard<()>>,
    previous: u8,
    _thread: PhantomData<Rc<()>>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        ACCESS.with(|value| value.set(self.previous));
    }
}
pub fn read() -> Result<Lease, AppError> {
    let inherited = access();
    let read = if inherited == 0 {
        Some(gate().try_read_owned().map_err(|_| busy())?)
    } else {
        None
    };
    let previous = ACCESS.with(|value| value.replace(inherited.max(1)));
    Ok(Lease {
        _read: read,
        _write: None,
        previous,
        _thread: PhantomData,
    })
}
pub fn restore() -> Result<Lease, AppError> {
    let inherited = access();
    let write = if inherited == 2 {
        None
    } else {
        Some(restore_permit()?)
    };
    let previous = ACCESS.with(|value| value.replace(2));
    Ok(Lease {
        _read: None,
        _write: write,
        previous,
        _thread: PhantomData,
    })
}
pub fn restore_permit() -> Result<OwnedRwLockWriteGuard<()>, AppError> {
    gate().try_write_owned().map_err(|_| busy())
}
pub async fn operation_permit() -> Option<OwnedRwLockReadGuard<()>> {
    if access() != 0 {
        None
    } else {
        Some(gate().read_owned().await)
    }
}
/// The caller owns the exclusive permit until both download and projection end.
pub async fn in_restore<F: std::future::Future>(
    _permit: &OwnedRwLockWriteGuard<()>,
    future: F,
) -> F::Output {
    RESTORING.scope((), future).await
}
pub fn project_restored<T>(permit: OwnedRwLockWriteGuard<()>, work: impl FnOnce() -> T) -> T {
    let _permit = permit;
    inherit(2, work)
}

#[cfg(test)]
thread_local! { static SNAPSHOT_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
pub(crate) fn pause_snapshot(
    started: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
) {
    SNAPSHOT_HOOK.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            started.send(()).unwrap();
            resume
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
        }))
    });
}
#[cfg(test)]
pub(crate) fn snapshot_boundary() {
    let hook = SNAPSHOT_HOOK.with(|hook| hook.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[serial_test::serial]
    fn restore_rejects_an_inflight_write_and_nested_calls_keep_the_lease() {
        let operation = read().unwrap();
        assert!(std::thread::spawn(|| restore().is_err()).join().unwrap());
        assert!(crate::block_on(async { read().is_ok() }));
        drop(operation);
        let replacement = restore().unwrap();
        assert!(read().is_ok());
        assert!(restore().is_ok());
        assert!(std::thread::spawn(|| read().is_err()).join().unwrap());
        drop(replacement);
        assert!(read().is_ok());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn cancelled_restore_projection_keeps_ownership_until_blocking_work_finishes() {
        let permit = restore_permit().unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            project_restored(permit, || {
                assert!(read().is_ok());
                started_tx.send(()).unwrap();
                finish_rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
            })
        });
        started_rx.await.unwrap();
        worker.abort(); // spawn_blocking continues; the caller must not own its lease.
        assert!(read().is_err());
        finish_tx.send(()).unwrap();
        let _ = worker.await;
        assert!(read().is_ok());
    }
}
