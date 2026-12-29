import type { LogEntryDto } from "../types/api";

export interface TimerAdapter {
  setTimeout: (callback: () => void, ms: number) => unknown;
  clearTimeout: (handle: unknown) => void;
  now: () => number;
}

const defaultTimers: TimerAdapter = {
  setTimeout: (cb, ms) => setTimeout(cb, ms),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  now: () => Date.now(),
};

/**
 * 节流合并器（leading + trailing，最多每 intervalMs 输出一次最新聚合值）。
 * 适用于 `engine://tasks-changed` 的 10Hz（100ms）UI 合并刷新。
 */
export class ThrottleMerger<T> {
  private readonly intervalMs: number;
  private readonly flushFn: (value: T) => void;
  private readonly timers: TimerAdapter;
  private pendingValue: T | undefined;
  private hasPending = false;
  private timerHandle: unknown = null;
  private lastFlushAt = Number.NEGATIVE_INFINITY;
  private disposed = false;

  constructor(intervalMs: number, flushFn: (value: T) => void, timers: TimerAdapter = defaultTimers) {
    this.intervalMs = Math.max(1, intervalMs);
    this.flushFn = flushFn;
    this.timers = timers;
  }

  push(value: T): void {
    if (this.disposed) return;
    this.pendingValue = value;
    this.hasPending = true;
    if (this.timerHandle !== null) return;

    const now = this.timers.now();
    const elapsed = now - this.lastFlushAt;
    if (elapsed >= this.intervalMs) {
      this.doFlush();
    } else {
      this.timerHandle = this.timers.setTimeout(() => {
        this.timerHandle = null;
        this.doFlush();
      }, Math.max(0, this.intervalMs - elapsed));
    }
  }

  flushNow(): void {
    if (this.disposed) return;
    if (this.timerHandle !== null) {
      this.timers.clearTimeout(this.timerHandle);
      this.timerHandle = null;
    }
    this.doFlush();
  }

  cancel(): void {
    if (this.timerHandle !== null) {
      this.timers.clearTimeout(this.timerHandle);
      this.timerHandle = null;
    }
    this.hasPending = false;
    this.pendingValue = undefined;
  }

  dispose(): void {
    this.cancel();
    this.disposed = true;
  }

  private doFlush(): void {
    if (this.disposed || !this.hasPending) return;
    const value = this.pendingValue as T;
    this.hasPending = false;
    this.pendingValue = undefined;
    this.lastFlushAt = this.timers.now();
    this.flushFn(value);
  }
}

/**
 * 按 `seq` 去重合并日志，按 seq 降序（最新在前），最多保留 maxItems 条。
 */
export function dedupeLogsBySeq(
  existing: readonly LogEntryDto[],
  incoming: readonly LogEntryDto[],
  maxItems = 500,
): LogEntryDto[] {
  const map = new Map<number, LogEntryDto>();
  for (const item of existing) map.set(item.seq, item);
  for (const item of incoming) map.set(item.seq, item);
  return [...map.values()]
    .sort((a, b) => b.seq - a.seq)
    .slice(0, Math.max(0, maxItems));
}

/**
 * 有界前插队列（最新在前，最多保留 maxItems 条），用于自检离散事件。
 */
export function pushBoundedFront<T>(list: readonly T[], item: T, maxItems: number): T[] {
  if (maxItems <= 0) return [];
  const next = [item, ...list];
  return next.length > maxItems ? next.slice(0, maxItems) : next;
}
