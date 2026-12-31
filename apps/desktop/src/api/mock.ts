// 内存 Mock IPC 传输层（供阶段 1 Agent F 在浏览器中开发自测 4 个页面）。
//
// 注意：本文件属于前端开发辅助 Mock（非冻结契约），Agent F 可在 `apps/desktop/src/` 内扩充 Mock 行为以覆盖交互测试。
// 冻结的是 `src/types/api.ts`；所有 Mock 返回必须满足 `CommandResult<C>` 类型与 `ApiError` 错误形状。
// 真实解析/调度语义以 Rust 后端为准，本 Mock 的简化字符串判断不作为任何兼容性实现依据。

import { ApiRequestError } from "./ipc";
import type {
  AppConfig,
  AppSettings,
  AutoSwitchStatusDto,
  Binding,
  CommandArgs,
  CommandName,
  CommandResult,
  Diagnostic,
  DryRunActionDto,
  DryRunTraceDto,
  EngineEventName,
  EngineStatusDto,
  EventPayload,
  HookStatus,
  InputAction,
  IrNode,
  IrProgram,
  KeyRef,
  LaunchStyle,
  LogEntryDto,
  MacroDetailDto,
  MacroDefinition,
  ParseOptions,
  PhysicalMouseButton,
  PlaybackMode,
  SaveCandidateRequest,
  SaveCandidatesRequest,
  ParseOutcome,
  ParsedMacroCandidate,
  Profile,
  ProfileLayer,
  RecordingPhaseDto,
  RecordingStateDto,
  RecordingSummaryDto,
  RunningTaskDto,
  SelfTestEvent,
  StepSummary,
  TestSessionDto,
  TriggerSpec,
  XmbcConfigCommitResultDto,
  XmbcConfigPreviewDto,
  XmbcPreviewBindingDto,
} from "../types/api";
import type { IpcTransport, UnlistenFn } from "./ipc";
import {
  asciiLower,
  collectLaunchAppPaths,
  externalLaunchPathEquals,
  isExternalLaunchAuthorized,
} from "../utils/externalLaunch";

interface CachedImport {
  macroCount: number;
  macroNames: string[];
  profileName: string;
  bindingCount: number;
}

interface ActiveTaskEntry {
  dto: RunningTaskDto;
  interval: ReturnType<typeof setInterval>;
  timeout: ReturnType<typeof setTimeout>;
}

interface TestSessionEntry {
  dto: TestSessionDto;
  timer?: ReturnType<typeof setTimeout>;
  finishTimer?: ReturnType<typeof setTimeout>;
  taskId?: string;
}

interface MockStore {
  config: AppConfig;
  generation: number;
  emergencyStopped: boolean;
  runState: EngineStatusDto["runState"];
  statusMessage?: string;
  hookStatus: HookStatus;
  isAdmin: boolean;
  logs: LogEntryDto[];
  seq: number;
  importTokens: Map<string, CachedImport>;
  testSessions: Map<string, TestSessionEntry>;
  cancelledRequests: Set<string>;
  selfTestActive: boolean;
  selfTestCleanup: (() => void) | null;
  keyFlashActive: boolean;
  keyFlashCleanup: (() => void) | null;
  keyFlashTimers: Set<ReturnType<typeof setTimeout>>;
  mouseIdentActive: boolean;
  todayTriggerCount: number;
  rateLimitedCount: number;
  selfInjectedFilteredCount: number;
  runningTasks: Map<string, ActiveTaskEntry>;
  autoSwitchLocked: boolean;
  autoSwitchLockUntil?: number;
  autoSwitchForeground?: string;
  autoSwitchMatchedProfileId?: string;
  autoSwitchLastAt?: string;
  xmbcPreviews: Map<string, XmbcConfigPreviewDto>;
  recorder: {
    phase: RecordingPhaseDto;
    startedAt: number;
    countdownEndsAt: number;
    hasRecording: boolean;
    options: { mergeGapMs: number; maxDurationMs: number; maxActions: number; ignoredKeys: string[] };
    summary?: RecordingSummaryDto;
  };
}

type AnyListener = (payload: unknown) => void;

const KNOWN_IR_TYPES = new Set([
  "sequence",
  "key_down",
  "key_up",
  "key_tap",
  "type_text",
  "mouse_down",
  "mouse_up",
  "mouse_click",
  "mouse_move_relative",
  "mouse_move_absolute",
  "mouse_wheel_vertical",
  "mouse_wheel_horizontal",
  "delay_ms",
  "random_delay_ms",
  "repeat_times",
  "launch_app",
  "release_modifiers",
]);

const BS = String.fromCharCode(92);

/** Mock 外部启动路径校验（仅演示浏览器端交互；真实校验在 Rust win-platform/app-service）。 */
function normalizeMockExternalLaunchPath(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const norm = trimmed.replaceAll("/", BS);
  if (norm.length < 7 || norm.length > 1024) return null;
  if (!/^[A-Za-z]:/.test(norm) || norm[2] !== BS) return null;
  const rest = norm.slice(3);
  const segments = rest.split(BS);
  if (segments.some((seg) => seg === "" || seg === "." || seg === "..")) return null;
  const forbidden = ['"', "{", "}", "<", ">", "|", "?", "*", ":"];
  if ([...rest].some((ch) => forbidden.includes(ch) || ch.charCodeAt(0) < 32)) return null;
  const last = segments[segments.length - 1];
  if (!asciiLower(last).endsWith(".exe") || asciiLower(last) === ".exe") return null;
  return norm;
}

const MOUSE_VK: Record<string, number> = {
  Left: 1,
  Right: 2,
  Middle: 4,
  X1: 5,
  X2: 6,
};

function makeId(prefix: string): string {
  return `${prefix}-${crypto.randomUUID()}`;
}

function nowIso(): string {
  return new Date().toISOString();
}

function monoMicros(): number {
  const base = typeof performance !== "undefined" ? performance.now() : Date.now();
  return Math.round(base * 1000);
}

function key(name: string) {
  return { kind: "named" as const, name };
}

function defaultSettings(): AppSettings {
  const combo = (k: string, ctrl = true, alt = true, shift = false) => ({
    ctrl,
    alt,
    shift,
    win: false,
    key: key(k),
  });
  return {
    keyboardMode: "virtualKey",
    clickHoldMs: 10,
    maxConcurrentTasks: 8,
    maxInputEventsPerSecond: 2000,
    ignoreThirdPartyInjectedTriggers: false,
    precisionMode: "balanced",
    launchAtStartup: false,
    restoreMasterStateOnLaunch: false,
    hotkeys: {
      prevProfile: combo("P"),
      nextProfile: combo("N"),
      directProfiles: [combo("1"), combo("2"), combo("3"), null, null, null, null, null, null],
      masterToggle: combo("M"),
      emergencyStop: combo("F12", true, true, true),
    },
    ghubActionButtonMap: ["Left", "Middle", "Right", "X1", "X2"],
    autoSwitch: {
      enabled: true,
      defaultProfileId: "",
      manualLockMinutes: 30,
      foregroundPollMs: 250,
    },
    externalLaunchEnabled: false,
    externalLaunchAllowedPaths: [],
  };
}

function summarizeNodes(steps: IrNode[], depth = 0, prefix = ""): StepSummary[] {
  const out: StepSummary[] = [];
  steps.forEach((n, i) => {
    const path = prefix ? `${prefix}.${i}` : String(i);
    let label: string = n.type;
    if (n.type === "delay_ms") label = `等待 ${n.ms} ms`;
    else if (n.type === "type_text") label = `输入文本（${Array.from(n.text).length} 字符）`;
    else if (n.type === "mouse_down" || n.type === "mouse_up" || n.type === "mouse_click") {
      label = `${n.button} ${n.type}`;
    } else if (n.type === "key_tap" || n.type === "key_down" || n.type === "key_up") {
      label = `${n.type} ${n.key.kind === "named" ? n.key.name : ""}`;
    } else if (n.type === "repeat_times") label = `有限循环 × ${n.count}`;
    else if (n.type === "launch_app") label = `启动外部程序 ${n.path}（${n.style}，需授权）`;
    out.push({ path, depth, label, nodeKind: n.type });
    if (n.type === "sequence") out.push(...summarizeNodes(n.steps, depth + 1, path));
    if (n.type === "repeat_times") out.push(...summarizeNodes(n.steps, depth + 1, path));
  });
  return out;
}

function countNodes(ir: IrNode): number {
  if (ir.type === "sequence" || ir.type === "repeat_times") {
    return 1 + ir.steps.reduce((s, c) => s + countNodes(c), 0);
  }
  return 1;
}

function leafEstimate(ir: IrNode): number {
  if (ir.type === "sequence") return ir.steps.reduce((s, c) => s + leafEstimate(c), 0);
  if (ir.type === "repeat_times") {
    return Math.min(1_000_000, ir.count * ir.steps.reduce((s, c) => s + leafEstimate(c), 0));
  }
  return 1;
}

function seedStore(): MockStore {
  const copySteps: IrNode[] = [
    { type: "key_down", key: key("LCTRL") },
    { type: "key_tap", key: key("C"), holdMs: 10 },
    { type: "key_up", key: key("LCTRL") },
  ];
  const macroCopy: MacroDefinition = {
    id: "macro-copy",
    name: "复制",
    notes: "XMBC {CTRL}C 示例",
    revision: 1,
    irVersion: 1,
    origin: {
      adapterId: "xmbc.simkeys",
      adapterVersion: "1.0.0",
      sourceKind: "xmbc",
      sourceApp: null,
      sourceAppVersion: null,
      sourceHash: "0".repeat(64),
      importedAt: nowIso(),
      downgradeNotes: [],
    },
    triggerHint: { mouseButton: "X1", event: "pressed", playbackMode: "onPress" },
    defaults: { clickHoldMs: 10 },
    program: { irVersion: 1, root: { type: "sequence", steps: copySteps } },
    sourceText: "{CTRL}C",
  };

  const clickSteps: IrNode[] = [
    { type: "mouse_down", button: "Left" },
    { type: "delay_ms", ms: 20 },
    { type: "mouse_up", button: "Left" },
  ];
  const macroClick: MacroDefinition = {
    id: "macro-click",
    name: "左键单击",
    notes: "左键单击示例宏",
    revision: 1,
    irVersion: 1,
    origin: {
      adapterId: "xmbc.simkeys",
      adapterVersion: "1.0.0",
      sourceKind: "xmbc",
      sourceApp: null,
      sourceAppVersion: null,
      sourceHash: "1".repeat(64),
      importedAt: nowIso(),
      downgradeNotes: [],
    },
    triggerHint: { mouseButton: "X1", event: "pressed", playbackMode: "holdRepeat" },
    defaults: { clickHoldMs: 10 },
    program: { irVersion: 1, root: { type: "sequence", steps: clickSteps } },
    sourceText: "{LMBD}{WAITMS:20}{LMBU}",
  };

  const macroText: MacroDefinition = {
    id: "macro-text-demo",
    name: "文本与循环示例",
    notes: "演示步骤编辑嵌套循环、type_text 脱敏显示与 XMBC 不可导出提示（Mock 种子）",
    revision: 1,
    irVersion: 1,
    origin: {
      adapterId: "ghub.lua.static",
      adapterVersion: "1.0.0",
      sourceKind: "ghubLua",
      sourceApp: "G HUB",
      sourceAppVersion: "2024.1",
      sourceHash: "3".repeat(64),
      importedAt: nowIso(),
      downgradeNotes: [],
    },
    triggerHint: { mouseButton: "X2", event: "pressed", playbackMode: "onPress" },
    defaults: { clickHoldMs: 10 },
    program: {
      irVersion: 1,
      root: {
        type: "sequence",
        steps: [
          { type: "type_text", text: "Hello MacroBridge" },
          { type: "delay_ms", ms: 50 },
          {
            type: "repeat_times",
            count: 3,
            steps: [
              { type: "mouse_click", button: "Left", holdMs: 10 },
              { type: "delay_ms", ms: 30 },
            ],
          },
        ],
      },
    },
    sourceText: "PressAndReleaseMouseButton(1)\nSleep(50)\nfor i=1,3 do PressAndReleaseMouseButton(1) Sleep(30) end",
  };

  const x1Bind: Binding = {
    id: "bind-x1",
    trigger: { type: "mouse_button", button: "X1" },
    mode: "onPress",
    blockOriginal: true,
    retriggerPolicy: "ignoreIfRunning",
    repeatIntervalMs: 10,
    intervalIncludesBodyDelay: true,
    macroId: macroCopy.id,
    onPressMacroId: null,
    onReleaseMacroId: null,
  };

  const profiles: Profile[] = [
    {
      id: "profile-office",
      name: "办公方案",
      notes: "默认办公宏方案",
      order: 0,
      bindings: [
        x1Bind,
        {
          id: "bind-kbd-f8",
          trigger: { type: "keyboard_hotkey", ctrl: true, alt: true, shift: false, win: false, key: key("F8") },
          mode: "onPress",
          blockOriginal: true,
          retriggerPolicy: "ignoreIfRunning",
          repeatIntervalMs: 10,
          intervalIncludesBodyDelay: true,
          macroId: macroClick.id,
          onPressMacroId: null,
          onReleaseMacroId: null,
        },
      ],
      createdAt: nowIso(),
      updatedAt: nowIso(),
      autoSwitchRule: { processNames: [], excludePathSubstrings: [] },
      layers: [],
    },
    {
      id: "profile-game",
      name: "单机游戏方案",
      notes: "单击循环示例",
      order: 1,
      bindings: [
        {
          ...x1Bind,
          id: "bind-x1-game",
          mode: "holdRepeat",
          macroId: macroClick.id,
        },
      ],
      createdAt: nowIso(),
      updatedAt: nowIso(),
      autoSwitchRule: { processNames: ["yuanshen.exe"], excludePathSubstrings: [] },
      layers: [],
    },
  ];

  return {
    config: {
      schemaVersion: 1,
      activeProfileId: profiles[0].id,
      masterEnabled: true,
      macros: {
        [macroCopy.id]: macroCopy,
        [macroClick.id]: macroClick,
        [macroText.id]: macroText,
      },
      profiles,
      settings: defaultSettings(),
    },
    generation: 1,
    emergencyStopped: false,
    runState: "paused",
    hookStatus: "normal",
    isAdmin: false,
    logs: [],
    seq: 0,
    importTokens: new Map(),
    testSessions: new Map(),
    cancelledRequests: new Set(),
    selfTestActive: false,
    selfTestCleanup: null,
    keyFlashActive: false,
    keyFlashCleanup: null,
    keyFlashTimers: new Set(),
    mouseIdentActive: false,
    todayTriggerCount: 0,
    rateLimitedCount: 0,
    selfInjectedFilteredCount: 0,
    runningTasks: new Map(),
    autoSwitchLocked: false,
    xmbcPreviews: new Map(),
    recorder: {
      phase: "idle",
      startedAt: 0,
      countdownEndsAt: 0,
      hasRecording: false,
      options: { mergeGapMs: 30, maxDurationMs: 600_000, maxActions: 5_000, ignoredKeys: [] },
    },
  };
}

function isModifierNamed(name: string): string | null {
  switch (name.toUpperCase()) {
    case "LCTRL":
      return "{CTRL}";
    case "RCTRL":
      return "{RCTRL}";
    case "LALT":
      return "{ALT}";
    case "RALT":
      return "{RALT}";
    case "LSHIFT":
      return "{SHIFT}";
    case "RSHIFT":
      return "{RSHIFT}";
    case "LWIN":
      return "{LWIN}";
    case "RWIN":
      return "{RWIN}";
    default:
      return null;
  }
}

function isModifierKey(k: KeyRef): boolean {
  if (k.kind === "named") return isModifierNamed(k.name) !== null;
  if (k.kind === "virtualKey") return [0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0x5b, 0x5c].includes(k.code);
  return false;
}

/**
 * 仅用于 Mock 的简化 XMBC 导出预览（非真实 source-xmbc 导出器），用于演示 Tab C 两种状态。
 */
function mockExportXmbcText(program: IrProgram): { ok: boolean; text: string; diagnostics: Diagnostic[] } {
  const diagnostics: Diagnostic[] = [];
  const keyLabel = (k: KeyRef): string => {
    if (k.kind === "named") {
      const n = k.name.toUpperCase();
      if (/^[A-Z0-9]$/.test(n)) return n;
      const map: Record<string, string> = {
        SPACE: "{SPACE}",
        RETURN: "{RETURN}",
        ESCAPE: "{ESCAPE}",
        TAB: "{TAB}",
        BACKSPACE: "{BACKSPACE}",
      };
      if (map[n]) return map[n];
      if (/^F([1-9]|1\d|2[0-4])$/.test(n)) return `{${n}}`;
      return "{VKC:65}";
    }
    if (k.kind === "virtualKey") return `{VKC:${k.code}}`;
    return k.extended ? `{SCE:${k.code}}` : `{SC:${k.code}}`;
  };

  const walkSeq = (steps: IrNode[], basePath: string): string => {
    let out = "";
    let i = 0;
    while (i < steps.length) {
      const node = steps[i];
      const path = basePath === "" ? String(i) : `${basePath}.${i}`;
      if (node.type === "sequence") {
        out += walkSeq(node.steps, path);
        i += 1;
        continue;
      }
      // Peephole：modifier down + key_tap + modifier up
      if (node.type === "key_down" && isModifierKey(node.key)) {
        const next = steps[i + 1];
        const after = steps[i + 2];
        if (
          next &&
          next.type === "key_tap" &&
          after &&
          after.type === "key_up" &&
          isModifierKey(after.key) &&
          JSON.stringify(next.key) !== JSON.stringify(node.key)
        ) {
          const mLabel =
            node.key.kind === "named" ? isModifierNamed(node.key.name) : null;
          if (mLabel) {
            out += `${mLabel}{HOLDMS:${next.holdMs ?? 10}}${keyLabel(next.key)}`;
            i += 3;
            continue;
          }
        }
      }
      switch (node.type) {
        case "key_tap":
          out += `{HOLDMS:${node.holdMs ?? 10}}${keyLabel(node.key)}`;
          break;
        case "key_down":
        case "key_up":
          diagnostics.push({
            severity: "error",
            code: "XMBC_EXPORT_UNSUPPORTED",
            message: "未配对的跨步骤 key_down/key_up 无法无损导出为 XMBC 标签（Mock 简化规则）",
            nodePath: path,
          });
          break;
        case "mouse_click": {
          const tag =
            node.button === "Left"
              ? "{LMB}"
              : node.button === "Middle"
                ? "{MMB}"
                : node.button === "Right"
                  ? "{RMB}"
                  : node.button === "X1"
                    ? "{MB4}"
                    : "{MB5}";
          out += `{HOLDMS:${node.holdMs ?? 10}}${tag}`;
          break;
        }
        case "mouse_down":
          out += node.button === "Left" ? "{LMBD}" : node.button === "Right" ? "{RMBD}" : "{MMBD}";
          break;
        case "mouse_up":
          out += node.button === "Left" ? "{LMBU}" : node.button === "Right" ? "{RMBU}" : "{MMBU}";
          break;
        case "delay_ms":
          out += `{WAITMS:${node.ms}}`;
          break;
        case "random_delay_ms":
          out += `{WAITMS:${node.minMs}-${node.maxMs}}`;
          break;
        case "mouse_move_relative":
          out += `{MADD:${node.dx},${node.dy}}`;
          break;
        case "mouse_wheel_vertical":
          if (node.clicks === 0) {
            diagnostics.push({
              severity: "error",
              code: "XMBC_EXPORT_UNSUPPORTED",
              message: "滚轮格数为 0 不可导出",
              nodePath: path,
            });
          } else {
            out += (node.clicks > 0 ? "{MWUP}" : "{MWDN}").repeat(Math.abs(node.clicks));
          }
          break;
        case "mouse_wheel_horizontal":
          if (node.clicks === 0) {
            diagnostics.push({
              severity: "error",
              code: "XMBC_EXPORT_UNSUPPORTED",
              message: "水平滚轮格数为 0 不可导出",
              nodePath: path,
            });
          } else {
            out += (node.clicks > 0 ? "{TILTR}" : "{TILTL}").repeat(Math.abs(node.clicks));
          }
          break;
        case "repeat_times": {
          const inner = walkSeq(node.steps, path);
          out += inner.repeat(Math.min(node.count, 500));
          if (node.count > 500) {
            diagnostics.push({
              severity: "error",
              code: "XMBC_EXPORT_EXPAND_LIMIT",
              message: "循环展开超出 Mock 预览上限（真实上限为 20,000 叶子步骤 / 1 MiB）",
              nodePath: path,
            });
          }
          break;
        }
        case "type_text":
          if (node.text.length === 0 || /[\x00-\x7F{}]/.test(node.text)) {
            diagnostics.push({
              severity: "error",
              code: "XMBC_EXPORT_UNSUPPORTED",
              message: "包含 ASCII 字符、花括号或空文本的 type_text 不能安全按纯文本导出为 XMBC",
              nodePath: path,
              suggestion: "可在本软件中直接运行该宏，XMBC 导出仅用于跨工具迁移纯标签步骤",
            });
          } else {
            out += node.text;
          }
          break;
        case "mouse_move_absolute":
          diagnostics.push({
            severity: "error",
            code: "XMBC_EXPORT_UNSUPPORTED",
            message: "绝对坐标移动无对应纯 XMBC 标签（不影响本软件直接运行）",
            nodePath: path,
          });
          break;
        case "launch_app": {
          const styleTag =
            node.style === "hidden"
              ? "RUNHID"
              : node.style === "maximized"
                ? "RUNMAX"
                : node.style === "minimized"
                  ? "RUNMIN"
                  : node.style === "noActivate"
                    ? "RUNINA"
                    : "RUN";
          out += `{${styleTag}:${node.path}}`;
          break;
        }
        case "release_modifiers":
          diagnostics.push({
            severity: "error",
            code: "XMBC_EXPORT_UNSUPPORTED",
            message: "release_modifiers 无对应纯 XMBC 标签",
            nodePath: path,
          });
          break;
      }
      i += 1;
    }
    return out;
  };

  const text = walkSeq(program.root.type === "sequence" ? program.root.steps : [program.root], "");
  return { ok: diagnostics.length === 0, text: diagnostics.length === 0 ? text : "", diagnostics };
}

function validateMockIr(program: IrProgram): Diagnostic[] {
  const diags: Diagnostic[] = [];
  const walk = (n: IrNode, path: string) => {
    const here = path === "" ? "root" : path;
    if (!n || typeof n !== "object" || !KNOWN_IR_TYPES.has((n as IrNode).type)) {
      diags.push({
        severity: "error",
        code: "IR_UNKNOWN_NODE_TYPE",
        message: `未知 IR 节点类型：${String((n as { type?: unknown })?.type)}`,
        nodePath: here,
      });
      return;
    }
    if (n.type === "sequence" || n.type === "repeat_times") {
      if (n.type === "repeat_times" && (!Number.isInteger(n.count) || n.count < 1 || n.count > 100_000)) {
        diags.push({
          severity: "error",
          code: "IR_VALIDATION_FAILED",
          message: "repeat_times.count 必须为 1..=100000 的整数",
          nodePath: path || "root",
        });
      }
      n.steps.forEach((c, i) => walk(c, path === "" ? String(i) : `${path}.${i}`));
    } else if (n.type === "delay_ms") {
      if (!Number.isInteger(n.ms) || n.ms < 0 || n.ms > 600_000) {
        diags.push({
          severity: "error",
          code: "IR_VALIDATION_FAILED",
          message: "delay_ms.ms 必须在 0..=600000 范围内",
          nodePath: path || "root",
        });
      }
    } else if (n.type === "random_delay_ms") {
      if (n.minMs < 0 || n.maxMs > 600_000 || n.minMs > n.maxMs) {
        diags.push({
          severity: "error",
          code: "IR_VALIDATION_FAILED",
          message: "random_delay_ms 需满足 0 <= minMs <= maxMs <= 600000",
          nodePath: path || "root",
        });
      }
    } else if (n.type === "launch_app") {
      if (normalizeMockExternalLaunchPath(n.path) !== n.path) {
        diags.push({
          severity: "error",
          code: "IR_VALIDATION_FAILED",
          message: `launch_app.path 非法（需为已规范化的带盘符绝对 .exe 路径）：${n.path}`,
          nodePath: path || "root",
        });
      }
    }
  };
  walk(program.root, "");
  return diags;
}

export function createMockTransport(): IpcTransport {
  const state = seedStore();
  const listeners = new Map<EngineEventName, Set<AnyListener>>();

  function emit<E extends EngineEventName>(event: E, payload: EventPayload<E>): void {
    const set = listeners.get(event);
    if (!set) return;
    for (const fn of set) fn(payload);
  }

  function pushLog(level: LogEntryDto["level"], message: string, code?: string): void {
    state.seq += 1;
    const entry: LogEntryDto = { seq: state.seq, timestamp: nowIso(), level, message };
    if (code) entry.code = code;
    state.logs.unshift(entry);
    if (state.logs.length > 500) state.logs.length = 500;
    emit("engine://logs", { entries: [entry] });
  }

  /** V1.2 验收修复：Mock 写入路径（保存/应用草稿/重编译/XMBC 配置导入）与后端一致的授权门控。 */
  function assertMockExternalLaunchAuthorized(program: IrProgram): void {
    const paths = collectLaunchAppPaths(program.root);
    if (paths.length === 0) return;
    const settings = state.config.settings;
    const unauthorized: string[] = [];
    for (const p of paths) {
      if (
        !isExternalLaunchAuthorized(settings, p) &&
        !unauthorized.some((u) => externalLaunchPathEquals(u, p))
      ) {
        unauthorized.push(p);
      }
    }
    if (unauthorized.length === 0) return;
    const reason =
      settings.externalLaunchEnabled !== true
        ? "外部程序启动总开关未开启"
        : "存在未在允许列表中的外部程序路径";
    throw new ApiRequestError(
      "EXTERNAL_LAUNCH_NOT_AUTHORIZED",
      `宏包含 launch_app 外部程序启动节点，但${reason}；请先在设置页「外部程序启动（高风险）」授权对应路径并开启外部程序启动总开关（完成显式两步确认）后再保存或导入（未授权路径：${unauthorized.join("、")}）`,
      {
        unauthorizedPaths: unauthorized,
        externalLaunchEnabled: settings.externalLaunchEnabled === true,
      },
    );
  }

  /** 为 Mock XMBC 配置绑定的 keysSource 构造简化 IR（含 `{RUN*}` 时生成 launch_app）。 */
  function mockXmbcBindingProgram(keysSource: string): IrProgram {
    const run = keysSource.match(/\{(RUN(?:HID|MAX|MIN|INA)?):([^}]*)\}/i);
    if (run) {
      const normalized = normalizeMockExternalLaunchPath(run[2] ?? "");
      if (!normalized) {
        throw new ApiRequestError(
          "XMBC_RUN_PATH_INVALID",
          `启动外部程序标签 {${run[1]}} 路径非法（Mock 示例诊断）`,
        );
      }
      const head = run[1].toUpperCase();
      const style: LaunchStyle =
        head === "RUNHID"
          ? "hidden"
          : head === "RUNMAX"
            ? "maximized"
            : head === "RUNMIN"
              ? "minimized"
              : head === "RUNINA"
                ? "noActivate"
                : "normal";
      return {
        irVersion: 1,
        root: {
          type: "sequence",
          steps: [{ type: "launch_app", path: normalized, style }],
        },
      };
    }
    return {
      irVersion: 1,
      root: {
        type: "sequence",
        steps: [{ type: "key_tap", key: { kind: "named", name: "A" }, holdMs: null }],
      },
    };
  }

  function effectiveMaster(): boolean {
    // 运行时启动默认未开启（PRD 12.5 restoreMasterStateOnLaunch=false）
    return state.runState === "running" && !state.emergencyStopped;
  }

  function statusDto(): EngineStatusDto {
    const p = state.config.profiles.find((x) => x.id === state.config.activeProfileId);
    const allSessions = [...state.testSessions.values()];
    const activeTest =
      allSessions.find((t) => t.dto.status === "countingDown" || t.dto.status === "running") ??
      allSessions[allSessions.length - 1];
    const out: EngineStatusDto = {
      masterEnabled: effectiveMaster(),
      emergencyStopped: state.emergencyStopped,
      effectiveEnabled: effectiveMaster(),
      runState: state.runState,
      activeProfileId: state.config.activeProfileId,
      activeProfileName: p?.name ?? "",
      profileGeneration: state.generation,
      hookStatus: state.hookStatus,
      isAdmin: state.isAdmin,
      uiAccess: false,
      activeTaskCount: state.runningTasks.size,
      maxConcurrentTasks: state.config.settings.maxConcurrentTasks,
      todayTriggerCount: state.todayTriggerCount,
      rateLimitedCount: state.rateLimitedCount,
      selfInjectedFilteredCount: state.selfInjectedFilteredCount,
      activeTestSession: activeTest ? { ...activeTest.dto } : null,
      autoSwitchLocked: isAutoSwitchLocked(),
    };
    if (state.statusMessage) out.statusMessage = state.statusMessage;
    return out;
  }

  /** 推进 Mock 录制阶段：倒计时到点自动进入录制（与后端 3 秒倒计时一致）。 */
  function recorderPhaseNow(): RecordingPhaseDto {
    const rec = state.recorder;
    const now = Date.now();
    if (rec.phase === "countingDown" && now >= rec.countdownEndsAt) {
      rec.phase = "recording";
      rec.startedAt = rec.countdownEndsAt;
    }
    return rec.phase;
  }

  function recordingStateDto(): RecordingStateDto {
    const rec = state.recorder;
    const phase = recorderPhaseNow();
    const recording = phase === "recording";
    const countingDown = phase === "countingDown";
    const live = recording || countingDown;
    const summary = rec.summary;
    return {
      phase,
      recording,
      countdownRemainingMs: countingDown
        ? Math.max(0, rec.countdownEndsAt - Date.now())
        : 0,
      stopHotkey: "Ctrl+Alt+Shift+F11",
      hasRecording: rec.hasRecording,
      elapsedMs: recording
        ? Math.max(0, Date.now() - rec.startedAt)
        : countingDown
          ? 0
          : summary?.durationMs ?? 0,
      actionCount: live ? 0 : summary?.actionCount ?? 0,
      ignoredCount: live ? 0 : summary?.ignoredCount ?? 0,
      ignoredBreakdown: live ? {} : summary?.ignoredBreakdown ?? {},
      ignoredKeys: live ? [] : summary?.ignoredKeys ?? [],
      ignoredMouseButtons: live ? [] : summary?.ignoredMouseButtons ?? [],
      warnings: live ? [] : summary?.warnings ?? [],
      truncated: live ? false : summary?.truncated ?? false,
      mergeGapMs: rec.options.mergeGapMs,
      maxDurationMs: rec.options.maxDurationMs,
      maxActions: rec.options.maxActions,
    };
  }

  function isAutoSwitchLocked(): boolean {
    if (!state.autoSwitchLocked) return false;
    if (state.autoSwitchLockUntil !== undefined) {
      if (Date.now() >= state.autoSwitchLockUntil) {
        state.autoSwitchLocked = false;
        state.autoSwitchLockUntil = undefined;
        return false;
      }
    }
    return true;
  }

  function autoSwitchStatusDto(): AutoSwitchStatusDto {
    const locked = isAutoSwitchLocked();
    const out: AutoSwitchStatusDto = {
      enabled: state.config.settings.autoSwitch?.enabled ?? true,
      locked,
    };
    if (locked && state.autoSwitchLockUntil !== undefined && Number.isFinite(state.autoSwitchLockUntil)) {
      out.lockRemainingSec = Math.max(1, Math.ceil((state.autoSwitchLockUntil - Date.now()) / 1000));
    }
    if (state.autoSwitchForeground) out.currentForegroundProcess = state.autoSwitchForeground;
    if (state.autoSwitchMatchedProfileId) out.matchedProfileId = state.autoSwitchMatchedProfileId;
    if (state.autoSwitchLastAt) out.lastAutoSwitchAt = state.autoSwitchLastAt;
    return out;
  }

  function emitStatus(): void {
    emit("engine://status", statusDto());
  }

  function emitTasksChanged(): void {
    const tasks = [...state.runningTasks.values()].map((t) => structuredClone(t.dto));
    emit("engine://tasks-changed", {
      tasks,
      activeCount: tasks.filter((t) => t.state === "running").length,
      maxConcurrentTasks: state.config.settings.maxConcurrentTasks,
    });
  }

  function referenceCount(id: string): number {
    let n = 0;
    for (const p of state.config.profiles) {
      for (const b of p.bindings) {
        if (
          b.macroId === id ||
          b.onPressMacroId === id ||
          b.onReleaseMacroId === id
        ) {
          n += 1;
        }
      }
    }
    return n;
  }

  function detailOf(m: MacroDefinition): MacroDetailDto {
    const refNames = new Set<string>();
    let refCount = 0;
    for (const p of state.config.profiles) {
      for (const b of p.bindings) {
        if (b.macroId === m.id || b.onPressMacroId === m.id || b.onReleaseMacroId === m.id) {
          refCount += 1;
          refNames.add(p.name);
        }
      }
    }
    return {
      id: m.id,
      name: m.name,
      notes: m.notes,
      revision: m.revision,
      irVersion: m.irVersion,
      origin: structuredClone(m.origin),
      triggerHint: m.triggerHint ? { ...m.triggerHint } : null,
      defaults: { ...m.defaults },
      program: structuredClone(m.program),
      sourceText: m.sourceText ?? null,
      referenceCount: refCount,
      referencingProfileNames: [...refNames],
      nodeCount: countNodes(m.program.root),
      executionMode: m.executionMode ?? "staticIr",
      ...(m.recording ? { recording: structuredClone(m.recording) } : {}),
    };
  }

  function requireMacro(id: string): MacroDefinition {
    const m = state.config.macros[id];
    if (!m) throw new ApiRequestError("MACRO_NOT_FOUND", `宏不存在：${id}`);
    return m;
  }

  function requireProfile(id: string): Profile {
    const p = state.config.profiles.find((x) => x.id === id);
    if (!p) throw new ApiRequestError("PROFILE_NOT_FOUND", `方案不存在：${id}`);
    return p;
  }

  function triggerLabel(t: TriggerSpec): string {
    if (t.type === "mouse_button") return `鼠标 ${t.button}`;
    const mods = [t.ctrl ? "Ctrl" : "", t.alt ? "Alt" : "", t.shift ? "Shift" : "", t.win ? "Win" : ""].filter(Boolean);
    const k = t.key.kind === "named" ? t.key.name : `VK(${t.key.kind === "virtualKey" ? t.key.code : t.key.code})`;
    return [...mods, k].join("+");
  }

  function isMockLayerHoldTrigger(trigger: TriggerSpec): boolean {
    return (
      trigger.type === "mouse_button" &&
      (trigger.button === "Middle" || trigger.button === "X1" || trigger.button === "X2")
    );
  }

  function assertMockLayerHoldTriggerShape(trigger: TriggerSpec): void {
    if (!isMockLayerHoldTrigger(trigger)) {
      throw new ApiRequestError(
        "CONFIG_SCHEMA_INVALID",
        "临时层触发键仅允许鼠标中键/X1/X2（禁止左键、右键与键盘组合）",
      );
    }
  }

  function validateMockLayerHoldTrigger(
    trigger: TriggerSpec,
    profile: Profile,
    excludeLayerId: string | undefined,
  ): string | null {
    if (!isMockLayerHoldTrigger(trigger)) {
      return "临时层触发键仅允许鼠标中键/X1/X2（禁止左键、右键与键盘组合）";
    }
    const key = JSON.stringify(trigger);
    if ((profile.bindings ?? []).some((b) => JSON.stringify(b.trigger) === key)) {
      return "该鼠标键已被基础绑定占用";
    }
    for (const layer of profile.layers ?? []) {
      if (excludeLayerId && layer.id === excludeLayerId) continue;
      if (JSON.stringify(layer.holdTrigger) === key) {
        return `该鼠标键已被临时层「${layer.name}」用作层触发键`;
      }
    }
    for (const layer of profile.layers ?? []) {
      if ((layer.bindings ?? []).some((b) => JSON.stringify(b.trigger) === key)) {
        return `该鼠标键已被临时层「${layer.name}」的绑定占用`;
      }
    }
    return null;
  }

  function removeRunningTask(taskId: string, logMessage?: string): void {
    const entry = state.runningTasks.get(taskId);
    if (!entry) return;
    clearInterval(entry.interval);
    clearTimeout(entry.timeout);
    state.runningTasks.delete(taskId);
    if (logMessage) pushLog("info", logMessage);
    emitTasksChanged();
    emitStatus();
  }

  function clearAllTasks(reason?: string): void {
    const count = state.runningTasks.size;
    for (const entry of state.runningTasks.values()) {
      clearInterval(entry.interval);
      clearTimeout(entry.timeout);
    }
    state.runningTasks.clear();
    if (count > 0 && reason) pushLog("info", `${reason}（已停止 ${count} 个任务并释放账本）`);
    if (count > 0) {
      emitTasksChanged();
      emitStatus();
    }
  }

  function cancelActiveTestSessions(message: string): void {
    for (const entry of state.testSessions.values()) {
      if (entry.dto.status === "countingDown" || entry.dto.status === "running") {
        if (entry.timer) clearTimeout(entry.timer);
        if (entry.finishTimer) clearTimeout(entry.finishTimer);
        if (entry.taskId) removeRunningTask(entry.taskId);
        entry.dto.status = "cancelled";
        entry.dto.message = message;
      }
    }
  }

  function startMockTask(opts: {
    macroId: string | null;
    macroName: string;
    mode: PlaybackMode;
    durationMs: number;
    isLiveTest: boolean;
    trigger?: TriggerSpec | null;
  }): string {
    const activeProfile =
      state.config.profiles.find((p) => p.id === state.config.activeProfileId) ??
      state.config.profiles[0];
    const taskId = makeId("task");
    const dto: RunningTaskDto = {
      taskId,
      macroId: opts.macroId,
      macroName: opts.macroName,
      profileId: activeProfile.id,
      profileName: activeProfile.name,
      mode: opts.mode,
      state: "running",
      elapsedMs: 0,
      roundCount: opts.mode === "onPress" ? 1 : 0,
      stepCount: 0,
      isLiveTest: opts.isLiveTest,
      trigger: opts.trigger ?? null,
    };
    const interval = setInterval(() => {
      const cur = state.runningTasks.get(taskId);
      if (!cur) return;
      cur.dto.elapsedMs += 300;
      cur.dto.stepCount += 4;
      if (cur.dto.mode !== "onPress") cur.dto.roundCount += 1;
      state.selfInjectedFilteredCount += 3;
      emitTasksChanged();
    }, 300);
    const timeout = setTimeout(() => {
      const cur = state.runningTasks.get(taskId);
      if (!cur) return;
      if (!opts.isLiveTest) state.todayTriggerCount += 1;
      removeRunningTask(
        taskId,
        opts.mode === "onPress"
          ? `宏「${opts.macroName}」执行完成并已检查账本释放`
          : `循环会话「${opts.macroName}」已结束，持有输入已全部释放`,
      );
    }, opts.durationMs);
    state.runningTasks.set(taskId, { dto, interval, timeout });
    emitTasksChanged();
    emitStatus();
    return taskId;
  }

  function switchToProfile(id: string): EngineStatusDto {
    const target = requireProfile(id);
    const changed = state.config.activeProfileId !== target.id;
    if (changed) {
      clearAllTasks("切换方案：旧方案任务已安全取消");
      cancelActiveTestSessions("切换方案取消了进行中的测试");
    }
    state.config.activeProfileId = target.id;
    state.generation += 1;
    // 手动切换（Mock）：进入手动锁定状态
    const minutes = state.config.settings.autoSwitch?.manualLockMinutes ?? 30;
    state.autoSwitchLocked = true;
    state.autoSwitchLockUntil =
      minutes === 0 ? Number.POSITIVE_INFINITY : Date.now() + minutes * 60_000;
    emit("engine://profile-changed", {
      profileId: target.id,
      name: target.name,
      generation: state.generation,
      source: "ui",
    });
    emitStatus();
    return statusDto();
  }

  function makeXmbcCandidate(text: string): ParseOutcome {
    const outcome: ParseOutcome = {
      adapterId: "xmbc.simkeys",
      adapterVersion: "1.0.0",
      candidates: [],
      diagnostics: [
        {
          severity: "info",
          code: "MOCK_PREVIEW_NOTE",
          message: "当前为前端 Mock 预览（简化结果），连接 Rust 后端后展示真实适配器编译结果",
        },
      ],
      skippedBranches: [],
      enablePrimaryMouseButtonEvents: null,
    };
    const trimmed = text.replace(/[\r\n]+$/, "").replace(/^[\r\n]+/, "");
    if (!trimmed.trim()) {
      outcome.diagnostics.push({
        severity: "error",
        code: "XMBC_BAD_PARAM",
        message: "输入文本为空，请粘贴 XMBC SimKeys 文本或选择文件",
      });
      return outcome;
    }
    if (trimmed.includes("{FOO}") || /\{UNKNOWN[A-Z]*\}/i.test(trimmed)) {
      const idx = trimmed.search(/\{[A-Z]+\}/i);
      outcome.diagnostics.push({
        severity: "error",
        code: "XMBC_UNKNOWN_TAG",
        message: "未知标签 `{FOO}`（Mock 示例诊断；真实解析由 Rust source-xmbc 完成）",
        span: {
          startByte: 0,
          endByte: 5,
          startLine: 1,
          startColumn: Math.max(1, idx + 1),
          endLine: 1,
          endColumn: Math.max(6, idx + 6),
        },
        sourceExcerpt: trimmed.slice(0, 80),
        suggestion: "请检查花括号标签拼写，或参考官方 SimKeys 标签白名单",
      });
      return outcome;
    }
    const runMatch = trimmed.match(/\{(RUN(?:HID|MAX|MIN|INA)?|RUNADM)(?::([^}]*))?\}/i);
    let steps: IrNode[] = [];
    const mockCandidateDiags: Diagnostic[] = [];
    if (runMatch) {
      const head = runMatch[1].toUpperCase();
      if (head === "RUNADM") {
        outcome.diagnostics.push({
          severity: "error",
          code: "XMBC_RUNADM_UNSUPPORTED",
          message: "管理员启动标签 {RUNADM:...} 永远不支持（Mock 示例诊断）",
          suggestion: "请删除 {RUNADM:...}；可改用普通 {RUN:绝对路径.exe} 并显式授权",
        });
        return outcome;
      }
      const rawPath = runMatch[2] ?? "";
      if (!runMatch[2] || !rawPath.trim()) {
        outcome.diagnostics.push({
          severity: "error",
          code: "XMBC_BAD_PARAM",
          message: `启动外部程序标签 {${head}} 缺少可执行文件完整绝对路径参数（Mock 示例诊断）`,
          suggestion: "请写成带盘符绝对 .exe 路径，如 {RUN:C:/Tools/App.exe}",
        });
        return outcome;
      }
      const normalized = normalizeMockExternalLaunchPath(rawPath);
      if (!normalized) {
        outcome.diagnostics.push({
          severity: "error",
          code: "XMBC_RUN_PATH_INVALID",
          message: `启动外部程序标签 {${head}:${rawPath}} 路径非法（Mock 示例诊断）`,
          suggestion: "需为带盘符的本地绝对 .exe 路径，不支持相对路径、裸 exe 名、命令行参数或 UNC 路径",
        });
        return outcome;
      }
      const style: LaunchStyle =
        head === "RUNHID"
          ? "hidden"
          : head === "RUNMAX"
            ? "maximized"
            : head === "RUNMIN"
              ? "minimized"
              : head === "RUNINA"
                ? "noActivate"
                : "normal";
      steps = [{ type: "launch_app", path: normalized, style }];
      mockCandidateDiags.push({
        severity: "warning",
        code: "XMBC_RUN_REQUIRES_AUTHORIZATION",
        message: `该宏会启动外部程序（${normalized}），保存/导入前需在设置中显式授权`,
        suggestion: "请完成两步确认授权并开启总开关后再导入",
      });
    } else {
      steps = trimmed.toUpperCase().includes("{CTRL}C")
        ? [
            { type: "key_down", key: key("LCTRL") },
            { type: "key_tap", key: key("C"), holdMs: 10 },
            { type: "key_up", key: key("LCTRL") },
          ]
        : [{ type: "key_tap", key: key("C"), holdMs: 10 }];
    }
    const rootNode: IrNode = { type: "sequence", steps };
    const program: IrProgram = { irVersion: 1, root: rootNode };
    const exportPrev = mockExportXmbcText(program);
    const cand: ParsedMacroCandidate = {
      candidateKey: "xmbc:main",
      suggestedName: "XMBC 导入宏",
      triggerHint: null,
      defaultBindingSuggestion: {
        mode: "onPress",
        blockOriginal: false,
        retriggerPolicy: "ignoreIfRunning",
        repeatIntervalMs: 10,
        intervalIncludesBodyDelay: true,
      },
      suggestBlockOriginal: false,
      program,
      previewSteps: summarizeNodes(steps),
      estimatedLeafActions: leafEstimate(program.root),
      xmbcPreview: {
        exportable: exportPrev.ok,
        previewText: exportPrev.ok ? exportPrev.text : null,
        message: exportPrev.ok ? null : "部分节点不可导出为纯 XMBC，不影响本软件直接运行",
        diagnostics: exportPrev.diagnostics,
      },
      diagnostics: [
        {
          severity: "info",
          code: "MOCK_PREVIEW_NOTE",
          message: "当前为前端 Mock 预览（简化示例 IR）；连接 Rust 后端后展示真实编译结果",
        },
        ...mockCandidateDiags,
      ],
      downgradeNotes: [],
    };
    outcome.candidates.push(cand);
    return outcome;
  }

  function makeLuaMockOutcome(text: string, options: ParseOptions): ParseOutcome {
    const steps4: IrNode[] = [
      { type: "mouse_down", button: "Left" },
      { type: "delay_ms", ms: 80 },
      { type: "mouse_up", button: "Left" },
    ];
    const steps5: IrNode[] = [
      { type: "key_down", key: key("LCTRL") },
      { type: "key_tap", key: key("C"), holdMs: 10 },
      { type: "key_up", key: key("LCTRL") },
    ];
    const buildCand = (
      keyStr: string,
      btn: "X1" | "X2",
      name: string,
      steps: IrNode[],
      mode: "onPress" | "holdRepeat" = "onPress",
      extraNotes: string[] = [],
    ): ParsedMacroCandidate => {
      const rootNode: IrNode = { type: "sequence", steps };
      const program: IrProgram = { irVersion: 1, root: rootNode };
      const exportPrev = mockExportXmbcText(program);
      return {
        candidateKey: keyStr,
        suggestedName: name,
        triggerHint: { mouseButton: btn, event: "pressed", playbackMode: mode },
        defaultBindingSuggestion: {
          mode,
          blockOriginal: true,
          retriggerPolicy: "ignoreIfRunning",
          repeatIntervalMs: 10,
          intervalIncludesBodyDelay: true,
        },
        suggestBlockOriginal: false,
        program,
        previewSteps: summarizeNodes(steps),
        estimatedLeafActions: leafEstimate(program.root),
        xmbcPreview: {
          exportable: exportPrev.ok,
          previewText: exportPrev.ok ? exportPrev.text : null,
          message: exportPrev.ok ? null : "部分节点不可导出为 XMBC，不影响本软件运行",
          diagnostics: exportPrev.diagnostics,
        },
        diagnostics: [],
        downgradeNotes: extraNotes,
      };
    };
    const outcome: ParseOutcome = {
      adapterId: "ghub.lua.static",
      adapterVersion: "1.0.0",
      candidates: [],
      diagnostics: [
        {
          severity: "info",
          code: "MOCK_PREVIEW_NOTE",
          message: "当前为前端 Mock 预览（固定分支示例），连接 Rust 后端后展示真实 Lua 静态编译结果",
        },
      ],
      skippedBranches: [],
    };
    if (!text.includes("OnEvent")) {
      outcome.diagnostics.push({
        severity: "error",
        code: "LUA_NO_ON_EVENT",
        message: "未找到 OnEvent(event, arg) 入口函数，无法提取按键分支（Mock 提示）",
        suggestion: "罗技 G HUB Lua 脚本需包含 function OnEvent(event, arg) ... end",
      });
      return outcome;
    }
    // 复杂状态机脚本（顶层表 + while 轮询等）→ 沙箱运行时候选（Mock 演示；真实判定由 Rust 适配器完成）。
    if (/(^|\n)\s*local\s+\w+\s*=\s*\{/.test(text) && /\bwhile\b/.test(text)) {
      const commentMatch = text.match(/^\s*--\s*(.+)$/m);
      const suggested =
        (commentMatch ? commentMatch[1].split("|")[0].trim().slice(0, 48) : "") ||
        "G HUB Lua 运行时脚本";
      outcome.candidates.push({
        candidateKey: "runtime:main",
        suggestedName: suggested,
        triggerHint: null,
        defaultBindingSuggestion: {
          mode: "onPress",
          blockOriginal: false,
          retriggerPolicy: "ignoreIfRunning",
          repeatIntervalMs: 10,
          intervalIncludesBodyDelay: true,
        },
        suggestBlockOriginal: false,
        program: { irVersion: 1, root: { type: "sequence", steps: [] } },
        previewSteps: [],
        estimatedLeafActions: 0,
        xmbcPreview: {
          exportable: false,
          previewText: null,
          message: "沙箱运行时脚本按事件动态执行，不转换为静态 IR，不支持步骤预览与 XMBC 导出",
          diagnostics: [],
        },
        diagnostics: [
          {
            severity: "warning",
            code: "LUA_RUNTIME_MODE",
            message:
              "已识别为复杂 G HUB Lua 脚本，将使用沙箱运行时模式（Lua 5.1 隔离执行）运行（Mock 示例）；不会转换为静态 IR，不支持步骤编辑与 XMBC 导出",
          },
        ],
        downgradeNotes: [],
        executionMode: "luaRuntime",
      });
      return outcome;
    }
    // Mock 局部受阻演示：源文本含 IsMouseButtonPressed 时 pressed:4 模拟动态循环受阻，其余分支仍可导入。
    // 遵循 ADR 0003：受阻候选 program 一律空 sequence、previewSteps 为空，错误与 SuggestedFix 只放 diagnostics。
    const hasDynamicLoop = text.includes("IsMouseButtonPressed");
    const ignorePeripheral = options.ignorePeripheralEffects === true;
    const loopFixApplied = (options.appliedFixes ?? []).some(
      (f) =>
        f.kind === "extract_loop_body_as_hold_repeat" &&
        (f.candidateKey == null || f.candidateKey === "*" || f.candidateKey === "pressed:4"),
    );
    const ignoreFixApplied =
      ignorePeripheral ||
      (options.appliedFixes ?? []).some((f) => f.kind === "ignore_peripheral_effects");

    if (hasDynamicLoop && !loopFixApplied) {
      const blockedRoot: IrNode = { type: "sequence", steps: [] };
      outcome.candidates.push({
        candidateKey: "pressed:4",
        suggestedName: "4号键宏（Mock 受阻示例）",
        triggerHint: { mouseButton: "X1", event: "pressed", playbackMode: "onPress" },
        defaultBindingSuggestion: {
          mode: "onPress",
          blockOriginal: true,
          retriggerPolicy: "ignoreIfRunning",
          repeatIntervalMs: 10,
          intervalIncludesBodyDelay: true,
        },
        suggestBlockOriginal: false,
        program: { irVersion: 1, root: blockedRoot },
        previewSteps: [],
        estimatedLeafActions: 0,
        xmbcPreview: {
          exportable: false,
          message: "候选存在阻塞错误，不生成可执行预览或 XMBC 导出预览",
          diagnostics: [],
        },
        diagnostics: [
          {
            severity: "error",
            code: "LUA_DYNAMIC_LOOP_UNSUPPORTED",
            message: "不支持依赖运行时状态 IsMouseButtonPressed 的循环（Mock 受阻示例，点击降级按钮可重新解析）",
            span: {
              startByte: 0,
              endByte: 20,
              startLine: 3,
              startColumn: 5,
              endLine: 5,
              endColumn: 12,
            },
            sourceExcerpt: "repeat\n  PressMouseButton(1)\nuntil not IsMouseButtonPressed(1)",
            suggestion: "可将循环体提取为普通宏，并改用软件的‘按住循环，松开停止’触发模式",
            suggestedFix: { kind: "extract_loop_body_as_hold_repeat", payload: {} },
          },
        ],
        downgradeNotes: [],
      });
      outcome.diagnostics.push({
        severity: "warning",
        code: "LUA_PARTIAL_BRANCH_BLOCKED",
        message: "部分分支未通过编译，其余兼容分支仍可勾选导入",
      });
    } else if (hasDynamicLoop && loopFixApplied) {
      outcome.candidates.push(
        buildCand("pressed:4", "X1", "4号键循环体（Mock 降级）", steps4, "holdRepeat", [
          "原始脚本循环条件被移除，改由软件触发模式接管循环",
        ]),
      );
    } else {
      const notes: string[] = [];
      if (text.includes("SetBacklightColor") || text.includes("OutputLCDMessage")) {
        if (!ignoreFixApplied) {
          outcome.candidates.push(buildCand("pressed:4", "X1", "4号键宏（灯效阻塞示例）", steps4));
          const c = outcome.candidates[outcome.candidates.length - 1];
          c.program = { irVersion: 1, root: { type: "sequence", steps: [] } };
          c.previewSteps = [];
          c.estimatedLeafActions = 0;
          c.xmbcPreview = { exportable: false, message: "候选存在阻塞错误，不展示可执行预览", diagnostics: [] };
          c.diagnostics = [
            {
              severity: "error",
              code: "LUA_UNSUPPORTED_API",
              message: "不支持外设灯效/LCD 指令 SetBacklightColor（Mock 示例）",
              suggestedFix: { kind: "ignore_peripheral_effects", payload: {} },
            },
          ];
          outcome.diagnostics.push({
            severity: "warning",
            code: "LUA_PARTIAL_BRANCH_BLOCKED",
            message: "部分分支未通过编译，其余兼容分支仍可勾选导入",
          });
        } else {
          notes.push("已忽略外设灯效/LCD 指令");
          outcome.candidates.push(
            buildCand("pressed:4", "X1", "4号键宏（忽略灯效）", steps4, "onPress", notes),
          );
        }
      } else {
        outcome.candidates.push(buildCand("pressed:4", "X1", "4号键宏（Mock）", steps4));
      }
    }

    outcome.candidates.push(buildCand("pressed:5", "X2", "5号键宏（Mock）", steps5));
    outcome.skippedBranches?.push({
      candidateKey: "released:1",
      reason: "空分支（仅包含日志或配置语句，已跳过，Mock 示例）",
    });
    return outcome;
  }

  function simpleKeyboardKeyFromDom(e: KeyboardEvent): string {
    if (e.code && /^Key[A-Z]$/.test(e.code)) return e.code.slice(3).toUpperCase();
    if (e.code && /^Digit[0-9]$/.test(e.code)) return e.code.slice(5);
    if (e.code && /^F([1-9]|1\d|2[0-4])$/.test(e.code)) return e.code;
    const map: Record<string, string> = {
      Enter: "RETURN",
      Escape: "ESCAPE",
      " ": "SPACE",
      Tab: "TAB",
      ArrowUp: "UP",
      ArrowDown: "DOWN",
      ArrowLeft: "LEFT",
      ArrowRight: "RIGHT",
    };
    return map[e.key] ?? e.key.toUpperCase().slice(0, 16);
  }

  function emitSelfTest(ev: SelfTestEvent): void {
    if (!state.selfTestActive) return;
    emit("engine://self-test", ev);
  }

  function emitKeyFlash(ev: SelfTestEvent): void {
    if (!state.keyFlashActive) return;
    emit("engine://key-flash", ev);
  }

  /** 浏览器 Mock：开启按键位置高亮时监听 window 的 mousedown / mouseup 并推送 engine://key-flash。 */
  function attachBrowserKeyFlashListeners(): void {
    if (state.keyFlashCleanup) return;
    if (typeof window === "undefined" || typeof window.addEventListener !== "function") return;
    const btnFromDom = (btn: number): PhysicalMouseButton | null => {
      if (btn === 0) return "Left";
      if (btn === 1) return "Middle";
      if (btn === 2) return "Right";
      if (btn === 3) return "X1";
      if (btn === 4) return "X2";
      return null;
    };
    const onMouse = (kind: "mouseDown" | "mouseUp") => (e: Event) => {
      const me = e as MouseEvent;
      const button = btnFromDom(me.button);
      if (!button) return;
      emitKeyFlash({
        kind,
        key: null,
        button,
        vk: MOUSE_VK[button] ?? null,
        isInjected: false,
        isSelfInjected: false,
        summary: `物理鼠标 ${button} ${kind === "mouseDown" ? "按下" : "松开"}（浏览器 Mock 模拟）`,
        timestampMicros: monoMicros(),
        wouldTrigger: false,
      });
    };
    const onMd = onMouse("mouseDown");
    const onMu = onMouse("mouseUp");
    window.addEventListener("mousedown", onMd);
    window.addEventListener("mouseup", onMu);
    state.keyFlashCleanup = () => {
      window.removeEventListener("mousedown", onMd);
      window.removeEventListener("mouseup", onMu);
      for (const t of state.keyFlashTimers) clearTimeout(t);
      state.keyFlashTimers.clear();
      state.keyFlashCleanup = null;
    };
  }

  function attachBrowserSelfTestListeners(): void {
    if (state.selfTestCleanup) return;
    if (typeof window === "undefined" || typeof window.addEventListener !== "function") return;
    const onKeyDown = (e: Event) => {
      const ke = e as KeyboardEvent;
      if (ke.repeat) return;
      const name = simpleKeyboardKeyFromDom(ke);
      emitSelfTest({
        kind: "keyDown",
        key: key(name),
        button: null,
        vk: ke.keyCode || null,
        isInjected: false,
        isSelfInjected: false,
        summary: `物理键盘按下 ${name}`,
        timestampMicros: monoMicros(),
        wouldTrigger: false,
      });
    };
    const onKeyUp = (e: Event) => {
      const ke = e as KeyboardEvent;
      const name = simpleKeyboardKeyFromDom(ke);
      emitSelfTest({
        kind: "keyUp",
        key: key(name),
        button: null,
        vk: ke.keyCode || null,
        isInjected: false,
        isSelfInjected: false,
        summary: `物理键盘松开 ${name}`,
        timestampMicros: monoMicros(),
        wouldTrigger: false,
      });
    };
    const btnFromDom = (btn: number): PhysicalMouseButton | null => {
      if (btn === 0) return "Left";
      if (btn === 1) return "Middle";
      if (btn === 2) return "Right";
      if (btn === 3) return "X1";
      if (btn === 4) return "X2";
      return null;
    };
    const onMouse = (kind: "mouseDown" | "mouseUp") => (e: Event) => {
      const me = e as MouseEvent;
      const button = btnFromDom(me.button);
      if (!button) return;
      emitSelfTest({
        kind,
        key: null,
        button,
        vk: MOUSE_VK[button] ?? null,
        isInjected: false,
        isSelfInjected: false,
        summary: `物理鼠标 ${button} ${kind === "mouseDown" ? "按下" : "松开"}（浏览器鼠标事件模拟）`,
        timestampMicros: monoMicros(),
        wouldTrigger: false,
      });
    };
    const onMd = onMouse("mouseDown");
    const onMu = onMouse("mouseUp");
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("mousedown", onMd);
    window.addEventListener("mouseup", onMu);
    state.selfTestCleanup = () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("mousedown", onMd);
      window.removeEventListener("mouseup", onMu);
      state.selfTestCleanup = null;
    };
  }

  function uniqueMockName(base: string): string {
    const names = new Set(Object.values(state.config.macros).map((m) => m.name));
    if (!names.has(base)) return base;
    let i = 2;
    while (names.has(`${base} (${i})`)) i += 1;
    return `${base} (${i})`;
  }

  function uniqueProfileName(base: string): string {
    const names = new Set(state.config.profiles.map((p) => p.name));
    if (!names.has(base)) return base;
    let i = 2;
    while (names.has(`${base} (${i})`)) i += 1;
    return `${base} (${i})`;
  }

  async function handle<C extends CommandName>(
    command: C,
    rawArgs: CommandArgs<C>,
  ): Promise<CommandResult<C>> {
    // 非泛型分发器配合 exhaustive never 检查保证所有命令（42 冻结 + set_key_flash_enabled + set_mouse_identification_mode）有显式处理分支
    const result = await dispatch(command, rawArgs as never);
    return result as CommandResult<C>;
  }

  async function dispatch(command: CommandName, args: never): Promise<unknown> {
    switch (command) {
      case "list_adapters":
        return [
          { id: "xmbc.simkeys", displayName: "XMBC SimKeys", adapterVersion: "1.0.0", fileExtensions: ["txt"] },
          { id: "ghub.lua.static", displayName: "罗技 G HUB Lua（静态子集）", adapterVersion: "1.0.0", fileExtensions: ["lua", "txt"] },
        ];
      case "detect_source": {
        const a = args as CommandArgs<"detect_source">;
        const text = a.input.text;
        const luaHit = /function\s+OnEvent\s*\(/.test(text) || /\bPressKey\(/.test(text);
        const xmbcHit = /\{[A-Za-z]+[:}][^}]*\}/.test(text) || /\{LMB\}|\{CTRL\}/.test(text);
        const recommended = luaHit && !xmbcHit ? "ghub.lua.static" : xmbcHit && !luaHit ? "xmbc.simkeys" : undefined;
        return [
          {
            adapterId: "ghub.lua.static",
            displayName: "罗技 G HUB Lua（静态子集）",
            confidence: luaHit ? (xmbcHit ? 70 : 90) : 10,
            evidence: luaHit ? ["包含 function OnEvent 或 PressKey 调用特征（Mock）"] : [],
            recommended: recommended === "ghub.lua.static",
          },
          {
            adapterId: "xmbc.simkeys",
            displayName: "XMBC SimKeys",
            confidence: xmbcHit ? (luaHit ? 70 : 85) : 10,
            evidence: xmbcHit ? ["包含 {标签} 结构（Mock）"] : [],
            recommended: recommended === "xmbc.simkeys",
          },
        ];
      }
      case "parse_source": {
        const a = args as CommandArgs<"parse_source">;
        await new Promise((r) => setTimeout(r, 120));
        if (a.options.requestId && state.cancelledRequests.has(a.options.requestId)) {
          state.cancelledRequests.delete(a.options.requestId);
          throw new ApiRequestError("REQUEST_CANCELLED", "解析请求已取消");
        }
        let adapter = a.adapterId ?? undefined;
        if (adapter && adapter !== "xmbc.simkeys" && adapter !== "ghub.lua.static") {
          throw new ApiRequestError("ADAPTER_UNKNOWN", `未知的适配器 ID：${adapter}`);
        }
        if (!adapter) {
          const text = a.input.text;
          const luaHit = /function\s+OnEvent\s*\(/.test(text) || /\bPressKey\(/.test(text);
          const xmbcHit = /\{[A-Za-z]+[:}][^}]*\}/.test(text) || /\{LMB\}|\{CTRL\}/.test(text);
          const recommended =
            luaHit && !xmbcHit ? "ghub.lua.static" : xmbcHit && !luaHit ? "xmbc.simkeys" : undefined;
          if (!recommended) {
            return {
              adapterId: luaHit ? "ghub.lua.static" : xmbcHit ? "xmbc.simkeys" : "",
              adapterVersion: "1.0.0",
              candidates: [],
              diagnostics: [
                {
                  severity: "info",
                  code: "ADAPTER_SELECTION_REQUIRED",
                  message: "自动识别未能确定唯一适配器，请手动选择来源类型后重新解析（ADAPTER_SELECTION_REQUIRED）",
                },
              ],
              skippedBranches: [],
            };
          }
          adapter = recommended;
        }
        return adapter === "ghub.lua.static"
          ? makeLuaMockOutcome(a.input.text, a.options)
          : makeXmbcCandidate(a.input.text);
      }
      case "list_macros":
        return Object.values(state.config.macros).map((m) => {
          const summary = {
            id: m.id,
            name: m.name,
            notes: m.notes,
            revision: m.revision,
            irVersion: m.irVersion,
            sourceKind: m.origin.sourceKind,
            adapterId: m.origin.adapterId,
            nodeCount: countNodes(m.program.root),
            referenceCount: referenceCount(m.id),
            executionMode: m.executionMode ?? "staticIr",
          };
          return m.triggerHint ? { ...summary, triggerHint: m.triggerHint } : summary;
        });
      case "get_macro": {
        const a = args as CommandArgs<"get_macro">;
        return detailOf(requireMacro(a.id));
      }
      case "save_macro_candidate":
      case "save_macro_candidates": {
        const a = args as { req: SaveCandidatesRequest | SaveCandidateRequest };
        const items = "items" in a.req ? a.req.items : [a.req.item];
        if (items.length === 0) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "批量导入候选列表不能为空");
        }
        const outcome =
          a.req.adapterId === "ghub.lua.static"
            ? makeLuaMockOutcome(a.req.input.text, a.req.options)
            : makeXmbcCandidate(a.req.input.text);
        // 事务性两阶段：先在临时数组中校验并组装全部宏，任一失败抛错即全部回滚（不写入 state.config.macros），全部通过后再一次性提交。
        const staged: MacroDefinition[] = [];
        const reservedNames = new Set(Object.values(state.config.macros).map((m) => m.name));
        for (const item of items) {
          if (item.name && item.name.length > 128) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "宏名称长度不能超过 128 个字符");
          }
          const cand = outcome.candidates.find((c) => c.candidateKey === item.candidateKey);
          if (!cand || cand.diagnostics.some((d) => d.severity === "error")) {
            throw new ApiRequestError("CANDIDATE_BLOCKED", `候选 ${item.candidateKey} 不存在或包含阻塞错误（事务已全部回滚）`);
          }
          // V1.2：写入前校验 launch_app 授权（未授权整批拒绝，不写入任何宏）
          assertMockExternalLaunchAuthorized(cand.program);
          const rawBase = item.name?.trim() || cand.suggestedName;
          let finalName = rawBase;
          let suffix = 2;
          while (reservedNames.has(finalName)) {
            finalName = `${rawBase} (${suffix})`;
            suffix += 1;
          }
          reservedNames.add(finalName);

          const id = makeId("macro");
          const srcKind = a.req.adapterId === "ghub.lua.static" ? "ghubLua" : "xmbc";
          const m: MacroDefinition = {
            id,
            name: finalName,
            notes: "",
            revision: 1,
            irVersion: 1,
            origin: {
              adapterId: a.req.adapterId,
              adapterVersion: "1.0.0",
              sourceKind: srcKind,
              sourceApp: a.req.input.declaredSourceApp ?? null,
              sourceAppVersion: a.req.input.declaredSourceVersion ?? null,
              sourceHash: "2".repeat(64),
              importedAt: nowIso(),
              downgradeNotes: cand.downgradeNotes ?? [],
            },
            triggerHint: cand.triggerHint ?? null,
            defaults: { clickHoldMs: a.req.options.clickHoldMs ?? 10 },
            program: structuredClone(cand.program),
            sourceText: a.req.input.text,
            executionMode: cand.executionMode ?? "staticIr",
          };
          staged.push(m);
        }
        for (const m of staged) {
          state.config.macros[m.id] = m;
        }
        pushLog("info", `导入 ${staged.length} 个宏到宏库（未绑定、未运行）`);
        return "items" in a.req ? staged.map(detailOf) : detailOf(staged[0]);
      }
      case "apply_macro_ir_draft": {
        const a = args as CommandArgs<"apply_macro_ir_draft">;
        const m = requireMacro(a.id);
        if ((m.executionMode ?? "staticIr") === "luaRuntime") {
          throw new ApiRequestError(
            "CONFIG_SCHEMA_INVALID",
            "沙箱运行时脚本按事件动态执行，不支持静态 IR 步骤编辑",
          );
        }
        const draft = a.draftIr as { root?: IrNode; irVersion?: number } | null;
        if (!draft || typeof draft !== "object" || !draft.root) {
          throw new ApiRequestError("IR_VALIDATION_FAILED", "草稿 IR 缺少 root 字段", {
            diagnostics: [
              { severity: "error", code: "IR_VALIDATION_FAILED", message: "草稿 IR 缺少 root 字段", nodePath: "root" },
            ],
          });
        }
        const diags = validateMockIr({ irVersion: draft.irVersion ?? 1, root: draft.root });
        if (diags.length > 0) {
          throw new ApiRequestError(diags[0].code, `草稿校验未通过：${diags[0].message}（旧版本 revision=${m.revision} 保持不变）`, {
            diagnostics: diags,
          });
        }
        // V1.2：应用草稿前校验 launch_app 授权（未授权旧 revision 保持不变）
        assertMockExternalLaunchAuthorized({ irVersion: 1, root: draft.root });
        m.program = structuredClone({ irVersion: 1, root: draft.root });
        m.revision += 1;
        pushLog("info", `宏「${m.name}」草稿 IR 已应用，revision=${m.revision}`);
        return detailOf(m);
      }
      case "recompile_macro_from_xmbc": {
        const a = args as CommandArgs<"recompile_macro_from_xmbc">;
        const m = requireMacro(a.id);
        if ((m.executionMode ?? "staticIr") === "luaRuntime") {
          throw new ApiRequestError(
            "CONFIG_SCHEMA_INVALID",
            "沙箱运行时脚本不支持用 XMBC 文本重编译（请编辑 Lua 原文）",
          );
        }
        const outcome = makeXmbcCandidate(a.source);
        if (outcome.candidates.length === 0 || outcome.diagnostics.some((d) => d.severity === "error")) {
          throw new ApiRequestError(
            outcome.diagnostics.find((d) => d.severity === "error")?.code ?? "XMBC_UNKNOWN_TAG",
            outcome.diagnostics.find((d) => d.severity === "error")?.message ?? "XMBC 编译失败（已保留旧 revision）",
            { diagnostics: outcome.diagnostics },
          );
        }
        // V1.2：重编译前校验 launch_app 授权（未授权旧 revision 保持不变）
        assertMockExternalLaunchAuthorized(outcome.candidates[0].program);
        m.program = structuredClone(outcome.candidates[0].program);
        m.sourceText = a.source;
        m.origin.sourceKind = "xmbc";
        m.origin.adapterId = "xmbc.simkeys";
        m.revision += 1;
        pushLog("info", `宏「${m.name}」已从 XMBC 文本重新编译（Mock），revision=${m.revision}`);
        return detailOf(m);
      }
      case "duplicate_macro": {
        const a = args as CommandArgs<"duplicate_macro">;
        const src = requireMacro(a.id);
        const copy: MacroDefinition = structuredClone(src);
        copy.id = makeId("macro");
        copy.name = uniqueMockName(a.newName?.trim() || `${src.name} 副本`);
        copy.revision = 1;
        state.config.macros[copy.id] = copy;
        return detailOf(copy);
      }
      case "rename_macro": {
        const a = args as CommandArgs<"rename_macro">;
        const m = requireMacro(a.id);
        if (!a.name.trim()) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "宏名称不能为空");
        if (a.name.trim().length > 128) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "宏名称长度不能超过 128 个字符");
        }
        m.name = a.name.trim();
        return detailOf(m);
      }
      case "delete_macro": {
        const a = args as CommandArgs<"delete_macro">;
        requireMacro(a.id);
        const refs = referenceCount(a.id);
        if (refs > 0 && !a.unbindReferences) {
          throw new ApiRequestError("MACRO_IN_USE", `宏仍被 ${refs} 条绑定引用`, {
            referenceCount: refs,
            references: state.config.profiles
              .filter((p) =>
                p.bindings.some(
                  (b) => b.macroId === a.id || b.onPressMacroId === a.id || b.onReleaseMacroId === a.id,
                ),
              )
              .map((p) => p.name),
          });
        }
        for (const p of state.config.profiles) {
          p.bindings = p.bindings.filter(
            (b) =>
              b.macroId !== a.id &&
              b.onPressMacroId !== a.id &&
              b.onReleaseMacroId !== a.id,
          );
        }
        delete state.config.macros[a.id];
        return null;
      }
      case "export_macro_xmbc": {
        const a = args as CommandArgs<"export_macro_xmbc">;
        const m = requireMacro(a.id);
        if ((m.executionMode ?? "staticIr") === "luaRuntime") {
          return {
            macroId: m.id,
            ok: false,
            text: null,
            byteLength: 0,
            message: "沙箱运行时脚本不支持 XMBC 导出/静态步骤编辑（由隔离 Lua 运行时执行）",
            diagnostics: [
              {
                severity: "error",
                code: "XMBC_EXPORT_UNSUPPORTED",
                message: "沙箱运行时脚本（Lua 5.1）按事件动态执行，不是固定线性指令，无法导出为 XMBC 文本",
              },
            ],
          };
        }
        const exp = mockExportXmbcText(m.program);
        if (!exp.ok) {
          return {
            macroId: m.id,
            ok: false,
            text: null,
            byteLength: 0,
            message: "部分 IR 步骤超出纯 XMBC 文本表达能力（Mock 导出预览，不影响本软件直接运行）",
            diagnostics: exp.diagnostics,
          };
        }
        return {
          macroId: m.id,
          ok: true,
          text: exp.text,
          byteLength: new TextEncoder().encode(exp.text).length,
          message: null,
          diagnostics: [
            {
              severity: "info",
              code: "MOCK_PREVIEW_NOTE",
              message: "Mock 简化 XMBC 导出预览；真实导出由 Rust source-xmbc 生成并保证确定性",
            },
          ],
        };
      }
      case "list_profiles":
        // ProfilesStateDto.masterEnabled 为引擎运行时 masterEnabled（与 get_engine_status 一致），非持久化 config.masterEnabled
        return {
          profiles: structuredClone(state.config.profiles).sort((a, b) => a.order - b.order),
          activeProfileId: state.config.activeProfileId,
          masterEnabled: effectiveMaster(),
        };
      case "create_profile": {
        const a = args as CommandArgs<"create_profile">;
        if (state.config.profiles.length >= 100) {
          throw new ApiRequestError("PROFILE_LIMIT_EXCEEDED", "方案数量已达上限 100 套");
        }
        const maxOrder = Math.max(0, ...state.config.profiles.map((p) => p.order));
        let bindings: Binding[] = [];
        let layers: ProfileLayer[] = [];
        if (a.copyFromId) {
          const src = requireProfile(a.copyFromId);
          bindings = structuredClone(src.bindings).map((b) => ({
            ...b,
            id: makeId("bind"),
          }));
          layers = structuredClone(src.layers ?? []).map((layer) => ({
            ...layer,
            id: makeId("layer"),
            bindings: (layer.bindings ?? []).map((b) => ({ ...b, id: makeId("bind") })),
          }));
        }
        const p: Profile = {
          id: makeId("profile"),
          name: uniqueProfileName(a.name.trim() || `未命名方案 ${state.config.profiles.length + 1}`),
          notes: "",
          order: maxOrder + 1,
          bindings,
          createdAt: nowIso(),
          updatedAt: nowIso(),
          autoSwitchRule: { processNames: [], excludePathSubstrings: [] },
          layers,
        };
        state.config.profiles.push(p);
        return structuredClone(p);
      }
      case "rename_profile": {
        const a = args as CommandArgs<"rename_profile">;
        const p = requireProfile(a.id);
        if (!a.name.trim()) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "方案名称不能为空");
        p.name = uniqueProfileNameExcluding(a.name.trim(), p.id);
        p.notes = a.notes;
        p.updatedAt = nowIso();
        emitStatus();
        return structuredClone(p);
      }
      case "delete_profile": {
        const a = args as CommandArgs<"delete_profile">;
        if (state.config.profiles.length <= 1) {
          throw new ApiRequestError("PROFILE_MIN_REQUIRED", "至少需要保留一套方案");
        }
        requireProfile(a.id);
        state.config.profiles = state.config.profiles.filter((p) => p.id !== a.id);
        if (state.config.activeProfileId === a.id) {
          const remaining = [...state.config.profiles].sort((x, y) => x.order - y.order);
          switchToProfile(remaining[0].id);
        }
        return {
          profiles: structuredClone(state.config.profiles).sort((x, y) => x.order - y.order),
          activeProfileId: state.config.activeProfileId,
          masterEnabled: effectiveMaster(),
        };
      }
      case "reorder_profiles": {
        const a = args as CommandArgs<"reorder_profiles">;
        if (a.orderedIds.length !== state.config.profiles.length) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "排序列表必须包含全部方案 ID");
        }
        a.orderedIds.forEach((id, idx) => {
          requireProfile(id).order = idx;
        });
        state.config.profiles.sort((x, y) => x.order - y.order);
        return {
          profiles: structuredClone(state.config.profiles).sort((x, y) => x.order - y.order),
          activeProfileId: state.config.activeProfileId,
          masterEnabled: effectiveMaster(),
        };
      }
      case "upsert_binding": {
        const a = args as CommandArgs<"upsert_binding">;
        const p = requireProfile(a.profileId);
        const b = structuredClone(a.binding);
        if (!b.id) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "绑定 ID 不能为空");
        if (b.mode === "pressReleasePair") {
          if (!b.onPressMacroId && !b.onReleaseMacroId) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "成对模式至少选择一个按下或松开宏");
          }
          if (b.macroId) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "成对模式 macroId 必须为 null");
          if (b.onPressMacroId) requireMacro(b.onPressMacroId);
          if (b.onReleaseMacroId) requireMacro(b.onReleaseMacroId);
        } else {
          if (!b.macroId) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "必须选择一个宏");
          requireMacro(b.macroId);
        }
        if (b.mode === "holdRepeat" || b.mode === "toggle") {
          const r = b.repeatIntervalMs ?? 10;
          if (r < 1 || r > 5000) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "repeatIntervalMs 必须在 1..=5000 范围内");
          }
        }
        if (b.trigger.type === "keyboard_hotkey") {
          const hasMod = b.trigger.ctrl || b.trigger.alt || b.trigger.shift || b.trigger.win;
          const vkName = b.trigger.key.kind === "named" ? b.trigger.key.name : "";
          if (!hasMod && /^[A-Za-z0-9]$/.test(vkName)) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "普通字母/数字热键必须带至少一个修饰键");
          }
        }
        let layer: ProfileLayer | null = null;
        if (a.layerId) {
          layer = (p.layers ?? []).find((l) => l.id === a.layerId) ?? null;
          if (!layer) throw new ApiRequestError("LAYER_NOT_FOUND", `临时层不存在：${a.layerId}`);
          layer.bindings ??= [];
        }
        const holdConflict = (p.layers ?? []).find(
          (l) => JSON.stringify(l.holdTrigger) === JSON.stringify(b.trigger),
        );
        if (holdConflict) {
          throw new ApiRequestError(
            "BINDING_TRIGGER_CONFLICT",
            `触发器 ${triggerLabel(b.trigger)} 是临时层「${holdConflict.name}」的层触发键，不能同时作为绑定触发器`,
          );
        }
        const scopeBindings = layer ? layer.bindings! : p.bindings;
        const dup = scopeBindings.find(
          (other) =>
            other.id !== b.id &&
            JSON.stringify(other.trigger) === JSON.stringify(b.trigger),
        );
        if (dup) {
          throw new ApiRequestError(
            "BINDING_TRIGGER_CONFLICT",
            `触发器 ${triggerLabel(b.trigger)} 在${layer ? `临时层「${layer.name}」` : "本方案"}已被其他绑定占用`,
          );
        }
        const idx = scopeBindings.findIndex((x) => x.id === b.id);
        if (idx >= 0) scopeBindings[idx] = b;
        else {
          if (scopeBindings.length >= 64) {
            throw new ApiRequestError("BINDING_LIMIT_EXCEEDED", "单方案绑定数量已达上限 64 条");
          }
          scopeBindings.push(b);
        }
        if (layer) layer.updatedAt = nowIso();
        p.updatedAt = nowIso();
        return structuredClone(p);
      }
      case "remove_binding": {
        const a = args as CommandArgs<"remove_binding">;
        const p = requireProfile(a.profileId);
        if (a.layerId) {
          const layer = (p.layers ?? []).find((l) => l.id === a.layerId);
          if (!layer) throw new ApiRequestError("LAYER_NOT_FOUND", `临时层不存在：${a.layerId}`);
          layer.bindings = (layer.bindings ?? []).filter((b) => b.id !== a.bindingId);
          layer.updatedAt = nowIso();
        } else {
          p.bindings = p.bindings.filter((b) => b.id !== a.bindingId);
        }
        p.updatedAt = nowIso();
        return structuredClone(p);
      }
      case "create_profile_layer": {
        const a = args as CommandArgs<"create_profile_layer">;
        const p = requireProfile(a.profileId);
        const layers = (p.layers ??= []);
        if (layers.length >= 5) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "方案临时层数量已达上限 5");
        }
        const name = a.name.trim();
        if (!name) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "临时层名称不能为空");
        if ([...name].length > 40) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "临时层名称长度不能超过 40 个字符");
        }
        if (layers.some((l) => l.name.trim() === name)) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", `方案已存在同名临时层「${name}」`);
        }
        assertMockLayerHoldTriggerShape(a.holdTrigger);
        const holdError = validateMockLayerHoldTrigger(a.holdTrigger, p, undefined);
        if (holdError) throw new ApiRequestError("BINDING_TRIGGER_CONFLICT", `层触发键不可用：${holdError}`);
        const now = nowIso();
        layers.push({
          id: makeId("layer"),
          name,
          holdTrigger: structuredClone(a.holdTrigger),
          bindings: [],
          createdAt: now,
          updatedAt: now,
        });
        p.updatedAt = now;
        return structuredClone(p);
      }
      case "update_profile_layer": {
        const a = args as CommandArgs<"update_profile_layer">;
        const p = requireProfile(a.profileId);
        const layers = p.layers ?? [];
        const idx = layers.findIndex((l) => l.id === a.layerId);
        if (idx < 0) throw new ApiRequestError("LAYER_NOT_FOUND", `临时层不存在：${a.layerId}`);
        const name = a.name.trim();
        if (!name) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "临时层名称不能为空");
        if ([...name].length > 40) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "临时层名称长度不能超过 40 个字符");
        }
        if (layers.some((l, i) => i !== idx && l.name.trim() === name)) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", `方案已存在同名临时层「${name}」`);
        }
        assertMockLayerHoldTriggerShape(a.holdTrigger);
        const holdError = validateMockLayerHoldTrigger(a.holdTrigger, p, a.layerId);
        if (holdError) throw new ApiRequestError("BINDING_TRIGGER_CONFLICT", `层触发键不可用：${holdError}`);
        const now = nowIso();
        layers[idx] = {
          ...layers[idx],
          name,
          holdTrigger: structuredClone(a.holdTrigger),
          updatedAt: now,
        };
        p.updatedAt = now;
        return structuredClone(p);
      }
      case "delete_profile_layer": {
        const a = args as CommandArgs<"delete_profile_layer">;
        const p = requireProfile(a.profileId);
        const layers = p.layers ?? [];
        if (!layers.some((l) => l.id === a.layerId)) {
          throw new ApiRequestError("LAYER_NOT_FOUND", `临时层不存在：${a.layerId}`);
        }
        p.layers = layers.filter((l) => l.id !== a.layerId);
        p.updatedAt = nowIso();
        return structuredClone(p);
      }
      case "switch_profile": {
        const a = args as CommandArgs<"switch_profile">;
        return switchToProfile(a.id);
      }
      case "switch_profile_relative": {
        const a = args as CommandArgs<"switch_profile_relative">;
        const sorted = [...state.config.profiles].sort((x, y) => x.order - y.order);
        const idx = sorted.findIndex((p) => p.id === state.config.activeProfileId);
        const nextIdx = (((idx + a.delta) % sorted.length) + sorted.length) % sorted.length;
        return switchToProfile(sorted[nextIdx].id);
      }
      case "set_master_enabled": {
        const a = args as CommandArgs<"set_master_enabled">;
        if (a.enabled) {
          state.emergencyStopped = false;
          state.statusMessage = undefined;
          state.runState = "running";
          pushLog("info", "总开关已开启（已建立释放屏障，按住未松开的键需先松开再按）");
        } else {
          state.runState = "paused";
          clearAllTasks("总开关已关闭");
          cancelActiveTestSessions("总开关关闭取消了真实测试");
          pushLog("info", "总开关已关闭（宏已暂停），所有运行中任务已停止");
        }
        state.config.masterEnabled = a.enabled;
        emitStatus();
        return statusDto();
      }
      case "emergency_stop": {
        state.emergencyStopped = true;
        state.config.masterEnabled = false;
        state.runState = "emergencyStopped";
        state.statusMessage = "已触发急停（Fail-Closed），需手动恢复总开关";
        clearAllTasks("紧急停止已触发");
        cancelActiveTestSessions("紧急停止取消了真实测试");
        pushLog("warning", "紧急停止已触发：停止所有宏、释放全部持有按键并关闭总开关", "ENGINE_EMERGENCY_STOPPED");
        emitStatus();
        return statusDto();
      }
      case "get_engine_status":
        return statusDto();
      case "list_running_tasks":
        return [...state.runningTasks.values()].map((t) => structuredClone(t.dto));
      case "stop_task": {
        const a = args as CommandArgs<"stop_task">;
        const entry = state.runningTasks.get(a.taskId);
        if (entry) {
          // 同步取消关联的真实测试会话
          for (const s of state.testSessions.values()) {
            if (s.taskId === a.taskId) {
              if (s.finishTimer) clearTimeout(s.finishTimer);
              s.dto.status = "cancelled";
              s.dto.message = "通过运行监控单独停止任务";
            }
          }
          removeRunningTask(a.taskId, `用户手动停止任务「${entry.dto.macroName}」，已释放其持有按键`);
        }
        return null;
      }
      case "dry_run_macro": {
        const a = args as CommandArgs<"dry_run_macro">;
        const m = requireMacro(a.id);
        const skip = a.skipDelays ?? true;
        if ((m.executionMode ?? "staticIr") === "luaRuntime") {
          return {
            macroId: m.id,
            skipDelays: skip,
            completed: false,
            truncated: false,
            virtualDurationMs: 0,
            displayDurationMs: 0,
            elapsedWallMicros: 0,
            actionCount: 0,
            actions: [],
            notes: [
              "沙箱运行时脚本按事件动态执行（含状态机/物理按键查询），无法静态 DryRun 推演；请绑定触发键后通过真实触发流程验证（Mock 提示）",
            ],
          };
        }
        const actions: DryRunActionDto[] = [];
        let virtualTime = 0;
        let displayTime = 0;
        let actionCount = 0;
        let truncated = false;
        const MAX_ITEMS = 500;

        const advance = (ms: number) => {
          virtualTime += ms;
          displayTime += skip ? 0 : ms;
        };
        const pushAct = (action: InputAction, summary: string) => {
          actionCount += 1;
          if (actions.length >= MAX_ITEMS) {
            truncated = true;
            return;
          }
          const item: DryRunActionDto = {
            sequence: actions.length,
            timeMs: displayTime,
            virtualTimeMs: virtualTime,
            summary,
            action,
          };
          actions.push(item);
        };
        let iterations = 0;
        const walk = (n: IrNode) => {
          iterations += 1;
          if (iterations > 3000) {
            truncated = true;
            return;
          }
          switch (n.type) {
            case "sequence":
              n.steps.forEach(walk);
              break;
            case "repeat_times": {
              const count = Math.min(n.count, 50);
              for (let i = 0; i < count; i += 1) n.steps.forEach(walk);
              if (n.count > count) truncated = true;
              break;
            }
            case "key_down":
              pushAct({ type: "key_down", key: n.key }, `键盘按下 ${n.key.kind === "named" ? n.key.name : "键"}`);
              break;
            case "key_up":
              pushAct({ type: "key_up", key: n.key }, `键盘松开 ${n.key.kind === "named" ? n.key.name : "键"}`);
              break;
            case "key_tap": {
              const h = n.holdMs ?? m.defaults.clickHoldMs ?? 10;
              pushAct({ type: "key_down", key: n.key }, `键盘点击：按下 ${n.key.kind === "named" ? n.key.name : "键"}`);
              advance(h);
              pushAct({ type: "key_up", key: n.key }, `键盘点击：松开 ${n.key.kind === "named" ? n.key.name : "键"}`);
              break;
            }
            case "mouse_down":
              pushAct({ type: "mouse_down", button: n.button }, `鼠标 ${n.button} 按下`);
              break;
            case "mouse_up":
              pushAct({ type: "mouse_up", button: n.button }, `鼠标 ${n.button} 松开`);
              break;
            case "mouse_click": {
              const h = n.holdMs ?? m.defaults.clickHoldMs ?? 10;
              pushAct({ type: "mouse_down", button: n.button }, `鼠标 ${n.button} 单击：按下`);
              advance(h);
              pushAct({ type: "mouse_up", button: n.button }, `鼠标 ${n.button} 单击：松开`);
              break;
            }
            case "mouse_move_relative":
              pushAct({ type: "mouse_move_relative", dx: n.dx, dy: n.dy }, `鼠标相对移动 (${n.dx}, ${n.dy})`);
              break;
            case "mouse_move_absolute":
              pushAct(
                { type: "mouse_move_absolute", x: n.x, y: n.y, space: n.space },
                `鼠标移动到绝对坐标 (${n.x}, ${n.y})`,
              );
              break;
            case "mouse_wheel_vertical":
              pushAct({ type: "mouse_wheel_vertical", clicks: n.clicks }, `垂直滚轮 ${n.clicks} 格`);
              break;
            case "mouse_wheel_horizontal":
              pushAct({ type: "mouse_wheel_horizontal", clicks: n.clicks }, `水平滚轮 ${n.clicks} 格`);
              break;
            case "delay_ms":
              advance(n.ms);
              break;
            case "random_delay_ms":
              advance(Math.round((n.minMs + n.maxMs) / 2));
              break;
            case "type_text": {
              const chars = Array.from(n.text);
              for (const ch of chars) {
                advance(2);
                pushAct({ type: "type_char", ch }, `Unicode 文本输入（字符已脱敏，共 ${chars.length} 字符）`);
              }
              break;
            }
            case "release_modifiers":
              for (const mod of ["LCTRL", "LALT", "LSHIFT", "LWIN"]) {
                pushAct({ type: "key_up", key: key(mod) }, `释放修饰键 ${mod}`);
              }
              break;
          }
        };
        walk(m.program.root);
        const trace: DryRunTraceDto = {
          macroId: m.id,
          skipDelays: skip,
          completed: !truncated,
          truncated,
          virtualDurationMs: virtualTime,
          displayDurationMs: displayTime,
          elapsedWallMicros: 800 + actions.length * 15,
          actionCount,
          actions,
          notes: [
            "Mock 纯 DryRun 推演结果（不发送真实键鼠输入）；type_text 已按字符展开并脱敏摘要",
            ...(skip ? ["已开启忽略等待：Delay 不计入展示时间 timeMs，偏移见 virtualTimeMs - timeMs"] : []),
          ],
        };
        return trace;
      }
      case "test_macro_live": {
        const a = args as CommandArgs<"test_macro_live">;
        const m = requireMacro(a.id);
        if ((m.executionMode ?? "staticIr") === "luaRuntime") {
          throw new ApiRequestError(
            "CONFIG_SCHEMA_INVALID",
            "沙箱运行时脚本依赖真实物理按键状态与事件流，不支持静态真实测试倒计时；请绑定触发键后在目标窗口直接验证",
          );
        }
        if (state.emergencyStopped || state.runState === "emergencyStopped") {
          throw new ApiRequestError("ENGINE_EMERGENCY_STOPPED", "当前处于紧急停止保护状态，请先开启顶部总开关恢复后再进行真实测试");
        }
        if (state.runState === "rateLimited") {
          throw new ApiRequestError("ENGINE_RATE_LIMIT_TRIPPED", "当前处于超速率保护状态，请先恢复总开关");
        }
        if (a.countdownMs < 0 || a.countdownMs > 10_000) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "countdownMs 必须在 0..=10000 范围内");
        }
        const sessionId = makeId("test");
        const dto: TestSessionDto = {
          sessionId,
          macroId: m.id,
          countdownMs: a.countdownMs,
          status: "countingDown",
        };
        const entry: TestSessionEntry = { dto };
        entry.timer = setTimeout(() => {
          const cur = state.testSessions.get(sessionId);
          if (!cur || cur.dto.status !== "countingDown") return;
          cur.dto.status = "running";
          emitStatus();
          const taskId = startMockTask({
            macroId: m.id,
            macroName: `${m.name}（真实测试 Mock）`,
            mode: "onPress",
            durationMs: 1800,
            isLiveTest: true,
          });
          cur.taskId = taskId;
          cur.finishTimer = setTimeout(() => {
            const fin = state.testSessions.get(sessionId);
            if (fin && fin.dto.status === "running") {
              fin.dto.status = "completed";
              state.todayTriggerCount += 1;
              removeRunningTask(taskId);
              pushLog("info", `真实测试宏「${m.name}」已完成（Mock，无真实输入）`);
              emitStatus();
            }
          }, 1850);
        }, a.countdownMs);
        state.testSessions.set(sessionId, entry);
        emitStatus();
        return { ...dto };
      }
      case "cancel_live_test": {
        const a = args as CommandArgs<"cancel_live_test">;
        const cur = state.testSessions.get(a.sessionId);
        if (cur) {
          if (cur.timer) clearTimeout(cur.timer);
          if (cur.finishTimer) clearTimeout(cur.finishTimer);
          if (cur.taskId) removeRunningTask(cur.taskId);
          if (cur.dto.status === "countingDown" || cur.dto.status === "running") {
            cur.dto.status = "cancelled";
            cur.dto.message = "用户主动取消测试";
          }
          emitStatus();
          emitTasksChanged();
        }
        return null;
      }
      case "get_recent_logs": {
        const a = args as CommandArgs<"get_recent_logs">;
        return state.logs.slice(0, Math.max(0, Math.min(a.limit ?? 100, 500))).map((l) => ({ ...l }));
      }
      case "clear_runtime_logs":
        state.logs = [];
        return null;
      case "prepare_external_launch_authorization": {
        const a = args as CommandArgs<"prepare_external_launch_authorization">;
        const normalized = normalizeMockExternalLaunchPath(a.path);
        if (!normalized) {
          throw new ApiRequestError(
            "EXTERNAL_LAUNCH_INVALID_PATH",
            "外部程序启动路径非法：需为带盘符的本地绝对 .exe 路径（Mock 不校验文件是否真实存在）",
          );
        }
        const fileName = normalized.split(BS).pop() || normalized;
        return {
          normalizedPath: normalized,
          fileName,
          fileSizeBytes: 65536,
          warning:
            "高风险：授权并开启总开关后，任何已保存的宏都可以在不再次确认的情况下启动该程序。仅授权你完全信任且路径固定的 .exe；程序被移动、删除，或在其路径上被替换为符号链接/重解析点等导致规范化路径变化时，运行时将拒绝启动（仅校验路径与文件属性，不校验文件内容哈希）。",
        };
      }
      case "authorize_external_launch": {
        const a = args as CommandArgs<"authorize_external_launch">;
        const normalized = normalizeMockExternalLaunchPath(a.path);
        if (!normalized) {
          throw new ApiRequestError(
            "EXTERNAL_LAUNCH_INVALID_PATH",
            "外部程序启动路径非法：需为带盘符的本地绝对 .exe 路径",
          );
        }
        const list = state.config.settings.externalLaunchAllowedPaths ?? [];
        if (!list.some((p) => externalLaunchPathEquals(p, normalized))) {
          if (list.length >= 32) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "外部程序启动允许列表最多 32 条");
          }
          state.config.settings.externalLaunchAllowedPaths = [...list, normalized];
        }
        pushLog("info", `已显式授权外部程序启动路径（Mock）：${normalized}`, "EXTERNAL_LAUNCH_ALLOWED");
        return structuredClone(state.config.settings);
      }
      case "revoke_external_launch": {
        const a = args as CommandArgs<"revoke_external_launch">;
        if (!normalizeMockExternalLaunchPath(a.path)) {
          throw new ApiRequestError(
            "EXTERNAL_LAUNCH_INVALID_PATH",
            "撤销路径非法：需为带盘符的本地绝对 .exe 路径",
          );
        }
        const normalized = normalizeMockExternalLaunchPath(a.path)!;
        const list = state.config.settings.externalLaunchAllowedPaths ?? [];
        state.config.settings.externalLaunchAllowedPaths = list.filter(
          (p) => !externalLaunchPathEquals(p, normalized),
        );
        pushLog("info", `已撤销外部程序启动授权路径（Mock）：${normalized}`);
        return structuredClone(state.config.settings);
      }
      case "set_external_launch_enabled": {
        const a = args as CommandArgs<"set_external_launch_enabled">;
        state.config.settings.externalLaunchEnabled = a.enabled;
        pushLog(
          "info",
          `外部程序启动总开关已${a.enabled ? "开启" : "关闭"}（Mock；已授权路径 ${state.config.settings.externalLaunchAllowedPaths?.length ?? 0} 条）`,
        );
        return structuredClone(state.config.settings);
      }
      case "get_settings":
        return structuredClone(state.config.settings);
      case "update_settings": {
        const a = args as CommandArgs<"update_settings">;
        const s = a.patch;
        if (
          s.externalLaunchEnabled !== state.config.settings.externalLaunchEnabled ||
          JSON.stringify(s.externalLaunchAllowedPaths ?? []) !==
            JSON.stringify(state.config.settings.externalLaunchAllowedPaths ?? [])
        ) {
          throw new ApiRequestError(
            "CONFIG_SCHEMA_INVALID",
            "外部程序启动授权字段必须通过 authorize_external_launch、revoke_external_launch 或 set_external_launch_enabled 专用命令修改",
          );
        }
        if (s.maxConcurrentTasks < 1 || s.maxConcurrentTasks > 32) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "maxConcurrentTasks 必须在 1..=32", {
            diagnostics: [{ severity: "error", code: "CONFIG_SCHEMA_INVALID", message: "maxConcurrentTasks 必须在 1..=32" }],
          });
        }
        if (s.clickHoldMs < 0 || s.clickHoldMs > 600_000) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "clickHoldMs 必须在 0..=600000 范围内");
        }
        if (s.maxInputEventsPerSecond < 1) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "maxInputEventsPerSecond 必须 ≥ 1");
        }
        if (!s.hotkeys.emergencyStop) {
          throw new ApiRequestError("EMERGENCY_HOTKEY_REQUIRED", "紧急停止热键不可删除");
        }
        const named = [
          { label: "上一套方案", c: s.hotkeys.prevProfile },
          { label: "下一套方案", c: s.hotkeys.nextProfile },
          { label: "总开关", c: s.hotkeys.masterToggle },
          { label: "紧急停止", c: s.hotkeys.emergencyStop },
          ...s.hotkeys.directProfiles.map((c, i) => ({ label: `直达方案 ${i + 1}`, c })),
        ].filter((x): x is { label: string; c: NonNullable<typeof x.c> } => x.c !== null);
        const seen = new Map<string, string>();
        for (const item of named) {
          const c = item.c;
          const keyId = `${c.ctrl}|${c.alt}|${c.shift}|${c.win}|${c.key.kind === "named" ? c.key.name.toUpperCase() : JSON.stringify(c.key)}`;
          const prev = seen.get(keyId);
          if (prev) {
            throw new ApiRequestError("HOTKEY_CONFLICT", `全局热键重复：「${item.label}」与「${prev}」冲突`, {
              diagnostics: [
                {
                  severity: "error",
                  code: "HOTKEY_CONFLICT",
                  message: `全局热键重复：「${item.label}」与「${prev}」冲突`,
                },
              ],
            });
          }
          seen.set(keyId, item.label);
          const kName = c.key.kind === "named" ? c.key.name.toUpperCase() : "";
          if (!c.ctrl && !c.alt && !c.shift && !c.win && /^[A-Z0-9]$/.test(kName)) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", `「${item.label}」为裸字母/数字热键，必须至少包含一个修饰键`);
          }
        }
        state.config.settings = structuredClone(s);
        emitStatus();
        return structuredClone(state.config.settings);
      }
      case "restart_as_admin":
        pushLog("info", "Mock 环境：真实环境将先通过 UAC 启动管理员实例，成功后再安全停宏释放按键并退出旧实例（取消 UAC 时旧实例继续运行）");
        return null;
      case "export_config_bundle": {
        const a = args as CommandArgs<"export_config_bundle">;
        if (!a.path.trim()) throw new ApiRequestError("INPUT_FILE_IO", "导出路径不能为空");
        pushLog("info", `配置包导出请求（Mock 未实际写磁盘）：${a.path}`);
        return null;
      }
      case "preview_import_bundle": {
        const a = args as CommandArgs<"preview_import_bundle">;
        if (!a.path.trim()) throw new ApiRequestError("INPUT_FILE_IO", "配置包路径不能为空");
        pushLog("info", `预览导入配置包（Mock 内存预览快照）：${a.path}`);
        const token = makeId("preview");
        const missing = a.path.toLowerCase().includes("missing");
        state.importTokens.set(token, {
          macroCount: 2,
          macroNames: ["导入示例宏 A（Mock）", "导入示例宏 B（Mock）"],
          profileName: "导入的方案",
          bindingCount: 2,
        });
        const diags: Diagnostic[] = [
          {
            severity: "info",
            code: "MOCK_PREVIEW_NOTE",
            message: "Mock 配置包预览：确认导入后将在内存宏库与方案列表中实际生成示例数据",
          },
          {
            severity: "info",
            code: "BUNDLE_EXTERNAL_LAUNCH_RESET",
            message:
              "导入配置包不会继承外部程序启动授权：导入提交后本机「外部程序启动」总开关将强制关闭、允许列表清空，需重新显式两步确认授权",
          },
        ];
        if (missing) {
          diags.push({
            severity: "warning",
            code: "MACRO_NOT_FOUND",
            message: "演示：包内存在 1 条本机与包内均缺失的外部宏引用，导入时将移除对应绑定",
          });
        }
        return {
          previewToken: token,
          exportedAt: nowIso(),
          macroCount: 2,
          profileCount: 1,
          bindingCount: 2,
          duplicateMacroCount: 1,
          profiles: [{ id: "import-p1", name: "导入的方案", bindingCount: 2 }],
          macroNames: ["导入示例宏 A（Mock）", "导入示例宏 B（Mock）"],
          missingMacroRefs: missing ? ["missing-external-macro-id"] : [],
          resolvableExternalMacroRefs: [],
          diagnostics: diags,
        };
      }
      case "commit_import_bundle": {
        const a = args as CommandArgs<"commit_import_bundle">;
        const cached = state.importTokens.get(a.previewToken);
        if (!cached) {
          throw new ApiRequestError("IMPORT_PREVIEW_NOT_FOUND", "预览 Token 不存在、已过期或已被消费，请重新预览");
        }
        // 一次性消费 token（防文件替换攻击语义在 Mock 内存中也按快照缓存实现）
        state.importTokens.delete(a.previewToken);
        // V1.2：导入配置包强制重置外部程序启动授权（绝不继承）
        state.config.settings.externalLaunchEnabled = false;
        state.config.settings.externalLaunchAllowedPaths = [];
        const newMacroIds: string[] = [];
        cached.macroNames.forEach((nm, idx) => {
          const id = makeId("macro");
          newMacroIds.push(id);
          const m: MacroDefinition = {
            id,
            name: uniqueMockName(nm),
            notes: "通过配置包导入（Mock）",
            revision: 1,
            irVersion: 1,
            origin: {
              adapterId: "xmbc.simkeys",
              adapterVersion: "1.0.0",
              sourceKind: "xmbc",
              sourceApp: "MacroBridge Bundle",
              sourceAppVersion: "1",
              sourceHash: "4".repeat(64),
              importedAt: nowIso(),
              downgradeNotes: [],
            },
            triggerHint: null,
            defaults: { clickHoldMs: 10 },
            program: {
              irVersion: 1,
              root: {
                type: "sequence",
                steps: [{ type: "mouse_click", button: idx === 0 ? "Left" : "Right", holdMs: 10 }],
              },
            },
            sourceText: "{LMB}",
          };
          state.config.macros[id] = m;
        });
        const maxOrder = Math.max(0, ...state.config.profiles.map((p) => p.order));
        const bindings: Binding[] = newMacroIds.slice(0, cached.bindingCount).map((mid, idx) => ({
          id: makeId("bind"),
          trigger: { type: "mouse_button", button: idx === 0 ? "X2" : "Middle" },
          mode: "onPress",
          blockOriginal: false,
          retriggerPolicy: "ignoreIfRunning",
          repeatIntervalMs: 10,
          intervalIncludesBodyDelay: true,
          macroId: mid,
          onPressMacroId: null,
          onReleaseMacroId: null,
        }));
        const prof: Profile = {
          id: makeId("profile"),
          name: uniqueProfileName(cached.profileName),
          notes: "由配置包导入",
          order: maxOrder + 1,
          bindings,
          createdAt: nowIso(),
          updatedAt: nowIso(),
        };
        state.config.profiles.push(prof);
        pushLog("info", `配置包已合并导入：新增 ${newMacroIds.length} 个宏、1 套方案（默认不切换激活、不自动运行）`);
        if (a.resolution.switchToImportedProfile === true) {
          switchToProfile(prof.id);
        }
        return null;
      }
      case "start_input_self_test":
        state.selfTestActive = true;
        attachBrowserSelfTestListeners();
        pushLog("info", "输入自检会话已开启（仅推送离散按键/鼠标 down/up，不推送鼠标移动）");
        return null;
      case "stop_input_self_test":
        state.selfTestActive = false;
        if (state.selfTestCleanup) state.selfTestCleanup();
        return null;
      case "test_simulate_mouse_action": {
        const a = args as CommandArgs<"test_simulate_mouse_action">;
        if (!state.selfTestActive) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "自检会话未开启：请先点击“开启自检”后再执行模拟鼠标动作");
        }
        if (!Number.isInteger(a.buttonNumber) || a.buttonNumber < 1 || a.buttonNumber > 5) {
          throw new ApiRequestError("LUA_BAD_API_ARG", "测试按钮编号必须在 1..=5");
        }
        const mapped = state.config.settings.ghubActionButtonMap[a.buttonNumber - 1] ?? "Left";
        const button = mapped as PhysicalMouseButton;
        emitSelfTest({
          kind: "mouseDown",
          key: null,
          button,
          vk: MOUSE_VK[button] ?? null,
          isInjected: true,
          isSelfInjected: true,
          summary: `模拟动作 ${a.buttonNumber} → 按下 ${button}（映射后动作按钮）`,
          timestampMicros: monoMicros(),
          wouldTrigger: false,
        });
        setTimeout(() => {
          emitSelfTest({
            kind: "mouseUp",
            key: null,
            button,
            vk: MOUSE_VK[button] ?? null,
            isInjected: true,
            isSelfInjected: true,
            summary: `模拟动作 ${a.buttonNumber} → 松开 ${button}`,
            timestampMicros: monoMicros(),
            wouldTrigger: false,
          });
        }, state.config.settings.clickHoldMs + 40);

        if (state.runState === "running" && !state.emergencyStopped) {
          const activeProfile = state.config.profiles.find(
            (p) => p.id === state.config.activeProfileId,
          );
          const binding = activeProfile?.bindings.find(
            (b) => b.trigger.type === "mouse_button" && b.trigger.button === button,
          );
          if (binding) {
            const mid = binding.mode === "pressReleasePair" ? binding.onPressMacroId : binding.macroId;
            const m = mid ? state.config.macros[mid] : undefined;
            startMockTask({
              macroId: m?.id ?? null,
              macroName: m?.name ?? "模拟触发宏",
              mode: binding.mode === "pressReleasePair" ? "onPress" : binding.mode,
              durationMs: binding.mode === "holdRepeat" || binding.mode === "toggle" ? 6000 : 2500,
              isLiveTest: false,
              trigger: binding.trigger,
            });
          }
        }
        pushLog("info", `自检模拟鼠标动作编号 ${a.buttonNumber} → ${mapped}（Mock 未发送真实点击）`);
        return null;
      }
      case "cancel_request": {
        const a = args as CommandArgs<"cancel_request">;
        state.cancelledRequests.add(a.requestId);
        return null;
      }
      case "set_key_flash_enabled": {
        const a = args as CommandArgs<"set_key_flash_enabled">;
        const was = state.keyFlashActive;
        state.keyFlashActive = a.enabled;
        if (a.enabled) {
          attachBrowserKeyFlashListeners();
          if (!was) {
            pushLog("info", "鼠标按键位置高亮已开启（Mock：监听浏览器 mousedown/mouseup）");
          }
        } else {
          if (state.keyFlashCleanup) state.keyFlashCleanup();
          if (was) pushLog("info", "鼠标按键位置高亮已关闭");
        }
        return null;
      }
      case "set_mouse_identification_mode": {
        const a = args as CommandArgs<"set_mouse_identification_mode">;
        const was = state.mouseIdentActive;
        state.mouseIdentActive = a.enabled;
        if (a.enabled) {
          if (!was) {
            pushLog(
              "info",
              "已开启鼠标按键识别模式（Mock：右键/中键/X1/X2 仅高亮识别，屏蔽默认行为且不触发宏，左键保持正常）",
            );
          }
        } else if (was) {
          pushLog("info", "已关闭鼠标按键识别模式，已恢复鼠标默认行为");
        }
        return null;
      }
      case "preview_xmbc_config_file": {
        const a = args as CommandArgs<"preview_xmbc_config_file">;
        if (!a.path || !a.path.trim()) {
          throw new ApiRequestError("XMBC_CONFIG_XML_INVALID", "XMBC 配置文件路径为空");
        }
        const token = makeId("xmbc-preview");
        const disabledDiag = {
          severity: "info" as const,
          code: "XMBC_BUTTON_DISABLED",
          message: "按钮在 XMBC 配置中 active=\"false\"（已禁用）；仍解析展示，可按需勾选导入",
        };
        const preview: XmbcConfigPreviewDto = {
          previewToken: token,
          sourcePath: a.path,
          fileName: a.path.split(/[\\/]/).pop() || "XMBCSettings.xml",
          xmbcVersion: "2.20.5",
          profiles: [
            {
              key: "default:layer0",
              name: "默认方案（XMBC）",
              sourceLayer: 0,
              processRule: [],
              bindings: [],
              macroCount: 0,
              importable: false,
              diagnostics: [
                {
                  severity: "info",
                  code: "XMBC_DEFAULT_EMPTY",
                  message: "<Default> 全局默认配置未包含模拟按键映射（保留默认方案占位）",
                },
              ],
            },
            {
              key: "app:yuanshen.exe:layer0",
              name: "原神（XMBC）",
              sourceLayer: 0,
              sourceApplication: "yuanshen.exe",
              processRule: ["yuanshen.exe"],
              bindings: [
                {
                  key: "app:yuanshen.exe:layer0:XLeft",
                  button: "XLeft",
                  actionCode: 28,
                  desc: "冰神",
                  keysSource: "{LMB}{WAITMS:100}{LMB}",
                  trigger: "X1",
                  playbackMode: "onPress",
                  blockOriginal: true,
                  macroName: "冰神",
                  importable: true,
                  disabledInXmbc: true,
                  defaultSelected: false,
                  diagnostics: [disabledDiag],
                },
                {
                  key: "app:yuanshen.exe:layer0:XRight",
                  button: "XRight",
                  actionCode: 28,
                  desc: "火神",
                  keysSource: "{RMB}{WAITMS:100}{RMB}",
                  trigger: "X2",
                  playbackMode: "onPress",
                  blockOriginal: true,
                  macroName: "火神",
                  importable: true,
                  disabledInXmbc: true,
                  defaultSelected: false,
                  diagnostics: [disabledDiag],
                },
              ],
              macroCount: 2,
              importable: true,
              diagnostics: [],
            },
            {
              key: "app:yuanshen.exe:layer1",
              name: "原神 · 第 2 层（XMBC）",
              sourceLayer: 1,
              sourceApplication: "yuanshen.exe",
              processRule: ["yuanshen.exe"],
              bindings: [
                {
                  key: "app:yuanshen.exe:layer1:XLeft_Layer1",
                  button: "XLeft_Layer1",
                  actionCode: 28,
                  desc: "火神",
                  keysSource: "{LMB}{WAITMS:80}{LMB}",
                  trigger: "X1",
                  playbackMode: "onPress",
                  blockOriginal: true,
                  macroName: "火神 (2)",
                  importable: true,
                  disabledInXmbc: true,
                  defaultSelected: false,
                  diagnostics: [disabledDiag],
                },
              ],
              macroCount: 1,
              importable: true,
              diagnostics: [],
            },
          ],
          summary: { profiles: 3, bindings: 3, macros: 3, blocked: 0, unsupported: 2 },
          unsupported: [
            {
              profileName: "原神（XMBC）",
              sourceLayer: 0,
              button: "TiltLeft",
              actionCode: 40,
              desc: "",
              keysSource: "",
              category: "tiltWheel",
              reason: "TiltLeft/TiltRight/WheelUp/WheelDown 按钮在当前版本无对应触发器，未导入",
            },
            {
              profileName: "原神 · 第 2 层（XMBC）",
              sourceLayer: 1,
              button: "Left_Layer1",
              actionCode: 74,
              desc: "",
              keysSource: "",
              category: "nativeAction",
              reason: "原生动作码 action=74 无法映射为模拟按键，未导入",
            },
          ],
          diagnostics: [
            {
              severity: "info",
              code: "XMBC_SETTING_UNMAPPED",
              message: "应用「yuanshen.exe」设置 MatchType=1 无法映射为 MacroBridge 配置，未导入",
            },
            {
              severity: "info",
              code: "XMBC_SETTING_UNMAPPED",
              message: "应用「yuanshen.exe」设置 EnableScript=false 无法映射为 MacroBridge 配置，未导入",
            },
            {
              severity: "info",
              code: "XMBC_IMPORT_SAFETY",
              message:
                "导入不会自动切换方案、不会运行宏，也不会改变总开关/急停状态；请核对预览并勾选要导入的绑定",
            },
          ],
        };
        // V1.2：路径含 `run`（如 XMBCSettings-RUN.xml）时追加一条含 `{RUN:...}` 的演示绑定，
        // 用于在浏览器 Mock 中演示「预览 Warning → 未授权拒绝 → 授权后导入成功」完整链路。
        if (/run/i.test(a.path)) {
          const exePath = "C:" + BS + "Tools" + BS + "App.exe";
          const runBinding: XmbcPreviewBindingDto = {
            key: "app:yuanshen.exe:layer0:RunDemo",
            button: "XRight",
            actionCode: 28,
            desc: "启动外部程序演示",
            keysSource: `{RUN:${exePath}}`,
            trigger: "X2",
            playbackMode: "onPress",
            blockOriginal: true,
            macroName: "启动工具",
            importable: true,
            disabledInXmbc: false,
            defaultSelected: true,
            diagnostics: [
              {
                severity: "warning",
                code: "XMBC_RUN_REQUIRES_AUTHORIZATION",
                message: `该宏包含 1 个启动外部程序的标签（${exePath}）；保存/导入前需在「设置 → 外部程序启动（高风险）」中显式授权该路径并开启总开关`,
                suggestion:
                  "请核对每个 .exe 绝对路径确属你信任的程序；未授权时保存会被拒绝，运行时会再次 fail-closed 复核",
              },
            ],
          };
          const appProfile = preview.profiles[1];
          if (appProfile) {
            appProfile.bindings.push(runBinding);
            appProfile.macroCount += 1;
          }
          preview.summary.bindings += 1;
          preview.summary.macros += 1;
        }
        state.xmbcPreviews.set(token, preview);
        return structuredClone(preview);
      }
      case "commit_xmbc_config_import": {
        const a = args as CommandArgs<"commit_xmbc_config_import">;
        const preview = state.xmbcPreviews.get(a.previewToken);
        if (!preview) {
          throw new ApiRequestError(
            "IMPORT_PREVIEW_NOT_FOUND",
            "XMBC 导入预览已过期或不存在，请重新选择文件预览",
          );
        }
        state.xmbcPreviews.delete(a.previewToken);
        const allBindings = preview.profiles.flatMap((p) =>
          p.bindings.map((b) => ({ profile: p, binding: b })),
        );
        let selected: Set<string> | null = null;
        if (a.selections) {
          selected = new Set(a.selections);
          for (const key of selected) {
            const found = allBindings.find((x) => x.binding.key === key);
            if (!found) {
              throw new ApiRequestError("CONFIG_SCHEMA_INVALID", `未知的 XMBC 绑定键 \`${key}\``);
            }
            if (!found.binding.importable) {
              throw new ApiRequestError("CANDIDATE_BLOCKED", `绑定 \`${key}\` 未通过校验，不能导入`);
            }
          }
        }
        const chosen = allBindings.filter((x) =>
          selected
            ? selected.has(x.binding.key)
            : x.binding.importable && !x.binding.disabledInXmbc && x.binding.defaultSelected !== false,
        );
        if (chosen.length === 0) {
          const hasDisabled = allBindings.some((x) => x.binding.importable && x.binding.disabledInXmbc);
          throw new ApiRequestError(
            "CONFIG_SCHEMA_INVALID",
            hasDisabled
              ? "没有选中任何可导入的 XMBC 绑定（active=\"false\" 的按钮默认不勾选，请手动勾选后再导入）"
              : "没有选中任何可导入的 XMBC 绑定",
          );
        }
        // V1.2 验收修复：写入前对所有待入库绑定的 program 复核外部启动授权，任一未授权整笔拒绝（无任何写入）。
        for (const x of chosen) {
          assertMockExternalLaunchAuthorized(mockXmbcBindingProgram(x.binding.keysSource));
        }
        const skippedBindings = allBindings
          .filter((x) => !chosen.includes(x))
          .map((x) => x.binding.key);
        const includedProfiles = preview.profiles.filter(
          (p) =>
            p.bindings.some((b) => chosen.some((x) => x.binding.key === b.key)) ||
            (a.selections === undefined &&
              p.key === "default:layer0" &&
              p.bindings.length === 0),
        );
        if (state.config.profiles.length + includedProfiles.length > 100) {
          throw new ApiRequestError("PROFILE_LIMIT_EXCEEDED", "导入后方案数将超过上限 100，已整体回滚");
        }
        const newMacroCount = chosen.length;
        if (Object.keys(state.config.macros).length + newMacroCount > 1000) {
          throw new ApiRequestError("MACRO_LIMIT_EXCEEDED", "导入后宏数量将超过上限 1000，已整体回滚");
        }
        const now = nowIso();
        const existingProfileNames = state.config.profiles.map((p) => p.name);
        const existingMacroNames = Object.values(state.config.macros).map((m) => m.name);
        let maxOrder = state.config.profiles.reduce((acc, p) => Math.max(acc, p.order), -1);
        const importedProfileIds: string[] = [];
        const importedMacroIds: string[] = [];
        let importedBindingCount = 0;
        for (const p of includedProfiles) {
          maxOrder += 1;
          const profileId = makeId("profile");
          let profileName = p.name;
          let n = 2;
          while (existingProfileNames.includes(profileName)) {
            profileName = `${p.name} (${n})`;
            n += 1;
          }
          existingProfileNames.push(profileName);
          const bindings: Binding[] = [];
          for (const b of p.bindings.filter((b) => chosen.some((x) => x.binding.key === b.key))) {
            const macroId = makeId("macro");
            let macroName = b.macroName;
            let mn = 2;
            while (existingMacroNames.includes(macroName)) {
              macroName = `${b.macroName} (${mn})`;
              mn += 1;
            }
            existingMacroNames.push(macroName);
            const macro: MacroDefinition = {
              id: macroId,
              name: macroName,
              notes: `来自 XMBC 配置：按钮 ${b.button}（${p.name}）`,
              revision: 1,
              irVersion: 1,
              origin: {
                adapterId: "xmbc.config",
                adapterVersion: preview.xmbcVersion,
                sourceKind: "xmbc",
                sourceApp: "XMBC",
                sourceAppVersion: preview.xmbcVersion,
                sourceHash: "0".repeat(64),
                importedAt: now,
                downgradeNotes: [`来源 XMBC 配置按钮 ${b.button}（${p.name}）`],
              },
              defaults: { clickHoldMs: state.config.settings.clickHoldMs ?? 10 },
              program: mockXmbcBindingProgram(b.keysSource),
              sourceText: b.keysSource,
              executionMode: "staticIr",
            };
            state.config.macros[macroId] = macro;
            importedMacroIds.push(macroId);
            const binding: Binding = {
              id: makeId("binding"),
              trigger: { type: "mouse_button", button: b.trigger ?? "X1" },
              mode: b.playbackMode,
              macroId,
              blockOriginal: b.blockOriginal,
              retriggerPolicy: "ignoreIfRunning",
              repeatIntervalMs: 10,
              intervalIncludesBodyDelay: true,
            };
            bindings.push(binding);
            importedBindingCount += 1;
          }
          state.config.profiles.push({
            id: profileId,
            name: profileName,
            notes: p.processRule.length
              ? `来源 XMBC 配置：应用 \`${p.sourceApplication ?? ""}\`，进程规则：${p.processRule.join(" / ")}`
              : "来源 XMBC 配置：<Default> 全局默认配置",
            order: maxOrder,
            bindings,
            createdAt: now,
            updatedAt: now,
            autoSwitchRule: { processNames: [...p.processRule], excludePathSubstrings: [] },
          });
          importedProfileIds.push(profileId);
        }
        pushLog(
          "info",
          `已导入 XMBC 配置（${preview.xmbcVersion}）：新增 ${importedProfileIds.length} 个方案、${importedMacroIds.length} 个宏、${importedBindingCount} 个绑定（未自动切换或运行宏）`,
        );
        const result: XmbcConfigCommitResultDto = {
          importedProfileIds,
          importedMacroIds,
          skippedBindings,
          importedBindingCount,
        };
        return result;
      }
      case "start_recording": {
        const a = args as CommandArgs<"start_recording">;
        const opts = a.options ?? {};
        const mergeGapMs = opts.mergeGapMs ?? 30;
        const maxDurationMs = opts.maxDurationMs ?? 600_000;
        const maxActions = opts.maxActions ?? 5_000;
        const ignoredKeys = (opts.ignoredKeys ?? []).map((k) => k.trim()).filter((k) => k.length > 0);
        if (mergeGapMs < 0 || mergeGapMs > 200) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "录制合并间隔 mergeGapMs 必须在 0..=200 范围内");
        }
        if (maxDurationMs < 1_000 || maxDurationMs > 3_600_000) {
          throw new ApiRequestError(
            "CONFIG_SCHEMA_INVALID",
            "最大录制时长 maxDurationMs 必须在 1000..=3600000 范围内",
          );
        }
        if (maxActions < 1 || maxActions > 20_000) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "最大动作数 maxActions 必须在 1..=20000 范围内");
        }
        const phase = recorderPhaseNow();
        if (phase === "countingDown" || phase === "recording") {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "已在录制或倒计时中，请先停止当前录制");
        }
        const now = Date.now();
        state.recorder = {
          phase: "countingDown",
          startedAt: 0,
          countdownEndsAt: now + 3_000,
          hasRecording: false,
          options: { mergeGapMs, maxDurationMs, maxActions, ignoredKeys },
        };
        pushLog(
          "info",
          "已开始按键录制倒计时（3000 ms 后自动开始；全局停止热键 Ctrl+Alt+Shift+F11；Mock：停止时返回演示动作，不采集真实键鼠）",
        );
        return recordingStateDto();
      }
      case "stop_recording": {
        const rec = state.recorder;
        const phase = recorderPhaseNow();
        if (phase === "countingDown") {
          // 倒计时中停止视为取消倒计时：不产生可保存结果
          const empty: RecordingSummaryDto = {
            durationMs: 0,
            actionCount: 0,
            ignoredCount: 0,
            ignoredBreakdown: {},
            ignoredKeys: [],
            ignoredMouseButtons: [],
            warnings: [],
            truncated: false,
            mergeGapMs: rec.options.mergeGapMs,
            maxDurationMs: rec.options.maxDurationMs,
            maxActions: rec.options.maxActions,
          };
          rec.phase = "stopped";
          rec.countdownEndsAt = 0;
          rec.hasRecording = false;
          rec.summary = empty;
          pushLog("info", "已取消录制倒计时（未产生录制结果）");
          return structuredClone(empty);
        }
        if (phase !== "recording") {
          if (rec.hasRecording && rec.summary) return structuredClone(rec.summary);
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "当前没有进行中的按键录制");
        }
        const durationMs = Math.max(1, Date.now() - rec.startedAt);
        const summary: RecordingSummaryDto = {
          durationMs,
          actionCount: 3,
          ignoredCount: 2,
          ignoredBreakdown: { injected: 1, alt_combo: 1 },
          ignoredKeys: [],
          ignoredMouseButtons: [],
          warnings: [],
          truncated: false,
          mergeGapMs: rec.options.mergeGapMs,
          maxDurationMs: rec.options.maxDurationMs,
          maxActions: rec.options.maxActions,
        };
        rec.phase = "stopped";
        rec.hasRecording = true;
        rec.summary = summary;
        pushLog("info", `已停止按键录制：${summary.actionCount} 个动作 / ${summary.durationMs} ms（Mock 演示数据）`);
        return structuredClone(summary);
      }
      case "get_recording_state":
        return recordingStateDto();
      case "save_recorded_macro": {
        const a = args as CommandArgs<"save_recorded_macro">;
        const name = a.name.trim();
        if (!name) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "录制宏名称不能为空");
        }
        const rec = state.recorder;
        const phase = recorderPhaseNow();
        if (phase === "countingDown" || phase === "recording") {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "请先停止录制后再保存为宏");
        }
        if (!rec.hasRecording || !rec.summary) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "没有可保存的录制内容（请先完成一次录制，空录制不可保存）");
        }
        const summary = structuredClone(rec.summary);
        const now = nowIso();
        const existingNames = Object.values(state.config.macros).map((m) => m.name);
        let macroName = name;
        let n = 2;
        while (existingNames.includes(macroName)) {
          macroName = `${name} (${n})`;
          n += 1;
        }
        const macroId = makeId("macro");
        const macro: MacroDefinition = {
          id: macroId,
          name: macroName,
          notes: `按键录制：${summary.actionCount} 个动作 / ${summary.durationMs} ms（忽略 ${summary.ignoredCount} 次）`,
          revision: 1,
          irVersion: 1,
          origin: {
            adapterId: "recorded",
            adapterVersion: "1.0.0",
            sourceKind: "recorded",
            sourceHash: "0".repeat(64),
            importedAt: now,
            downgradeNotes: [`来源：按键录制器（合并阈值 ${summary.mergeGapMs} ms）`],
          },
          defaults: { clickHoldMs: state.config.settings.clickHoldMs ?? 10 },
          program: {
            irVersion: 1,
            root: {
              type: "sequence",
              steps: [
                {
                  type: "repeat_times",
                  count: 2,
                  steps: [{ type: "mouse_click", button: "Left", holdMs: 40 }],
                },
                { type: "delay_ms", ms: 210 },
                { type: "key_tap", key: { kind: "named", name: "A" }, holdMs: 50 },
              ],
            },
          },
          executionMode: "staticIr",
          recording: summary,
        };
        state.config.macros[macroId] = macro;
        rec.phase = "idle";
        rec.hasRecording = false;
        rec.summary = undefined;
        pushLog("info", `已保存录制宏 \`${macroName}\`：${summary.actionCount} 个动作 / ${summary.durationMs} ms`);
        return detailOf(macro);
      }
      case "get_auto_switch_status":
        return autoSwitchStatusDto();
      case "unlock_auto_switch": {
        state.autoSwitchLocked = false;
        state.autoSwitchLockUntil = undefined;
        emitStatus();
        return autoSwitchStatusDto();
      }
      case "update_profile_auto_switch_rule": {
        const a = args as CommandArgs<"update_profile_auto_switch_rule">;
        const p = requireProfile(a.profileId);
        const validateList = (list: string[], label: string) => {
          if (list.length > 32) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", `${label}数量超过上限 32`);
          }
          for (const raw of list) {
            if (!raw.trim()) {
              throw new ApiRequestError("CONFIG_SCHEMA_INVALID", `${label}不能包含空字符串`);
            }
            if (raw.trim().length > 260) {
              throw new ApiRequestError("CONFIG_SCHEMA_INVALID", `${label}单条长度不能超过 260 字符`);
            }
            if (label === "进程名规则" && raw.split("||").some((part) => !part.trim())) {
              throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "进程名规则使用 || 分隔时存在空模式");
            }
          }
        };
        validateList(a.rule.processNames ?? [], "进程名规则");
        validateList(a.rule.excludePathSubstrings ?? [], "排除路径子串");
        p.autoSwitchRule = structuredClone(a.rule);
        p.updatedAt = nowIso();
        return structuredClone(p);
      }
      default: {
        const _exhaustive: never = command;
        throw new Error(`未实现的 Mock 命令: ${String(_exhaustive)}`);
      }
    }
  }

  function uniqueProfileNameExcluding(base: string, excludeId: string): string {
    const names = new Set(state.config.profiles.filter((p) => p.id !== excludeId).map((p) => p.name));
    if (!names.has(base)) return base;
    let i = 2;
    while (names.has(`${base} (${i})`)) i += 1;
    return `${base} (${i})`;
  }

  return {
    invoke: handle,
    async listen<E extends EngineEventName>(
      event: E,
      handler: (payload: EventPayload<E>) => void,
    ): Promise<UnlistenFn> {
      let set = listeners.get(event);
      if (!set) {
        set = new Set();
        listeners.set(event, set);
      }
      const fn = handler as AnyListener;
      set.add(fn);
      return () => {
        set.delete(fn);
      };
    },
  };
}
