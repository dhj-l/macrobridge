//! 基于 `arc-swap` 的无锁路由快照容器（PRD 6.3：钩子回调 O(1) 原子快照读取，禁止互斥锁）。

use std::sync::Arc;

use arc_swap::ArcSwap;
use core_types::RuntimeRoutingTable;

#[derive(Debug)]
pub struct RoutingSnapshotHolder {
    inner: Arc<ArcSwap<RuntimeRoutingTable>>,
}

impl RoutingSnapshotHolder {
    pub fn new(initial: Arc<RuntimeRoutingTable>) -> Self {
        Self {
            inner: Arc::new(ArcSwap::from(initial)),
        }
    }

    pub fn shared_handle(&self) -> Arc<ArcSwap<RuntimeRoutingTable>> {
        self.inner.clone()
    }

    /// 原子替换当前路由快照（切换方案、总开关、绑定变更时调用）。
    pub fn store(&self, next: Arc<RuntimeRoutingTable>) {
        self.inner.store(next);
    }

    /// 无锁读取当前快照（O(1)）。
    pub fn load_full(&self) -> Arc<RuntimeRoutingTable> {
        self.inner.load_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holder_swaps_atomically() {
        let r1 = Arc::new(RuntimeRoutingTable {
            profile_id: "p1".into(),
            profile_name: "方案1".into(),
            generation: 1,
            triggers_enabled: true,
            ignore_third_party_injected_triggers: false,
            mouse_routes: [None, None, None, None, None],
            keyboard_routes: Default::default(),
            layers: Vec::new(),
        });
        let holder = RoutingSnapshotHolder::new(r1.clone());
        assert!(Arc::ptr_eq(&holder.load_full(), &r1));
        let r2 = Arc::new(RuntimeRoutingTable {
            profile_id: "p2".into(),
            ..(*r1).clone()
        });
        holder.store(r2.clone());
        assert_eq!(holder.load_full().profile_id, "p2");
    }
}
