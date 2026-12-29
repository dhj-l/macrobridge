//! 冷路径共享的取消标记注册表（PRD 16.1 / 契约修订 ADR 0003）。
//!
//! 适用边界：仅在后台解析/编译/导入等冷路径使用（带互斥锁保护，绝不放进钩子回调或引擎热路径）。
//!
//! 冻结协作协议（`app-service`、Agent A `source-xmbc`、Agent B `source-ghub-lua` 必须共同遵守）：
//! 1. `cancel_request` 命令调用 [`request_parse_cancel`] 按 `request_id` 登记取消标记（幂等）。
//! 2. 适配器 `parse` 在**开始解析时、每个候选分支之间、长循环内（如 AST 求值步循环 / 长 token 流循环）**
//!    定期调用 [`is_parse_cancelled`]（传入 `options.request_id` 的 `&str`；`None` 时无需检查）。
//! 3. 适配器一旦检测到取消，立即返回 [`cancelled_outcome`]（`diagnostics` 含唯一
//!    `Severity::Error` 且 `code == "REQUEST_CANCELLED"`，`candidates` 为空）。
//! 4. `app-service` 的 `parse_source` 在工作线程闭包第一行创建 [`CancelFlagGuard`]（RAII），
//!    拿到 `ParseOutcome` 后检查 `outcome.diagnostics` 是否含 `REQUEST_CANCELLED`：若是则映射为
//!    `Err(ApiError::from_diagnostics(outcome.diagnostics))`（其 `code` 即为 `"REQUEST_CANCELLED"`）。
//!    `CancelFlagGuard` 在闭包正常返回或 panic unwind 时 `Drop`，保证清除该 `request_id` 的标记不泄漏。
//!    同时，若调用方在任务正常结束后未使用 Guard，也可显式调用 [`clear_parse_cancel`]（幂等）。

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;

use crate::adapter::ParseOutcome;

/// 按 `request_id` 字符串登记、查询、清除取消标记的线程安全集合。
#[derive(Debug, Default)]
pub struct CancellationRegistry {
    inner: Mutex<HashSet<String>>,
}

impl CancellationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashSet<String>> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 登记取消标记（幂等：重复登记同一 `request_id` 不报错）。
    pub fn request_cancel(&self, request_id: &str) {
        if request_id.is_empty() {
            return;
        }
        self.lock().insert(request_id.to_owned());
    }

    /// 查询指定 `request_id` 是否已被请求取消。空字符串或未登记返回 `false`。
    pub fn is_cancelled(&self, request_id: &str) -> bool {
        if request_id.is_empty() {
            return false;
        }
        self.lock().contains(request_id)
    }

    /// 清除指定 `request_id` 的取消标记（幂等）。
    pub fn clear(&self, request_id: &str) {
        self.lock().remove(request_id);
    }

    /// 清空全部取消标记（仅用于测试隔离或全局重置）。
    pub fn clear_all(&self) {
        self.lock().clear();
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }
}

/// 进程级全局取消注册表（供未显式传递 registry 的 `MacroSourceAdapter::parse` 签名直接使用）。
pub fn global_cancellation_registry() -> &'static CancellationRegistry {
    static GLOBAL: OnceLock<CancellationRegistry> = OnceLock::new();
    GLOBAL.get_or_init(CancellationRegistry::new)
}

/// 供 `app-service` 的 `cancel_request` 命令调用：登记 `request_id` 取消标记。
pub fn request_parse_cancel(request_id: &str) {
    global_cancellation_registry().request_cancel(request_id);
}

/// 供适配器 `parse` 在检查点调用：查询 `request_id` 是否已取消。
pub fn is_parse_cancelled(request_id: &str) -> bool {
    global_cancellation_registry().is_cancelled(request_id)
}

/// 清除 `request_id` 的取消标记（幂等）。
pub fn clear_parse_cancel(request_id: &str) {
    global_cancellation_registry().clear(request_id);
}

/// 构造取消时的标准 `ParseOutcome`：`candidates` 为空，`diagnostics` 含 Error `REQUEST_CANCELLED`。
pub fn cancelled_outcome(adapter_id: &str, adapter_version: &str) -> ParseOutcome {
    let mut outcome = ParseOutcome::new(adapter_id, adapter_version);
    outcome.diagnostics.push(cancelled_diagnostic());
    outcome
}

/// 构造标准取消诊断（`Severity::Error`、`code = "REQUEST_CANCELLED"`）。
pub fn cancelled_diagnostic() -> Diagnostic {
    Diagnostic::error(codes::REQUEST_CANCELLED, "解析请求已取消")
        .with_suggestion("如需继续导入，请重新点击“解析预览”")
}

/// 判断 `ParseOutcome` 是否为取消结果（全局 `diagnostics` 含 `REQUEST_CANCELLED` Error）。
pub fn is_cancelled_outcome(outcome: &ParseOutcome) -> bool {
    outcome
        .diagnostics
        .iter()
        .any(|d| d.is_error() && d.code == codes::REQUEST_CANCELLED)
}

/// RAII 取消标记守卫：Drop 时自动调用 `clear_parse_cancel` 清理标记，保证正常/异常退出都不泄漏。
/// 注意：构造时**不会**清除已存在的标记（保留“先 `cancel_request` 预取消、后 `parse_source` 立即命中”的语义）。
#[derive(Debug)]
pub struct CancelFlagGuard {
    request_id: Option<String>,
}

impl CancelFlagGuard {
    pub fn new(request_id: Option<String>) -> Self {
        Self { request_id }
    }

    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// 便捷检查当前守卫对应的 `request_id` 是否已被取消。
    pub fn is_cancelled(&self) -> bool {
        self.request_id.as_deref().is_some_and(is_parse_cancelled)
    }
}

impl Drop for CancelFlagGuard {
    fn drop(&mut self) {
        if let Some(id) = self.request_id.as_deref() {
            clear_parse_cancel(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Severity;
    use std::sync::Arc;

    #[test]
    fn pre_cancelled_request_is_observed_and_guard_cleans_up_on_normal_and_panic_exit() {
        let reg = global_cancellation_registry();
        reg.clear_all();

        // 预取消：先登记，再进入 parse 流程
        let req_id = "req-pre-cancel-1";
        request_parse_cancel(req_id);
        assert!(is_parse_cancelled(req_id));

        {
            let guard = CancelFlagGuard::new(Some(req_id.to_string()));
            assert!(guard.is_cancelled());
            let outcome = cancelled_outcome("xmbc.simkeys", "1.0.0");
            assert!(outcome.candidates.is_empty());
            assert_eq!(outcome.diagnostics.len(), 1);
            assert_eq!(outcome.diagnostics[0].severity, Severity::Error);
            assert_eq!(outcome.diagnostics[0].code, codes::REQUEST_CANCELLED);
            assert!(is_cancelled_outcome(&outcome));
        }
        assert!(
            !is_parse_cancelled(req_id),
            "Guard 正常 Drop 后必须清除取消标记"
        );

        // 异常 unwind 退出同样清理
        request_parse_cancel(req_id);
        let res = std::panic::catch_unwind(|| {
            let _guard = CancelFlagGuard::new(Some(req_id.to_string()));
            panic!("simulated worker panic");
        });
        assert!(res.is_err());
        assert!(!is_parse_cancelled(req_id), "panic unwind 也必须清理标记");
    }

    #[test]
    fn registry_isolates_requests_and_is_idempotent() {
        let reg = CancellationRegistry::new();
        assert!(reg.is_empty());
        reg.request_cancel("");
        assert!(reg.is_empty(), "空 request_id 不登记");

        reg.request_cancel("a");
        reg.request_cancel("a");
        assert_eq!(reg.len(), 1, "重复登记幂等");
        assert!(reg.is_cancelled("a"));
        assert!(!reg.is_cancelled("b"));

        reg.request_cancel("b");
        assert_eq!(reg.len(), 2);
        reg.clear("a");
        reg.clear("a");
        assert!(!reg.is_cancelled("a"));
        assert!(reg.is_cancelled("b"));
        reg.clear_all();
        assert!(reg.is_empty());
    }

    #[test]
    fn concurrent_registrations_and_queries_are_thread_safe() {
        let reg = Arc::new(CancellationRegistry::new());
        let mut handles = Vec::new();
        for t in 0..8u32 {
            let r = Arc::clone(&reg);
            handles.push(std::thread::spawn(move || {
                for i in 0..500u32 {
                    let id = format!("t{t}-req-{i}");
                    r.request_cancel(&id);
                    assert!(r.is_cancelled(&id));
                    if i % 2 == 0 {
                        r.clear(&id);
                    }
                }
            }));
        }
        for h in handles {
            h.join().expect("worker join");
        }
        assert_eq!(reg.len(), 8 * 250);
    }

    #[test]
    fn no_request_id_never_cancels_and_guard_handles_none() {
        let guard = CancelFlagGuard::new(None);
        assert!(guard.request_id().is_none());
        assert!(!guard.is_cancelled());
    }
}
