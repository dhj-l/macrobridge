//! 运行日志内存环形缓冲（500 条）、批量推送队列与磁盘滚动日志（5 × 5 MiB，`tracing-appender` 非阻塞落盘）。
//!
//! 隐私约束（PRD 13.4）：日志仅记录引擎/宿主生成的摘要文案与宏名，绝不写入 `type_text` 的明文内容。

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use core_types::time::now_iso8601;
use core_types::{LogEntryDto, LogLevel, LOG_MEMORY_CAPACITY};
use tracing_appender::non_blocking::{NonBlocking, NonBlockingBuilder, WorkerGuard};

pub const LOG_BATCH_INTERVAL_MS: u64 = 200;
pub const LOG_BATCH_MAX_ITEMS: usize = 50;
pub const DISK_LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const DISK_LOG_MAX_FILES: usize = 5;
const DISK_LOG_FILE_NAME: &str = "macrobridge.log";

fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// 按大小滚动的单文件写入器：保留 `macrobridge.log` 及 `.1`～`.4` 共 5 个文件，每个 ≤ 5 MiB。
struct SizeRotatingFile {
    dir: PathBuf,
    current: Option<File>,
    current_len: u64,
}

impl SizeRotatingFile {
    fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let active = dir.join(DISK_LOG_FILE_NAME);
        let mut file = OpenOptions::new().create(true).append(true).open(&active)?;
        let mut len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len >= DISK_LOG_MAX_BYTES {
            drop(file);
            let tmp = Self {
                dir: dir.to_path_buf(),
                current: None,
                current_len: 0,
            };
            tmp.rotate_existing_files()?;
            file = OpenOptions::new().create(true).append(true).open(&active)?;
            len = 0;
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            current: Some(file),
            current_len: len,
        })
    }

    fn archived_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("{DISK_LOG_FILE_NAME}.{index}"))
    }

    fn rotate_existing_files(&self) -> io::Result<()> {
        let oldest = self.archived_path(DISK_LOG_MAX_FILES - 1);
        if oldest.exists() {
            fs::remove_file(&oldest)?;
        }
        for idx in (1..DISK_LOG_MAX_FILES.saturating_sub(1)).rev() {
            let from = self.archived_path(idx);
            if from.exists() {
                fs::rename(&from, self.archived_path(idx + 1))?;
            }
        }
        let active = self.dir.join(DISK_LOG_FILE_NAME);
        if active.exists() {
            fs::rename(&active, self.archived_path(1))?;
        }
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(f) = self.current.take() {
            let _ = f.sync_data();
        }
        self.rotate_existing_files()?;
        let active = self.dir.join(DISK_LOG_FILE_NAME);
        let file = OpenOptions::new().create(true).append(true).open(active)?;
        self.current = Some(file);
        self.current_len = 0;
        Ok(())
    }
}

impl Write for SizeRotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.current_len.saturating_add(buf.len() as u64) > DISK_LOG_MAX_BYTES
            && self.current_len > 0
        {
            self.rotate()?;
        }
        let written = match self.current.as_mut() {
            Some(f) => f.write(buf)?,
            None => 0,
        };
        self.current_len = self.current_len.saturating_add(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(f) = self.current.as_mut() {
            f.flush()?;
        }
        Ok(())
    }
}

pub struct LogHub {
    seq: AtomicU64,
    ring: Mutex<VecDeque<LogEntryDto>>,
    pending: Mutex<Vec<LogEntryDto>>,
    last_batch_flush: Mutex<Instant>,
    disk_writer: Option<Mutex<NonBlocking>>,
    disk_guard: Mutex<Option<WorkerGuard>>,
}

impl LogHub {
    pub fn new(log_dir: Option<&Path>) -> Self {
        let (disk_writer, disk_guard) = match log_dir {
            Some(dir) => match SizeRotatingFile::open(dir) {
                Ok(file) => {
                    let (nb, guard) = NonBlockingBuilder::default()
                        .buffered_lines_limit(8_192)
                        .lossy(true)
                        .thread_name("macrobridge-disk-log")
                        .finish(file);
                    (Some(Mutex::new(nb)), Some(guard))
                }
                Err(err) => {
                    tracing::warn!("failed to open MacroBridge disk log: {err}");
                    (None, None)
                }
            },
            None => (None, None),
        };
        Self {
            seq: AtomicU64::new(1),
            ring: Mutex::new(VecDeque::with_capacity(LOG_MEMORY_CAPACITY)),
            pending: Mutex::new(Vec::new()),
            last_batch_flush: Mutex::new(Instant::now()),
            disk_writer,
            disk_guard: Mutex::new(disk_guard),
        }
    }

    pub fn push(&self, level: LogLevel, code: Option<String>, message: String) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let entry = LogEntryDto {
            seq,
            timestamp: now_iso8601(),
            level,
            code: code.clone(),
            message: message.clone(),
        };
        {
            let mut ring = lock_or_recover(&self.ring);
            ring.push_back(entry.clone());
            while ring.len() > LOG_MEMORY_CAPACITY {
                ring.pop_front();
            }
        }
        {
            let mut pending = lock_or_recover(&self.pending);
            pending.push(entry.clone());
        }
        let level_label = match level {
            LogLevel::Error => "ERROR",
            LogLevel::Warning => "WARN ",
            LogLevel::Info => "INFO ",
            LogLevel::Debug => "DEBUG",
        };
        match level {
            LogLevel::Error => tracing::error!(code = code.as_deref(), "{}", message),
            LogLevel::Warning => tracing::warn!(code = code.as_deref(), "{}", message),
            LogLevel::Info => tracing::info!(code = code.as_deref(), "{}", message),
            LogLevel::Debug => tracing::debug!(code = code.as_deref(), "{}", message),
        }
        if let Some(writer) = &self.disk_writer {
            let line = match code {
                Some(c) => format!("{} [{level_label}] [{c}] {message}\n", entry.timestamp),
                None => format!("{} [{level_label}] {message}\n", entry.timestamp),
            };
            let mut guard = lock_or_recover(writer);
            let _ = guard.write_all(line.as_bytes());
        }
    }

    pub fn info(&self, message: impl Into<String>) {
        self.push(LogLevel::Info, None, message.into());
    }

    pub fn warn(&self, code: Option<&str>, message: impl Into<String>) {
        self.push(LogLevel::Warning, code.map(str::to_string), message.into());
    }

    pub fn error(&self, code: Option<&str>, message: impl Into<String>) {
        self.push(LogLevel::Error, code.map(str::to_string), message.into());
    }

    /// 最近 `limit` 条日志，按 `seq` 降序（最新在前），与前端 `dedupeLogsBySeq` 排序约定一致。
    pub fn recent(&self, limit: u32) -> Vec<LogEntryDto> {
        let n = (limit.min(LOG_MEMORY_CAPACITY as u32)) as usize;
        let ring = lock_or_recover(&self.ring);
        ring.iter()
            .rev()
            .take(n)
            .cloned()
            .collect::<Vec<LogEntryDto>>()
    }

    pub fn clear(&self) {
        lock_or_recover(&self.ring).clear();
        lock_or_recover(&self.pending).clear();
        *lock_or_recover(&self.last_batch_flush) = Instant::now();
    }

    /// 距上次批量推送是否已达到 200ms。
    pub fn batch_interval_elapsed(&self) -> bool {
        lock_or_recover(&self.last_batch_flush).elapsed()
            >= Duration::from_millis(LOG_BATCH_INTERVAL_MS)
    }

    pub fn pending_count(&self) -> usize {
        lock_or_recover(&self.pending).len()
    }

    /// 距离下一次日志批量推送还需等待的微秒数（无待推送项返回 `None`；已满 50 条或超 200ms 返回 `Some(0)`）。
    pub fn next_batch_due_in_micros(&self) -> Option<u64> {
        let pending_len = self.pending_count();
        if pending_len == 0 {
            return None;
        }
        if pending_len >= LOG_BATCH_MAX_ITEMS {
            return Some(0);
        }
        let elapsed_us = lock_or_recover(&self.last_batch_flush)
            .elapsed()
            .as_micros();
        let target_us = (LOG_BATCH_INTERVAL_MS * 1_000) as u128;
        if elapsed_us >= target_us {
            Some(0)
        } else {
            Some((target_us - elapsed_us) as u64)
        }
    }

    /// 取出当前待推送批次并记录推送时间（不丢日志，按 seq 升序输出便于阅读）。
    pub fn drain_batch(&self) -> Vec<LogEntryDto> {
        *lock_or_recover(&self.last_batch_flush) = Instant::now();
        let mut out = std::mem::take(&mut *lock_or_recover(&self.pending));
        out.sort_by_key(|e| e.seq);
        out
    }

    /// 停机收尾：把剩余待推送批次刷入磁盘并等待 `tracing-appender` 工作线程排空。
    pub fn shutdown_flush(&self) {
        let _ = self.drain_batch();
        if let Some(writer) = &self.disk_writer {
            let mut guard = lock_or_recover(writer);
            let _ = guard.flush();
        }
        // 提前 drop WorkerGuard 会阻塞等待落盘线程退出，保证退出后日志完整。
        if let Some(guard) = lock_or_recover(&self.disk_guard).take() {
            drop(guard);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_caps_at_500_and_recent_is_descending() {
        let hub = LogHub::new(None);
        for i in 0..700 {
            hub.info(format!("msg-{i}"));
        }
        assert_eq!(hub.recent(1000).len(), 500);
        let r = hub.recent(100);
        assert_eq!(r.len(), 100);
        assert!(r[0].seq > r[99].seq);
        assert_eq!(r[0].message, "msg-699");
        assert_eq!(hub.recent(0).len(), 0);
        assert!(hub.batch_interval_elapsed() || hub.pending_count() == 700);
        assert_eq!(
            hub.next_batch_due_in_micros(),
            Some(0),
            "满 50 条应立即触发批量推送"
        );
        let drained = hub.drain_batch();
        assert_eq!(drained.len(), 700);
        assert_eq!(hub.pending_count(), 0);
        assert_eq!(hub.next_batch_due_in_micros(), None);
        hub.clear();
        assert!(hub.recent(10).is_empty());
    }

    #[test]
    fn size_rotating_file_keeps_at_most_five_files_under_limit() {
        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("logs");
        let hub = LogHub::new(Some(&log_dir));
        // 每条 ~1 KiB，写 6 万条（约 60 MiB）会多次触发 5 MiB 滚动并清理最旧文件。
        let chunk = "x".repeat(1000);
        for _ in 0..60_000 {
            hub.info(chunk.clone());
        }
        hub.shutdown_flush();
        let files: Vec<_> = std::fs::read_dir(&log_dir).unwrap().flatten().collect();
        assert!(
            files.len() <= DISK_LOG_MAX_FILES,
            "滚动日志文件数不得超过 {DISK_LOG_MAX_FILES}，实际 {}",
            files.len()
        );
        assert!(!files.is_empty());
        for f in files {
            let size = f.metadata().unwrap().len();
            assert!(
                size <= DISK_LOG_MAX_BYTES + 4096,
                "单文件大小 {} 超限",
                size
            );
        }
    }
}
