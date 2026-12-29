//! 导入预览快照 Token 缓存（PRD 16.2 防文件替换攻击，api-contract 7.6）。

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use core_types::error_codes as codes;
use core_types::{ApiError, ConfigBundle};

struct CacheEntry {
    inserted_at: Instant,
    seq: u64,
    bundle: ConfigBundle,
}

#[derive(Default)]
struct CacheInner {
    entries: HashMap<String, CacheEntry>,
    next_seq: u64,
}

/// 线程安全的导入预览快照缓存：只凭 `previewToken` 返回预览时缓存的快照，绝不重读磁盘原文件。
/// 容量超限淘汰最旧插入项（按单调序号），TTL 过期项在访问或插入时清理。
pub struct ImportPreviewCache {
    inner: Mutex<CacheInner>,
    capacity: usize,
    ttl: Duration,
}

impl ImportPreviewCache {
    /// 构造缓存；`capacity == 0` 按 1 处理以防无意义容量导致异常。
    pub fn new(capacity: usize, ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(CacheInner::default()),
            capacity: capacity.max(1),
            ttl,
        }
    }

    fn lock_inner(&self) -> MutexGuard<'_, CacheInner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn purge_expired(inner: &mut CacheInner, now: Instant, ttl: Duration) {
        inner
            .entries
            .retain(|_, entry| now.saturating_duration_since(entry.inserted_at) < ttl);
    }

    fn not_found_error() -> ApiError {
        ApiError::new(
            codes::IMPORT_PREVIEW_NOT_FOUND,
            "导入预览已过期或不存在，请重新预览",
        )
    }

    /// 存入快照并返回新生成的 UUIDv4 `previewToken`；插入前清理过期项，容量满时淘汰最旧项。
    pub fn insert(&self, bundle: ConfigBundle) -> String {
        let mut inner = self.lock_inner();
        let now = Instant::now();
        Self::purge_expired(&mut inner, now, self.ttl);
        while inner.entries.len() >= self.capacity {
            let oldest_key = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.seq)
                .map(|(k, _)| k.clone());
            match oldest_key {
                Some(k) => {
                    inner.entries.remove(&k);
                }
                None => break,
            }
        }
        let token = uuid::Uuid::new_v4().to_string();
        let seq = inner.next_seq;
        inner.next_seq = inner.next_seq.wrapping_add(1);
        inner.entries.insert(
            token.clone(),
            CacheEntry {
                inserted_at: now,
                seq,
                bundle,
            },
        );
        token
    }

    /// 只读获取未过期快照（不删除）；不存在或已过期返回 `IMPORT_PREVIEW_NOT_FOUND`。
    pub fn peek(&self, token: &str) -> Result<ConfigBundle, ApiError> {
        let mut inner = self.lock_inner();
        let now = Instant::now();
        let expired = inner
            .entries
            .get(token)
            .is_some_and(|entry| now.saturating_duration_since(entry.inserted_at) >= self.ttl);
        if expired {
            inner.entries.remove(token);
        }
        match inner.entries.get(token) {
            Some(entry) => Ok(entry.bundle.clone()),
            None => Err(Self::not_found_error()),
        }
    }

    /// 一次性消费取出未过期快照并立即从缓存删除；第二次用同 token `take` 或 `peek` 均报 `IMPORT_PREVIEW_NOT_FOUND`。
    pub fn take(&self, token: &str) -> Result<ConfigBundle, ApiError> {
        let mut inner = self.lock_inner();
        let now = Instant::now();
        let expired = inner
            .entries
            .get(token)
            .is_some_and(|entry| now.saturating_duration_since(entry.inserted_at) >= self.ttl);
        if expired {
            inner.entries.remove(token);
            return Err(Self::not_found_error());
        }
        match inner.entries.remove(token) {
            Some(entry) => Ok(entry.bundle),
            None => Err(Self::not_found_error()),
        }
    }
}

impl Default for ImportPreviewCache {
    /// 默认容量 16、TTL 10 分钟。
    fn default() -> Self {
        Self::new(16, Duration::from_secs(600))
    }
}
