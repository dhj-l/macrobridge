// 方案页「按键识别模式」纯逻辑模块（不依赖 Vue / DOM 运行时，可直接被 node:test 导入测试）。
//
// 行为约定：
// - 仅当「active 且页面可见且窗口聚焦」时才发送心跳续期（后端 20 秒未收到心跳自动关闭兜底）；
// - 失焦/隐藏时立即 stop（清心跳定时器并调用 setEnabled(false)），绝不在后台继续续期或在后台启动；
// - stop() 幂等；start 尚未完成就 stop 时以最后意图为准，绝不残留幽灵心跳定时器；
// - 外部方案/总开关/急停事件触发时关闭页面开关且不自动重开（需手动重新开启）；
// - contextmenu 守卫：开启期间拦截方案配置页根容器右键菜单，关闭或卸载立即恢复。

export const MOUSE_IDENT_HEARTBEAT_MS = 5000;
export const IDENT_FOREGROUND_NOT_ACTIVE = "IDENT_FOREGROUND_NOT_ACTIVE";

export interface MouseIdentificationLifecycleDeps {
  /** 调用后端 `set_mouse_identification_mode({ enabled })`。 */
  setEnabled: (enabled: boolean) => Promise<unknown>;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (id: unknown) => void;
  heartbeatMs?: number;
  onError?: (error: unknown) => void;
  /** `setEnabled(true)` 抛错或返回未生效结果时触发（在清理 active 与心跳之后、onError 之后调用）。 */
  onEnableFailed?: (error: unknown) => void;
}

function isEnableEffectiveResult(result: unknown): boolean {
  if (result === false) return false;
  if (typeof result === "object" && result !== null) {
    const rec = result as Record<string, unknown>;
    if (rec.enabled === false || rec.active === false) return false;
  }
  return true;
}

function foregroundNotActiveError(): { code: string; message: string } {
  return {
    code: IDENT_FOREGROUND_NOT_ACTIVE,
    message: "主窗口未处于系统前台，已保持默认鼠标行为",
  };
}

function extractErrorCode(error: unknown): string | null {
  if (typeof error === "object" && error !== null) {
    const code = (error as Record<string, unknown>).code;
    if (typeof code === "string") return code;
  }
  return null;
}

function extractErrorMessage(error: unknown): string {
  if (typeof error === "object" && error !== null) {
    const message = (error as Record<string, unknown>).message;
    if (typeof message === "string" && message) return message;
  }
  if (error instanceof Error) return error.message;
  return String(error);
}

function enableFailureNotice(error: unknown): string {
  if (extractErrorCode(error) === IDENT_FOREGROUND_NOT_ACTIVE) {
    return "主窗口未处于系统前台，已保持默认鼠标行为";
  }
  return `按键识别模式未能开启：${extractErrorMessage(error)}`;
}

export interface MouseIdentificationLifecycle {
  start(): Promise<void>;
  stop(): Promise<void>;
  /**
   * 在仍 active 且前台允许时立即重新发送 setEnabled(true) 并重置心跳周期：
   * 用于后端因“暂停宏触发以便安全识别”按钮关闭总开关而顺带关闭识别后，无闪烁地重新声明识别模式。
   */
  reassert(): Promise<void>;
  setFocused(focused: boolean): void;
  setVisible(visible: boolean): void;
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
  let focused = true;
  let visible = true;

  function foregroundAllowed(): boolean {
    return focused && visible;
  }

  function clearHeartbeat(): void {
    if (timer !== null && timer !== undefined) {
      clearTimer(timer);
      timer = null;
    }
  }

  function failEnableAttempt(myGeneration: number, error: unknown): void {
    if (myGeneration !== generation) return;
    active = false;
    generation += 1;
    clearHeartbeat();
    deps.onError?.(error);
    deps.onEnableFailed?.(error);
  }

  function scheduleHeartbeat(myGeneration: number): void {
    clearHeartbeat();
    timer = setTimer(() => {
      timer = null;
      if (!active || myGeneration !== generation || !foregroundAllowed()) return;
      // 每 5 秒续期一次：重复调用 enabled=true 会刷新后端心跳（幂等）。
      // 续期被拒（如失去系统前台）时立即回落 active=false 并停止心跳，避免定时器错误刷屏。
      void Promise.resolve()
        .then(() => deps.setEnabled(true))
        .then(
          (result) => {
            if (myGeneration !== generation) return;
            if (!isEnableEffectiveResult(result)) {
              failEnableAttempt(myGeneration, foregroundNotActiveError());
            }
          },
          (error) => {
            failEnableAttempt(myGeneration, error);
          },
        );
      scheduleHeartbeat(myGeneration);
    }, heartbeatMs);
  }

  async function start(): Promise<void> {
    if (active || !foregroundAllowed()) return;
    active = true;
    const myGeneration = ++generation;
    scheduleHeartbeat(myGeneration);
    try {
      const result = await deps.setEnabled(true);
      if (!isEnableEffectiveResult(result)) {
        failEnableAttempt(myGeneration, foregroundNotActiveError());
      }
    } catch (error) {
      failEnableAttempt(myGeneration, error);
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

  async function reassert(): Promise<void> {
    if (!active || !foregroundAllowed()) return;
    const myGeneration = generation;
    scheduleHeartbeat(myGeneration);
    try {
      const result = await deps.setEnabled(true);
      if (!isEnableEffectiveResult(result)) {
        failEnableAttempt(myGeneration, foregroundNotActiveError());
      }
    } catch (error) {
      failEnableAttempt(myGeneration, error);
    }
  }

  function setFocused(on: boolean): void {
    if (focused === on) return;
    focused = on;
    if (!on && active) void stop();
  }

  function setVisible(on: boolean): void {
    if (visible === on) return;
    visible = on;
    if (!on && active) void stop();
  }

  return {
    start,
    stop,
    reassert,
    setFocused,
    setVisible,
    isActive: () => active,
    isHeartbeatScheduled: () => timer !== null,
  };
}

export interface MouseIdentificationState {
  /** 页面开关「屏蔽鼠标默认行为（仅识别按键）」当前是否为开。 */
  userEnabled: boolean;
  /** 是否真正向后台开启了识别模式并维持心跳。 */
  active: boolean;
  /** 因窗口失焦/不可见而暂停（开关仍为开，回到前台会自动恢复）。 */
  paused: boolean;
  /** 外部自动关闭等非侵入提示文案（空串表示无）。 */
  notice: string;
}

export interface MouseIdentificationControllerDeps extends MouseIdentificationLifecycleDeps {
  onChange?: (state: MouseIdentificationState) => void;
  initialFocused?: boolean;
  initialVisible?: boolean;
}

export interface MouseIdentificationController {
  setPageEnabled(enabled: boolean): Promise<void>;
  setUserEnabled(enabled: boolean): Promise<void>;
  setWindowForeground(focused: boolean, visible: boolean): void;
  notifyProfileChanged(): void;
  notifyMasterChanged(): void;
  notifyEmergencyStopped(): void;
  /** 页面/开关/前台/可见仍满足时立即重新开启识别并重置心跳（用于按钮关闭总开关后的兜底恢复）。 */
  reassert(): Promise<void>;
  dispose(): Promise<void>;
  state(): MouseIdentificationState;
}

/**
 * 组件与 store 的纯逻辑协调器：
 * - 只有「页面高亮开 + 页面识别开关开 + 窗口聚焦 + 文档可见」全部满足才真正 enable 心跳；
 * - 失焦/隐藏立即 stop（放弃后台续期），重新聚焦/可见且开关仍为开时自动恢复；
 * - 外部方案切换/总开关切换/急停立即关闭开关并停止心跳，绝不自动重开；手动重新打开才恢复。
 */
export function createMouseIdentificationController(
  deps: MouseIdentificationControllerDeps,
): MouseIdentificationController {
  let pageEnabled = false;
  let userEnabled = true;
  let focused = deps.initialFocused ?? true;
  let visible = deps.initialVisible ?? true;
  let notice = "";
  let disposed = false;

  const lifecycle = createMouseIdentificationLifecycle({
    ...deps,
    onEnableFailed: (error) => {
      deps.onEnableFailed?.(error);
      if (disposed) return;
      userEnabled = false;
      notice = enableFailureNotice(error);
      emit();
    },
  });

  function computeState(): MouseIdentificationState {
    return {
      userEnabled,
      active: lifecycle.isActive(),
      paused: pageEnabled && userEnabled && !(focused && visible),
      notice,
    };
  }

  function emit(): void {
    deps.onChange?.(computeState());
  }

  function reconcile(): Promise<void> {
    if (disposed) {
      if (lifecycle.isActive()) {
        const pending = lifecycle.stop();
        emit();
        return pending.then(() => emit());
      }
      emit();
      return Promise.resolve();
    }
    lifecycle.setFocused(focused);
    lifecycle.setVisible(visible);
    const want = pageEnabled && userEnabled && focused && visible;
    if (want) {
      if (!lifecycle.isActive()) {
        const pending = lifecycle.start();
        emit();
        return pending.then(() => emit());
      }
      emit();
      return Promise.resolve();
    }
    if (lifecycle.isActive()) {
      const pending = lifecycle.stop();
      emit();
      return pending.then(() => emit());
    }
    emit();
    return Promise.resolve();
  }

  async function setPageEnabled(enabled: boolean): Promise<void> {
    pageEnabled = enabled;
    userEnabled = enabled ? true : false;
    notice = "";
    await reconcile();
  }

  async function setUserEnabled(enabled: boolean): Promise<void> {
    if (userEnabled === enabled) {
      if (enabled && notice) {
        notice = "";
        await reconcile();
      }
      return;
    }
    userEnabled = enabled;
    if (enabled) notice = "";
    await reconcile();
  }

  function setWindowForeground(focusedNow: boolean, visibleNow: boolean): void {
    focused = focusedNow;
    visible = visibleNow;
    void reconcile();
  }

  function autoDisable(reason: string): void {
    if (disposed || !userEnabled) return;
    userEnabled = false;
    notice = `检测到${reason}，已自动关闭按键识别模式；需要时请手动重新开启`;
    void reconcile();
  }

  async function reassert(): Promise<void> {
    if (disposed) return;
    const want = pageEnabled && userEnabled && focused && visible;
    if (!want) return;
    if (!lifecycle.isActive()) {
      await reconcile();
      return;
    }
    await lifecycle.reassert();
    emit();
  }

  async function dispose(): Promise<void> {
    if (disposed) return;
    disposed = true;
    pageEnabled = false;
    userEnabled = false;
    notice = "";
    const pending = lifecycle.isActive() ? lifecycle.stop() : Promise.resolve();
    emit();
    await pending;
    try {
      await deps.setEnabled(false);
    } catch (error) {
      deps.onError?.(error);
    }
    emit();
  }

  return {
    setPageEnabled,
    setUserEnabled,
    setWindowForeground,
    notifyProfileChanged: () => autoDisable("方案切换"),
    notifyMasterChanged: () => autoDisable("总开关变化"),
    notifyEmergencyStopped: () => autoDisable("急停"),
    reassert,
    dispose,
    state: computeState,
  };
}

export interface MasterPauseCoordinatorDeps {
  /** 调用后端把总开关暂时关掉（通常为 engineStore.setMasterEnabled(false)）。 */
  setMasterEnabled: (enabled: boolean) => Promise<unknown>;
  /** 总开关关闭成功后立即重新声明识别模式并重置心跳（通常为 identController.reassert()）。 */
  reassertIdentification: () => Promise<void>;
}

export interface MasterPauseCoordinator {
  /** 本流程是否为“页面按钮发起的总开关关闭”；期间应跳过外部 notifyMasterChanged。 */
  isInternalPause(): boolean;
  /**
   * 判断一次 masterEnabled 变化是否应作为外部总开关切换关闭识别：
   * - 总开关变为 true 时照旧清理内部标记；
   * - 按钮内部关闭（false 且标记为真）不触发外部关闭；
   * - 其余真实变化全部返回 true。
   */
  shouldPropagateMasterChange(next: boolean, prev: boolean | undefined): boolean;
  /** 按钮点击流程：设置内部标记 → 关闭总开关 → 重新声明识别；失败时复位标记并抛出原错误。 */
  pauseForRecognition(): Promise<void>;
  isRunning(): boolean;
}

/**
 * 「暂时暂停宏触发以便安全识别」按钮协调器（纯逻辑，可被 node:test 直接测试）。
 * 关键保证：按钮导致的总开关关闭不会触发外部 `notifyMasterChanged`，成功后立即 reassert 识别模式；
 * 失败/中断时内部标记必定复位，不会误伤之后其他来源的总开关切换。
 */
export function createMasterPauseCoordinator(
  deps: MasterPauseCoordinatorDeps,
): MasterPauseCoordinator {
  let running = false;
  let internalPause = false;

  function shouldPropagateMasterChange(
    next: boolean,
    prev: boolean | undefined,
  ): boolean {
    if (next === true) internalPause = false;
    if (prev === undefined || next === prev) return false;
    if (next === false && internalPause) return false;
    return true;
  }

  async function pauseForRecognition(): Promise<void> {
    if (running) return;
    running = true;
    internalPause = true;
    try {
      await deps.setMasterEnabled(false);
      await deps.reassertIdentification();
    } catch (error) {
      internalPause = false;
      throw error;
    } finally {
      running = false;
      internalPause = false;
    }
  }

  return {
    isInternalPause: () => internalPause,
    isRunning: () => running,
    shouldPropagateMasterChange,
    pauseForRecognition,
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
