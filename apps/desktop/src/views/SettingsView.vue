<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import {
  NAlert,
  NButton,
  NCollapse,
  NCollapseItem,
  NInput,
  NInputNumber,
  NModal,
  NRadio,
  NRadioGroup,
  NSelect,
  NSwitch,
  NTag,
  useMessage,
} from "naive-ui";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  invokeCommand,
  toApiError,
  type AppSettings,
  type Diagnostic,
  type HotkeyCombo,
  type MacroMouseButton,
  type SelfTestEvent,
} from "../api";
import { useEngineStore } from "../stores/engine";
import {
  directDefaultHotkey,
  validateHotkeySettings,
} from "../utils/bindingRules";
import { extractDiagnostics } from "../utils/diagnostics";
import { validateAutoSwitchSettings } from "../utils/autoSwitch";
import {
  hotkeyComboLabel,
  keyRefLabel,
  mouseButtonLabel,
  triggerLabel,
} from "../utils/labels";
import { copyTextToClipboard, isTauriEnv } from "../utils/platform";
import { openComplianceModal } from "../utils/compliance";
import { externalMasterSwitchAction } from "../utils/externalLaunch";
import HotkeyCaptureModal from "../components/HotkeyCaptureModal.vue";
import ImportBundleModal from "../components/ImportBundleModal.vue";
import ExternalLaunchAuthModal from "../components/ExternalLaunchAuthModal.vue";
import DiagnosticList from "../components/DiagnosticList.vue";

const engineStore = useEngineStore();
const message = useMessage();

const settingsDraft = ref<AppSettings | null>(null);
const savedJson = ref("");
const loading = ref(true);
const saving = ref(false);
const saveError = ref<{ code: string; message: string; diagnostics: Diagnostic[] } | null>(null);

const captureOpen = ref(false);
const captureField = ref<string>("prevProfile");

const importBundleOpen = ref(false);
const dirModalOpen = ref(false);
const licenseModalOpen = ref(false);

const exportPath = ref("");
const exporting = ref(false);

const selfTestRunning = ref(false);
let didStartSelfTest = false;
const simulateLoading = ref(false);

// V1.2 外部程序启动（高风险）授权状态（独立于 update_settings 草稿，直接走专用授权命令）
const externalAuthModalOpen = ref(false);
const externalAuthPaths = ref<string[]>([]);
const externalAuthHint = ref("");
// V1.2 验收修复：开启总开关也必须经两步确认弹窗（先展示风险 → 勾选确认 → 再调用后端）
const externalEnableModalOpen = ref(false);
const externalEnableHint = ref("");
const externalToggling = ref(false);
const revokingPath = ref<string | null>(null);

onMounted(async () => {
  loading.value = true;
  try {
    await loadSettings();
  } finally {
    loading.value = false;
  }
});

onBeforeUnmount(() => {
  if (didStartSelfTest) {
    didStartSelfTest = false;
    void invokeCommand("stop_input_self_test", {}).catch(() => undefined);
  }
});

function defaultAutoSwitchSettings() {
  return {
    enabled: true,
    defaultProfileId: "",
    manualLockMinutes: 30,
    foregroundPollMs: 250,
  };
}

async function loadSettings() {
  try {
    const s = await invokeCommand("get_settings", {});
    if (!s.autoSwitch) s.autoSwitch = defaultAutoSwitchSettings();
    if (typeof s.externalLaunchEnabled !== "boolean") s.externalLaunchEnabled = false;
    if (!Array.isArray(s.externalLaunchAllowedPaths)) s.externalLaunchAllowedPaths = [];
    settingsDraft.value = structuredClone(s);
    savedJson.value = JSON.stringify(s);
    engineStore.settings = structuredClone(s);
  } catch (e) {
    const err = toApiError(e);
    saveError.value = { code: err.code, message: err.message, diagnostics: [] };
  }
}

const autoSwitchModel = computed(() => {
  const s = settingsDraft.value;
  if (!s) return defaultAutoSwitchSettings();
  if (!s.autoSwitch) s.autoSwitch = defaultAutoSwitchSettings();
  return s.autoSwitch;
});

const autoSwitchProfileOptions = computed(() => {
  const opts = [{ label: "（空 = 按顺序第一套方案兜底）", value: "" }];
  for (const p of [...engineStore.profiles].sort((a, b) => a.order - b.order)) {
    opts.push({ label: p.name, value: p.id });
  }
  return opts;
});

const isDirty = computed(() =>
  settingsDraft.value ? JSON.stringify(settingsDraft.value) !== savedJson.value : false,
);

const macroHotkeysForCheck = computed(() =>
  engineStore.profiles.flatMap((p) =>
    p.bindings
      .filter((b) => b.trigger.type === "keyboard_hotkey")
      .map((b) => ({
        label: `方案「${p.name}」的绑定 ${triggerLabel(b.trigger)}`,
        trigger: b.trigger,
      })),
  ),
);

const hotkeyIssues = computed(() =>
  settingsDraft.value
    ? validateHotkeySettings(settingsDraft.value.hotkeys, macroHotkeysForCheck.value)
    : [],
);

function errorsForField(field: string): string[] {
  return hotkeyIssues.value.filter((i) => i.field === field).map((i) => i.message);
}

function setHotkeyField(field: string, combo: HotkeyCombo | null) {
  const s = settingsDraft.value;
  if (!s) return;
  const hk = s.hotkeys;
  switch (field) {
    case "prevProfile":
      if (combo) hk.prevProfile = combo;
      break;
    case "nextProfile":
      if (combo) hk.nextProfile = combo;
      break;
    case "masterToggle":
      if (combo) hk.masterToggle = combo;
      break;
    case "emergencyStop":
      if (combo) hk.emergencyStop = combo;
      break;
    default: {
      if (field.startsWith("directProfiles.")) {
        const idx = Number(field.split(".")[1]);
        if (Number.isInteger(idx) && idx >= 0 && idx < 9) {
          const arr = [...hk.directProfiles];
          arr[idx] = combo;
          hk.directProfiles = arr;
        }
      }
      break;
    }
  }
}

function getHotkeyField(field: string): HotkeyCombo | null {
  const hk = settingsDraft.value?.hotkeys;
  if (!hk) return null;
  if (field === "prevProfile") return hk.prevProfile;
  if (field === "nextProfile") return hk.nextProfile;
  if (field === "masterToggle") return hk.masterToggle;
  if (field === "emergencyStop") return hk.emergencyStop;
  if (field.startsWith("directProfiles.")) {
    return hk.directProfiles[Number(field.split(".")[1])] ?? null;
  }
  return null;
}

function openCapture(field: string) {
  captureField.value = field;
  captureOpen.value = true;
}

function onCaptureConfirm(combo: HotkeyCombo | null) {
  setHotkeyField(captureField.value, combo);
}

function toggleDirectProfile(idx: number, enabled: boolean) {
  const s = settingsDraft.value;
  if (!s) return;
  const arr = [...s.hotkeys.directProfiles];
  arr[idx] = enabled ? directDefaultHotkey(idx) : null;
  s.hotkeys.directProfiles = arr;
}

const captureInitial = computed(() => getHotkeyField(captureField.value));
const captureAllowClear = computed(() => captureField.value.startsWith("directProfiles."));
const captureTitle = computed(() => `设置热键：${captureLabel(captureField.value)}`);

function captureLabel(field: string): string {
  if (field === "prevProfile") return "上一套方案";
  if (field === "nextProfile") return "下一套方案";
  if (field === "masterToggle") return "总开关";
  if (field === "emergencyStop") return "紧急停止";
  if (field.startsWith("directProfiles.")) {
    return `直达方案 ${Number(field.split(".")[1]) + 1}`;
  }
  return field;
}

function clientSaveErrors(): string[] {
  const s = settingsDraft.value;
  if (!s) return ["设置尚未加载完成"];
  const errors = hotkeyIssues.value.map((i) => i.message);
  if (!Number.isInteger(s.clickHoldMs) || s.clickHoldMs < 0 || s.clickHoldMs > 600_000) {
    errors.push("默认单击保持时长 clickHoldMs 必须在 0～600000 ms 之间");
  }
  if (!Number.isInteger(s.maxConcurrentTasks) || s.maxConcurrentTasks < 1 || s.maxConcurrentTasks > 32) {
    errors.push("最大同时运行宏数 maxConcurrentTasks 必须在 1～32 之间");
  }
  if (!Number.isInteger(s.maxInputEventsPerSecond) || s.maxInputEventsPerSecond < 1) {
    errors.push("每秒最大模拟输入事件数 maxInputEventsPerSecond 必须为 ≥ 1 的整数");
  }
  if (s.ghubActionButtonMap.length !== 5) {
    errors.push("ghubActionButtonMap 必须包含 5 个鼠标按键映射");
  }
  if (s.autoSwitch) {
    const autoErr = validateAutoSwitchSettings({
      manualLockMinutes: s.autoSwitch.manualLockMinutes ?? 30,
      foregroundPollMs: s.autoSwitch.foregroundPollMs ?? 250,
    });
    if (autoErr) errors.push(autoErr);
  }
  return errors;
}

async function saveSettings() {
  const s = settingsDraft.value;
  if (!s) return;
  saveError.value = null;
  const localErrors = clientSaveErrors();
  if (localErrors.length > 0) {
    message.error(`请先修正设置表单中的 ${localErrors.length} 处问题（详见热键或数值校验提示）`);
    return;
  }
  saving.value = true;
  try {
    // update_settings 契约要求传完整对象 patch（AppSettings 无字段级 default）
    const updated = await invokeCommand("update_settings", {
      patch: structuredClone(s),
    });
    settingsDraft.value = structuredClone(updated);
    savedJson.value = JSON.stringify(updated);
    engineStore.settings = structuredClone(updated);
    await engineStore.refreshEngineStatus().catch(() => undefined);
    message.success("全部设置已保存并生效");
  } catch (e) {
    const err = toApiError(e);
    saveError.value = {
      code: err.code,
      message: err.message,
      diagnostics: extractDiagnostics(err.details),
    };
  } finally {
    saving.value = false;
  }
}

function discardSettingsChanges() {
  if (!savedJson.value) return;
  settingsDraft.value = JSON.parse(savedJson.value) as AppSettings;
  saveError.value = null;
  message.info("已放弃未保存的设置更改");
}

// ===== 外部程序启动（高风险）专门授权流程（两步确认，绝不经 update_settings 修改） =====
const externalLaunchEnabled = computed(
  () => settingsDraft.value?.externalLaunchEnabled === true,
);
const externalAllowedPaths = computed<string[]>(
  () => settingsDraft.value?.externalLaunchAllowedPaths ?? [],
);

/** 仅同步授权字段到草稿与已保存快照（不把授权误记为未保存草稿，也不覆盖其它未保存修改）。 */
function applyExternalLaunchSettings(updated: AppSettings) {
  const s = settingsDraft.value;
  if (s) {
    s.externalLaunchEnabled = updated.externalLaunchEnabled;
    s.externalLaunchAllowedPaths = [...(updated.externalLaunchAllowedPaths ?? [])];
  }
  if (savedJson.value) {
    try {
      const saved = JSON.parse(savedJson.value) as AppSettings;
      saved.externalLaunchEnabled = updated.externalLaunchEnabled;
      saved.externalLaunchAllowedPaths = [...(updated.externalLaunchAllowedPaths ?? [])];
      savedJson.value = JSON.stringify(saved);
    } catch {
      // 忽略损坏的本地快照字符串
    }
  }
  if (engineStore.settings) {
    engineStore.settings.externalLaunchEnabled = updated.externalLaunchEnabled;
    engineStore.settings.externalLaunchAllowedPaths = [...(updated.externalLaunchAllowedPaths ?? [])];
  }
}

async function setExternalEnabledNow(enabled: boolean) {
  if (externalToggling.value) return;
  externalToggling.value = true;
  try {
    const updated = await invokeCommand("set_external_launch_enabled", { enabled });
    applyExternalLaunchSettings(updated);
    message.success(
      enabled
        ? `外部程序启动总开关已开启（已授权路径 ${(updated.externalLaunchAllowedPaths ?? []).length} 条）`
        : "外部程序启动总开关已关闭（运行时会拒绝所有 launch_app 节点）",
    );
  } catch (e) {
    const err = toApiError(e);
    message.error(`切换外部程序启动总开关失败（${err.code}）：${err.message}`);
  } finally {
    externalToggling.value = false;
  }
}

/** 总开关交互：开启需两步确认弹窗；关闭可直接执行（立即 fail-closed）。 */
function onExternalSwitchChange(next: boolean) {
  if (externalToggling.value) return;
  const action = externalMasterSwitchAction(externalLaunchEnabled.value, next);
  if (action === "noop") return;
  if (action === "confirm-enable") {
    externalEnableHint.value = `当前已授权路径 ${externalAllowedPaths.value.length} 条。开启后，任何已保存的宏都可在不再次确认的情况下启动这些路径；关闭状态下运行时会拒绝全部 launch_app 节点。`;
    externalEnableModalOpen.value = true;
    return;
  }
  void setExternalEnabledNow(false);
}

function onExternalEnableConfirmed(updated: AppSettings) {
  applyExternalLaunchSettings(updated);
  externalEnableModalOpen.value = false;
  message.success(
    `外部程序启动总开关已开启（已授权路径 ${(updated.externalLaunchAllowedPaths ?? []).length} 条）`,
  );
}

function openExternalAuthModal() {
  externalAuthPaths.value = [];
  externalAuthHint.value =
    "从设置页新增授权：请填写完整绝对 .exe 路径，完成两步确认后才会写入允许列表。";
  externalAuthModalOpen.value = true;
}

function onExternalAuthorized(updated: AppSettings) {
  applyExternalLaunchSettings(updated);
  externalAuthModalOpen.value = false;
  message.success("外部程序启动授权已更新并持久化");
}

async function revokeExternalPath(path: string) {
  if (revokingPath.value) return;
  revokingPath.value = path;
  try {
    const updated = await invokeCommand("revoke_external_launch", { path });
    applyExternalLaunchSettings(updated);
    message.success("已撤销该外部程序路径的启动授权");
  } catch (e) {
    const err = toApiError(e);
    message.error(`撤销授权失败（${err.code}）：${err.message}`);
  } finally {
    revokingPath.value = null;
  }
}

// ===== 自检向导 =====
async function startSelfTest() {
  try {
    await invokeCommand("start_input_self_test", {});
    selfTestRunning.value = true;
    didStartSelfTest = true;
    message.success("自检会话已开启，请按下物理鼠标侧键或键盘键查看下方离散事件");
  } catch (e) {
    const err = toApiError(e);
    message.error(`开启自检失败：${err.message}`);
  }
}

async function stopSelfTest() {
  try {
    await invokeCommand("stop_input_self_test", {});
    selfTestRunning.value = false;
    message.info("自检会话已停止");
  } catch (e) {
    const err = toApiError(e);
    message.warning(`停止自检失败：${err.message}`);
  }
}

function selfTestTarget(ev: SelfTestEvent): string {
  if (ev.button) return mouseButtonLabel(ev.button);
  if (ev.key) return keyRefLabel(ev.key);
  return "-";
}

function selfTestKindLabel(kind: SelfTestEvent["kind"]): string {
  switch (kind) {
    case "mouseDown":
      return "鼠标按下";
    case "mouseUp":
      return "鼠标松开";
    case "keyDown":
      return "键盘按下";
    case "keyUp":
      return "键盘松开";
  }
}

function mappedActionButton(n: number): MacroMouseButton {
  return settingsDraft.value?.ghubActionButtonMap[n - 1] ?? "Left";
}

function setActionMapEntry(idx: number, val: unknown) {
  const s = settingsDraft.value;
  if (!s) return;
  if (val !== "Left" && val !== "Middle" && val !== "Right" && val !== "X1" && val !== "X2") return;
  const arr: MacroMouseButton[] = [...s.ghubActionButtonMap];
  while (arr.length < 5) arr.push("Left");
  arr[idx] = val;
  s.ghubActionButtonMap = arr;
}

const mouseOptions: { label: string; value: MacroMouseButton }[] = (
  ["Left", "Middle", "Right", "X1", "X2"] as MacroMouseButton[]
).map((b) => ({ label: mouseButtonLabel(b), value: b }));

async function simulateMouseAction(n: number) {
  if (!selfTestRunning.value) {
    message.warning("请先点击「开启自检」开启自检会话");
    return;
  }
  simulateLoading.value = true;
  try {
    await invokeCommand("test_simulate_mouse_action", { buttonNumber: n });
  } catch (e) {
    const err = toApiError(e);
    if (err.code === "CONFIG_SCHEMA_INVALID") {
      selfTestRunning.value = false;
      message.warning(`模拟动作未执行：${err.message}`);
    } else {
      message.error(`模拟动作失败（${err.code}）：${err.message}`);
    }
  } finally {
    simulateLoading.value = false;
  }
}

// ===== 数据与路径 =====
async function chooseExportPath() {
  if (!isTauriEnv()) {
    if (!exportPath.value.trim()) {
      exportPath.value = "C:\\Mock\\macrobridge-bundle.json";
    }
    message.info("浏览器 Mock 模式可手填路径；桌面版使用系统文件保存对话框");
    return;
  }
  try {
    const selected = await saveDialog({
      defaultPath: exportPath.value.trim() || "macrobridge-bundle.json",
      filters: [{ name: "MacroBridge 配置包（JSON）", extensions: ["json"] }],
    });
    if (typeof selected === "string" && selected) {
      exportPath.value = selected;
    }
  } catch (e) {
    message.error(`打开保存对话框失败：${toApiError(e).message}`);
  }
}

async function exportBundle() {
  if (!exportPath.value.trim()) {
    message.warning("请先输入或选择导出文件路径");
    return;
  }
  exporting.value = true;
  try {
    await invokeCommand("export_config_bundle", { path: exportPath.value.trim() });
    if (isTauriEnv()) {
      message.success("配置包已导出（仅含宏与方案，不含本机日志与临时状态）");
    } else {
      message.info("Mock 导出请求已完成（已在内存日志记录路径；浏览器 Mock 不实际写磁盘文件）");
    }
  } catch (e) {
    const err = toApiError(e);
    message.error(`导出配置包失败（${err.code}）：${err.message}`);
  } finally {
    exporting.value = false;
  }
}

const configPaths = [
  { label: "配置根目录", path: "%APPDATA%\\MacroBridge\\" },
  { label: "日志目录（logs）", path: "%APPDATA%\\MacroBridge\\logs\\" },
  { label: "主配置文件", path: "%APPDATA%\\MacroBridge\\config.json" },
  { label: "自动备份文件", path: "%APPDATA%\\MacroBridge\\config.json.bak" },
];

async function copyPath(p: string) {
  const ok = await copyTextToClipboard(p);
  if (ok) message.success("路径已复制，请粘贴到 Windows 资源管理器地址栏回车打开");
  else message.warning("复制失败，请手动选中路径复制");
}

const openSourceLicenses = [
  { name: "Tauri 2（桌面运行时 / WebView2 封装）", license: "MIT / Apache-2.0" },
  { name: "Vue 3 / Pinia / Vue Router", license: "MIT" },
  { name: "Naive UI 2（唯一组件库）", license: "MIT" },
  { name: "Vite / @vitejs/plugin-vue / TypeScript", license: "MIT / Apache-2.0" },
  { name: "@tauri-apps/api / plugin-dialog", license: "MIT / Apache-2.0" },
  { name: "Rust：serde / schemars", license: "MIT / Apache-2.0 / MIT" },
  { name: "Rust：full_moon 3.2（Lua 5.1 AST 静态解析）", license: "MIT" },
  { name: "Rust：windows-rs（Win32 API 绑定）", license: "MIT / Apache-2.0" },
  { name: "Rust：crossbeam-channel / arc-swap / sha2 / encoding_rs", license: "MIT / Apache-2.0" },
];

const hotkeyBasicFields = [
  { field: "prevProfile", label: "上一套方案" },
  { field: "nextProfile", label: "下一套方案" },
  { field: "masterToggle", label: "总开关" },
  { field: "emergencyStop", label: "紧急停止" },
];
</script>

<template>
  <div class="page page--scroll">
    <div class="page-header settings-header">
      <div class="page-heading">
        <h1 class="page-title">设置与自检</h1>
        <p class="page-subtitle">
          修改会先在本地草稿中合并，点击「保存全部设置」后统一生效。
        </p>
      </div>
      <div class="btn-row" style="align-items: center">
        <NTag v-if="isDirty" type="warning" size="small" :bordered="false">有未保存的更改</NTag>
        <NTag v-else type="success" size="small" :bordered="false">已同步</NTag>
        <NButton size="small" secondary :disabled="!isDirty" @click="discardSettingsChanges">放弃更改</NButton>
        <NButton type="primary" size="small" :loading="saving" :disabled="!settingsDraft" @click="saveSettings">
          保存全部设置
        </NButton>
      </div>
    </div>

    <div v-if="loading" class="panel muted" style="text-align: center">正在加载设置…</div>

    <NAlert
      v-if="saveError"
      type="error"
      :title="`保存或读取设置失败（${saveError.code}）— 原设置未被修改`"
      :bordered="false"
    >
      <div>{{ saveError.message }}</div>
      <DiagnosticList v-if="saveError.diagnostics.length > 0" :diagnostics="saveError.diagnostics" />
      <div class="btn-row" style="margin-top: 8px">
        <NButton size="tiny" quaternary @click="saveError = null">关闭提示</NButton>
      </div>
    </NAlert>

    <template v-if="settingsDraft">
      <!-- 1. 常用热键 -->
      <div class="panel">
        <div class="panel-header">
          <div>
            <h2 class="panel-title">常用热键</h2>
            <p class="panel-sub">捕获时自动忽略纯修饰键；普通字母或数字必须搭配修饰键；急停键不可删除，只能改键。</p>
          </div>
        </div>

        <div class="hotkey-grid">
          <div
            v-for="item in hotkeyBasicFields"
            :key="item.field"
            class="hotkey-tile"
            :class="{ 'has-error': errorsForField(item.field).length > 0 }"
          >
            <div>
              <div class="hotkey-tile-label">
                {{ item.label }}
                <NTag v-if="item.field === 'emergencyStop'" type="error" size="tiny" :bordered="false">
                  不可删除
                </NTag>
              </div>
              <div
                v-for="(err, i) in errorsForField(item.field)"
                :key="i"
                class="text-danger small-text"
                style="margin-top: 2px"
              >
                {{ err }}
              </div>
            </div>
            <div class="btn-row" style="align-items: center; gap: 6px; flex-wrap: nowrap">
              <span class="kbd-badge">{{ hotkeyComboLabel(getHotkeyField(item.field)) }}</span>
              <NButton size="tiny" secondary @click="openCapture(item.field)">修改</NButton>
            </div>
          </div>
        </div>

        <NCollapse class="collapse-list" style="margin-top: 12px">
          <NCollapseItem name="direct" title="直达方案热键（1～9，可选）">
            <p class="muted" style="margin: 0 0 10px">
              打开开关即启用默认组合键 Ctrl+Alt+数字，也可以逐个改成其他组合键。
            </p>
            <div class="settings-grid" style="gap: 4px 24px">
              <div
                v-for="i in 9"
                :key="i"
                class="hotkey-row"
                style="border-bottom: none; padding: 4px 0"
                :class="{ 'has-error': errorsForField(`directProfiles.${i - 1}`).length > 0 }"
              >
                <div class="tag-row" style="flex-wrap: wrap; gap: 6px">
                  <span class="small-text" style="min-width: 60px; color: var(--ink-600)">直达方案 {{ i }}</span>
                  <NSwitch
                    :value="settingsDraft.hotkeys.directProfiles[i - 1] !== null"
                    size="small"
                    @update:value="(v: boolean) => toggleDirectProfile(i - 1, v)"
                  />
                  <span class="kbd-badge">{{ hotkeyComboLabel(settingsDraft.hotkeys.directProfiles[i - 1]) }}</span>
                </div>
                <NButton
                  size="tiny"
                  quaternary
                  :disabled="settingsDraft.hotkeys.directProfiles[i - 1] === null"
                  @click="openCapture(`directProfiles.${i - 1}`)"
                >
                  改键
                </NButton>
                <div
                  v-for="(err, idx) in errorsForField(`directProfiles.${i - 1}`)"
                  :key="idx"
                  class="text-danger small-text"
                  style="flex-basis: 100%"
                >
                  {{ err }}
                </div>
              </div>
            </div>
          </NCollapseItem>
        </NCollapse>

        <NAlert v-if="hotkeyIssues.length > 0" type="error" :bordered="false" style="margin-top: 12px">
          热键存在 {{ hotkeyIssues.length }} 处冲突或安全规则问题（上方已内联标红），保存前请全部修正。
        </NAlert>
      </div>

      <!-- 2. 按应用自动切换 -->
      <div class="panel">
        <div class="panel-header">
          <div>
            <h2 class="panel-title">按应用自动切换</h2>
            <p class="panel-sub">
              前台应用命中某套方案的规则时自动切换。优先级：手动锁定 &gt; 指定应用规则 &gt; 默认方案；各方案的规则在「方案配置」中编辑。
            </p>
          </div>
        </div>
        <div class="settings-grid">
          <div class="setting-item">
            <span class="setting-label">启用自动切换</span>
            <div>
              <NSwitch v-model:value="autoSwitchModel.enabled" />
            </div>
            <span class="setting-desc">开启后后台按前台窗口进程名自动切换方案；本软件自身在前台时不触发。</span>
          </div>

          <div class="setting-item">
            <span class="setting-label">默认方案</span>
            <NSelect
              v-model:value="autoSwitchModel.defaultProfileId"
              :options="autoSwitchProfileOptions"
            />
            <span class="setting-desc">没有规则命中时切换到该方案；留空表示使用方案顺序中的第一套。</span>
          </div>

          <div class="setting-item">
            <span class="setting-label">手动切换后锁定（分钟，0～1440）</span>
            <NInputNumber
              v-model:value="autoSwitchModel.manualLockMinutes"
              :min="0"
              :max="1440"
              :precision="0"
            />
            <span class="setting-desc">手动切换后在此时间内不自动切换；填 0 表示一直锁定，直到在方案页点击「解除锁定」。</span>
          </div>
        </div>

        <NCollapse class="collapse-list" style="margin-top: 12px">
          <NCollapseItem name="poll" title="高级：前台检测间隔">
            <div class="setting-item" style="max-width: 340px; border-bottom: none">
              <span class="setting-label">检测间隔（ms，100～2000）</span>
              <NInputNumber
                v-model:value="autoSwitchModel.foregroundPollMs"
                :min="100"
                :max="2000"
                :precision="0"
              />
              <span class="setting-desc">后台线程轮询前台窗口的间隔，默认 250 ms；空闲时不忙循环。</span>
            </div>
          </NCollapseItem>
        </NCollapse>
      </div>

      <!-- 3. 常规与数据 -->
      <div class="panel">
        <div class="panel-header">
          <div>
            <h2 class="panel-title">常规与数据</h2>
            <p class="panel-sub">启动行为、配置包导入导出与数据目录。</p>
          </div>
        </div>

        <div class="settings-grid" style="margin-bottom: 14px">
          <div class="setting-item">
            <div class="row-between">
              <span class="setting-label">登录 Windows 时自动启动</span>
              <NSwitch v-model:value="settingsDraft.launchAtStartup" />
            </div>
            <span class="setting-desc">
              开启后把当前程序路径写入当前用户启动项，登录 Windows 时自动启动；建议安装在稳定路径（如 Program Files）以免移动后失效。
            </span>
          </div>
          <div class="setting-item">
            <div class="row-between">
              <span class="setting-label">启动时恢复上次总开关状态</span>
              <NSwitch v-model:value="settingsDraft.restoreMasterStateOnLaunch" />
            </div>
            <span class="setting-desc">
              默认关闭：每次启动后总开关保持暂停，需手动开启一次，避免启动后意外触发宏。
            </span>
          </div>
        </div>

        <div class="subcard">
          <div class="field-label">导出配置包（包含宏库与方案，不含本机日志与授权）</div>
          <div class="form-row" style="margin-bottom: 6px">
            <NInput
              v-model:value="exportPath"
              style="flex: 1 1 220px; min-width: 0"
              placeholder="输入导出文件完整路径（.json）"
              clearable
            />
            <NButton secondary style="flex-shrink: 0" @click="chooseExportPath">选择位置…</NButton>
            <NButton type="primary" style="flex-shrink: 0" :loading="exporting" @click="exportBundle">导出</NButton>
          </div>
          <div class="muted small-text">
            {{ isTauriEnv() ? "使用系统保存对话框，由后端原子写入配置包 JSON。" : "浏览器 Mock 模式可手填路径（点击「选择位置」可填入示例路径）；Mock 不会真实写磁盘文件。" }}
          </div>

          <div class="row-between" style="margin-top: 14px; flex-wrap: wrap; gap: 10px">
            <div class="btn-row">
              <NButton size="small" secondary @click="importBundleOpen = true">导入配置包（预览合并）…</NButton>
              <NButton size="small" secondary @click="dirModalOpen = true">配置与日志目录</NButton>
            </div>
            <div class="btn-row">
              <NButton quaternary size="small" @click="licenseModalOpen = true">开源组件许可</NButton>
              <NButton quaternary size="small" @click="openComplianceModal">查看合规提示</NButton>
            </div>
          </div>
        </div>
      </div>

      <!-- 4. 高级与维护（默认折叠） -->
      <div class="section">
        <div class="section-head">
          <div>
            <h3 class="section-title">高级与维护</h3>
            <p class="section-desc">一般无需修改。展开后请先阅读其中的说明。</p>
          </div>
        </div>

        <NCollapse class="collapse-list">
          <NCollapseItem name="exec" title="执行设置（键盘模式、并发与精度）">
            <div class="settings-grid">
              <div class="setting-item" style="grid-column: 1 / -1">
                <span class="setting-label">键盘模拟发送模式</span>
                <NRadioGroup v-model:value="settingsDraft.keyboardMode">
                  <NRadio value="virtualKey" style="margin-right: 24px">虚拟键码 VirtualKey（默认，兼容性广）</NRadio>
                  <NRadio value="scanCode">扫描码 ScanCode（按物理位置注入）</NRadio>
                </NRadioGroup>
                <span class="setting-desc">
                  若个别游戏对扫描码响应更好，可切换为 ScanCode（默认 VirtualKey 即可）。宏中显式指定的扫描码步骤始终按扫描码发送，不受此模式影响；个别扫描码为 0 的特殊键会自动回退 VK 并记录一次 Warning。
                </span>
              </div>

              <div class="setting-item">
                <span class="setting-label">默认单击保持时长（ms）</span>
                <NInputNumber v-model:value="settingsDraft.clickHoldMs" :min="0" :max="600000" :precision="0" />
                <span class="setting-desc">单击类步骤未显式指定保持时间时使用，默认 10 ms。</span>
              </div>

              <div class="setting-item">
                <span class="setting-label">最大同时运行宏数（1～32）</span>
                <NInputNumber v-model:value="settingsDraft.maxConcurrentTasks" :min="1" :max="32" :precision="0" />
                <span class="setting-desc">达到上限时新的非关键触发会被忽略并记录警告，默认 8。</span>
              </div>

              <div class="setting-item">
                <span class="setting-label">每秒最大模拟输入事件数</span>
                <NInputNumber v-model:value="settingsDraft.maxInputEventsPerSecond" :min="1" :precision="0" />
                <span class="setting-desc">令牌桶限流，默认 2000 次/秒。超限触发熔断：停止所有宏、释放按键并关闭总开关进入保护。</span>
              </div>

              <div class="setting-item">
                <span class="setting-label">忽略第三方软件注入事件触发</span>
                <div>
                  <NSwitch v-model:value="settingsDraft.ignoreThirdPartyInjectedTriggers" />
                </div>
                <span class="setting-desc">
                  默认关闭。开启后仅物理硬件事件可触发宏；鼠标厂商驱动映射出来的键盘组合键将不再触发宏。全局控制热键与紧急停止始终有效。
                </span>
              </div>

              <div class="setting-item" style="grid-column: 1 / -1">
                <span class="setting-label">精度模式</span>
                <NRadioGroup v-model:value="settingsDraft.precisionMode">
                  <NRadio value="balanced" style="margin-right: 24px">均衡 balanced（默认，空闲低占用）</NRadio>
                  <NRadio value="extreme">极致时序 extreme</NRadio>
                </NRadioGroup>
                <span v-if="settingsDraft.precisionMode === 'extreme'" class="text-warning setting-desc">
                  极致时序模式允许短窗口自旋等待以提高定时精度，会增加瞬时 CPU 占用；日常使用建议保持「均衡」。
                </span>
                <span v-else class="setting-desc">均衡模式使用高精度可等待定时器混合调度，空闲 CPU 占用低。</span>
              </div>
            </div>
          </NCollapseItem>

          <NCollapseItem name="external" title="外部程序启动（高风险，默认关闭）">
            <NAlert type="warning" :bordered="false">
              <div>
                XMBC <span class="mono">{RUN:...}</span> / <span class="mono">{RUNHID:...}</span> 等标签会编译为
                <span class="mono">launch_app</span> 步骤。默认关闭：必须同时满足总开关开启 + 路径在下方允许列表 +
                运行时该 .exe 仍存在且非符号链接/重解析点、系统规范化路径一致，才会启动；任一不满足一律拒绝并写日志。
              </div>
              <div style="margin-top: 4px">
                开启总开关与每次新增授权都需两步确认；<span class="mono">{RUNADM:...}</span> 管理员启动永远拒绝；配置包导入导出不会携带本页授权。
              </div>
            </NAlert>
            <div class="row-between" style="margin-top: 10px; align-items: center">
              <div class="btn-row" style="align-items: center">
                <NButton size="small" secondary type="primary" @click="openExternalAuthModal">
                  添加授权路径…
                </NButton>
                <span class="muted small-text">最多 32 条，仅支持带盘符的本地绝对 .exe 路径</span>
              </div>
              <div class="btn-row" style="align-items: center">
                <NTag :type="externalLaunchEnabled ? 'error' : 'default'" size="small" :bordered="false">
                  {{ externalLaunchEnabled ? "总开关：已开启" : "总开关：关闭" }}
                </NTag>
                <NSwitch
                  :value="externalLaunchEnabled"
                  :loading="externalToggling"
                  @update:value="(v: boolean) => onExternalSwitchChange(v)"
                />
              </div>
            </div>
            <div v-if="externalAllowedPaths.length === 0" class="muted small-text" style="margin-top: 8px">
              尚未授权任何外部程序路径。
            </div>
            <div
              v-for="p in externalAllowedPaths"
              :key="p"
              class="kv-row"
              style="align-items: center; gap: 8px; margin-top: 6px"
            >
              <span class="mono small-text" style="flex: 1; min-width: 0; word-break: break-all">{{ p }}</span>
              <NButton
                size="tiny"
                secondary
                type="error"
                :loading="revokingPath === p"
                @click="revokeExternalPath(p)"
              >
                撤销
              </NButton>
            </div>
          </NCollapseItem>

          <NCollapseItem name="selftest" title="罗技按键映射自检向导">
            <div class="row-between" style="margin-bottom: 12px; align-items: center">
              <span class="muted">
                自检只记录离散的按键与鼠标键按下/松开事件（不含鼠标移动），最多保留最近 200 条。
              </span>
              <div class="btn-row" style="align-items: center">
                <NTag :type="selfTestRunning ? 'success' : 'default'" size="small" :bordered="false">
                  {{ selfTestRunning ? "自检进行中" : "自检未开启" }}
                </NTag>
                <NButton v-if="!selfTestRunning" type="primary" size="small" @click="startSelfTest">
                  开启自检
                </NButton>
                <NButton v-else type="warning" size="small" @click="stopSelfTest">
                  停止自检
                </NButton>
                <NButton size="small" secondary @click="engineStore.clearSelfTestEvents()">清空事件</NButton>
              </div>
            </div>

            <div class="table-wrap" style="max-height: 280px">
              <table class="data-table">
                <thead>
                  <tr>
                    <th>时钟偏移</th>
                    <th>事件类型</th>
                    <th>目标按键</th>
                    <th>VK</th>
                    <th>事件来源</th>
                    <th>会触发宏</th>
                    <th>摘要</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="(ev, idx) in engineStore.selfTestEvents" :key="`${ev.timestampMicros}-${idx}`">
                    <td class="mono small-text">{{ (ev.timestampMicros / 1000).toFixed(1) }} ms</td>
                    <td>{{ selfTestKindLabel(ev.kind) }}</td>
                    <td><strong>{{ selfTestTarget(ev) }}</strong></td>
                    <td class="mono">{{ ev.vk ?? "-" }}</td>
                    <td>
                      <NTag
                        size="tiny"
                        :type="ev.isSelfInjected ? 'info' : ev.isInjected ? 'warning' : 'success'"
                        :bordered="false"
                      >
                        {{ ev.isSelfInjected ? "本软件模拟" : ev.isInjected ? "第三方注入" : "物理输入" }}
                      </NTag>
                    </td>
                    <td>{{ ev.wouldTrigger ? "是" : "否" }}</td>
                    <td class="small-text">{{ ev.summary }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
            <div v-if="engineStore.selfTestEvents.length === 0" class="muted small-text" style="text-align: center; padding: 10px 0">
              暂无自检事件。点击「开启自检」后按下物理按键，或点击下方模拟动作按钮。
            </div>

            <div style="margin-top: 14px">
              <div class="field-label">模拟动作函数参数 1～5（等价单击，含 clickHoldMs 后自动松开）</div>
              <div class="btn-row">
                <NButton
                  v-for="n in [1, 2, 3, 4, 5]"
                  :key="n"
                  size="small"
                  secondary
                  type="primary"
                  :disabled="!selfTestRunning"
                  :loading="simulateLoading"
                  @click="simulateMouseAction(n)"
                >
                  测试动作 {{ n }} → {{ mouseButtonLabel(mappedActionButton(n)) }}
                </NButton>
              </div>
              <div class="muted small-text" style="margin-top: 6px" v-if="!selfTestRunning">
                请先点击上方「开启自检」。
              </div>
              <div class="muted small-text" style="margin-top: 8px">
                提示：动作函数参数与 OnEvent 事件回调 arg 的鼠标键编号不同（动作参数 2=中键，事件 arg 2=右键），属于正常现象。
              </div>

              <NCollapse style="margin-top: 10px">
                <NCollapseItem name="ghub-map" title="高级映射覆盖（ghubActionButtonMap，非必要不修改）">
                  <div class="settings-grid">
                    <div v-for="n in [1, 2, 3, 4, 5]" :key="n" class="form-row" style="margin-bottom: 0">
                      <span class="small-text" style="width: 60px">动作 {{ n }}：</span>
                      <NSelect
                        size="small"
                        style="width: 180px"
                        :value="mappedActionButton(n)"
                        :options="mouseOptions"
                        @update:value="(v: unknown) => setActionMapEntry(n - 1, v)"
                      />
                    </div>
                  </div>
                  <div class="btn-row" style="margin-top: 12px">
                    <NButton size="small" type="primary" :loading="saving" @click="saveSettings">
                      保存映射覆盖
                    </NButton>
                    <span class="muted small-text">默认映射 [Left, Middle, Right, X1, X2]，保存后写入后续导入宏的来源元数据。</span>
                  </div>
                </NCollapseItem>
              </NCollapse>
            </div>
          </NCollapseItem>

          <NCollapseItem name="about" title="关于与合规声明">
            <div class="stack" style="gap: 8px; font-size: 12.5px; line-height: 1.7; color: var(--ink-600)">
              <div>
                <strong>适用平台与运行方式：</strong>Windows x64（WH_MOUSE_LL / WH_KEYBOARD_LL 全局钩子 + SendInput 注入）。本软件在本地运行，无账号、无云同步、无遥测上报、无自动更新联网请求。
              </div>
              <div>
                <strong class="text-warning">宏使用风险提示：</strong>在在线竞技游戏（如 VALORANT、CS2、三角洲等带反作弊保护的游戏）中使用宏可能违反服务条款并导致账号封禁，风险由使用者自负。本软件面向办公效率与允许宏的单机环境，不提供绕过反作弊功能、不注入游戏进程、不读写游戏内存。
              </div>
              <div>
                <strong>安全软件提示说明：</strong>全局钩子与模拟输入属于安全软件敏感行为特征。MVP 版本未购买代码签名，Windows SmartScreen 或杀毒软件可能出现提示，请核对官方渠道与哈希值。
              </div>
              <div>
                <strong>安全兜底：</strong>关闭窗口默认最小化到托盘而非退出；托盘退出会执行完整停机序列。托盘菜单提供「解除按键卡死」应急释放常见修饰键与鼠标键。
              </div>
              <div class="tag-row" style="margin-top: 4px">
                <NTag type="info" size="small" :bordered="false">MacroBridge v0.1.0 · MVP</NTag>
              </div>
            </div>
          </NCollapseItem>
        </NCollapse>
      </div>
    </template>

    <HotkeyCaptureModal
      :show="captureOpen"
      :title="captureTitle"
      :initial="captureInitial"
      :allow-clear="captureAllowClear"
      @update:show="(v: boolean) => (captureOpen = v)"
      @confirm="onCaptureConfirm"
    />

    <ImportBundleModal
      :show="importBundleOpen"
      @update:show="(v: boolean) => (importBundleOpen = v)"
    />

    <ExternalLaunchAuthModal
      :show="externalAuthModalOpen"
      :paths="externalAuthPaths"
      :source-hint="externalAuthHint"
      @update:show="(v: boolean) => (externalAuthModalOpen = v)"
      @authorized="onExternalAuthorized"
    />

    <ExternalLaunchAuthModal
      :show="externalEnableModalOpen"
      :paths="[]"
      :enable-only="true"
      :source-hint="externalEnableHint"
      @update:show="(v: boolean) => (externalEnableModalOpen = v)"
      @authorized="onExternalEnableConfirmed"
    />

    <!-- 配置与日志目录复制指引 -->
    <NModal
      :show="dirModalOpen"
      preset="card"
      title="配置与日志目录指引"
      style="width: 640px; max-width: 94vw"
      @update:show="(v: boolean) => (dirModalOpen = v)"
    >
      <div class="stack" style="gap: 10px">
        <NAlert type="info" :bordered="false">
          点击下方「复制路径」，再按 Win+E 打开 Windows 资源管理器，粘贴到地址栏回车即可直达目录（%APPDATA% 会自动展开）。
        </NAlert>
        <div v-for="item in configPaths" :key="item.path" class="kv-row" style="align-items: center">
          <div style="min-width: 0; flex: 1">
            <div class="muted small-text">{{ item.label }}</div>
            <div class="mono" style="font-size: 12.5px; margin-top: 2px">{{ item.path }}</div>
          </div>
          <NButton size="small" secondary @click="copyPath(item.path)">复制路径</NButton>
        </div>
        <div class="muted small-text">
          存储安全机制：写入采用同目录临时文件 + FlushFileBuffers + 原子改名替换，保留上一次有效 <span class="mono">config.json.bak</span>；主文件损坏时先另存为 <span class="mono">config.corrupt.&lt;时间戳&gt;.json</span> 证据备份再尝试从备份恢复。遇到高于当前支持版本（schemaVersion &gt; 1）的配置将拒绝覆盖。
        </div>
        <div style="text-align: right">
          <NButton secondary @click="dirModalOpen = false">关闭</NButton>
        </div>
      </div>
    </NModal>

    <!-- 开源组件许可（纯本地静态展示，零联网） -->
    <NModal
      :show="licenseModalOpen"
      preset="card"
      title="开源组件与许可信息"
      style="width: 620px; max-width: 94vw"
      @update:show="(v: boolean) => (licenseModalOpen = v)"
    >
      <div class="table-wrap" style="max-height: 360px">
        <table class="data-table">
          <thead>
            <tr>
              <th>组件名称</th>
              <th>许可证</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in openSourceLicenses" :key="item.name">
              <td>{{ item.name }}</td>
              <td class="mono small-text">{{ item.license }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="muted small-text" style="margin-top: 10px">
        以上许可说明来自本地项目依赖清单，查看本窗口不会访问任何外部网站或发起网络连接。
      </div>
    </NModal>
  </div>
</template>
