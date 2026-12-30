// 鼠标按键位置实时高亮的纯逻辑模块（不依赖 Vue / DOM，可直接被 node:test 导入测试）。
//
// 关键行为：
// - 5 个标准槽位（Left / Right / Middle / X1 / X2）各自独立管理按下/高亮状态与定时器；
// - 最短可见高亮时长 220ms：极短点击（如按下后 20ms 松开）也要让肉眼看见；
// - 长按松开后若已亮满 220ms 则立即熄灭，不多拖时间；
// - 同一键连点、不同键交叉按下松开互不覆盖，组件卸载时 dispose 清理全部定时器。

import type { PhysicalMouseButton } from "../types/api";

export const KEY_FLASH_MIN_VISIBLE_MS = 220;

export type KeyFlashButton = "Left" | "Right" | "Middle" | "X1" | "X2";

export const KEY_FLASH_BUTTONS: readonly KeyFlashButton[] = [
  "Left",
  "Right",
  "Middle",
  "X2",
  "X1",
];

export const KEY_FLASH_BUTTON_LABELS: Record<KeyFlashButton, string> = {
  Left: "左键",
  Right: "右键",
  Middle: "中键",
  X2: "X2（前进侧键）",
  X1: "X1（后退侧键）",
};

export function isKeyFlashButton(value: unknown): value is KeyFlashButton {
  return (
    value === "Left" ||
    value === "Right" ||
    value === "Middle" ||
    value === "X1" ||
    value === "X2"
  );
}

export function keyFlashButtonLabel(button: KeyFlashButton): string {
  return KEY_FLASH_BUTTON_LABELS[button];
}

export type KeyFlashRecord<T> = Record<KeyFlashButton, T>;

export function createKeyFlashRecord<T>(initial: T): KeyFlashRecord<T> {
  return {
    Left: initial,
    Right: initial,
    Middle: initial,
    X1: initial,
    X2: initial,
  };
}

export interface KeyFlashSnapshot {
  pressed: KeyFlashRecord<boolean>;
  highlighted: KeyFlashRecord<boolean>;
}

export function createEmptyKeyFlashSnapshot(): KeyFlashSnapshot {
  return {
    pressed: createKeyFlashRecord(false),
    highlighted: createKeyFlashRecord(false),
  };
}

export interface KeyFlashControllerOptions {
  /** 最短可见高亮毫秒数，默认 220。 */
  minVisibleMs?: number;
  /** 当前时间（毫秒），默认 Date.now，测试可注入假时钟。 */
  now?: () => number;
  /** 定时器实现，默认 globalThis.setTimeout，测试可注入假调度器。 */
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (id: unknown) => void;
  /** 状态变化回调：snapshot 为变化后的完整快照，changedButtons 为本次状态发生变化的按键。 */
  onChange?: (snapshot: KeyFlashSnapshot, changedButtons: KeyFlashButton[]) => void;
}

export class KeyFlashController {
  private readonly minVisibleMs: number;
  private readonly now: () => number;
  private readonly setTimer: (fn: () => void, ms: number) => unknown;
  private readonly clearTimer: (id: unknown) => void;
  private readonly onChange?: (
    snapshot: KeyFlashSnapshot,
    changedButtons: KeyFlashButton[],
  ) => void;

  private pressed: KeyFlashRecord<boolean> = createKeyFlashRecord(false);
  private highlighted: KeyFlashRecord<boolean> = createKeyFlashRecord(false);
  private downAt: KeyFlashRecord<number | null> = createKeyFlashRecord<number | null>(null);
  private timers: KeyFlashRecord<unknown | null> = createKeyFlashRecord<unknown | null>(null);
  private disposed = false;

  constructor(options: KeyFlashControllerOptions = {}) {
    this.minVisibleMs = options.minVisibleMs ?? KEY_FLASH_MIN_VISIBLE_MS;
    this.now = options.now ?? (() => Date.now());
    this.setTimer =
      options.setTimer ??
      ((fn, ms) => globalThis.setTimeout(fn, ms) as unknown);
    this.clearTimer =
      options.clearTimer ??
      ((id) => globalThis.clearTimeout(id as ReturnType<typeof setTimeout>));
    this.onChange = options.onChange;
  }

  snapshot(): KeyFlashSnapshot {
    return {
      pressed: { ...this.pressed },
      highlighted: { ...this.highlighted },
    };
  }

  isPressed(button: KeyFlashButton): boolean {
    return this.pressed[button];
  }

  isHighlighted(button: KeyFlashButton): boolean {
    return this.highlighted[button];
  }

  /**
   * 处理一次物理鼠标按下/松开：
   * - Down：清掉该键旧定时器，立即点亮并记录开始时间；
   * - Up：按 max(0, 220 - 已亮时长) 决定立即熄灭或延迟熄灭。
   */
  handleButton(button: KeyFlashButton, isDown: boolean): void {
    if (this.disposed) return;
    const changed: KeyFlashButton[] = [];
    const markChanged = () => {
      if (!changed.includes(button)) changed.push(button);
    };

    if (isDown) {
      this.clearButtonTimer(button);
      if (!this.pressed[button]) {
        this.pressed[button] = true;
        markChanged();
      }
      if (!this.highlighted[button]) {
        this.highlighted[button] = true;
        markChanged();
      }
      // 每次按下都重新计时，避免上一次松开的延时熄灭定时器误关本次高亮。
      this.downAt[button] = this.now();
    } else {
      if (this.pressed[button]) {
        this.pressed[button] = false;
        markChanged();
      }
      if (this.highlighted[button]) {
        const startedAt = this.downAt[button] ?? this.now();
        const elapsed = Math.max(0, this.now() - startedAt);
        const remaining = Math.max(0, this.minVisibleMs - elapsed);
        this.clearButtonTimer(button);
        if (remaining <= 0) {
          this.highlighted[button] = false;
          this.downAt[button] = null;
          markChanged();
        } else {
          this.timers[button] = this.setTimer(() => {
            this.timers[button] = null;
            this.downAt[button] = null;
            if (this.highlighted[button]) {
              this.highlighted[button] = false;
              this.emit([button]);
            }
          }, remaining);
        }
      }
    }
    if (changed.length > 0) this.emit(changed);
  }

  /** 清空所有按键状态与定时器（例如关闭高亮开关时）。 */
  reset(): void {
    for (const button of KEY_FLASH_BUTTONS) {
      this.clearButtonTimer(button);
      this.downAt[button] = null;
      this.pressed[button] = false;
      this.highlighted[button] = false;
    }
  }

  /** 组件卸载时调用：清理全部定时器并停止后续事件处理。 */
  dispose(): void {
    this.reset();
    this.disposed = true;
  }

  private clearButtonTimer(button: KeyFlashButton): void {
    const id = this.timers[button];
    if (id !== null && id !== undefined) {
      this.clearTimer(id);
      this.timers[button] = null;
    }
  }

  private emit(changedButtons: KeyFlashButton[]): void {
    this.onChange?.(this.snapshot(), changedButtons);
  }
}

export interface KeyFlashEventLike {
  kind?: string | null;
  button?: PhysicalMouseButton | null;
  isInjected?: boolean | null;
  isSelfInjected?: boolean | null;
}

export interface KeyFlashDispatchResult {
  handled: boolean;
  button?: KeyFlashButton;
  isDown?: boolean;
}

/**
 * 默认事件过滤规则：只响应非注入（且非自有注入）的真实物理鼠标按下/松开事件；
 * 鼠标滚轮、键盘事件、isSelfInjected=true、isInjected=true 一律不触发高亮。
 */
export function isKeyFlashHighlightEvent(
  ev: KeyFlashEventLike | null | undefined,
): boolean {
  if (!ev) return false;
  if (ev.kind !== "mouseDown" && ev.kind !== "mouseUp") return false;
  if (!isKeyFlashButton(ev.button)) return false;
  if (ev.isSelfInjected === true || ev.isInjected === true) return false;
  return true;
}

export function applyKeyFlashEvent(
  controller: KeyFlashController,
  ev: KeyFlashEventLike | null | undefined,
): KeyFlashDispatchResult {
  if (!isKeyFlashHighlightEvent(ev)) return { handled: false };
  const button = ev!.button as KeyFlashButton;
  const isDown = ev!.kind === "mouseDown";
  controller.handleButton(button, isDown);
  return { handled: true, button, isDown };
}

export interface KeyFlashLifecycleDeps {
  /** 调用后端 `set_key_flash_enabled({ enabled })`。 */
  setEnabled: (enabled: boolean) => Promise<unknown>;
  /** 订阅 `engine://key-flash`，返回取消订阅函数。 */
  listen: (handler: (ev: KeyFlashEventLike) => void) => Promise<() => void>;
  /** 收到事件时回调（由调用方再经默认过滤规则处理）。 */
  onEvent: (ev: KeyFlashEventLike) => void;
  onError?: (error: unknown) => void;
}

export interface KeyFlashLifecycle {
  start(): Promise<void>;
  stop(): Promise<void>;
  isActive(): boolean;
}

/**
 * 组件生命周期辅助：
 * - `start()` 先订阅事件再开启后端推送；
 * - `stop()` 先取消订阅再调用 `set_key_flash_enabled(false)`；
 * - 重复 start/stop 幂等；start 尚未完成就 stop 时以最后意图为准，绝不留后台幽灵订阅。
 */
export function createKeyFlashLifecycle(deps: KeyFlashLifecycleDeps): KeyFlashLifecycle {
  let active = false;
  let generation = 0;
  let unlisten: (() => void) | null = null;

  async function start(): Promise<void> {
    if (active) return;
    active = true;
    const myGeneration = ++generation;
    try {
      const off = await deps.listen((ev) => {
        if (active && myGeneration === generation) deps.onEvent(ev);
      });
      if (!active || myGeneration !== generation) {
        off();
        return;
      }
      unlisten = off;
      await deps.setEnabled(true);
    } catch (error) {
      if (active && myGeneration === generation) {
        active = false;
        const off = unlisten;
        unlisten = null;
        try {
          off?.();
        } catch {
          // 忽略取消订阅异常
        }
      }
      deps.onError?.(error);
    }
  }

  async function stop(): Promise<void> {
    if (!active) return;
    active = false;
    generation += 1;
    const off = unlisten;
    unlisten = null;
    try {
      off?.();
    } finally {
      try {
        await deps.setEnabled(false);
      } catch (error) {
        deps.onError?.(error);
      }
    }
  }

  return {
    start,
    stop,
    isActive: () => active,
  };
}
