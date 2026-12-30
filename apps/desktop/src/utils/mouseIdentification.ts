// 方案页「按键识别模式」纯逻辑模块（不依赖 Vue / DOM 运行时，可直接被 node:test 导入测试）。
//
// 行为约定：
// - 开启后每 5 秒调用一次 setEnabled(true) 续期后端心跳（后端 20 秒未收到心跳自动关闭兜底）；
// - stop() 先清心跳定时器再调用 setEnabled(false)，重复调用幂等；
// - start 尚未完成就 stop 时以最后意图为准，绝不残留幽灵心跳定时器；
// - contextmenu 守卫：开启期间拦截方案配置页根容器右键菜单，关闭或卸载立即恢复。

export const MOUSE_IDENT_HEARTBEAT_MS = 5000;

export interface MouseIdentificationLifecycleDeps {
  /** 调用后端 `set_mouse_identification_mode({ enabled })`。 */
  setEnabled: (enabled: boolean) => Promise<unknown>;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (id: unknown) => void;
  heartbeatMs?: number;
  onError?: (error: unknown) => void;
}

export interface MouseIdentificationLifecycle {
  start(): Promise<void>;
  stop(): Promise<void>;
  isActive(): boolean;
  isHeartbeatScheduled(): boolean;
}

export function createMouseIdentificationLifecycle(
  deps: MouseIdentificationLifecycleDeps,
): MouseIdentificationLifecycle {
  const heartbeatMs = deps.heartbeatMs ?? MOUSE_IDENT_HEARTBEAT_MS;
  const setTimer =
    deps.setTimer ?? ((fn, ms) => globalThis.setTimeout(fn, ms) as unknown);
  const clearTimer =
    deps.clearTimer ??
    ((id) => globalThis.clearTimeout(id as ReturnType<typeof setTimeout>));

  let active = false;
  let generation = 0;
  let timer: unknown | null = null;

  function clearHeartbeat(): void {
    if (timer !== null && timer !== undefined) {
      clearTimer(timer);
      timer = null;
    }
  }

  function scheduleHeartbeat(myGeneration: number): void {
    clearHeartbeat();
    timer = setTimer(() => {
      timer = null;
      if (!active || myGeneration !== generation) return;
      // 每 5 秒续期一次：重复调用 enabled=true 会刷新后端心跳（幂等）。
      void Promise.resolve()
        .then(() => deps.setEnabled(true))
        .catch((error) => deps.onError?.(error));
      scheduleHeartbeat(myGeneration);
    }, heartbeatMs);
  }

  async function start(): Promise<void> {
    if (active) return;
    active = true;
    const myGeneration = ++generation;
    scheduleHeartbeat(myGeneration);
    try {
      await deps.setEnabled(true);
    } catch (error) {
      if (active && myGeneration === generation) {
        active = false;
        generation += 1;
        clearHeartbeat();
      }
      deps.onError?.(error);
    }
  }

  async function stop(): Promise<void> {
    if (!active) return;
    active = false;
    generation += 1;
    clearHeartbeat();
    try {
      await deps.setEnabled(false);
    } catch (error) {
      deps.onError?.(error);
    }
  }

  return {
    start,
    stop,
    isActive: () => active,
    isHeartbeatScheduled: () => timer !== null,
  };
}

export interface ContextMenuEventLike {
  preventDefault(): void;
}

export interface ContextMenuTargetLike {
  addEventListener(
    type: "contextmenu",
    listener: (event: ContextMenuEventLike) => void,
  ): void;
  removeEventListener(
    type: "contextmenu",
    listener: (event: ContextMenuEventLike) => void,
  ): void;
}

/**
 * 在目标元素上挂载 `contextmenu` 守卫：仅当 `isActive()` 为真时调用 `preventDefault()`；
 * 返回的清理函数会立即移除监听（关闭开关或离开页面时恢复系统默认右键菜单）。
 */
export function attachContextMenuGuard(
  target: ContextMenuTargetLike,
  isActive: () => boolean,
): () => void {
  const listener = (event: ContextMenuEventLike) => {
    if (isActive()) event.preventDefault();
  };
  target.addEventListener("contextmenu", listener);
  let disposed = false;
  return () => {
    if (disposed) return;
    disposed = true;
    target.removeEventListener("contextmenu", listener);
  };
}
