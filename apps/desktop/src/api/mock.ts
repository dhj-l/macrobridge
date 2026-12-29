// 内存 Mock IPC 传输层（供阶段 1 Agent F 在浏览器中开发自测 4 个页面）。
//
// 注意：本文件属于前端开发辅助 Mock（非冻结契约），Agent F 可在 `apps/desktop/src/` 内扩充 Mock 行为以覆盖交互测试。
// 冻结的是 `src/types/api.ts`；所有 Mock 返回必须满足 `CommandResult<C>` 类型与 `ApiError` 错误形状。
// 真实解析/调度语义以 Rust 后端为准，本 Mock 的简化字符串判断不作为任何兼容性实现依据。

import { ApiRequestError } from "./ipc";
import type {
  AppConfig,
  AppSettings,
  Binding,
  CommandArgs,
  CommandName,
  CommandResult,
  Diagnostic,
  DryRunTraceDto,
  EngineEventName,
  EngineStatusDto,
  EventPayload,
  HookStatus,
  IrNode,
  IrProgram,
  LogEntryDto,
  MacroDetailDto,
  MacroDefinition,
  ParseOptions,
  SaveCandidateRequest,
  SaveCandidatesRequest,
  ParseOutcome,
  ParsedMacroCandidate,
  Profile,
  RunningTaskDto,
  StepSummary,
  TestSessionDto,
  TriggerSpec,
} from "../types/api";
import type { IpcTransport, UnlistenFn } from "./ipc";

interface MockStore {
  config: AppConfig;
  generation: number;
  emergencyStopped: boolean;
  runState: EngineStatusDto["runState"];
  statusMessage?: string;
  hookStatus: HookStatus;
  logs: LogEntryDto[];
  seq: number;
  importTokens: Map<string, { names: string[]; profileNames: string[] }>;
  testSessions: Map<string, { dto: TestSessionDto; timer?: ReturnType<typeof setTimeout> }>;
  cancelledRequests: Set<string>;
  selfTestActive: boolean;
  todayTriggerCount: number;
}

type AnyListener = (payload: unknown) => void;

function makeId(prefix: string): string {
  return `${prefix}-${crypto.randomUUID()}`;
}

function nowIso(): string {
  return new Date().toISOString();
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
  };
}

function summarizeNodes(steps: IrNode[], depth = 0, prefix = ""): StepSummary[] {
  const out: StepSummary[] = [];
  steps.forEach((n, i) => {
    const path = prefix ? `${prefix}.${i}` : String(i);
    let label: string = n.type;
    if (n.type === "delay_ms") label = `等待 ${n.ms} ms`;
    else if (n.type === "mouse_down" || n.type === "mouse_up" || n.type === "mouse_click") {
      label = `${n.button} ${n.type}`;
    } else if (n.type === "key_tap" || n.type === "key_down" || n.type === "key_up") {
      label = `${n.type} ${n.key.kind === "named" ? n.key.name : ""}`;
    } else if (n.type === "repeat_times") label = `有限循环 × ${n.count}`;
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
  if (ir.type === "repeat_times") return ir.count * ir.steps.reduce((s, c) => s + leafEstimate(c), 0);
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
      bindings: [x1Bind],
      createdAt: nowIso(),
      updatedAt: nowIso(),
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
    },
  ];

  return {
    config: {
      schemaVersion: 1,
      activeProfileId: profiles[0].id,
      masterEnabled: true,
      macros: { [macroCopy.id]: macroCopy, [macroClick.id]: macroClick },
      profiles,
      settings: defaultSettings(),
    },
    generation: 1,
    emergencyStopped: false,
    runState: "paused",
    hookStatus: "normal",
    logs: [],
    seq: 0,
    importTokens: new Map(),
    testSessions: new Map(),
    cancelledRequests: new Set(),
    selfTestActive: false,
    todayTriggerCount: 0,
  };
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

  function effectiveMaster(): boolean {
    // 运行时启动默认未开启（PRD 12.5 restoreMasterStateOnLaunch=false）
    return state.runState === "running" && !state.emergencyStopped;
  }

  function statusDto(): EngineStatusDto {
    const p = state.config.profiles.find((x) => x.id === state.config.activeProfileId);
    const out: EngineStatusDto = {
      masterEnabled: effectiveMaster(),
      emergencyStopped: state.emergencyStopped,
      effectiveEnabled: effectiveMaster(),
      runState: state.runState,
      activeProfileId: state.config.activeProfileId,
      activeProfileName: p?.name ?? "",
      profileGeneration: state.generation,
      hookStatus: state.hookStatus,
      isAdmin: false,
      activeTaskCount: 0,
      maxConcurrentTasks: state.config.settings.maxConcurrentTasks,
      todayTriggerCount: state.todayTriggerCount,
      rateLimitedCount: 0,
      selfInjectedFilteredCount: 0,
    };
    if (state.statusMessage) out.statusMessage = state.statusMessage;
    const activeTest = [...state.testSessions.values()].find(
      (t) => t.dto.status === "countingDown" || t.dto.status === "running",
    );
    if (activeTest) out.activeTestSession = { ...activeTest.dto };
    return out;
  }

  function emitStatus(): void {
    emit("engine://status", statusDto());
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

  function switchToProfile(id: string): EngineStatusDto {
    const target = requireProfile(id);
    state.config.activeProfileId = target.id;
    state.generation += 1;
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
      diagnostics: [],
      skippedBranches: [],
    };
    const trimmed = text.replace(/[\r\n]+$/, "").replace(/^[\r\n]+/, "");
    if (trimmed.includes("{FOO}")) {
      outcome.diagnostics.push({
        severity: "error",
        code: "XMBC_UNKNOWN_TAG",
        message: "未知标签 `{FOO}`（Mock 示例诊断；真实解析由 Rust source-xmbc 完成）",
      });
      return outcome;
    }
    if (trimmed.toUpperCase().includes("{RUN:")) {
      outcome.diagnostics.push({
        severity: "error",
        code: "XMBC_RUN_DISABLED",
        message: "MVP 为防止粘贴恶意宏自动执行程序而禁用启动外部程序标签（{RUN}）",
      });
      return outcome;
    }
    // Mock 仅生成固定预览（Ctrl+C 或原样提示），真实解析阶段 2 替换
    const steps: IrNode[] =
      trimmed.toUpperCase().includes("{CTRL}C") || trimmed === "{CTRL}C"
        ? [
            { type: "key_down", key: key("LCTRL") },
            { type: "key_tap", key: key("C"), holdMs: 10 },
            { type: "key_up", key: key("LCTRL") },
          ]
        : [{ type: "key_tap", key: key("C"), holdMs: 10 }];
    const rootNode: IrNode = { type: "sequence", steps };
    const program: IrProgram = { irVersion: 1, root: rootNode };
    const previewText = "{LMBD}{WAITMS:10}{LMBU}";
    const cand: ParsedMacroCandidate = {
      candidateKey: "xmbc:main",
      suggestedName: "XMBC 导入宏",
      triggerHint: { mouseButton: "X1", event: "pressed", playbackMode: "onPress" },
      defaultBindingSuggestion: {
        mode: "onPress",
        blockOriginal: true,
        retriggerPolicy: "ignoreIfRunning",
        repeatIntervalMs: 10,
        intervalIncludesBodyDelay: true,
      },
      suggestBlockOriginal: false,
      program,
      previewSteps: summarizeNodes(steps),
      estimatedLeafActions: leafEstimate(program.root),
      xmbcPreview: { exportable: true, previewText, diagnostics: [] },
      diagnostics: [
        {
          severity: "info",
          code: "MOCK_PREVIEW_NOTE",
          message: "当前为前端 Mock 预览（固定示例 IR）；连接 Rust 后端后展示真实编译结果",
        },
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
          exportable: true,
          previewText: keyStr === "pressed:4" ? "{LMBD}{WAITMS:80}{LMBU}" : "{LCTRL}C",
          diagnostics: [],
        },
        diagnostics: [],
        downgradeNotes: extraNotes,
      };
    };
    const outcome: ParseOutcome = {
      adapterId: "ghub.lua.static",
      adapterVersion: "1.0.0",
      candidates: [],
      diagnostics: [],
      skippedBranches: [],
    };
    // Mock 局部受阻演示：源文本含 IsMouseButtonPressed 时 pressed:4 模拟动态循环受阻，其余分支仍可导入。
    // 遵循 ADR 0003：受阻候选 program 一律空 sequence、previewSteps 为空，错误与 SuggestedFix 只放 diagnostics。
    const hasDynamicLoop = text.includes("IsMouseButtonPressed");
    const loopFixApplied = (options.appliedFixes ?? []).some(
      (f) =>
        f.kind === "extract_loop_body_as_hold_repeat" &&
        (f.candidateKey == null || f.candidateKey === "*" || f.candidateKey === "pressed:4"),
    );
    if (hasDynamicLoop && !loopFixApplied) {
      const blockedSteps: IrNode[] = [];
      const blockedRoot: IrNode = { type: "sequence", steps: blockedSteps };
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
            message: "不支持依赖运行时状态的 repeat/until 循环（Mock 受阻示例，点击降级按钮可重新解析）",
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
      outcome.candidates.push(buildCand("pressed:4", "X1", "4号键宏（Mock）", steps4));
    }
    outcome.candidates.push(buildCand("pressed:5", "X2", "5号键宏（Mock）", steps5));
    return outcome;
  }

  async function handle<C extends CommandName>(
    command: C,
    rawArgs: CommandArgs<C>,
  ): Promise<CommandResult<C>> {
    // 非泛型分发器配合 exhaustive never 检查保证所有 42 个命令有显式处理分支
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
        const xmbcHit = /\{[A-Za-z]+\}/.test(text);
        const recommended = luaHit ? "ghub.lua.static" : xmbcHit ? "xmbc.simkeys" : undefined;
        return [
          {
            adapterId: "ghub.lua.static",
            displayName: "罗技 G HUB Lua（静态子集）",
            confidence: luaHit ? 90 : 10,
            evidence: luaHit ? ["包含 OnEvent 函数特征（Mock）"] : [],
            recommended: recommended === "ghub.lua.static",
          },
          {
            adapterId: "xmbc.simkeys",
            displayName: "XMBC SimKeys",
            confidence: xmbcHit ? 85 : 10,
            evidence: xmbcHit ? ["包含 {标签} 结构（Mock）"] : [],
            recommended: recommended === "xmbc.simkeys",
          },
        ];
      }
      case "parse_source": {
        const a = args as CommandArgs<"parse_source">;
        if (a.options.requestId && state.cancelledRequests.has(a.options.requestId)) {
          throw new ApiRequestError("REQUEST_CANCELLED", "解析请求已取消");
        }
        const adapter = a.adapterId || (a.input.text.includes("OnEvent") ? "ghub.lua.static" : "xmbc.simkeys");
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
        const outcome =
          a.req.adapterId === "ghub.lua.static"
            ? makeLuaMockOutcome(a.req.input.text, a.req.options)
            : makeXmbcCandidate(a.req.input.text);
        const items = "items" in a.req ? a.req.items : [a.req.item];
        const created: MacroDefinition[] = [];
        for (const item of items) {
          const cand = outcome.candidates.find((c) => c.candidateKey === item.candidateKey);
          if (!cand || cand.diagnostics.some((d) => d.severity === "error")) {
            throw new ApiRequestError("CANDIDATE_BLOCKED", `候选 ${item.candidateKey} 不存在或包含阻塞错误`);
          }
          const id = makeId("macro");
          const srcKind = a.req.adapterId === "ghub.lua.static" ? "ghubLua" : "xmbc";
          const m: MacroDefinition = {
            id,
            name: item.name?.trim() || cand.suggestedName,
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
          };
          state.config.macros[id] = m;
          created.push(m);
        }
        pushLog("info", `导入 ${created.length} 个宏到宏库（未绑定、未运行）`);
        const first = detailOf(created[0]);
        return "items" in a.req ? created.map(detailOf) : first;
      }
      case "apply_macro_ir_draft": {
        const a = args as CommandArgs<"apply_macro_ir_draft">;
        const m = requireMacro(a.id);
        const draft = a.draftIr as { root?: IrNode };
        if (!draft || typeof draft !== "object" || !draft.root) {
          throw new ApiRequestError("IR_VALIDATION_FAILED", "草稿 IR 缺少 root 字段");
        }
        m.program = { irVersion: 1, root: draft.root };
        m.revision += 1;
        pushLog("info", `宏「${m.name}」草稿 IR 已应用，revision=${m.revision}`);
        return detailOf(m);
      }
      case "recompile_macro_from_xmbc": {
        const a = args as CommandArgs<"recompile_macro_from_xmbc">;
        const m = requireMacro(a.id);
        const outcome = makeXmbcCandidate(a.source);
        if (outcome.candidates.length === 0) {
          throw new ApiRequestError(
            outcome.diagnostics[0]?.code ?? "XMBC_UNKNOWN_TAG",
            outcome.diagnostics[0]?.message ?? "XMBC 编译失败",
          );
        }
        m.program = structuredClone(outcome.candidates[0].program);
        m.sourceText = a.source;
        m.revision += 1;
        return detailOf(m);
      }
      case "duplicate_macro": {
        const a = args as CommandArgs<"duplicate_macro">;
        const src = requireMacro(a.id);
        const copy: MacroDefinition = structuredClone(src);
        copy.id = makeId("macro");
        copy.name = a.newName?.trim() || `${src.name} 副本`;
        copy.revision = 1;
        state.config.macros[copy.id] = copy;
        return detailOf(copy);
      }
      case "rename_macro": {
        const a = args as CommandArgs<"rename_macro">;
        const m = requireMacro(a.id);
        if (!a.name.trim()) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "宏名称不能为空");
        m.name = a.name.trim();
        return detailOf(m);
      }
      case "delete_macro": {
        const a = args as CommandArgs<"delete_macro">;
        requireMacro(a.id);
        const refs = referenceCount(a.id);
        if (refs > 0 && !a.unbindReferences) {
          throw new ApiRequestError("MACRO_IN_USE", `宏仍被 ${refs} 条绑定引用`, { referenceCount: refs });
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
        const text = m.sourceText ?? "{CTRL}C";
        return { macroId: m.id, ok: true, text, byteLength: new TextEncoder().encode(text).length, diagnostics: [] };
      }
      case "list_profiles":
        // ProfilesStateDto.masterEnabled 为引擎运行时 masterEnabled（与 get_engine_status 一致），非持久化 config.masterEnabled
        return {
          profiles: structuredClone(state.config.profiles),
          activeProfileId: state.config.activeProfileId,
          masterEnabled: effectiveMaster(),
        };
      case "create_profile": {
        const a = args as CommandArgs<"create_profile">;
        const maxOrder = Math.max(0, ...state.config.profiles.map((p) => p.order));
        let bindings: Binding[] = [];
        if (a.copyFromId) bindings = structuredClone(requireProfile(a.copyFromId).bindings).map((b) => ({ ...b, id: makeId("bind") }));
        const p: Profile = {
          id: makeId("profile"),
          name: a.name.trim() || `未命名方案 ${state.config.profiles.length + 1}`,
          notes: "",
          order: maxOrder + 1,
          bindings,
          createdAt: nowIso(),
          updatedAt: nowIso(),
        };
        state.config.profiles.push(p);
        return structuredClone(p);
      }
      case "rename_profile": {
        const a = args as CommandArgs<"rename_profile">;
        const p = requireProfile(a.id);
        if (!a.name.trim()) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "方案名称不能为空");
        p.name = a.name.trim();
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
          switchToProfile(state.config.profiles[0].id);
        }
        return {
          profiles: structuredClone(state.config.profiles),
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
          profiles: structuredClone(state.config.profiles),
          activeProfileId: state.config.activeProfileId,
          masterEnabled: effectiveMaster(),
        };
      }
      case "upsert_binding": {
        const a = args as CommandArgs<"upsert_binding">;
        const p = requireProfile(a.profileId);
        const b = structuredClone(a.binding);
        if (b.mode === "pressReleasePair") {
          if (!b.onPressMacroId && !b.onReleaseMacroId) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "成对模式至少选择一个按下或松开宏");
          }
          if (b.onPressMacroId) requireMacro(b.onPressMacroId);
          if (b.onReleaseMacroId) requireMacro(b.onReleaseMacroId);
        } else {
          if (!b.macroId) throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "必须选择一个宏");
          requireMacro(b.macroId);
        }
        if (b.trigger.type === "keyboard_hotkey") {
          const hasMod = b.trigger.ctrl || b.trigger.alt || b.trigger.shift || b.trigger.win;
          const vkName = b.trigger.key.kind === "named" ? b.trigger.key.name : "";
          if (!hasMod && /^[A-Za-z0-9]$/.test(vkName)) {
            throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "普通字母/数字热键必须带至少一个修饰键");
          }
        }
        const dup = p.bindings.find(
          (other) =>
            other.id !== b.id &&
            JSON.stringify(other.trigger) === JSON.stringify(b.trigger),
        );
        if (dup) {
          throw new ApiRequestError("BINDING_TRIGGER_CONFLICT", `触发器 ${triggerLabel(b.trigger)} 在本方案已被其他绑定占用`);
        }
        const idx = p.bindings.findIndex((x) => x.id === b.id);
        if (idx >= 0) p.bindings[idx] = b;
        else p.bindings.push(b);
        p.updatedAt = nowIso();
        return structuredClone(p);
      }
      case "remove_binding": {
        const a = args as CommandArgs<"remove_binding">;
        const p = requireProfile(a.profileId);
        p.bindings = p.bindings.filter((b) => b.id !== a.bindingId);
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
        const nextIdx = (idx + a.delta + sorted.length) % sorted.length;
        return switchToProfile(sorted[nextIdx].id);
      }
      case "set_master_enabled": {
        const a = args as CommandArgs<"set_master_enabled">;
        if (a.enabled) {
          state.emergencyStopped = false;
          state.statusMessage = undefined;
          state.runState = "running";
        } else {
          state.runState = "paused";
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
        pushLog("warning", "紧急停止已触发：停止所有宏并关闭总开关", "ENGINE_EMERGENCY_STOPPED");
        emitStatus();
        return statusDto();
      }
      case "get_engine_status":
        return statusDto();
      case "list_running_tasks": {
        const list: RunningTaskDto[] = [];
        return list;
      }
      case "stop_task":
        return null;
      case "dry_run_macro": {
        const a = args as CommandArgs<"dry_run_macro">;
        const m = requireMacro(a.id);
        const skip = a.skipDelays ?? true;
        const trace: DryRunTraceDto = {
          macroId: m.id,
          skipDelays: skip,
          completed: true,
          truncated: false,
          virtualDurationMs: 100,
          displayDurationMs: skip ? 10 : 100,
          elapsedWallMicros: 1200,
          actionCount: 3,
          actions: [
            { sequence: 0, timeMs: 0, virtualTimeMs: 0, summary: "键盘按下 LCTRL", action: { type: "key_down", key: key("LCTRL") } },
            { sequence: 1, timeMs: skip ? 0 : 10, virtualTimeMs: 10, summary: "键盘点击 C", action: { type: "key_down", key: key("C") } },
            { sequence: 2, timeMs: skip ? 0 : 10, virtualTimeMs: 10, summary: "键盘松开 LCTRL", action: { type: "key_up", key: key("LCTRL") } },
          ],
          notes: ["Mock 推演结果（不发送真实键鼠输入）"],
        };
        return trace;
      }
      case "test_macro_live": {
        const a = args as CommandArgs<"test_macro_live">;
        const m = requireMacro(a.id);
        const sessionId = makeId("test");
        const dto: TestSessionDto = {
          sessionId,
          macroId: m.id,
          countdownMs: a.countdownMs,
          status: "countingDown",
        };
        const timer = setTimeout(() => {
          const cur = state.testSessions.get(sessionId);
          if (!cur || cur.dto.status === "cancelled") return;
          cur.dto.status = "running";
          emitStatus();
          cur.timer = setTimeout(() => {
            const fin = state.testSessions.get(sessionId);
            if (fin && fin.dto.status === "running") {
              fin.dto.status = "completed";
              pushLog("info", `真实测试宏「${m.name}」已完成（Mock，无真实输入）`);
              emitStatus();
            }
          }, 300);
        }, a.countdownMs);
        state.testSessions.set(sessionId, { dto, timer });
        emitStatus();
        return { ...dto };
      }
      case "cancel_live_test": {
        const a = args as CommandArgs<"cancel_live_test">;
        const cur = state.testSessions.get(a.sessionId);
        if (cur) {
          if (cur.timer) clearTimeout(cur.timer);
          cur.dto.status = "cancelled";
          emitStatus();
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
      case "get_settings":
        return structuredClone(state.config.settings);
      case "update_settings": {
        const a = args as CommandArgs<"update_settings">;
        const s = a.patch;
        if (s.maxConcurrentTasks < 1 || s.maxConcurrentTasks > 32) {
          throw new ApiRequestError("CONFIG_SCHEMA_INVALID", "maxConcurrentTasks 必须在 1..=32");
        }
        const combos = [s.hotkeys.prevProfile, s.hotkeys.nextProfile, s.hotkeys.masterToggle, s.hotkeys.emergencyStop, ...s.hotkeys.directProfiles.filter((x): x is NonNullable<typeof x> => x !== null)];
        const seen = new Set<string>();
        for (const c of combos) {
          const keyId = `${c.ctrl}|${c.alt}|${c.shift}|${c.win}|${c.key.kind === "named" ? c.key.name : JSON.stringify(c.key)}`;
          if (seen.has(keyId)) throw new ApiRequestError("HOTKEY_CONFLICT", `全局热键重复：${keyId}`);
          seen.add(keyId);
        }
        state.config.settings = structuredClone(s);
        emitStatus();
        return structuredClone(state.config.settings);
      }
      case "restart_as_admin":
        pushLog("info", "Mock 环境：真实环境将先安全停止宏与释放按键，再通过 UAC 启动管理员实例");
        return null;
      case "export_config_bundle": {
        const a = args as CommandArgs<"export_config_bundle">;
        pushLog("info", `配置包导出请求（Mock 未实际写磁盘）：${a.path}`);
        return null;
      }
      case "preview_import_bundle": {
        const a = args as CommandArgs<"preview_import_bundle">;
        pushLog("info", `预览导入配置包（Mock）：${a.path}`);
        const token = makeId("preview");
        state.importTokens.set(token, { names: ["导入示例宏 A"], profileNames: ["导入的方案 1"] });
        return {
          previewToken: token,
          exportedAt: nowIso(),
          macroCount: 1,
          profileCount: 1,
          bindingCount: 1,
          duplicateMacroCount: 0,
          profiles: [{ id: "import-p1", name: "导入的方案 1", bindingCount: 1 }],
          macroNames: ["导入示例宏 A"],
          missingMacroRefs: [],
          resolvableExternalMacroRefs: [],
          diagnostics: [] as Diagnostic[],
        };
      }
      case "commit_import_bundle": {
        const a = args as CommandArgs<"commit_import_bundle">;
        const cached = state.importTokens.get(a.previewToken);
        if (!cached) throw new ApiRequestError("IMPORT_PREVIEW_NOT_FOUND", "预览 Token 不存在或已过期");
        state.importTokens.delete(a.previewToken);
        return null;
      }
      case "start_input_self_test":
        state.selfTestActive = true;
        return null;
      case "stop_input_self_test":
        state.selfTestActive = false;
        return null;
      case "test_simulate_mouse_action": {
        const a = args as CommandArgs<"test_simulate_mouse_action">;
        if (a.buttonNumber < 1 || a.buttonNumber > 5) {
          throw new ApiRequestError("LUA_BAD_API_ARG", "测试按钮编号必须在 1..=5");
        }
        pushLog("info", `自检模拟鼠标动作编号 ${a.buttonNumber}（Mock 不发送真实点击）`);
        return null;
      }
      case "cancel_request": {
        const a = args as CommandArgs<"cancel_request">;
        state.cancelledRequests.add(a.requestId);
        return null;
      }
      default: {
        const _exhaustive: never = command;
        throw new Error(`未实现的 Mock 命令: ${String(_exhaustive)}`);
      }
    }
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
