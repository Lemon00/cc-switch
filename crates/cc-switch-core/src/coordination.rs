//! Per-app switch lock
//!
//! 确保同一应用同时只有一个切换、进入 / 退出代理的操作在执行，防止并发操作导致
//! 指针、代理路由和客户端文件不一致。

use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedRwLockReadGuard, RwLock};

pub struct AppOperationGuard {
    _app: OwnedMutexGuard<()>,
    _dataset: Option<OwnedRwLockReadGuard<()>>,
}

/// 每个应用类型一把互斥锁，保证同一应用的切换操作串行执行。
///
/// 不同应用之间（如 Claude 和 Codex）可以并行切换。
#[derive(Clone, Default)]
pub struct AppOperationLocks {
    locks: Arc<RwLock<HashMap<String, Arc<Mutex<()>>>>>,
}

impl AppOperationLocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// 获取指定应用的切换锁。
    ///
    /// 返回 `OwnedMutexGuard`，持有期间同一 `app_type` 的其他切换会排队等待。
    pub async fn lock_for_app(&self, app_type: &str) -> AppOperationGuard {
        let dataset = crate::dataset::operation_permit().await;
        let lock = {
            let locks = self.locks.read().await;
            if let Some(lock) = locks.get(app_type) {
                lock.clone()
            } else {
                drop(locks);
                let mut locks = self.locks.write().await;
                locks
                    .entry(app_type.to_string())
                    .or_insert_with(|| Arc::new(Mutex::new(())))
                    .clone()
            }
        };
        AppOperationGuard {
            _app: lock.lock_owned().await,
            _dataset: dataset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::Poll;

    #[tokio::test]
    async fn cloned_coordinators_serialize_the_same_app() {
        let locks = AppOperationLocks::new();
        let cloned = locks.clone();
        let first = locks.lock_for_app("claude").await;
        let second = cloned.lock_for_app("claude");
        tokio::pin!(second);
        assert!(matches!(futures::poll!(&mut second), Poll::Pending));
        drop(first);
        assert!(matches!(futures::poll!(&mut second), Poll::Ready(_)));
    }

    #[tokio::test]
    async fn other_apps_and_separate_instances_are_independent() {
        let locks = AppOperationLocks::new();
        let separate = AppOperationLocks::new();
        let _first = locks.lock_for_app("claude").await;
        let other_app = locks.lock_for_app("codex");
        tokio::pin!(other_app);
        assert!(matches!(futures::poll!(&mut other_app), Poll::Ready(_)));
        let other_instance = separate.lock_for_app("claude");
        tokio::pin!(other_instance);
        assert!(matches!(
            futures::poll!(&mut other_instance),
            Poll::Ready(_)
        ));
    }
}
