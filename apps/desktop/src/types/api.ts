// 本文件由 `pnpm api:generate` 从 `core-types`（serde + schemars）自动生成，阶段 0 冻结。
// 禁止手工修改：要调整契约必须先向总指挥 Agent 申请，修改 Rust 类型后重新生成。

/**
 * 宏执行模式（ADR 0009）：默认 `staticIr`（旧配置/旧 JSON 缺省值），`luaRuntime` 为沙箱运行时脚本。
 */
export type ExecutionMode = "staticIr" | "luaRuntime";
export type MacroMouseButton = "Left" | "Middle" | "Right" | "X1" | "X2";
export type MacroSourceKind =
  | "xmbc"
  | "ghubLua"
  | "manual"
  /**
   * 阶段 3 V1.1-4：按键录制器保存的宏。
   */
  | "recorded";
export type IrNode =
  | {
      steps: IrNode[];
      type: "sequence";
    }
  | {
      key: KeyRef;
      type: "key_down";
    }
  | {
      key: KeyRef;
      type: "key_up";
    }
  | {
      holdMs?: number | null;
      key: KeyRef;
      type: "key_tap";
    }
  | {
      text: string;
      type: "type_text";
    }
  | {
      button: MacroMouseButton;
      type: "mouse_down";
    }
  | {
      button: MacroMouseButton;
      type: "mouse_up";
    }
  | {
      button: MacroMouseButton;
      holdMs?: number | null;
      type: "mouse_click";
    }
  | {
      dx: number;
      dy: number;
      type: "mouse_move_relative";
    }
  | {
      space: CoordSpace;
      type: "mouse_move_absolute";
      x: number;
      y: number;
    }
  | {
      clicks: number;
      type: "mouse_wheel_vertical";
    }
  | {
      clicks: number;
      type: "mouse_wheel_horizontal";
    }
  | {
      ms: number;
      type: "delay_ms";
    }
  | {
      maxMs: number;
      minMs: number;
      type: "random_delay_ms";
    }
  | {
      count: number;
      steps: IrNode[];
      type: "repeat_times";
    }
  /**
   * V1.2：请求宿主启动外部程序（默认关闭 + 显式授权 + 运行时 fail-closed 复核）。
   * **增量兼容**：旧程序无需迁移；旧版本加载含 `launch_app` 的配置会因未知节点类型
   * `IR_UNKNOWN_NODE_TYPE` 明确报错（见 ADR 0010），绝不静默跳过。
   */
  | {
      path: string;
      style: LaunchStyle;
      type: "launch_app";
    }
  | {
      type: "release_modifiers";
    };
export type KeyRef =
  | {
      kind: "named";
      name: string;
    }
  | {
      code: number;
      kind: "virtualKey";
    }
  | {
      code: number;
      extended: boolean;
      kind: "scanCode";
    };
export type CoordSpace = "gHubNormalized65535" | "virtualDesktopPixels";
/**
 * 外部程序启动窗口样式（对应 XMBC `{RUN}`/`{RUNHID}`/`{RUNMAX}`/`{RUNMIN}`/`{RUNINA}`）。
 */
export type LaunchStyle = "normal" | "hidden" | "maximized" | "minimized" | "noActivate";
export type TriggerEventKind = "pressed" | "released";
/**
 * 物理鼠标键（用于触发器、钩子事件），与动作鼠标键 `MacroMouseButton` 类型分离。
 */
export type PhysicalMouseButton = "Left" | "Middle" | "Right" | "X1" | "X2";
export type PlaybackMode = "onPress" | "holdRepeat" | "toggle" | "pressReleasePair";
export type KeyboardMode = "virtualKey" | "scanCode";
export type PrecisionMode = "balanced" | "extreme";
export type RetriggerPolicy = "ignoreIfRunning" | "restart";
export type TriggerSpec =
  | {
      button: PhysicalMouseButton;
      type: "mouse_button";
    }
  | {
      alt: boolean;
      ctrl: boolean;
      key: KeyRef;
      shift: boolean;
      type: "keyboard_hotkey";
      win: boolean;
    };
/**
 * 引擎发往 `InputSink` 的原子输入动作（PRD 7.2：`key_tap`/`mouse_click` 由引擎展开为可中断子步骤；
 * 滚轮 `clicks` 单位是滚轮格数，后端乘 `WHEEL_DELTA=120`；`type_text` 按 Unicode 字符拆为 `TypeChar`）。
 */
export type InputAction =
  | {
      key: KeyRef;
      type: "key_down";
    }
  | {
      key: KeyRef;
      type: "key_up";
    }
  | {
      button: MacroMouseButton;
      type: "mouse_down";
    }
  | {
      button: MacroMouseButton;
      type: "mouse_up";
    }
  | {
      dx: number;
      dy: number;
      type: "mouse_move_relative";
    }
  | {
      space: CoordSpace;
      type: "mouse_move_absolute";
      x: number;
      y: number;
    }
  | {
      clicks: number;
      type: "mouse_wheel_vertical";
    }
  | {
      clicks: number;
      type: "mouse_wheel_horizontal";
    }
  | {
      ch: string;
      type: "type_char";
    };
export type TestSessionStatus = "countingDown" | "running" | "completed" | "cancelled" | "failed";
export type HookStatus = "normal" | "permissionLimited" | "reconnecting" | "failed";
export type EngineRunState = "running" | "paused" | "emergencyStopped" | "rateLimited" | "faulted";
export type Severity = "error" | "warning" | "info";
export type SuggestedFixKind =
  /**
   * 提取循环体并设为 `holdRepeat` 播放模式（PRD 9.6）。
   */
  | "extract_loop_body_as_hold_repeat"
  /**
   * 忽略外设灯效/LCD 指令并继续编译（PRD 9.7）。
   */
  | "ignore_peripheral_effects";
export type LogLevel = "error" | "warning" | "info" | "debug";
/**
 * 录制器阶段（阶段 3 验收修复：开始前 3 秒倒计时可取消，倒计时期间不录制任何事件）。
 */
export type RecordingPhaseDto = "idle" | "countingDown" | "recording" | "stopped";
export type TaskRunState = "running" | "stopping";
export type SelfTestEventKind = "mouseDown" | "mouseUp" | "keyDown" | "keyUp";
export type ProfileSwitchSource =
  | "hotkey"
  | "tray"
  | "ui"
  | "startup"
  /**
   * 阶段 1：按前台应用规则自动切换。
   */
  | "auto";
export type HookEventKind = "mouseDown" | "mouseUp" | "keyDown" | "keyUp" | "wheel";

export interface CommandContractMap {
  apply_macro_ir_draft: {
    args: ApplyMacroIrDraftArgs;
    result: MacroDetailDto;
  };
  authorize_external_launch: {
    args: PathArgs;
    result: AppSettings;
  };
  cancel_live_test: {
    args: CancelLiveTestArgs;
    result: null;
  };
  cancel_request: {
    args: CancelRequestArgs;
    result: null;
  };
  clear_runtime_logs: {
    args: NoArgs;
    result: null;
  };
  commit_import_bundle: {
    args: CommitImportBundleArgs;
    result: null;
  };
  commit_xmbc_config_import: {
    args: CommitXmbcConfigImportArgs;
    result: XmbcConfigCommitResultDto;
  };
  create_profile: {
    args: CreateProfileArgs;
    result: Profile;
  };
  create_profile_layer: {
    args: CreateProfileLayerArgs;
    result: Profile;
  };
  delete_macro: {
    args: DeleteMacroArgs;
    result: null;
  };
  delete_profile: {
    args: IdArgs;
    result: ProfilesStateDto;
  };
  delete_profile_layer: {
    args: DeleteProfileLayerArgs;
    result: Profile;
  };
  detect_source: {
    args: DetectSourceArgs;
    result: DetectionDto[];
  };
  dry_run_macro: {
    args: DryRunMacroArgs;
    result: DryRunTraceDto;
  };
  duplicate_macro: {
    args: DuplicateMacroArgs;
    result: MacroDetailDto;
  };
  emergency_stop: {
    args: NoArgs;
    result: EngineStatusDto;
  };
  export_config_bundle: {
    args: PathArgs;
    result: null;
  };
  export_macro_xmbc: {
    args: IdArgs;
    result: ExportXmbcDto;
  };
  get_auto_switch_status: {
    args: NoArgs;
    result: AutoSwitchStatusDto;
  };
  get_engine_status: {
    args: NoArgs;
    result: EngineStatusDto;
  };
  get_macro: {
    args: IdArgs;
    result: MacroDetailDto;
  };
  get_recent_logs: {
    args: GetRecentLogsArgs;
    result: LogEntryDto[];
  };
  get_recording_state: {
    args: NoArgs;
    result: RecordingStateDto;
  };
  get_settings: {
    args: NoArgs;
    result: AppSettings;
  };
  list_adapters: {
    args: NoArgs;
    result: AdapterInfo[];
  };
  list_macros: {
    args: NoArgs;
    result: MacroSummaryDto[];
  };
  list_profiles: {
    args: NoArgs;
    result: ProfilesStateDto;
  };
  list_running_tasks: {
    args: NoArgs;
    result: RunningTaskDto[];
  };
  parse_source: {
    args: ParseSourceArgs;
    result: ParseOutcome;
  };
  prepare_external_launch_authorization: {
    args: PathArgs;
    result: ExternalLaunchAuthorizationPreviewDto;
  };
  preview_import_bundle: {
    args: PathArgs;
    result: ImportPreviewDto;
  };
  preview_xmbc_config_file: {
    args: PathArgs;
    result: XmbcConfigPreviewDto;
  };
  recompile_macro_from_xmbc: {
    args: RecompileMacroFromXmbcArgs;
    result: MacroDetailDto;
  };
  remove_binding: {
    args: RemoveBindingArgs;
    result: Profile;
  };
  rename_macro: {
    args: RenameMacroArgs;
    result: MacroDetailDto;
  };
  rename_profile: {
    args: RenameProfileArgs;
    result: Profile;
  };
  reorder_profiles: {
    args: ReorderProfilesArgs;
    result: ProfilesStateDto;
  };
  restart_as_admin: {
    args: NoArgs;
    result: null;
  };
  revoke_external_launch: {
    args: PathArgs;
    result: AppSettings;
  };
  save_macro_candidate: {
    args: SaveMacroCandidateArgs;
    result: MacroDetailDto;
  };
  save_macro_candidates: {
    args: SaveMacroCandidatesArgs;
    result: MacroDetailDto[];
  };
  save_recorded_macro: {
    args: SaveRecordedMacroArgs;
    result: MacroDetailDto;
  };
  set_external_launch_enabled: {
    args: SetExternalLaunchEnabledArgs;
    result: AppSettings;
  };
  set_key_flash_enabled: {
    args: SetKeyFlashEnabledArgs;
    result: null;
  };
  set_master_enabled: {
    args: SetMasterEnabledArgs;
    result: EngineStatusDto;
  };
  set_mouse_identification_mode: {
    args: SetMouseIdentificationModeArgs;
    result: null;
  };
  start_input_self_test: {
    args: NoArgs;
    result: null;
  };
  start_recording: {
    args: StartRecordingArgs;
    result: RecordingStateDto;
  };
  stop_input_self_test: {
    args: NoArgs;
    result: null;
  };
  stop_recording: {
    args: NoArgs;
    result: RecordingSummaryDto;
  };
  stop_task: {
    args: StopTaskArgs;
    result: null;
  };
  switch_profile: {
    args: IdArgs;
    result: EngineStatusDto;
  };
  switch_profile_relative: {
    args: SwitchProfileRelativeArgs;
    result: EngineStatusDto;
  };
  test_macro_live: {
    args: TestMacroLiveArgs;
    result: TestSessionDto;
  };
  test_simulate_mouse_action: {
    args: TestSimulateMouseActionArgs;
    result: null;
  };
  unlock_auto_switch: {
    args: NoArgs;
    result: AutoSwitchStatusDto;
  };
  update_profile_auto_switch_rule: {
    args: UpdateProfileAutoSwitchRuleArgs;
    result: Profile;
  };
  update_profile_layer: {
    args: UpdateProfileLayerArgs;
    result: Profile;
  };
  update_settings: {
    args: UpdateSettingsArgs;
    result: AppSettings;
  };
  upsert_binding: {
    args: UpsertBindingArgs;
    result: Profile;
  };
}
export interface ApplyMacroIrDraftArgs {
  draftIr: unknown;
  id: string;
}
export interface MacroDetailDto {
  defaults: MacroDefaults;
  executionMode?: ExecutionMode;
  id: string;
  irVersion: number;
  name: string;
  nodeCount: number;
  notes: string;
  origin: OriginMetadata;
  program: IrProgram;
  /**
   * 按键录制元数据（阶段 3 新增，仅录制宏携带）。
   */
  recording?: RecordingSummaryDto | null;
  referenceCount: number;
  referencingProfileNames: string[];
  revision: number;
  sourceText?: string | null;
  triggerHint?: TriggerHint | null;
}
export interface MacroDefaults {
  clickHoldMs?: number;
}
export interface OriginMetadata {
  adapterId: string;
  adapterVersion: string;
  downgradeNotes?: string[];
  ghubActionMap?: MacroMouseButton[] | null;
  importedAt: string;
  sourceApp?: string | null;
  sourceAppVersion?: string | null;
  sourceHash: string;
  sourceKind: MacroSourceKind;
}
export interface IrProgram {
  irVersion: number;
  root: IrNode;
}
/**
 * 录制摘要（`stop_recording` 返回；同时持久化到录制宏的 `recording` 元数据）。
 */
export interface RecordingSummaryDto {
  actionCount: number;
  durationMs: number;
  ignoredBreakdown: {
    [k: string]: number;
  };
  ignoredCount: number;
  ignoredKeys: KeyRef[];
  ignoredMouseButtons: MacroMouseButton[];
  maxActions: number;
  maxDurationMs: number;
  mergeGapMs: number;
  truncated: boolean;
  warnings: string[];
}
export interface TriggerHint {
  event?: TriggerEventKind | null;
  mouseButton?: PhysicalMouseButton | null;
  playbackMode?: PlaybackMode | null;
}
export interface PathArgs {
  path: string;
}
export interface AppSettings {
  /**
   * 按应用自动切换方案设置（阶段 1 新增；缺省默认值保证旧配置兼容）。
   */
  autoSwitch?: AutoSwitchSettings;
  clickHoldMs: number;
  /**
   * V1.2 已显式授权允许启动的外部程序绝对 `.exe` 路径（默认空，最多 32 条；缺省空保证旧配置兼容）。
   */
  externalLaunchAllowedPaths?: string[];
  /**
   * V1.2 外部程序启动总开关（高风险，默认关闭；缺省 `false` 保证旧配置兼容）。
   */
  externalLaunchEnabled?: boolean;
  /**
   * 罗技动作编号 1..=5 对应宏鼠标键（默认 `[Left, Middle, Right, X1, X2]`，高级覆盖）。
   */
  ghubActionButtonMap: MacroMouseButton[];
  hotkeys: HotkeySettings;
  ignoreThirdPartyInjectedTriggers: boolean;
  keyboardMode: KeyboardMode;
  launchAtStartup: boolean;
  maxConcurrentTasks: number;
  maxInputEventsPerSecond: number;
  precisionMode: PrecisionMode;
  restoreMasterStateOnLaunch: boolean;
}
/**
 * 全局「按应用自动切换」设置（阶段 1 V1.1-2）。
 */
export interface AutoSwitchSettings {
  /**
   * 空 = 按 order 最小的一套方案兜底；填了但不存在时回退到 order 最小并记 Warning 日志。
   */
  defaultProfileId?: string;
  enabled?: boolean;
  /**
   * 前台窗口检测间隔（毫秒，范围 100..=2000）。
   */
  foregroundPollMs?: number;
  /**
   * 手动切换后的锁定分钟数（0 表示一直锁定直到用户明确解除；范围 0..=1440）。
   */
  manualLockMinutes?: number;
}
export interface HotkeySettings {
  directProfiles: (HotkeyCombo | null)[];
  emergencyStop: HotkeyCombo;
  masterToggle: HotkeyCombo;
  nextProfile: HotkeyCombo;
  prevProfile: HotkeyCombo;
}
export interface HotkeyCombo {
  alt: boolean;
  ctrl: boolean;
  key: KeyRef;
  shift: boolean;
  win: boolean;
}
export interface CancelLiveTestArgs {
  sessionId: string;
}
export interface CancelRequestArgs {
  requestId: string;
}
/**
 * 无参数命令的入参（JSON `{}`）。
 */
export interface NoArgs {
  [k: string]: never;
}
export interface CommitImportBundleArgs {
  previewToken: string;
  resolution: ImportResolutionDto;
}
export interface ImportResolutionDto {
  /**
   * 是否连带导入/关联包内引用的外部宏（默认 `false`）。
   */
  includeReferencedMacros?: boolean;
  /**
   * 默认 `true`：为导入宏与方案生成新 ID 合并（绝不覆盖现有同名方案）。
   */
  regenerateIds?: boolean;
  /**
   * 导入完成后是否切换激活到首个导入方案（PRD 13.3：默认 `false`，不自动切换）。
   */
  switchToImportedProfile?: boolean;
}
/**
 * 阶段 2 增补：提交 XMBC 配置导入（只消费缓存快照，不重读磁盘）。
 */
export interface CommitXmbcConfigImportArgs {
  previewToken: string;
  /**
   * 选中的绑定键列表（来自预览 `bindings[].key`）；缺省/None 表示导入全部可导入绑定。
   */
  selections?: string[] | null;
}
export interface XmbcConfigCommitResultDto {
  importedBindingCount: number;
  importedMacroIds: string[];
  importedProfileIds: string[];
  skippedBindings: string[];
}
export interface CreateProfileArgs {
  copyFromId?: string | null;
  name: string;
}
export interface Profile {
  /**
   * 按应用自动切换规则（阶段 1 新增；缺省空规则保证旧配置兼容）。
   */
  autoSwitchRule?: ProfileAutoSwitchRule;
  bindings: Binding[];
  createdAt: string;
  id: string;
  /**
   * 按住临时层（阶段 4 新增；缺省空列表保证旧配置兼容）。
   */
  layers?: ProfileLayer[];
  name: string;
  notes: string;
  order: number;
  updatedAt: string;
}
export interface ProfileAutoSwitchRule {
  /**
   * 前台进程完整 exe 路径包含任一子串（大小写不敏感）则不匹配该方案。
   */
  excludePathSubstrings?: string[];
  /**
   * 进程名或带 `*`/`?` 通配的模式（大小写不敏感；支持用 `||` 分隔多个模式）。
   */
  processNames?: string[];
}
export interface Binding {
  blockOriginal: boolean;
  id: string;
  intervalIncludesBodyDelay?: boolean;
  /**
   * 序列化为 `null` 或字符串（与 PRD 10.2 JSON 示例一致），不加 skip_serializing_if。
   */
  macroId?: string | null;
  mode: PlaybackMode;
  onPressMacroId?: string | null;
  onReleaseMacroId?: string | null;
  repeatIntervalMs?: number;
  retriggerPolicy: RetriggerPolicy;
  trigger: TriggerSpec;
}
/**
 * 阶段 4：按住临时层（Fn 层）。`hold_trigger` 仅允许鼠标中键/X1/X2。
 */
export interface ProfileLayer {
  bindings?: Binding[];
  createdAt?: string;
  holdTrigger: TriggerSpec;
  id: string;
  name: string;
  updatedAt?: string;
}
/**
 * 阶段 4：新建按住临时层（Fn 层）。`holdTrigger` 仅允许鼠标中键/X1/X2。
 */
export interface CreateProfileLayerArgs {
  holdTrigger: TriggerSpec;
  name: string;
  profileId: string;
}
export interface DeleteMacroArgs {
  id: string;
  unbindReferences?: boolean;
}
/**
 * 只含 `id: string` 的通用入参（`get_macro` / `delete_macro` 以外的纯 id 命令共用，避免重复类型）。
 */
export interface IdArgs {
  id: string;
}
export interface ProfilesStateDto {
  activeProfileId: string;
  /**
   * 引擎运行时 `master_enabled`（与 `get_engine_status` 的 `masterEnabled` 完全一致），
   * **不是**持久化的 `AppConfig.masterEnabled`（持久化偏好默认 true，而启动后运行时默认 false）。
   */
  masterEnabled: boolean;
  profiles: Profile[];
}
/**
 * 阶段 4：删除按住临时层及其层内绑定。
 */
export interface DeleteProfileLayerArgs {
  layerId: string;
  profileId: string;
}
export interface DetectSourceArgs {
  input: SourceInput;
}
export interface SourceInput {
  declaredSourceApp?: string | null;
  declaredSourceVersion?: string | null;
  fileName?: string | null;
  text: string;
}
export interface DetectionDto {
  adapterId: string;
  confidence: number;
  displayName: string;
  evidence: string[];
  recommended: boolean;
}
export interface DryRunMacroArgs {
  id: string;
  skipDelays?: boolean;
}
export interface DryRunTraceDto {
  actionCount: number;
  actions: DryRunActionDto[];
  completed: boolean;
  displayDurationMs: number;
  elapsedWallMicros: number;
  macroId: string;
  notes: string[];
  skipDelays: boolean;
  truncated: boolean;
  virtualDurationMs: number;
}
export interface DryRunActionDto {
  action: InputAction;
  sequence: number;
  summary: string;
  /**
   * 展示用时间轴毫秒：skipDelays=true 时为压缩等待后的时间；否则等于 virtual_time_ms。
   */
  timeMs: number;
  /**
   * 包含原始 Delay 的虚拟时间轴毫秒。
   */
  virtualTimeMs: number;
}
export interface DuplicateMacroArgs {
  id: string;
  newName?: string | null;
}
export interface EngineStatusDto {
  /**
   * 阶段 4：当前生效的按住临时层 id/名称（可选，无层生效时省略）。
   */
  activeLayerId?: string | null;
  activeLayerName?: string | null;
  activeProfileId: string;
  activeProfileName: string;
  activeTaskCount: number;
  activeTestSession?: TestSessionDto | null;
  /**
   * 当前是否处于手动切换后的自动切换锁定状态（阶段 1 新增可选字段，默认 false）。
   */
  autoSwitchLocked?: boolean;
  effectiveEnabled: boolean;
  emergencyStopped: boolean;
  hookStatus: HookStatus;
  isAdmin: boolean;
  masterEnabled: boolean;
  maxConcurrentTasks: number;
  profileGeneration: number;
  rateLimitedCount: number;
  runState: EngineRunState;
  selfInjectedFilteredCount: number;
  statusMessage?: string | null;
  todayTriggerCount: number;
  /**
   * 当前进程是否真正持有 Windows `UIAccess` 特权（`TokenUIAccess` 非 0；阶段 2 追加字段，默认 false）。
   */
  uiAccess?: boolean;
}
export interface TestSessionDto {
  countdownMs: number;
  macroId: string;
  message?: string | null;
  sessionId: string;
  status: TestSessionStatus;
}
export interface ExportXmbcDto {
  byteLength: number;
  diagnostics: Diagnostic[];
  macroId: string;
  message?: string | null;
  ok: boolean;
  text?: string | null;
}
export interface Diagnostic {
  code: string;
  message: string;
  /**
   * IR 节点路径（形如 `0.2` 或 `root`），用于步骤编辑器定位与导出错误定位。
   */
  nodePath?: string | null;
  severity: Severity;
  sourceExcerpt?: string | null;
  span?: SourceSpan | null;
  suggestedFix?: SuggestedFix | null;
  suggestion?: string | null;
}
/**
 * 源码区间：`start_byte`/`end_byte` 为 0-based UTF-8 字节半开区间 `[start, end)`；
 * `start_line`/`end_line` 与 `start_column`/`end_column` 为 1-based 行号与字符列号。
 */
export interface SourceSpan {
  endByte: number;
  endColumn: number;
  endLine: number;
  startByte: number;
  startColumn: number;
  startLine: number;
}
export interface SuggestedFix {
  kind: SuggestedFixKind;
  payload: unknown;
}
/**
 * 按应用自动切换状态（阶段 1 V1.1-2）。
 */
export interface AutoSwitchStatusDto {
  currentForegroundProcess?: string | null;
  enabled: boolean;
  lastAutoSwitchAt?: string | null;
  lockRemainingSec?: number | null;
  locked: boolean;
  matchedProfileId?: string | null;
}
export interface GetRecentLogsArgs {
  limit?: number;
}
export interface LogEntryDto {
  code?: string | null;
  level: LogLevel;
  message: string;
  seq: number;
  timestamp: string;
}
/**
 * 录制器实时状态（`get_recording_state`）。
 */
export interface RecordingStateDto {
  actionCount: number;
  /**
   * 倒计时剩余毫秒数（仅 countingDown 阶段非 0）。
   */
  countdownRemainingMs: number;
  elapsedMs: number;
  hasRecording: boolean;
  ignoredBreakdown: {
    [k: string]: number;
  };
  ignoredCount: number;
  ignoredKeys: KeyRef[];
  ignoredMouseButtons: MacroMouseButton[];
  maxActions: number;
  maxDurationMs: number;
  mergeGapMs: number;
  /**
   * 当前阶段（idle / countingDown / recording / stopped）。
   */
  phase: RecordingPhaseDto;
  /**
   * 兼容字段：等价于 `phase == "recording"`。
   */
  recording: boolean;
  /**
   * 全局停止录制热键展示文本（默认 `Ctrl+Alt+Shift+F11`）。
   */
  stopHotkey: string;
  truncated: boolean;
  warnings: string[];
}
export interface AdapterInfo {
  adapterVersion: string;
  displayName: string;
  fileExtensions: string[];
  id: string;
}
export interface MacroSummaryDto {
  adapterId: string;
  executionMode?: ExecutionMode;
  id: string;
  irVersion: number;
  name: string;
  nodeCount: number;
  notes: string;
  referenceCount: number;
  revision: number;
  sourceKind: MacroSourceKind;
  triggerHint?: TriggerHint | null;
}
export interface RunningTaskDto {
  elapsedMs: number;
  isLiveTest: boolean;
  /**
   * 阶段 4：层内任务所属临时层 id（基础层任务省略）。
   */
  layerId?: string | null;
  macroId?: string | null;
  macroName: string;
  mode: PlaybackMode;
  profileId: string;
  profileName: string;
  roundCount: number;
  state: TaskRunState;
  stepCount: number;
  taskId: string;
  trigger?: TriggerSpec | null;
}
export interface ParseSourceArgs {
  adapterId?: string | null;
  input: SourceInput;
  options: ParseOptions;
}
export interface ParseOptions {
  /**
   * 用户在预览报告上主动点击 SuggestedFix 后重新解析时传入（PRD 15.3 Tab A）。
   */
  appliedFixes?: AppliedFix[];
  clickHoldMs?: number;
  /**
   * 罗技动作按钮编号 1..=5 映射覆盖（默认 `None` 使用官方动作表，PRD 9.2）。
   */
  ghubActionButtonMap?: MacroMouseButton[] | null;
  /**
   * 用户显式勾选“忽略灯效/LCD 指令并继续”（PRD 9.7，默认 `false`）。
   */
  ignorePeripheralEffects?: boolean;
  /**
   * 长耗时取消请求 ID（PRD 16.1）。
   */
  requestId?: string | null;
  /**
   * “去除首尾空白”复选框（PRD 8.1，默认 `false`；默认仅忽略首尾 `\r`/`\n` 换行，普通空格保留）。
   */
  trimWhitespace?: boolean;
}
export interface AppliedFix {
  /**
   * 仅对指定 `candidate_key` 生效；为 `None` 或 `"*"` 时对所有匹配候选生效。
   */
  candidateKey?: string | null;
  kind: SuggestedFixKind;
}
export interface ParseOutcome {
  adapterId: string;
  adapterVersion: string;
  candidates: ParsedMacroCandidate[];
  diagnostics: Diagnostic[];
  enablePrimaryMouseButtonEvents?: boolean | null;
  skippedBranches?: SkippedBranch[];
}
export interface ParsedMacroCandidate {
  candidateKey: string;
  defaultBindingSuggestion: BindingDefaults;
  diagnostics: Diagnostic[];
  downgradeNotes?: string[];
  estimatedLeafActions: number;
  /**
   * 候选执行模式（阶段 0 新增，缺省 `staticIr` 保证旧 JSON 兼容）。
   */
  executionMode?: ExecutionMode;
  previewSteps: StepSummary[];
  program: IrProgram;
  /**
   * Lua `CancelDefaultEvent()` 解析结果（PRD 5.1 / 9.7）。
   */
  suggestBlockOriginal?: boolean;
  suggestedName: string;
  triggerHint?: TriggerHint | null;
  xmbcPreview: ExportPreviewStatus;
}
export interface BindingDefaults {
  blockOriginal: boolean;
  intervalIncludesBodyDelay: boolean;
  mode: PlaybackMode;
  repeatIntervalMs: number;
  retriggerPolicy: RetriggerPolicy;
}
export interface StepSummary {
  depth: number;
  label: string;
  nodeKind: string;
  path: string;
  sourceLine?: number | null;
}
export interface ExportPreviewStatus {
  diagnostics: Diagnostic[];
  exportable: boolean;
  message?: string | null;
  previewText?: string | null;
}
export interface SkippedBranch {
  candidateKey: string;
  reason: string;
}
/**
 * V1.2 外部程序启动授权预检结果（`prepare_external_launch_authorization` 返回，不落盘）。
 */
export interface ExternalLaunchAuthorizationPreviewDto {
  /**
   * 文件名（仅展示用）。
   */
  fileName: string;
  /**
   * 文件大小（字节，仅展示用）。
   */
  fileSizeBytes: number;
  /**
   * 校验并规范化后的完整绝对 `.exe` 路径（反斜杠形式）。
   */
  normalizedPath: string;
  /**
   * 固定高风险提示文案（前端二次确认必须原样展示）。
   */
  warning: string;
}
export interface ImportPreviewDto {
  bindingCount: number;
  diagnostics: Diagnostic[];
  duplicateMacroCount: number;
  exportedAt: string;
  macroCount: number;
  macroNames: string[];
  missingMacroRefs: string[];
  previewToken: string;
  profileCount: number;
  profiles: ImportPreviewProfileDto[];
  resolvableExternalMacroRefs: string[];
}
export interface ImportPreviewProfileDto {
  bindingCount: number;
  id: string;
  name: string;
}
export interface XmbcConfigPreviewDto {
  diagnostics: Diagnostic[];
  fileName: string;
  previewToken: string;
  profiles: XmbcPreviewProfileDto[];
  sourcePath: string;
  summary: XmbcPreviewSummaryDto;
  unsupported: XmbcUnsupportedEntryDto[];
  xmbcVersion: string;
}
/**
 * XMBC 完整配置文件预览中的方案（按 <Default>/<Application> × 层拆分）。
 */
export interface XmbcPreviewProfileDto {
  bindings: XmbcPreviewBindingDto[];
  diagnostics: Diagnostic[];
  importable: boolean;
  key: string;
  macroCount: number;
  name: string;
  processRule: string[];
  sourceApplication?: string | null;
  sourceLayer: number;
}
/**
 * XMBC 完整配置文件预览中的单个按钮绑定（阶段 2 V1.1-1）。
 */
export interface XmbcPreviewBindingDto {
  actionCode: number;
  blockOriginal: boolean;
  button: string;
  /**
   * 预览弹窗的默认勾选状态：`importable && !disabled_in_xmbc`。
   */
  defaultSelected?: boolean;
  desc: string;
  diagnostics: Diagnostic[];
  /**
   * XMBC 中该按钮 `active="false"`（已禁用）：仍解析展示，但默认不勾选，用户可手动勾选导入。
   */
  disabledInXmbc?: boolean;
  importable: boolean;
  /**
   * 全局唯一键（`{profileKey}:{buttonTag}`），提交时作为 selections 项。
   */
  key: string;
  keysSource: string;
  macroName: string;
  playbackMode: PlaybackMode;
  trigger?: PhysicalMouseButton | null;
}
export interface XmbcPreviewSummaryDto {
  bindings: number;
  blocked: number;
  macros: number;
  profiles: number;
  unsupported: number;
}
/**
 * 兼容报告中不支持的条目（Tilt/Wheel 按钮、原生动作码、mts 鼠标增强元素等）。
 */
export interface XmbcUnsupportedEntryDto {
  actionCode?: number | null;
  button: string;
  /**
   * `tiltWheel` / `nativeAction` / `mts`
   */
  category: string;
  desc: string;
  keysSource: string;
  profileName: string;
  reason: string;
  sourceLayer: number;
}
export interface RecompileMacroFromXmbcArgs {
  id: string;
  source: string;
}
export interface RemoveBindingArgs {
  bindingId: string;
  /**
   * 阶段 4：可选临时层作用域；缺省或 `null` 表示基础层绑定。
   */
  layerId?: string | null;
  profileId: string;
}
export interface RenameMacroArgs {
  id: string;
  name: string;
}
export interface RenameProfileArgs {
  id: string;
  name: string;
  notes: string;
}
export interface ReorderProfilesArgs {
  orderedIds: string[];
}
export interface SaveMacroCandidateArgs {
  req: SaveCandidateRequest;
}
/**
 * PRD 16.2 单条候选事务性导入（与 `-> MacroDetailDto` 签名对应）。
 */
export interface SaveCandidateRequest {
  adapterId: string;
  input: SourceInput;
  item: SaveCandidateItem;
  options: ParseOptions;
}
export interface SaveCandidateItem {
  candidateKey: string;
  name?: string | null;
}
export interface SaveMacroCandidatesArgs {
  req: SaveCandidatesRequest;
}
/**
 * PRD 16.2 注释所述“批量勾选候选一次传多条事务性导入”的补充请求（见 ADR 0002），返回 `Vec<MacroDetailDto>`。
 */
export interface SaveCandidatesRequest {
  adapterId: string;
  input: SourceInput;
  items: SaveCandidateItem[];
  options: ParseOptions;
}
/**
 * 阶段 3 增补：保存录制结果为宏。
 */
export interface SaveRecordedMacroArgs {
  name: string;
}
/**
 * V1.2：外部程序启动总开关入参。
 */
export interface SetExternalLaunchEnabledArgs {
  enabled: boolean;
}
/**
 * 阶段 2 增补：开启/关闭鼠标按键位置实时高亮推送（幂等）。
 */
export interface SetKeyFlashEnabledArgs {
  enabled: boolean;
}
export interface SetMasterEnabledArgs {
  enabled: boolean;
}
/**
 * 方案页「按键识别模式」：开启后仅识别右键/中键/X1/X2 并高亮，屏蔽系统默认行为且不触发宏（幂等，兼作心跳续期）。
 */
export interface SetMouseIdentificationModeArgs {
  enabled: boolean;
}
/**
 * 阶段 3 增补：开始按键录制。
 */
export interface StartRecordingArgs {
  options?: RecordingOptionsDto | null;
}
/**
 * 按键录制器选项（阶段 3 V1.1-4，全部可选，缺省使用默认值）。
 */
export interface RecordingOptionsDto {
  /**
   * 额外始终忽略的按键名（如 `Tab`、`Esc`；系统组合热键 Alt+Tab/Alt+F4/Win 等内置忽略）。
   */
  ignoredKeys?: string[] | null;
  /**
   * 最大动作数（默认 5000，范围 1..=20000）。
   */
  maxActions?: number | null;
  /**
   * 最大录制时长（毫秒，默认 600000，范围 1000..=3600000）。
   */
  maxDurationMs?: number | null;
  /**
   * 相邻相同点击合并阈值（毫秒，默认 30，范围 0..=200）。
   */
  mergeGapMs?: number | null;
}
export interface StopTaskArgs {
  taskId: string;
}
export interface SwitchProfileRelativeArgs {
  delta: number;
}
export interface TestMacroLiveArgs {
  countdownMs: number;
  id: string;
}
export interface TestSimulateMouseActionArgs {
  buttonNumber: number;
}
/**
 * 阶段 1 增补：保存某方案的「按应用自动切换」规则。
 */
export interface UpdateProfileAutoSwitchRuleArgs {
  profileId: string;
  rule: ProfileAutoSwitchRule;
}
/**
 * 阶段 4：编辑按住临时层的名称与层触发键（不改变层 id 与层内绑定）。
 */
export interface UpdateProfileLayerArgs {
  holdTrigger: TriggerSpec;
  layerId: string;
  name: string;
  profileId: string;
}
export interface UpdateSettingsArgs {
  patch: AppSettings;
}
export interface UpsertBindingArgs {
  binding: Binding;
  /**
   * 阶段 4：可选临时层作用域；缺省或 `null` 表示基础层绑定。
   */
  layerId?: string | null;
  profileId: string;
}
export interface EventContractMap {
  "engine://key-flash": SelfTestEvent;
  "engine://logs": LogsBatchEvent;
  "engine://profile-changed": ProfileChangedEvent;
  "engine://self-test": SelfTestEvent;
  "engine://status": EngineStatusDto;
  "engine://tasks-changed": TasksChangedEvent;
}
/**
 * `engine://self-test` 负载：仅自检会话开启期间推送离散事件（绝不含鼠标移动）。
 * 同时复用为 `engine://key-flash` 负载（阶段 2 按键位置高亮，仅含非注入物理鼠标按下/松开）。
 */
export interface SelfTestEvent {
  button?: PhysicalMouseButton | null;
  isInjected: boolean;
  isSelfInjected: boolean;
  key?: KeyRef | null;
  kind: SelfTestEventKind;
  summary: string;
  timestampMicros: number;
  vk?: number | null;
  wouldTrigger: boolean;
}
/**
 * `engine://logs` 负载：最多每 200ms 或累计 50 条推送一批。
 */
export interface LogsBatchEvent {
  entries: LogEntryDto[];
}
/**
 * `engine://profile-changed` 负载：PRD 16.3 `{ profileId, name, generation, source }`。
 */
export interface ProfileChangedEvent {
  generation: number;
  name: string;
  profileId: string;
  source: ProfileSwitchSource;
}
/**
 * `engine://tasks-changed` 负载：合并后以最多 10Hz 推送一次的聚合快照。
 */
export interface TasksChangedEvent {
  activeCount: number;
  maxConcurrentTasks: number;
  tasks: RunningTaskDto[];
}
export interface ApiError {
  code: string;
  details?: unknown;
  message: string;
}
export interface AppConfig {
  activeProfileId: string;
  macros: {
    [k: string]: MacroDefinition;
  };
  masterEnabled: boolean;
  profiles: Profile[];
  schemaVersion: number;
  settings: AppSettings;
}
export interface MacroDefinition {
  defaults: MacroDefaults;
  /**
   * 执行模式（阶段 0 新增，缺省 `staticIr` 保证旧配置与旧 JSON 兼容）。
   */
  executionMode?: ExecutionMode;
  id: string;
  irVersion: number;
  name: string;
  notes: string;
  origin: OriginMetadata;
  program: IrProgram;
  /**
   * 按键录制元数据（阶段 3 新增；仅 `sourceKind = recorded` 的宏携带）。
   */
  recording?: RecordingSummaryDto | null;
  revision: number;
  sourceText?: string | null;
  triggerHint?: TriggerHint | null;
}
export interface HookEvent {
  /**
   * 键盘为 Windows VK 码；鼠标按键事件为对应 VK_LBUTTON/VK_RBUTTON/VK_MBUTTON/VK_XBUTTON1/VK_XBUTTON2。
   */
  code: number;
  extraData: number;
  flags: number;
  kind: HookEventKind;
  scanCode: number;
  timestampMicros: number;
}

// ===== 以下为固定类型别名与强类型调用映射（由 api-footer.ts 模板追加） =====

export type SourceInputDto = SourceInput;
export type ParseOptionsDto = ParseOptions;
export type ParseOutcomeDto = ParseOutcome;
export type AppSettingsDto = AppSettings;
export type BindingDto = Binding;
export type ProfileDto = Profile;

export type CommandName = keyof CommandContractMap;
export type CommandArgs<C extends CommandName> = CommandContractMap[C]["args"];
export type CommandResult<C extends CommandName> = CommandContractMap[C]["result"];

export type EngineEventName = keyof EventContractMap;
export type EventPayload<E extends EngineEventName> = EventContractMap[E];

export const EVENT_NAMES = {
  status: "engine://status",
  profileChanged: "engine://profile-changed",
  tasksChanged: "engine://tasks-changed",
  logs: "engine://logs",
  selfTest: "engine://self-test",
  keyFlash: "engine://key-flash",
} as const satisfies Record<string, EngineEventName>;

/** PRD 19.2 核心错误码常量（完整基线见 docs/api-contract.md 第 8 节）。 */
export const ERROR_CODES = {
  inputTooLarge: "INPUT_TOO_LARGE",
  inputEncodingInvalid: "INPUT_ENCODING_INVALID",
  xmbcUnknownTag: "XMBC_UNKNOWN_TAG",
  xmbcUnsupportedTag: "XMBC_UNSUPPORTED_TAG",
  xmbcRunDisabled: "XMBC_RUN_DISABLED",
  xmbcRunPathInvalid: "XMBC_RUN_PATH_INVALID",
  xmbcRunadmUnsupported: "XMBC_RUNADM_UNSUPPORTED",
  xmbcRunRequiresAuthorization: "XMBC_RUN_REQUIRES_AUTHORIZATION",
  xmbcBadParam: "XMBC_BAD_PARAM",
  xmbcDanglingModifier: "XMBC_DANGLING_MODIFIER",
  xmbcMalformedBrace: "XMBC_MALFORMED_BRACE",
  xmbcUnverifiedTag: "XMBC_UNVERIFIED_TAG",
  irUnknownNodeType: "IR_UNKNOWN_NODE_TYPE",
  irValidationFailed: "IR_VALIDATION_FAILED",
  irNodeLimitExceeded: "IR_NODE_LIMIT_EXCEEDED",
  configSchemaInvalid: "CONFIG_SCHEMA_INVALID",
  configVersionTooNew: "CONFIG_VERSION_TOO_NEW",
  bindingTriggerConflict: "BINDING_TRIGGER_CONFLICT",
  macroInUse: "MACRO_IN_USE",
  macroNotFound: "MACRO_NOT_FOUND",
  profileNotFound: "PROFILE_NOT_FOUND",
  profileMinRequired: "PROFILE_MIN_REQUIRED",
  hotkeyConflict: "HOTKEY_CONFLICT",
  emergencyHotkeyRequired: "EMERGENCY_HOTKEY_REQUIRED",
  candidateBlocked: "CANDIDATE_BLOCKED",
  engineRateLimitTripped: "ENGINE_RATE_LIMIT_TRIPPED",
  engineEmergencyStopped: "ENGINE_EMERGENCY_STOPPED",
  importPreviewNotFound: "IMPORT_PREVIEW_NOT_FOUND",
  externalLaunchNotAuthorized: "EXTERNAL_LAUNCH_NOT_AUTHORIZED",
  externalLaunchInvalidPath: "EXTERNAL_LAUNCH_INVALID_PATH",
  externalLaunchDenied: "EXTERNAL_LAUNCH_DENIED",
  externalLaunchAllowed: "EXTERNAL_LAUNCH_ALLOWED",
  externalLaunchRateLimited: "EXTERNAL_LAUNCH_RATE_LIMITED",
  externalLaunchFailed: "EXTERNAL_LAUNCH_FAILED",
  externalLaunchQueueFull: "EXTERNAL_LAUNCH_QUEUE_FULL",
} as const;
