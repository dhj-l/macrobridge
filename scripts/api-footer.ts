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
