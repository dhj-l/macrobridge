<script setup lang="ts">
import { computed, reactive, ref, watch } from "vue";
import { useRouter } from "vue-router";
import {
  NAlert,
  NButton,
  NCheckbox,
  NInput,
  NSelect,
  NTag,
  useMessage,
} from "naive-ui";
import {
  invokeCommand,
  toApiError,
  type AdapterInfo,
  type AppSettings,
  type AppliedFix,
  type DetectionDto,
  type Diagnostic,
  type IrNode,
  type MacroDetailDto,
  type ParseOptions,
  type ParseOutcome,
  type ParsedMacroCandidate,
  type SourceInput,
  type SuggestedFixKind,
} from "../api";
import { useEngineStore } from "../stores/engine";
import {
  candidateCompatibility,
  candidateHasError,
  extractDiagnostics,
  mergeAppliedFixes,
  suggestedFixLabel,
} from "../utils/diagnostics";
import {
  PLAYBACK_MODE_LABELS,
  formatDateTime,
  sourceKindLabel,
  triggerHintLabel,
  validateMacroName,
} from "../utils/labels";
import DiagnosticList from "./DiagnosticList.vue";
import RecompileXmbcBox from "./RecompileXmbcBox.vue";
import ExternalLaunchAuthModal from "./ExternalLaunchAuthModal.vue";

const props = withDefaults(
  defineProps<{
    macro: MacroDetailDto | null;
    initialSource?: string;
    initialAdapterMode?: string;
    hasDraftChanges?: boolean;
    adapters?: AdapterInfo[];
  }>(),
  {
    initialSource: "",
    initialAdapterMode: "auto",
    hasDraftChanges: false,
    adapters: () => [],
  },
);

const emit = defineEmits<{
  imported: [];
  recompiled: [detail: MacroDetailDto];
  selectMacro: [id: string];
}>();

const router = useRouter();
const message = useMessage();
const engineStore = useEngineStore();

const tabMode = ref<"origin" | "import">(props.macro ? "origin" : "import");

const adapterMode = ref<string>(props.initialAdapterMode || "auto");
const adapterOptions = computed(() => {
  const base = [{ label: "自动识别来源（先检测特征，无明确胜者时不盲目解析）", value: "auto" }];
  if (props.adapters.length > 0) {
    for (const a of props.adapters) {
      base.push({ label: `${a.displayName}（${a.id}）`, value: a.id });
    }
  } else {
    base.push({ label: "XMBC SimKeys（xmbc.simkeys）", value: "xmbc.simkeys" });
    base.push({ label: "罗技 G HUB Lua（ghub.lua.static）", value: "ghub.lua.static" });
  }
  return base;
});

const sourceAppVersion = ref("");
const sourceText = ref(props.initialSource || "");
const fileName = ref<string | undefined>(undefined);
const trimWhitespace = ref(false);
const ignorePeripheralEffects = ref(false);
const appliedFixes = ref<AppliedFix[]>([]);

const fileInputRef = ref<HTMLInputElement | null>(null);
const gutterRef = ref<HTMLPreElement | null>(null);

const parsing = ref(false);
const activeRequestId = ref<string | null>(null);
const outcome = ref<ParseOutcome | null>(null);
const detections = ref<DetectionDto[]>([]);
const parseError = ref<{ code: string; message: string; diagnostics: Diagnostic[] } | null>(null);
const noWinnerHint = ref(false);

const checkedKeys = ref<string[]>([]);
const nameMap = reactive<Record<string, string>>({});
const importing = ref(false);
const importedCount = ref(0);
const lastImportedIds = ref<string[]>([]);
// V1.2：含 launch_app 候选导入前的外部程序授权引导（两步确认弹窗）
const launchAuthOpen = ref(false);
const launchAuthPaths = ref<string[]>([]);
const launchAuthHint = ref("");
const launchAuthEnableOnly = ref(false);
const lastParsedContext = ref<{
  input: SourceInput;
  adapterId: string;
  options: ParseOptions;
} | null>(null);

watch(
  () => props.macro?.id,
  (id) => {
    if (id) tabMode.value = "origin";
  },
);

const lineCount = computed(() =>
  Math.max(1, sourceText.value.split(/\r\n|\r|\n/).length),
);

const lineNumbers = computed(() => {
  const arr: string[] = [];
  for (let i = 1; i <= lineCount.value; i += 1) arr.push(String(i));
  return arr.join("\n");
});

function onSourceScroll(e: Event) {
  const target = e.target as HTMLTextAreaElement;
  if (gutterRef.value) {
    gutterRef.value.scrollTop = target.scrollTop;
    gutterRef.value.scrollLeft = target.scrollLeft;
  }
}

function buildInput(overrideText?: string): SourceInput {
  return {
    text: overrideText ?? sourceText.value,
    fileName: fileName.value || undefined,
    declaredSourceVersion: sourceAppVersion.value.trim() || undefined,
    declaredSourceApp:
      adapterMode.value === "ghub.lua.static"
        ? "G HUB"
        : adapterMode.value === "xmbc.simkeys"
          ? "XMBC"
          : undefined,
  };
}

function buildOptions(withRequestId: boolean, requestId?: string): ParseOptions {
  const opts: ParseOptions = {
    clickHoldMs: engineStore.settings?.clickHoldMs ?? 10,
    trimWhitespace: trimWhitespace.value,
    ignorePeripheralEffects: ignorePeripheralEffects.value,
    appliedFixes: appliedFixes.value.map((f) => ({ ...f })),
  };
  if (withRequestId && requestId) opts.requestId = requestId;
  return opts;
}

const textDirtySinceParse = computed(() => {
  if (!lastParsedContext.value || tabMode.value !== "import") return false;
  return (
    sourceText.value !== lastParsedContext.value.input.text ||
    trimWhitespace.value !== lastParsedContext.value.options.trimWhitespace
  );
});

async function runParse(opts?: {
  forcedInput?: SourceInput;
  forcedAdapterId?: string | null;
  allowAutoFallback?: boolean;
}) {
  const text = opts?.forcedInput?.text ?? sourceText.value;
  if (!text.trim()) {
    message.warning("请先粘贴源码或选择 .lua / .txt 文件");
    return;
  }

  parsing.value = true;
  parseError.value = null;
  importedCount.value = 0;
  const reqId = crypto.randomUUID();
  activeRequestId.value = reqId;

  try {
    const input = opts?.forcedInput ?? buildInput();
    const options = buildOptions(true, reqId);
    let adapterToUse: string | undefined;

    if (opts && opts.forcedAdapterId !== undefined) {
      adapterToUse = opts.forcedAdapterId ?? undefined;
    } else if (adapterMode.value !== "auto") {
      adapterToUse = adapterMode.value;
      try {
        detections.value = await invokeCommand("detect_source", { input });
      } catch {
        detections.value = [];
      }
    } else {
      detections.value = await invokeCommand("detect_source", { input });
      const recommended = detections.value.find((d) => d.recommended);
      if (recommended) {
        adapterToUse = recommended.adapterId;
      } else if (opts?.allowAutoFallback) {
        adapterToUse = undefined;
      } else {
        noWinnerHint.value = true;
        outcome.value = null;
        lastParsedContext.value = null;
        message.info("自动识别无明确胜者，请在上方手动选择适配器后再解析");
        return;
      }
    }

    const result = await invokeCommand("parse_source", {
      input,
      adapterId: adapterToUse,
      options,
    });

    if (result.diagnostics.some((d) => d.code === "REQUEST_CANCELLED" && d.severity === "error")) {
      message.info("解析已取消");
      return;
    }

    outcome.value = result;
    noWinnerHint.value = false;

    // 保留仍存在候选的用户改名，其余填入建议名称
    const nextNames: Record<string, string> = {};
    for (const c of result.candidates) {
      nextNames[c.candidateKey] = nameMap[c.candidateKey] ?? c.suggestedName;
    }
    for (const k of Object.keys(nameMap)) delete nameMap[k];
    Object.assign(nameMap, nextNames);

    // 默认勾选所有无 Error 候选，受阻候选不勾选且禁用勾选
    checkedKeys.value = result.candidates
      .filter((c) => !candidateHasError(c))
      .map((c) => c.candidateKey);

    const effectiveAdapterId =
      adapterToUse ?? result.adapterId ?? "";
    lastParsedContext.value = {
      input,
      adapterId: effectiveAdapterId,
      options: buildOptions(false),
    };
  } catch (e) {
    const err = toApiError(e);
    if (err.code === "REQUEST_CANCELLED") {
      message.info("解析已取消");
    } else {
      parseError.value = {
        code: err.code,
        message: err.message,
        diagnostics: extractDiagnostics(err.details),
      };
    }
  } finally {
    parsing.value = false;
    activeRequestId.value = null;
  }
}

async function cancelParse() {
  const rid = activeRequestId.value;
  if (!rid) return;
  try {
    await invokeCommand("cancel_request", { requestId: rid });
    message.info("已发送解析取消请求…");
  } catch (e) {
    const err = toApiError(e);
    message.warning(`取消请求失败：${err.message}`);
  }
}

async function onFileSelected(e: Event) {
  const input = e.target as HTMLInputElement;
  const file = input.files?.[0];
  if (!file) return;
  try {
    fileName.value = file.name;
    sourceText.value = await file.text();
    tabMode.value = "import";
    message.success(
      `已读取文件「${file.name}」（${file.size} 字节）到文本框。浏览器内按文本解码；桌面端 Rust 后端会做 UTF-8/UTF-16/ANSI 编码识别。`,
    );
  } catch (err) {
    message.error(`读取文件失败：${toApiError(err).message}`);
  } finally {
    input.value = "";
  }
}

function toggleCandidate(c: ParsedMacroCandidate, checked: boolean) {
  if (candidateHasError(c)) return;
  if (checked) {
    if (!checkedKeys.value.includes(c.candidateKey)) {
      checkedKeys.value = [...checkedKeys.value, c.candidateKey];
    }
  } else {
    checkedKeys.value = checkedKeys.value.filter((k) => k !== c.candidateKey);
  }
}

const selectedCandidates = computed(() => {
  if (!outcome.value) return [];
  return outcome.value.candidates.filter((c) =>
    checkedKeys.value.includes(c.candidateKey),
  );
});

const canImport = computed(() => {
  if (!lastParsedContext.value || !outcome.value) return false;
  if (selectedCandidates.value.length === 0 || importing.value) return false;
  if (selectedCandidates.value.some(candidateHasError)) return false;
  const aid = lastParsedContext.value.adapterId || outcome.value.adapterId;
  return Boolean(aid);
});

function collectCandidateLaunchPaths(candidates: ParsedMacroCandidate[]): string[] {
  const out: string[] = [];
  const walk = (node: IrNode) => {
    if (node.type === "launch_app") {
      if (node.path && !out.some((p) => p.toLowerCase() === node.path.toLowerCase())) {
        out.push(node.path);
      }
      return;
    }
    if (node.type === "sequence" || node.type === "repeat_times") {
      for (const child of node.steps) walk(child);
    }
  };
  for (const c of candidates) walk(c.program.root);
  return out;
}

function isPathAllowed(settings: AppSettings, path: string): boolean {
  const allowed = settings.externalLaunchAllowedPaths ?? [];
  return allowed.some((p) => p.toLowerCase() === path.toLowerCase());
}

/**
 * 导入前授权门控：返回 true 表示需要弹窗引导授权（已打开弹窗，调用方应中止本次导入）。
 */
function gateExternalLaunchAuthorization(chosen: ParsedMacroCandidate[], settings: AppSettings): boolean {
  const paths = collectCandidateLaunchPaths(chosen);
  if (paths.length === 0) return false;
  const unauthorized = paths.filter((p) => !isPathAllowed(settings, p));
  if (unauthorized.length > 0) {
    launchAuthPaths.value = unauthorized;
    launchAuthEnableOnly.value = false;
    launchAuthHint.value =
      "所选宏包含 launch_app（XMBC {RUN*:...}）外部程序启动步骤：请先逐个完成两步确认授权，授权成功后会自动继续导入。";
    launchAuthOpen.value = true;
    return true;
  }
  if (!settings.externalLaunchEnabled) {
    launchAuthPaths.value = [];
    launchAuthEnableOnly.value = true;
    launchAuthHint.value =
      "所选宏的启动路径均已授权，但「外部程序启动」总开关处于关闭状态；需显式确认开启后才能保存。";
    launchAuthOpen.value = true;
    return true;
  }
  return false;
}

function onLaunchAuthorized() {
  launchAuthOpen.value = false;
  message.success("外部程序启动授权已更新，正在重试导入…");
  void importSelected();
}

function onLaunchAuthModalShow(v: boolean) {
  launchAuthOpen.value = v;
  if (!v) {
    launchAuthPaths.value = [];
    launchAuthEnableOnly.value = false;
  }
}

async function importSelected() {
  const ctx = lastParsedContext.value;
  if (!ctx || !outcome.value) return;
  const chosen = outcome.value.candidates.filter((c) =>
    checkedKeys.value.includes(c.candidateKey),
  );
  if (chosen.length === 0) {
    message.warning("请至少勾选 1 个候选宏");
    return;
  }
  if (chosen.some(candidateHasError)) {
    message.error("所选候选中包含编译未通过的宏，已阻止导入");
    return;
  }
  // V1.2：检测 launch_app 需显式授权；未满足时打开两步确认弹窗并中止本次导入，授权后自动重试
  if (collectCandidateLaunchPaths(chosen).length > 0) {
    try {
      const settings = await invokeCommand("get_settings", {});
      if (gateExternalLaunchAuthorization(chosen, settings)) return;
    } catch (e) {
      const err = toApiError(e);
      message.error(`读取外部程序启动授权状态失败（${err.code}）：${err.message}`);
      return;
    }
  }
  const items: { candidateKey: string; name: string }[] = [];
  for (const c of chosen) {
    const rawName = (nameMap[c.candidateKey] ?? c.suggestedName).trim();
    const name = rawName || c.suggestedName;
    const nameErr = validateMacroName(name);
    if (nameErr) {
      message.error(`候选「${c.candidateKey}」名称无效：${nameErr}`);
      return;
    }
    items.push({ candidateKey: c.candidateKey, name });
  }

  const adapterId = ctx.adapterId || outcome.value.adapterId;
  if (!adapterId) {
    message.error("无法确定适配器 ID，请重新解析后再导入");
    return;
  }

  importing.value = true;
  importedCount.value = 0;
  try {
    let imported: MacroDetailDto[] = [];
    if (items.length === 1) {
      const detail = await invokeCommand("save_macro_candidate", {
        req: {
          input: ctx.input,
          adapterId,
          options: ctx.options,
          item: items[0],
        },
      });
      imported = [detail];
    } else {
      imported = await invokeCommand("save_macro_candidates", {
        req: {
          input: ctx.input,
          adapterId,
          options: ctx.options,
          items,
        },
      });
    }
    await Promise.all([engineStore.refreshMacros(), engineStore.refreshProfiles()]);
    importedCount.value = imported.length;
    lastImportedIds.value = imported.map((m) => m.id);
    message.success(`已导入 ${imported.length} 个宏（未自动绑定、未自动运行）`);
    emit("imported");
  } catch (e) {
    const err = toApiError(e);
    const diags = extractDiagnostics(err.details);
    message.error(`导入失败（${err.code}）：${err.message}`);
    if (diags.length > 0) {
      parseError.value = { code: err.code, message: err.message, diagnostics: diags };
    }
    if (err.code === "EXTERNAL_LAUNCH_NOT_AUTHORIZED") {
      const detail = err.details as { unauthorizedPaths?: unknown } | undefined;
      const paths = Array.isArray(detail?.unauthorizedPaths)
        ? detail!.unauthorizedPaths.filter((p): p is string => typeof p === "string")
        : collectCandidateLaunchPaths(chosen);
      launchAuthPaths.value = paths;
      launchAuthEnableOnly.value = paths.length === 0;
      launchAuthHint.value = "后端拒绝保存：所选宏包含未授权或总开关关闭的 launch_app 步骤，请完成两步确认授权后重试。";
      launchAuthOpen.value = true;
    }
  } finally {
    importing.value = false;
  }
}

function applySuggestedFix(candidateKey: string | null, kind: SuggestedFixKind) {
  if (!lastParsedContext.value) return;
  appliedFixes.value = mergeAppliedFixes(appliedFixes.value, candidateKey, kind);
  const ctx = lastParsedContext.value;
  void runParse({
    forcedInput: ctx.input,
    forcedAdapterId: ctx.adapterId || outcome.value?.adapterId || null,
  });
}

function candidateFixKinds(c: ParsedMacroCandidate): SuggestedFixKind[] {
  const set = new Set<SuggestedFixKind>();
  for (const d of c.diagnostics) {
    if (d.suggestedFix) set.add(d.suggestedFix.kind);
  }
  return [...set];
}

const globalFixKinds = computed<SuggestedFixKind[]>(() => {
  if (!outcome.value) return [];
  const set = new Set<SuggestedFixKind>();
  for (const d of outcome.value.diagnostics) {
    if (d.suggestedFix) set.add(d.suggestedFix.kind);
  }
  return [...set];
});

const globalErrors = computed(
  () =>
    outcome.value?.diagnostics.filter(
      (d) => d.severity === "error" && d.code !== "REQUEST_CANCELLED",
    ) ?? [],
);

const partialBlockedWarning = computed(
  () =>
    outcome.value?.diagnostics.find(
      (d) => d.code === "LUA_PARTIAL_BRANCH_BLOCKED" && d.severity === "warning",
    ) ?? null,
);

const globalOtherDiags = computed(
  () =>
    outcome.value?.diagnostics.filter(
      (d) =>
        d.severity !== "error" &&
        d.code !== "LUA_PARTIAL_BRANCH_BLOCKED" &&
        d.code !== "MOCK_PREVIEW_NOTE",
    ) ?? [],
);

const hasMockNote = computed(() => {
  if (!outcome.value) return false;
  return (
    outcome.value.diagnostics.some((d) => d.code === "MOCK_PREVIEW_NOTE") ||
    outcome.value.candidates.some((c) =>
      c.diagnostics.some((d) => d.code === "MOCK_PREVIEW_NOTE"),
    )
  );
});

const adapterSelectionInfo = computed(
  () =>
    outcome.value?.diagnostics.find((d) => d.code === "ADAPTER_SELECTION_REQUIRED") ??
    null,
);

const recommendedDetection = computed(
  () => detections.value.find((d) => d.recommended) ?? null,
);

function adapterDisplayName(id: string): string {
  return (
    props.adapters.find((a) => a.id === id)?.displayName ??
    (id === "ghub.lua.static" ? "罗技 G HUB Lua" : id === "xmbc.simkeys" ? "XMBC SimKeys" : id)
  );
}

const recompileInitial = computed(() => {
  if (!props.macro) return "";
  if (props.macro.sourceText && props.macro.origin.sourceKind === "xmbc") {
    return props.macro.sourceText;
  }
  return props.macro.sourceText || "{LMB}";
});

function toggleIgnorePeripheral(v: boolean) {
  ignorePeripheralEffects.value = v;
  if (outcome.value && lastParsedContext.value && !parsing.value) {
    void runParse({
      forcedInput: lastParsedContext.value.input,
      forcedAdapterId: lastParsedContext.value.adapterId || outcome.value.adapterId || null,
    });
  }
}
</script>

<template>
  <div class="stack">
    <div class="row-between" v-if="macro">
      <div class="btn-row">
        <NButton
          size="small"
          :type="tabMode === 'origin' ? 'primary' : 'default'"
          secondary
          @click="tabMode = 'origin'"
        >
          查看当前宏来源
        </NButton>
        <NButton
          size="small"
          :type="tabMode === 'import' ? 'primary' : 'default'"
          secondary
          @click="tabMode = 'import'"
        >
          解析 / 导入新源码
        </NButton>
      </div>
      <span class="muted small-text">正文与触发分离：Lua 的 arg 只用于提取建议触发键，导入后可在任意方案绑定</span>
    </div>

    <!-- ===== 已导入宏的来源与重编译视图 ===== -->
    <template v-if="macro && tabMode === 'origin'">
      <div class="panel" style="background: #f8fafc">
        <div class="panel-header">
          <h3 class="panel-title">来源元数据（OriginMetadata）</h3>
          <div class="tag-row">
            <NTag size="small" type="info">{{ sourceKindLabel(macro.origin.sourceKind) }}</NTag>
            <NTag v-if="macro.executionMode === 'luaRuntime'" size="small" type="warning">
              G HUB Lua 运行时脚本（沙箱）
            </NTag>
            <NTag size="small">revision {{ macro.revision }}</NTag>
          </div>
        </div>
        <div class="kv-row"><span class="kv-key">适配器</span><span class="kv-val mono">{{ macro.origin.adapterId }}（v{{ macro.origin.adapterVersion }}）</span></div>
        <div class="kv-row" style="margin-top: 6px"><span class="kv-key">来源软件 / 版本</span><span class="kv-val">{{ macro.origin.sourceApp || "未声明" }} / {{ macro.origin.sourceAppVersion || "未声明" }}</span></div>
        <div class="kv-row" style="margin-top: 6px"><span class="kv-key">导入时间</span><span class="kv-val">{{ formatDateTime(macro.origin.importedAt) }}</span></div>
        <div class="kv-row" style="margin-top: 6px">
          <span class="kv-key">原始源码哈希（SHA-256）</span>
          <span class="kv-val mono" style="word-break: break-all; font-size: 12px">{{ macro.origin.sourceHash }}</span>
        </div>
        <div class="kv-row" style="margin-top: 6px">
          <span class="kv-key">来源建议触发（仅供参考）</span>
          <span class="kv-val">{{ triggerHintLabel(macro.triggerHint) }}<span v-if="macro.triggerHint?.playbackMode"> · 建议 {{ PLAYBACK_MODE_LABELS[macro.triggerHint.playbackMode] }}</span></span>
        </div>
        <div v-if="macro.origin.ghubActionMap && macro.origin.ghubActionMap.length" class="kv-row" style="margin-top: 6px">
          <span class="kv-key">导入时动作键映射</span>
          <span class="kv-val mono">{{ macro.origin.ghubActionMap.join(", ") }}</span>
        </div>
      </div>

      <NAlert
        v-if="macro.origin.downgradeNotes && macro.origin.downgradeNotes.length > 0"
        type="warning"
        title="导入降级记录"
        :bordered="false"
      >
        <ul style="margin: 0; padding-left: 18px">
          <li v-for="(n, i) in macro.origin.downgradeNotes" :key="i">{{ n }}</li>
        </ul>
      </NAlert>

      <div class="field-block" style="margin-bottom: 0">
        <div class="field-label">原始源码文本（sourceText，只读存档）</div>
        <pre class="excerpt-pre" style="max-height: 240px; background: #f8fafc">{{ macro.sourceText || "（该宏无保存的原始源码文本，可通过下方重新编译生成）" }}</pre>
      </div>

      <NAlert
        v-if="macro.recording"
        type="info"
        :title="`按键录制：${macro.recording.actionCount} 个动作 / ${macro.recording.durationMs} ms（忽略 ${macro.recording.ignoredCount} 次${macro.recording.truncated ? '，已截断' : ''}）`"
        :bordered="false"
      >
        <div class="small-text">
          合并阈值 {{ macro.recording.mergeGapMs }} ms；丢弃统计：
          <span v-for="(count, key) in macro.recording.ignoredBreakdown" :key="key" style="margin-right: 8px">
            {{ key }} ×{{ count }}
          </span>
          <template v-if="Object.keys(macro.recording.ignoredBreakdown).length === 0">无</template>
        </div>
        <ul v-if="macro.recording.warnings.length > 0" class="small-text" style="margin: 4px 0 0; padding-left: 18px">
          <li v-for="(w, idx) in macro.recording.warnings" :key="idx">{{ w }}</li>
        </ul>
      </NAlert>

      <NAlert
        v-if="macro.executionMode === 'luaRuntime'"
        type="warning"
        title="G HUB Lua 运行时脚本（沙箱）"
        :bordered="false"
      >
        该宏在隔离的 Lua 5.1 沙箱中按 OnEvent 事件动态执行（支持表/状态机/动态循环等复杂脚本），
        不转换为静态 IR，因此不支持步骤编辑、XMBC 导出与静态 DryRun/真实测试倒计时。
        请在「方案配置」中绑定触发键（如 X1/X2）后真机触发验证；脚本 OutputLogMessage 输出会显示在「运行监控」日志。
      </NAlert>

      <div v-if="macro.executionMode !== 'luaRuntime'" class="field-block" style="margin-bottom: 0">
        <div class="field-label">从 XMBC 文本重新编译</div>
        <RecompileXmbcBox
          :macro-id="macro.id"
          :initial-source="recompileInitial"
          :has-draft-changes="hasDraftChanges"
          @recompiled="(d) => emit('recompiled', d)"
        />
      </div>
    </template>

    <!-- ===== 源码粘贴与解析导入视图 ===== -->
    <template v-if="tabMode === 'import' || !macro">
      <div class="field-block" style="margin-bottom: 10px">
        <div class="field-label">来源类型</div>
        <NSelect v-model:value="adapterMode" :options="adapterOptions" />
      </div>

      <div class="form-row">
        <span class="small-text muted">来源软件版本（可选）：</span>
        <NInput
          v-model:value="sourceAppVersion"
          size="small"
          style="width: 240px"
          placeholder="例如 2.20.5 或 G HUB 2024.1"
        />
        <input
          ref="fileInputRef"
          type="file"
          accept=".lua,.txt"
          style="display: none"
          @change="onFileSelected"
        />
        <NButton size="small" secondary @click="fileInputRef?.click()">
          选择 .lua / .txt 文件
        </NButton>
      </div>
      <div class="muted" style="margin-bottom: 10px">
        可粘贴 XMBC SimKeys 文本或罗技 G HUB Lua 脚本；Lua 多分支脚本会按 (event, arg) 拆分为多个独立宏候选，可只勾选其中一部分导入。
      </div>

      <div class="field-block">
        <div class="field-label">源码内容（{{ lineCount }} 行 · 等宽编辑）</div>
        <div class="code-editor">
          <pre ref="gutterRef" class="line-gutter">{{ lineNumbers }}</pre>
          <textarea
            v-model="sourceText"
            class="code-textarea"
            spellcheck="false"
            placeholder="粘贴源码，例如：{CTRL}C{WAITMS:100}{CTRL}V 或 function OnEvent(event, arg) ... end"
            @scroll="onSourceScroll"
          />
        </div>
      </div>

      <div class="tag-row" style="gap: 18px; margin-bottom: 10px">
        <NCheckbox v-model:checked="trimWhitespace">
          去除首尾所有空白（默认仅忽略首尾换行）
        </NCheckbox>
        <NCheckbox
          :checked="ignorePeripheralEffects"
          @update:checked="toggleIgnorePeripheral"
        >
          忽略灯效/LCD 指令并继续（ignorePeripheralEffects）
        </NCheckbox>
      </div>

      <div class="btn-row">
        <NButton type="primary" :loading="parsing" @click="runParse()">
          {{ parsing ? "正在解析预览…" : "解析预览" }}
        </NButton>
        <NButton v-if="parsing" type="warning" secondary @click="cancelParse">
          取消解析
        </NButton>
        <span v-if="activeRequestId" class="muted mono small-text">requestId: {{ activeRequestId.slice(0, 8) }}…</span>
        <span v-if="appliedFixes.length > 0" class="muted small-text">
          已应用修复项 {{ appliedFixes.length }} 条（重解析时生效）
        </span>
      </div>

      <!-- 识别结果徽标与证据 -->
      <div v-if="recommendedDetection || detections.length > 0" class="panel" style="background: #f8fafc; padding: 10px 12px">
        <div v-if="recommendedDetection" class="tag-row">
          <NTag type="success" size="small">已识别为 {{ recommendedDetection.displayName }}</NTag>
          <span class="small-text muted">
            置信度 {{ recommendedDetection.confidence }}%（可手动更改上方来源类型）
          </span>
        </div>
        <div v-else class="tag-row">
          <NTag type="info" size="small">特征检测（无高置信度推荐）</NTag>
          <span class="small-text muted">请手动指定适配器</span>
        </div>
        <ul v-if="detections.some((d) => d.evidence.length > 0)" class="muted small-text" style="margin: 6px 0 0; padding-left: 18px">
          <template v-for="d in detections" :key="d.adapterId">
            <li v-for="(ev, i) in d.evidence" :key="`${d.adapterId}-${i}`">
              {{ d.displayName }}：{{ ev }}
            </li>
          </template>
        </ul>
      </div>

      <!-- 无明确自动识别胜者提示 -->
      <NAlert v-if="noWinnerHint" type="info" title="自动识别无明确胜者，未盲目执行解析" :bordered="false">
        <div>上方源码同时存在多种来源特征或特征不足，无法高置信度确定唯一适配器。</div>
        <div class="btn-row" style="margin-top: 8px">
          <NButton size="tiny" secondary @click="adapterMode = 'ghub.lua.static'; runParse()">
            按罗技 G HUB Lua 解析
          </NButton>
          <NButton size="tiny" secondary @click="adapterMode = 'xmbc.simkeys'; runParse()">
            按 XMBC SimKeys 解析
          </NButton>
          <NButton size="tiny" quaternary @click="runParse({ allowAutoFallback: true })">
            仍交由后端自动识别尝试
          </NButton>
        </div>
      </NAlert>

      <!-- 全局错误横幅 -->
      <NAlert
        v-if="globalErrors.length > 0"
        type="error"
        title="全局解析失败：存在阻塞错误，未生成可导入候选"
        :bordered="false"
      >
        <DiagnosticList :diagnostics="globalErrors" />
      </NAlert>

      <NAlert v-if="parseError" type="error" :title="`解析请求失败（${parseError.code}）`" :bordered="false">
        <div>{{ parseError.message }}</div>
        <DiagnosticList v-if="parseError.diagnostics.length" :diagnostics="parseError.diagnostics" />
      </NAlert>

      <!-- 局部受阻黄色横幅 -->
      <NAlert
        v-if="partialBlockedWarning"
        type="warning"
        title="部分分支未通过编译，其余兼容分支可勾选导入"
        :bordered="false"
      >
        {{ partialBlockedWarning.message }}（受阻候选复选框已禁用并标红；具体 Error 与降级按钮在对应候选卡片上，或点击下方按钮尝试应用修复。）
      </NAlert>

      <NAlert v-if="adapterSelectionInfo" type="info" title="需要手动选择适配器" :bordered="false">
        {{ adapterSelectionInfo.message }}
      </NAlert>

      <NAlert v-if="hasMockNote" type="info" :bordered="false" style="font-size: 12px">
        <span class="mono">MOCK_PREVIEW_NOTE</span>：当前浏览器环境展示的是前端内存 Mock 简化预览，并非真实 Rust 适配器编译结果；切换到 Tauri 桌面后端后此处自动展示真实解析与真实 XMBC 导出预览。
      </NAlert>

      <DiagnosticList v-if="globalOtherDiags.length > 0" :diagnostics="globalOtherDiags" />

      <div v-if="globalFixKinds.length > 0" class="btn-row">
        <NButton
          v-for="k in globalFixKinds"
          :key="k"
          size="small"
          type="warning"
          secondary
          @click="applySuggestedFix(null, k)"
        >
          {{ suggestedFixLabel(k) }}
        </NButton>
      </div>

      <!-- 候选列表 -->
      <div v-if="outcome" class="stack" style="gap: 12px">
        <div class="row-between">
          <strong>解析候选（{{ outcome.candidates.length }} 个，已勾选 {{ selectedCandidates.length }} 个）</strong>
          <div class="btn-row" v-if="outcome.candidates.some((c) => !candidateHasError(c))">
            <NButton
              size="tiny"
              quaternary
              @click="checkedKeys = outcome!.candidates.filter((c) => !candidateHasError(c)).map((c) => c.candidateKey)"
            >
              全选可导入项
            </NButton>
            <NButton size="tiny" quaternary @click="checkedKeys = []">清空勾选</NButton>
          </div>
        </div>

        <div v-if="outcome.candidates.length === 0" class="panel" style="background: #f8fafc">
          <span class="muted">本次未产生可导入的宏候选。若是罗技 Lua，请确认存在非空的 OnEvent(event, arg) 分支；若显示 ADAPTER_SELECTION_REQUIRED，请手动选择适配器后重试。</span>
        </div>

        <div
          v-for="c in outcome.candidates"
          :key="c.candidateKey"
          class="candidate-card"
          :class="{ 'is-blocked': candidateHasError(c) }"
        >
          <div class="row-between">
            <div class="tag-row">
              <NCheckbox
                :checked="checkedKeys.includes(c.candidateKey)"
                :disabled="candidateHasError(c)"
                @update:checked="(v: boolean) => toggleCandidate(c, v)"
              >
                <span class="small-text">选择导入</span>
              </NCheckbox>
              <span class="muted small-text mono">{{ c.candidateKey }}</span>
              <NTag size="small" :type="candidateCompatibility(c).tagType" :bordered="false">
                {{ candidateCompatibility(c).label }}
              </NTag>
            </div>
            <NTag v-if="candidateHasError(c)" type="error" size="small">编译未通过 · 禁止勾选导入</NTag>
          </div>

          <div class="form-row" style="margin-top: 10px; margin-bottom: 8px">
            <span class="small-text muted" style="width: 70px">宏名称：</span>
            <NInput
              :value="nameMap[c.candidateKey] ?? c.suggestedName"
              size="small"
              style="flex: 1; min-width: 200px"
              :disabled="candidateHasError(c)"
              placeholder="宏名称（≤128 字符）"
              @update:value="(v: string) => (nameMap[c.candidateKey] = v)"
            />
          </div>

          <div class="kv-row">
            <span class="kv-key">来源触发事件与按键</span>
            <span class="kv-val">{{ triggerHintLabel(c.triggerHint) }}</span>
          </div>
          <div class="kv-row" style="margin-top: 4px">
            <span class="kv-key">建议播放模式</span>
            <span class="kv-val">
              {{ PLAYBACK_MODE_LABELS[c.defaultBindingSuggestion.mode] }}
              <span class="muted">（导入后可在方案中更改）</span>
            </span>
          </div>
          <div class="kv-row" style="margin-top: 4px">
            <span class="kv-key">动作步数估算（展开叶子）</span>
            <span class="kv-val mono">{{ c.estimatedLeafActions }}</span>
          </div>
          <div class="kv-row" style="margin-top: 4px" v-if="c.suggestBlockOriginal">
            <span class="kv-key">原脚本拦截提示</span>
            <span class="kv-val">
              <NTag size="tiny" type="warning" :bordered="false">脚本调用过 CancelDefaultEvent，建议拦截原键</NTag>
            </span>
          </div>

          <!-- 运行时脚本候选说明（不显示假步骤预览/XMBC 预览） -->
          <NAlert
            v-if="c.executionMode === 'luaRuntime'"
            type="warning"
            title="G HUB Lua 运行时脚本（沙箱）"
            :bordered="false"
            style="margin-top: 10px"
          >
            该脚本含表/状态机/动态循环等复杂结构，导入后在隔离 Lua 5.1 沙箱中按事件真实运行（不转换为静态 IR）；
            不支持步骤编辑与 XMBC 导出。源码原文会完整保存到宏的 sourceText，可在宏详情查看。
          </NAlert>

          <!-- 预览步骤 -->
          <div v-else style="margin-top: 10px">
            <div class="small-text muted" style="margin-bottom: 4px">
              步骤预览（XMBC 可导出：
              <span :class="c.xmbcPreview.exportable ? 'text-success' : 'text-warning'">
                {{ c.xmbcPreview.exportable ? "是" : "否（不影响本软件运行）" }}
              </span>
              ）
            </div>
            <div
              v-if="candidateHasError(c)"
              style="padding: 10px; background: #fef2f2; border-radius: 6px; font-size: 12px; color: #b91c1c"
            >
              该候选编译未通过，按契约不展示可执行预览（program 为空 sequence、estimatedLeafActions = 0）。
            </div>
            <div v-else-if="c.previewSteps.length === 0" class="muted small-text" style="padding: 6px 0">
              （空步骤序列）
            </div>
            <div
              v-else
              style="max-height: 200px; overflow: auto; border: 1px solid #e2e8f0; border-radius: 6px; padding: 6px 8px"
            >
              <div
                v-for="s in c.previewSteps"
                :key="s.path"
                class="small-text mono"
                :style="{ paddingLeft: s.depth * 18 + 'px', lineHeight: '20px' }"
              >
                <span>{{ s.label }}</span>
                <span v-if="s.sourceLine" class="muted">（源第 {{ s.sourceLine }} 行）</span>
              </div>
            </div>
            <pre v-if="c.xmbcPreview.exportable && c.xmbcPreview.previewText" class="excerpt-pre" style="margin-top: 6px">{{ c.xmbcPreview.previewText }}</pre>
          </div>

          <NAlert
            v-if="c.downgradeNotes && c.downgradeNotes.length > 0"
            type="warning"
            title="降级记录"
            :bordered="false"
            style="margin-top: 10px"
          >
            <ul style="margin: 0; padding-left: 18px" class="small-text">
              <li v-for="(n, i) in c.downgradeNotes" :key="i">{{ n }}</li>
            </ul>
          </NAlert>

          <div v-if="c.diagnostics.filter((d) => d.code !== 'MOCK_PREVIEW_NOTE').length > 0" style="margin-top: 8px">
            <DiagnosticList
              :diagnostics="c.diagnostics.filter((d) => d.code !== 'MOCK_PREVIEW_NOTE')"
            />
          </div>

          <div v-if="candidateFixKinds(c).length > 0" class="btn-row" style="margin-top: 10px">
            <NButton
              v-for="kind in candidateFixKinds(c)"
              :key="kind"
              size="small"
              type="warning"
              secondary
              :loading="parsing"
              @click="applySuggestedFix(c.candidateKey, kind)"
            >
              {{ suggestedFixLabel(kind) }}
            </NButton>
          </div>
        </div>

        <!-- 已跳过空分支 -->
        <div v-if="outcome.skippedBranches && outcome.skippedBranches.length > 0" class="panel" style="padding: 10px 12px; background: #f8fafc">
          <div class="small-text" style="font-weight: 600">已跳过的空分支（{{ outcome.skippedBranches.length }}，不生成候选）</div>
          <ul class="muted small-text" style="margin: 4px 0 0; padding-left: 18px">
            <li v-for="s in outcome.skippedBranches" :key="s.candidateKey">
              <span class="mono">{{ s.candidateKey }}</span>：{{ s.reason }}
            </li>
          </ul>
        </div>

        <NAlert v-if="textDirtySinceParse" type="info" :bordered="false">
          文本框内容在解析后已修改。点击「导入选中宏」将按上次预览时使用的源码快照提交；如需导入最新文本，请先重新点击「解析预览」。
        </NAlert>

        <div class="panel" style="background: #f8fafc">
          <div class="row-between">
            <div class="small-text">
              导入为相互独立的宏：不会自动绑定到按键，也不会自动运行。后端保存时会重新校验候选确保无 Error。
            </div>
            <div class="btn-row">
              <NButton type="primary" :disabled="!canImport" :loading="importing" @click="importSelected">
                导入选中宏到宏库（{{ selectedCandidates.length }}）
              </NButton>
            </div>
          </div>
        </div>

        <NAlert v-if="importedCount > 0" type="success" :bordered="false">
          <div class="row-between">
            <span>已导入 {{ importedCount }} 个宏（未自动绑定、未自动运行）。</span>
            <div class="btn-row">
              <NButton
                v-if="lastImportedIds[0]"
                size="small"
                secondary
                @click="emit('selectMacro', lastImportedIds[0])"
              >
                查看刚导入的宏 →
              </NButton>
              <NButton size="small" type="success" @click="router.push('/profiles')">
                去绑定到方案 →
              </NButton>
            </div>
          </div>
        </NAlert>
      </div>

      <!-- 无候选但自动识别出了适配器的兜底提示 -->
      <div v-else-if="recommendedDetection" class="muted small-text">
        适配器：{{ adapterDisplayName(recommendedDetection.adapterId) }}
      </div>
    </template>

    <ExternalLaunchAuthModal
      :show="launchAuthOpen"
      :paths="launchAuthPaths"
      :source-hint="launchAuthHint"
      :enable-only="launchAuthEnableOnly"
      @update:show="onLaunchAuthModalShow"
      @authorized="onLaunchAuthorized"
    />
  </div>
</template>
