// 强类型 IPC 客户端与传输层抽象（阶段 0 冻结接口形状；阶段 2 无需改页面调用即可切真实后端）。
//
// 传输选择规则：
// - 在 Tauri WebView2 内（存在 `window.__TAURI_INTERNALS__`）自动使用 `@tauri-apps/api` 的 invoke/listen；
// - 在纯浏览器 `vite dev`（Agent F 阶段 1 自测）中使用 `mock.ts` 的内存 Mock 传输；
// - 也可通过 `setIpcTransport()` 显式覆盖（例如单元测试注入自定义 Mock）。

import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import type {
  CommandArgs,
  CommandName,
  CommandResult,
  EngineEventName,
  EventPayload,
  ApiError,
} from "../types/api";
import { createMockTransport } from "./mock";

export type UnlistenFn = () => void;

export interface IpcTransport {
  invoke<C extends CommandName>(command: C, args: CommandArgs<C>): Promise<CommandResult<C>>;
  listen<E extends EngineEventName>(
    event: E,
    handler: (payload: EventPayload<E>) => void,
  ): Promise<UnlistenFn>;
}

/** 携带 `ApiError` 结构化字段的 Error 子类，便于 `instanceof Error` 与 `err.code` 同时使用。 */
export class ApiRequestError extends Error {
  readonly code: string;
  readonly details?: unknown;

  constructor(code: string, message: string, details?: unknown) {
    super(message);
    this.name = "ApiRequestError";
    this.code = code;
    this.details = details;
  }

  toApiError(): ApiError {
    const out: ApiError = { code: this.code, message: this.message };
    if (this.details !== undefined) out.details = this.details;
    return out;
  }
}

/** 将任意来源异常统一归一为 `ApiError`（Toast / 内联错误展示直接取 `.message` 与 `.code`）。 */
export function toApiError(err: unknown): ApiError {
  if (err instanceof ApiRequestError) return err.toApiError();
  if (typeof err === "object" && err !== null) {
    const rec = err as Record<string, unknown>;
    if (typeof rec.code === "string" && typeof rec.message === "string") {
      const out: ApiError = { code: rec.code, message: rec.message };
      if (rec.details !== undefined) out.details = rec.details;
      return out;
    }
    if (typeof rec.message === "string") {
      return { code: "UNKNOWN_ERROR", message: rec.message };
    }
  }
  if (typeof err === "string") return { code: "UNKNOWN_ERROR", message: err };
  return { code: "UNKNOWN_ERROR", message: String(err) };
}

export const tauriTransport: IpcTransport = {
  async invoke<C extends CommandName>(
    command: C,
    args: CommandArgs<C>,
  ): Promise<CommandResult<C>> {
    try {
      return (await tauriInvoke(command, args as Record<string, unknown>)) as CommandResult<C>;
    } catch (e) {
      const apiErr = toApiError(e);
      throw new ApiRequestError(apiErr.code, apiErr.message, apiErr.details);
    }
  },

  async listen<E extends EngineEventName>(
    event: E,
    handler: (payload: EventPayload<E>) => void,
  ): Promise<UnlistenFn> {
    const unlisten = await tauriListen<unknown>(event, (ev) => {
      handler(ev.payload as EventPayload<E>);
    });
    return unlisten;
  },
};

function detectDefaultTransport(): IpcTransport {
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    return tauriTransport;
  }
  return createMockTransport();
}

let currentTransport: IpcTransport = detectDefaultTransport();

export function setIpcTransport(transport: IpcTransport): void {
  currentTransport = transport;
}

export function getIpcTransport(): IpcTransport {
  return currentTransport;
}

export function invokeCommand<C extends CommandName>(
  command: C,
  args: CommandArgs<C>,
): Promise<CommandResult<C>> {
  return currentTransport.invoke(command, args);
}

export function listenEvent<E extends EngineEventName>(
  event: E,
  handler: (payload: EventPayload<E>) => void,
): Promise<UnlistenFn> {
  return currentTransport.listen(event, handler);
}

export const api = {
  invoke: invokeCommand,
  listen: listenEvent,
  toApiError,
};
