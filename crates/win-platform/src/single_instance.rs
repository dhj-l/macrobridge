//! 命名 Mutex 单实例保护与管理员工具交接（PRD 11.5）。

use std::marker::PhantomData;
use std::rc::Rc;

use core_types::error_codes as codes;
use core_types::ApiError;

use crate::win32;
use crate::win_str::to_wide_null;

/// 单实例命名 Mutex 守卫。仅在持有线程释放（`PhantomData<Rc<()>>` 绑定创建线程，与 Win32 Mutex 线程所有权一致）。
pub struct SingleInstanceGuard {
    handle: usize,
    owns_mutex: bool,
    name: String,
    _thread_bound: PhantomData<Rc<()>>,
}

impl std::fmt::Debug for SingleInstanceGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SingleInstanceGuard")
            .field("name", &self.name)
            .field("owns_mutex", &self.owns_mutex)
            .finish()
    }
}

impl SingleInstanceGuard {
    /// 获取命名 Mutex。
    ///
    /// - 首次创建成功返回 `Ok(Some(guard))`（调用方独占持有）。
    /// - 已有实例持有同名 Mutex 时返回 `Ok(None)`（调用方可映射为 `error_codes::SINGLE_INSTANCE_RUNNING`）。
    pub fn acquire(name: &str) -> Result<Option<Self>, ApiError> {
        if name.trim().is_empty() {
            return Err(ApiError::new(
                codes::CONFIG_SCHEMA_INVALID,
                "单实例命名 Mutex 的名称不能为空",
            ));
        }
        let wide = to_wide_null(name).ok_or_else(|| {
            ApiError::new(
                codes::CONFIG_SCHEMA_INVALID,
                "单实例命名 Mutex 名称不能包含内嵌 NUL 字符",
            )
        })?;

        let info = win32::sysinfo::create_named_mutex(&wide).map_err(|code| {
            ApiError::new(
                "SINGLE_INSTANCE_FAILED",
                format!("创建单实例命名 Mutex 失败，系统错误码：{code}（0x{code:08X}）"),
            )
        })?;

        if info.already_exists {
            // 已存在对象时 bInitialOwner 被系统忽略，本线程未获得所有权，直接关闭句柄不调用 ReleaseMutex。
            win32::sysinfo::close_kernel_handle(info.handle);
            return Ok(None);
        }

        Ok(Some(Self {
            handle: info.handle,
            owns_mutex: true,
            name: name.to_string(),
            _thread_bound: PhantomData,
        }))
    }

    /// Mutex 名称（便于日志与管理员重启交接核对）。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 主动释放单实例 Mutex 并关闭句柄（供管理员重启在拉起新实例前或旧实例退出前显式交接）。
    pub fn release(mut self) {
        self.cleanup();
    }

    fn cleanup(&mut self) {
        if self.handle != 0 {
            if self.owns_mutex {
                win32::sysinfo::release_mutex_handle(self.handle);
            }
            win32::sysinfo::close_kernel_handle(self.handle);
            self.handle = 0;
            self.owns_mutex = false;
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    fn unique_mutex_name() -> String {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        format!(
            "Local\\MacroBridge.SingleInstance.UnitTest.{}.{}",
            std::process::id(),
            seq
        )
    }

    #[test]
    fn duplicate_acquire_same_thread_returns_none_then_recovers() {
        let name = unique_mutex_name();
        let first = SingleInstanceGuard::acquire(&name).unwrap();
        assert!(first.is_some());
        let first = first.unwrap();
        assert_eq!(first.name(), name.as_str());

        let second = SingleInstanceGuard::acquire(&name).unwrap();
        assert!(
            second.is_none(),
            "同名 Mutex 未释放时第二次获取必须返回 None"
        );

        first.release();
        let third = SingleInstanceGuard::acquire(&name).unwrap();
        assert!(third.is_some(), "释放后应可再次获取单实例 Mutex");
        drop(third);
    }

    #[test]
    fn cross_thread_cannot_acquire_until_owner_drops() {
        let name = unique_mutex_name();
        let (ready_tx, ready_rx) = sync_channel::<bool>(1);
        let (go_drop_tx, go_drop_rx) = sync_channel::<()>(1);
        let (done_tx, done_rx) = sync_channel::<()>(1);

        let worker_name = name.clone();
        let worker = std::thread::spawn(move || {
            let guard = SingleInstanceGuard::acquire(&worker_name).unwrap();
            ready_tx.send(guard.is_some()).unwrap();
            let _ = go_drop_rx.recv_timeout(Duration::from_secs(5));
            // guard 在此离开作用域 Drop（释放 + CloseHandle）。
            drop(guard);
            done_tx.send(()).unwrap();
        });

        assert!(ready_rx.recv_timeout(Duration::from_secs(5)).unwrap());
        let competing = SingleInstanceGuard::acquire(&name).unwrap();
        assert!(competing.is_none(), "其他线程持有 Mutex 时不应获取成功");

        go_drop_tx.send(()).unwrap();
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.join().unwrap();

        let after = SingleInstanceGuard::acquire(&name).unwrap();
        assert!(after.is_some());
        drop(after);
    }

    #[test]
    fn invalid_mutex_names_return_api_error() {
        assert!(SingleInstanceGuard::acquire("").is_err());
        assert!(SingleInstanceGuard::acquire("   ").is_err());
        assert!(SingleInstanceGuard::acquire("Local\\Bad\0Name").is_err());
    }
}
