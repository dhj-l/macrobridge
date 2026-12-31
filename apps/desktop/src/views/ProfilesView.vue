<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref } from "vue";
import { onBeforeRouteLeave, useRouter } from "vue-router";
import {
  NAlert,
  NButton,
  NCollapse,
  NCollapseItem,
  NInput,
  NModal,
  NRadio,
  NRadioGroup,
  NTag,
  useDialog,
  useMessage,
} from "naive-ui";
import { invokeCommand, toApiError, type AutoSwitchStatusDto, type Binding, type HotkeyCombo, type PhysicalMouseButton, type Profile, type ProfileLayer, type TriggerSpec } from "../api";
import { useEngineStore } from "../stores/engine";
import {
  describeAutoSwitchStatus,
  formatRuleListInput,
  parseRuleListInput,
} from "../utils/autoSwitch";
import { triggerEquivalenceKey } from "../utils/bindingRules";
import {
  LAYER_HOLD_BUTTONS,
  LAYER_HOLD_BUTTON_LABELS,
  MAX_LAYERS_PER_PROFILE,
  layerBindings,
  layerHoldButton,
  suggestLayerHoldButton,
  validateLayerHoldTrigger,
  validateLayerName,
  type LayerHoldButton,
} from "../utils/layers";
import { attachContextMenuGuard } from "../utils/mouseIdentification";
import {
  PLAYBACK_MODE_LABELS,
  hotkeyComboLabel,
  triggerLabel,
} from "../utils/labels";
import MouseSlotCard from "../components/MouseSlotCard.vue";
import MouseKeyIndicator from "../components/MouseKeyIndicator.vue";
import BindingEditorModal from "../components/BindingEditorModal.vue";
import HotkeyCaptureModal from "../components/HotkeyCaptureModal.vue";
import UiIcon from "../components/UiIcon.vue";

const router = useRouter();
const engineStore = useEngineStore();
const message = useMessage();
const dialog = useDialog();

const selectedProfileId = ref<string>("");
const busy = ref(false);

const sortedProfiles = computed(() =>
  [...engineStore.profiles].sort((a, b) => a.order - b.order),
);

const activeProfileId = computed(
  () =>
    engineStore.engineStatus?.activeProfileId ||
    engineStore.profilesActiveId ||
    (sortedProfiles.value[0]?.id ?? ""),
);

const viewedProfile = computed<Profile | null>(() => {
  if (sortedProfiles.value.length === 0) return null;
  return (
    sortedProfiles.value.find((p) => p.id === selectedProfileId.value) ??
    sortedProfiles.value.find((p) => p.id === activeProfileId.value) ??
    sortedProfiles.value[0]
  );
});

const viewedIndex = computed(() =>
  viewedProfile.value
    ? sortedProfiles.value.findIndex((p) => p.id === viewedProfile.value!.id)
    : -1,
);

const renameModalOpen = ref(false);
const renameModalName = ref("");
const renameModalNotes = ref("");

const createModalOpen = ref(false);
const createName = ref("");
const createCopySelected = ref(false);

const captureHotkeyOpen = ref(false);
const bindingEditorOpen = ref(false);
const editingBinding = ref<Binding | null>(null);
const presetTrigger = ref<TriggerSpec | null>(null);
/** 阶段 4：绑定编辑弹窗当前作用域（null=基础层，非空=该临时层）。 */
const bindingLayerScope = ref<ProfileLayer | null>(null);

function macroNameById(id: string | null | undefined): string {
  if (!id) return "未分配";
  const m = engineStore.macros.find((x) => x.id === id);
  return m ? m.name : `未知宏（${id.slice(0, 8)}…）`;
}

function bindingSummary(b: Binding): string {
  if (b.mode === "pressReleasePair") {
    return `按下：${macroNameById(b.onPressMacroId)} / 松开：${macroNameById(b.onReleaseMacroId)}`;
  }
  return macroNameById(b.macroId);
}

function bindingForMouse(button: PhysicalMouseButton): Binding | null {
  if (!viewedProfile.value) return null;
  return (
    viewedProfile.value.bindings.find(
      (b) => b.trigger.type === "mouse_button" && b.trigger.button === button,
    ) ?? null
  );
}

// ===== 鼠标按键位置指示器联动：卡片高亮与点击图示直达绑定配置 =====
const advancedNames = ref<Array<string | number> | null>(null);
const slotFlash = reactive<Record<PhysicalMouseButton, boolean>>({
  Left: false,
  Right: false,
  Middle: false,
  X1: false,
  X2: false,
});
const slotFlashTimers = new Map<PhysicalMouseButton, ReturnType<typeof setTimeout>>();
const slotCardRefs = new Map<PhysicalMouseButton, HTMLElement>();

function setSlotCardRef(button: PhysicalMouseButton, el: unknown): void {
  const candidate =
    el && typeof el === "object" && "$el" in el
      ? (el as { $el?: unknown }).$el
      : el;
  if (candidate instanceof HTMLElement) {
    slotCardRefs.set(button, candidate);
  } else {
    slotCardRefs.delete(button);
  }
}

function pulseSlotCard(button: PhysicalMouseButton, ms = 650): void {
  slotFlash[button] = true;
  const existing = slotFlashTimers.get(button);
  if (existing) clearTimeout(existing);
  const timer = setTimeout(() => {
    slotFlash[button] = false;
    slotFlashTimers.delete(button);
  }, ms);
  slotFlashTimers.set(button, timer);
}

function onIndicatorFlash(button: PhysicalMouseButton, active: boolean): void {
  slotFlash[button] = active;
}

async function onIndicatorConfigure(button: PhysicalMouseButton): Promise<void> {
  if (button === "Left" || button === "Right") {
    const names = Array.isArray(advancedNames.value)
      ? [...advancedNames.value]
      : advancedNames.value === null || advancedNames.value === undefined
        ? []
        : [advancedNames.value];
    if (!names.includes("advanced")) names.push("advanced");
    advancedNames.value = names;
    await nextTick();
  }
  pulseSlotCard(button);
  const card = slotCardRefs.get(button);
  card?.scrollIntoView({ block: "nearest" });
  openSlotEditor(button);
}

// ===== 方案配置页按键识别模式：根容器 contextmenu 兜底拦截 + 路由离开/卸载强制关闭 =====
const pageRootEl = ref<HTMLElement | null>(null);
const identActive = ref(false);
let disposeContextMenuGuard: (() => void) | null = null;

function onIdentModeChange(active: boolean): void {
  identActive.value = active;
}

async function forceStopIdentification(): Promise<void> {
  identActive.value = false;
  try {
    await invokeCommand("set_mouse_identification_mode", { enabled: false });
  } catch {
    // 离开页面/卸载时尽力而为：后端重复关闭幂等，失败不打断导航
  }
}

onBeforeRouteLeave(() => {
  identActive.value = false;
  void forceStopIdentification();
  return true;
});

onBeforeUnmount(() => {
  disposeContextMenuGuard?.();
  disposeContextMenuGuard = null;
  void forceStopIdentification();
  stopAutoSwitchPolling();
  if (autoSwitchVisibilityHandler && typeof document !== "undefined") {
    document.removeEventListener("visibilitychange", autoSwitchVisibilityHandler);
    autoSwitchVisibilityHandler = null;
  }
  for (const timer of slotFlashTimers.values()) clearTimeout(timer);
  slotFlashTimers.clear();
  slotCardRefs.clear();
});

// ===== 按应用自动切换：状态轮询（窗口不可见时停止）与方案规则编辑 =====
const autoSwitchStatus = ref<AutoSwitchStatusDto | null>(null);
const ruleProcessNamesInput = ref("");
const ruleExcludePathsInput = ref("");
let autoSwitchTimer: ReturnType<typeof setInterval> | null = null;
let autoSwitchVisibilityHandler: (() => void) | null = null;

const autoSwitchSummary = computed(() =>
  describeAutoSwitchStatus(autoSwitchStatus.value, sortedProfiles.value),
);

async function refreshAutoSwitchStatus(): Promise<void> {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  try {
    autoSwitchStatus.value = await invokeCommand("get_auto_switch_status", {});
  } catch {
    // 状态轮询失败不打断页面操作
  }
}

function stopAutoSwitchPolling(): void {
  if (autoSwitchTimer) {
    clearInterval(autoSwitchTimer);
    autoSwitchTimer = null;
  }
}

function startAutoSwitchPolling(): void {
  stopAutoSwitchPolling();
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  void refreshAutoSwitchStatus();
  autoSwitchTimer = setInterval(() => {
    void refreshAutoSwitchStatus();
  }, 1000);
}

function syncRuleInputs(p: Profile | null): void {
  ruleProcessNamesInput.value = formatRuleListInput(p?.autoSwitchRule?.processNames ?? []);
  ruleExcludePathsInput.value = formatRuleListInput(p?.autoSwitchRule?.excludePathSubstrings ?? []);
}

async function saveAutoSwitchRule(): Promise<void> {
  const p = viewedProfile.value;
  if (!p) return;
  busy.value = true;
  try {
    const updated = await invokeCommand("update_profile_auto_switch_rule", {
      profileId: p.id,
      rule: {
        processNames: parseRuleListInput(ruleProcessNamesInput.value),
        excludePathSubstrings: parseRuleListInput(ruleExcludePathsInput.value),
      },
    });
    await engineStore.refreshProfiles();
    syncEditFields(updated);
    await refreshAutoSwitchStatus();
    message.success("按应用自动切换规则已保存，后台监听将立即按新规则重新评估");
  } catch (e) {
    applyError(e, "保存自动切换规则失败");
  } finally {
    busy.value = false;
  }
}

async function unlockAutoSwitch(): Promise<void> {
  busy.value = true;
  try {
    autoSwitchStatus.value = await invokeCommand("unlock_auto_switch", {});
    await Promise.all([
      engineStore.refreshEngineStatus().catch(() => undefined),
      engineStore.refreshProfiles().catch(() => undefined),
    ]);
    await refreshAutoSwitchStatus();
    message.success("已解除手动锁定并重新评估自动切换");
  } catch (e) {
    applyError(e, "解除锁定失败");
  } finally {
    busy.value = false;
  }
}

const keyboardBindings = computed(() =>
  (viewedProfile.value?.bindings ?? []).filter(
    (b) => b.trigger.type === "keyboard_hotkey",
  ),
);

function syncEditFields(p: Profile | null) {
  syncRuleInputs(p);
}

function selectProfile(p: Profile) {
  selectedProfileId.value = p.id;
  syncEditFields(p);
}

onMounted(async () => {
  if (pageRootEl.value) {
    disposeContextMenuGuard = attachContextMenuGuard(pageRootEl.value, () => identActive.value);
  }
  if (!engineStore.initialized && !engineStore.initializing) {
    await engineStore.init();
  }
  selectedProfileId.value = activeProfileId.value;
  syncEditFields(viewedProfile.value);
  if (typeof document !== "undefined") {
    autoSwitchVisibilityHandler = () => {
      if (document.visibilityState === "hidden") stopAutoSwitchPolling();
      else startAutoSwitchPolling();
    };
    document.addEventListener("visibilitychange", autoSwitchVisibilityHandler);
  }
  startAutoSwitchPolling();
  if (!engineStore.settings) {
    try {
      await engineStore.refreshSettings();
    } catch {
      // 顶栏/设置页也可重试
    }
  }
});

function applyError(e: unknown, prefix = "操作失败") {
  const err = toApiError(e);
  if (err.code === "PROFILE_MIN_REQUIRED") {
    message.warning("至少需要保留一套方案，不允许删除最后一套（可改为清空其绑定）");
    return;
  }
  message.error(`${prefix}：${err.message}（${err.code}）`);
}

async function activateProfile(id: string) {
  busy.value = true;
  try {
    await engineStore.switchProfile(id);
    message.success("已切换激活方案");
  } catch (e) {
    applyError(e, "切换方案失败");
  } finally {
    busy.value = false;
  }
}

async function createProfileSubmit() {
  busy.value = true;
  try {
    const p = await invokeCommand("create_profile", {
      name: createName.value.trim(),
      copyFromId:
        createCopySelected.value && viewedProfile.value
          ? viewedProfile.value.id
          : undefined,
    });
    await engineStore.refreshProfiles();
    selectedProfileId.value = p.id;
    syncEditFields(p);
    createModalOpen.value = false;
    createName.value = "";
    message.success(`已创建方案「${p.name}」`);
  } catch (e) {
    applyError(e, "新建方案失败");
  } finally {
    busy.value = false;
  }
}

async function duplicateViewed() {
  const src = viewedProfile.value;
  if (!src) return;
  busy.value = true;
  try {
    const p = await invokeCommand("create_profile", {
      name: `${src.name} 副本`,
      copyFromId: src.id,
    });
    await engineStore.refreshProfiles();
    selectedProfileId.value = p.id;
    syncEditFields(p);
    message.success(`已复制方案为「${p.name}」`);
    message.info("提示：复制的方案仍共享宏库中的宏本体，修改宏会影响所有引用它的方案");
  } catch (e) {
    applyError(e, "复制方案失败");
  } finally {
    busy.value = false;
  }
}

function openRenameModal() {
  const p = viewedProfile.value;
  if (!p) return;
  renameModalName.value = p.name;
  renameModalNotes.value = p.notes;
  renameModalOpen.value = true;
}

async function saveRename(name: string, notes: string) {
  const p = viewedProfile.value;
  if (!p) return;
  if (!name.trim()) {
    message.warning("方案名称不能为空");
    return;
  }
  busy.value = true;
  try {
    const updated = await invokeCommand("rename_profile", {
      id: p.id,
      name: name.trim(),
      notes,
    });
    await engineStore.refreshProfiles();
    syncEditFields(updated);
    renameModalOpen.value = false;
    message.success("方案名称与备注已保存");
  } catch (e) {
    applyError(e, "保存名称失败");
  } finally {
    busy.value = false;
  }
}

function confirmDeleteViewed() {
  const p = viewedProfile.value;
  if (!p) return;
  if (sortedProfiles.value.length <= 1) {
    message.warning("至少需要保留一套方案，最后一套方案不可删除");
    return;
  }
  const isActive = p.id === activeProfileId.value;
  dialog.warning({
    title: `删除方案「${p.name}」？`,
    content: isActive
      ? "这是当前激活方案。删除后引擎会先安全切换到剩余方案中排序最前的一套再继续删除，宏库中的宏本体不会被删除。"
      : "仅删除这套方案及其按键绑定规则，不会删除宏库中的宏本体。此操作不可撤销。",
    positiveText: "确认删除",
    negativeText: "取消",
    onPositiveClick: async () => {
      try {
        const res = await invokeCommand("delete_profile", { id: p.id });
        engineStore.applyProfilesState(res);
        selectedProfileId.value = res.activeProfileId;
        syncEditFields(viewedProfile.value);
        message.success("方案已删除");
      } catch (e) {
        applyError(e, "删除方案失败");
      }
    },
  });
}

async function moveViewed(delta: -1 | 1) {
  const idx = viewedIndex.value;
  if (idx < 0) return;
  const target = idx + delta;
  if (target < 0 || target >= sortedProfiles.value.length) return;
  const orderedIds = sortedProfiles.value.map((p) => p.id);
  const [moved] = orderedIds.splice(idx, 1);
  orderedIds.splice(target, 0, moved);
  busy.value = true;
  try {
    const res = await invokeCommand("reorder_profiles", { orderedIds });
    engineStore.applyProfilesState(res);
    message.success("方案顺序已保存");
  } catch (e) {
    applyError(e, "调整顺序失败");
  } finally {
    busy.value = false;
  }
}

function openSlotEditor(button: PhysicalMouseButton) {
  bindingLayerScope.value = null;
  editingBinding.value = bindingForMouse(button);
  presetTrigger.value = { type: "mouse_button", button };
  bindingEditorOpen.value = true;
}

function openEditExisting(b: Binding) {
  bindingLayerScope.value = null;
  editingBinding.value = b;
  presetTrigger.value = null;
  bindingEditorOpen.value = true;
}

async function unbind(b: Binding) {
  const p = viewedProfile.value;
  if (!p) return;
  try {
    await invokeCommand("remove_binding", { profileId: p.id, bindingId: b.id });
    await engineStore.refreshProfiles();
    message.success("已解绑该槽位（相关循环任务如存在会被安全取消）");
  } catch (e) {
    applyError(e, "解绑失败");
  }
}

function editMacroJump(macroId: string) {
  void router.push({ path: "/macros", query: { id: macroId } });
}

function startAddKeyboardBinding() {
  captureHotkeyOpen.value = true;
}

function onKeyboardCaptured(combo: HotkeyCombo | null) {
  if (!combo || !viewedProfile.value) return;
  const trigger: TriggerSpec = {
    type: "keyboard_hotkey",
    ctrl: combo.ctrl,
    alt: combo.alt,
    shift: combo.shift,
    win: combo.win,
    key: combo.key,
  };
  const tKey = triggerEquivalenceKey(trigger);
  const existing = viewedProfile.value.bindings.find(
    (b) => triggerEquivalenceKey(b.trigger) === tKey,
  );
  if (existing) {
    message.info("该键盘组合在当前方案已有绑定，已为您打开编辑窗口");
    openEditExisting(existing);
    return;
  }
  bindingLayerScope.value = null;
  editingBinding.value = null;
  presetTrigger.value = trigger;
  bindingEditorOpen.value = true;
}

// ===== 阶段 4：按住临时层（Fn 层） =====
const layers = computed<ProfileLayer[]>(() => viewedProfile.value?.layers ?? []);
const activeLayerName = computed(() => engineStore.engineStatus?.activeLayerName ?? null);
const layerEditorOpen = ref(false);
const editingLayer = ref<ProfileLayer | null>(null);
const layerFormName = ref("");
const layerFormHold = ref<LayerHoldButton>("X1");
const layerFormError = ref("");
const layerFormSubmitting = ref(false);

function openLayerCreate() {
  const p = viewedProfile.value;
  if (!p) return;
  editingLayer.value = null;
  layerFormName.value = "";
  layerFormHold.value = suggestLayerHoldButton(p);
  layerFormError.value = "";
  layerEditorOpen.value = true;
}

function openLayerEdit(layer: ProfileLayer) {
  editingLayer.value = layer;
  layerFormName.value = layer.name;
  layerFormHold.value = layerHoldButton(layer.holdTrigger) ?? "X1";
  layerFormError.value = "";
  layerEditorOpen.value = true;
}

async function submitLayerForm() {
  const p = viewedProfile.value;
  if (!p) return;
  layerFormError.value = "";
  const otherNames = layers.value
    .filter((l) => l.id !== editingLayer.value?.id)
    .map((l) => l.name);
  const nameErr = validateLayerName(layerFormName.value, otherNames, editingLayer.value?.name);
  if (nameErr) {
    layerFormError.value = nameErr;
    return;
  }
  const trigger: TriggerSpec = { type: "mouse_button", button: layerFormHold.value };
  const holdErr = validateLayerHoldTrigger(trigger, p, editingLayer.value?.id);
  if (holdErr) {
    layerFormError.value = holdErr;
    return;
  }
  layerFormSubmitting.value = true;
  try {
    if (editingLayer.value) {
      await invokeCommand("update_profile_layer", {
        profileId: p.id,
        layerId: editingLayer.value.id,
        name: layerFormName.value.trim(),
        holdTrigger: trigger,
      });
      message.success("临时层已更新，引擎路由已热更新");
    } else {
      await invokeCommand("create_profile_layer", {
        profileId: p.id,
        name: layerFormName.value.trim(),
        holdTrigger: trigger,
      });
      message.success("临时层已创建；按住对应鼠标键即可临时启用该层绑定");
    }
    await engineStore.refreshProfiles();
    layerEditorOpen.value = false;
  } catch (e) {
    const err = toApiError(e);
    layerFormError.value = `${err.message}（${err.code}）`;
  } finally {
    layerFormSubmitting.value = false;
  }
}

function confirmDeleteLayer(layer: ProfileLayer) {
  const p = viewedProfile.value;
  if (!p) return;
  dialog.warning({
    title: `删除临时层「${layer.name}」？`,
    content: `将同时删除该层内的 ${layerBindings(layer).length} 条绑定；按住该层触发键时所有触发器将回退基础绑定。若当前正按住该层，删除后层状态会立即清空并安全释放相关任务。此操作不可撤销。`,
    positiveText: "确认删除",
    negativeText: "取消",
    onPositiveClick: async () => {
      try {
        await invokeCommand("delete_profile_layer", { profileId: p.id, layerId: layer.id });
        await engineStore.refreshProfiles();
        message.success("临时层已删除");
      } catch (e) {
        applyError(e, "删除临时层失败");
      }
    },
  });
}

function openLayerBindingNew(layer: ProfileLayer) {
  bindingLayerScope.value = layer;
  editingBinding.value = null;
  presetTrigger.value = null;
  bindingEditorOpen.value = true;
}

function openLayerBindingEdit(layer: ProfileLayer, b: Binding) {
  bindingLayerScope.value = layer;
  editingBinding.value = b;
  presetTrigger.value = null;
  bindingEditorOpen.value = true;
}

async function unbindLayerBinding(layer: ProfileLayer, b: Binding) {
  const p = viewedProfile.value;
  if (!p) return;
  try {
    await invokeCommand("remove_binding", {
      profileId: p.id,
      layerId: layer.id,
      bindingId: b.id,
    });
    await engineStore.refreshProfiles();
    message.success("已解绑层内绑定");
  } catch (e) {
    applyError(e, "解绑层内绑定失败");
  }
}
</script>

<template>
  <div ref="pageRootEl" class="page page--fixed profiles-page">
    <div class="page-header">
      <div class="page-heading">
        <h1 class="page-title">方案配置</h1>
        <p class="page-subtitle">
          每套方案是一组「按键 → 宏」的绑定。任一时刻只有一套方案生效，切换后立即按新方案触发。
        </p>
      </div>
    </div>

    <div class="two-pane-layout">
      <!-- 左栏：方案列表（固定常驻、独立滚动） -->
      <aside class="pane profile-list-pane">
        <div class="pane-head">
          <h2 class="pane-title">我的方案 <span class="pane-sub">{{ sortedProfiles.length }} 套</span></h2>
        </div>
        <div class="pane-body">
          <div
            v-if="sortedProfiles.length === 0"
            class="muted"
            style="padding: 16px 0; text-align: center"
          >
            正在加载方案…
          </div>
          <div
            v-for="p in sortedProfiles"
            :key="p.id"
            class="profile-item"
            :class="{ 'is-selected': viewedProfile?.id === p.id }"
            @click="selectProfile(p)"
          >
            <div class="profile-item-top">
              <span class="profile-name">{{ p.name }}</span>
              <span v-if="p.id === activeProfileId" class="active-pill">启用中</span>
            </div>
            <div class="profile-item-meta">绑定 {{ p.bindings.length }} 条</div>
          </div>
        </div>
        <div class="pane-foot profile-actions">
          <NButton size="small" type="primary" block @click="createModalOpen = true">
            <template #icon><UiIcon name="plus" :size="15" /></template>
            新建方案
          </NButton>
          <div class="profile-actions-row">
            <NButton size="tiny" quaternary :disabled="!viewedProfile || busy" @click="duplicateViewed">
              复制
            </NButton>
            <NButton size="tiny" quaternary :disabled="!viewedProfile || busy" @click="openRenameModal">
              编辑资料
            </NButton>
            <NButton
              size="tiny"
              quaternary
              :disabled="!viewedProfile || sortedProfiles.length <= 1 || busy"
              @click="confirmDeleteViewed"
            >
              删除
            </NButton>
            <span class="flex-spacer" />
            <NButton
              size="tiny"
              quaternary
              title="上移"
              aria-label="方案上移"
              :disabled="viewedIndex <= 0 || busy"
              @click="moveViewed(-1)"
            >
              <template #icon><UiIcon name="chevron-up" :size="14" /></template>
            </NButton>
            <NButton
              size="tiny"
              quaternary
              title="下移"
              aria-label="方案下移"
              :disabled="viewedIndex < 0 || viewedIndex >= sortedProfiles.length - 1 || busy"
              @click="moveViewed(1)"
            >
              <template #icon><UiIcon name="chevron-down" :size="14" /></template>
            </NButton>
          </div>
        </div>
      </aside>

      <!-- 右栏：方案详情（独立滚动，不影响左侧列表） -->
      <section v-if="viewedProfile" class="pane profile-detail-pane">
        <div class="pane-body profile-detail-scroll">
          <div class="profile-hero">
            <div class="profile-hero-main">
              <div class="profile-hero-title">
                <h2>{{ viewedProfile.name }}</h2>
                <span v-if="viewedProfile.id === activeProfileId" class="pill pill-success">当前生效</span>
                <span v-else class="pill pill-neutral">仅查看 · 未启用</span>
                <span v-if="activeLayerName" class="pill pill-info">当前按键层：{{ activeLayerName }}</span>
              </div>
              <p class="profile-notes" :class="{ 'is-empty': !viewedProfile.notes }">
                {{ viewedProfile.notes || "暂无备注说明" }}
              </p>
              <p class="profile-hero-hint">
                方案共享宏库中的宏本体，修改某个宏会影响所有引用它的方案。
              </p>
            </div>
            <div class="profile-hero-actions">
              <NButton size="small" secondary @click="openRenameModal">编辑资料</NButton>
              <NButton
                v-if="viewedProfile.id !== activeProfileId"
                size="small"
                type="primary"
                :loading="busy"
                @click="activateProfile(viewedProfile.id)"
              >
                切换到此方案
              </NButton>
            </div>
          </div>

          <!-- 常用：鼠标按键 -->
          <section class="section">
            <div class="section-head">
              <div>
                <h3 class="section-title"><UiIcon name="mouse" :size="16" /> 鼠标按键</h3>
                <p class="section-desc">
                  点击卡片或上方鼠标图示即可绑定宏。默认只列出侧键与中键，避免误改左、右键。
                </p>
              </div>
            </div>

            <MouseKeyIndicator
              :profile="viewedProfile"
              :macros="engineStore.macros"
              @configure="onIndicatorConfigure"
              @flash-card="onIndicatorFlash"
              @ident-mode="onIdentModeChange"
            />

            <div class="slot-grid">
              <MouseSlotCard
                title="X1（后退侧键）"
                button="X1"
                :binding="bindingForMouse('X1')"
                :macros="engineStore.macros"
                :press-flash="slotFlash.X1"
                :ref="(el) => setSlotCardRef('X1', el)"
                @configure="openSlotEditor('X1')"
                @unbind="bindingForMouse('X1') && unbind(bindingForMouse('X1')!)"
                @edit-macro="editMacroJump"
              />
              <MouseSlotCard
                title="X2（前进侧键）"
                button="X2"
                :binding="bindingForMouse('X2')"
                :macros="engineStore.macros"
                :press-flash="slotFlash.X2"
                :ref="(el) => setSlotCardRef('X2', el)"
                @configure="openSlotEditor('X2')"
                @unbind="bindingForMouse('X2') && unbind(bindingForMouse('X2')!)"
                @edit-macro="editMacroJump"
              />
              <MouseSlotCard
                title="中键（Middle）"
                button="Middle"
                :binding="bindingForMouse('Middle')"
                :macros="engineStore.macros"
                :press-flash="slotFlash.Middle"
                :ref="(el) => setSlotCardRef('Middle', el)"
                @configure="openSlotEditor('Middle')"
                @unbind="bindingForMouse('Middle') && unbind(bindingForMouse('Middle')!)"
                @edit-macro="editMacroJump"
              />
            </div>

            <NCollapse v-model:expanded-names="advancedNames" class="collapse-list">
              <NCollapseItem name="advanced" title="高级：左键 / 右键绑定（日常按键，谨慎修改）">
                <NAlert type="warning" :bordered="false" style="margin-bottom: 12px">
                  左键与右键是 Windows 日常操作的核心按键。若绑定宏并开启「拦截原键」，正常点击会被接管。建议优先使用侧键、中键或键盘热键；已拦截时可随时关闭顶部总开关恢复鼠标。
                </NAlert>
                <div class="slot-grid">
                  <MouseSlotCard
                    title="左键（Left）· 谨慎"
                    button="Left"
                    :binding="bindingForMouse('Left')"
                    :macros="engineStore.macros"
                    danger
                    :press-flash="slotFlash.Left"
                    :ref="(el) => setSlotCardRef('Left', el)"
                    @configure="openSlotEditor('Left')"
                    @unbind="bindingForMouse('Left') && unbind(bindingForMouse('Left')!)"
                    @edit-macro="editMacroJump"
                  />
                  <MouseSlotCard
                    title="右键（Right）· 谨慎"
                    button="Right"
                    :binding="bindingForMouse('Right')"
                    :macros="engineStore.macros"
                    danger
                    :press-flash="slotFlash.Right"
                    :ref="(el) => setSlotCardRef('Right', el)"
                    @configure="openSlotEditor('Right')"
                    @unbind="bindingForMouse('Right') && unbind(bindingForMouse('Right')!)"
                    @edit-macro="editMacroJump"
                  />
                </div>
              </NCollapseItem>
            </NCollapse>
          </section>

          <!-- 更多设置：折叠收纳不常用功能 -->
          <section class="section">
            <div class="section-head">
              <div>
                <h3 class="section-title"><UiIcon name="layers" :size="16" /> 更多设置</h3>
                <p class="section-desc">按需展开。日常使用通常只需配置上面的鼠标按键。</p>
              </div>
            </div>

            <NCollapse class="collapse-list">
              <NCollapseItem name="keyboard" :title="`键盘热键绑定（${keyboardBindings.length}）`">
                <div class="row-between" style="margin-bottom: 10px">
                  <span class="muted">
                    可用于键盘组合键，也可配合鼠标驱动把扩展侧键映射为组合键后作为触发器。
                  </span>
                  <NButton type="primary" size="small" @click="startAddKeyboardBinding">
                    <template #icon><UiIcon name="plus" :size="14" /></template>
                    添加键盘热键
                  </NButton>
                </div>
                <div v-if="keyboardBindings.length > 0" class="table-wrap" style="max-height: 260px">
                  <table class="data-table">
                    <thead>
                      <tr>
                        <th>触发组合</th>
                        <th>模式</th>
                        <th>执行宏</th>
                        <th>拦截原键</th>
                        <th>操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      <tr v-for="b in keyboardBindings" :key="b.id">
                        <td><span class="kbd-badge">{{ triggerLabel(b.trigger) }}</span></td>
                        <td>{{ PLAYBACK_MODE_LABELS[b.mode] }}</td>
                        <td>{{ bindingSummary(b) }}</td>
                        <td>
                          <NTag size="tiny" :type="b.blockOriginal ? 'warning' : 'default'" :bordered="false">
                            {{ b.blockOriginal ? "是" : "否" }}
                          </NTag>
                        </td>
                        <td>
                          <div class="btn-row">
                            <NButton size="tiny" secondary @click="openEditExisting(b)">编辑</NButton>
                            <NButton size="tiny" type="error" secondary @click="unbind(b)">解绑</NButton>
                          </div>
                        </td>
                      </tr>
                    </tbody>
                  </table>
                </div>
                <div v-else class="muted" style="padding: 4px 0">
                  当前方案还没有键盘热键绑定。
                </div>
              </NCollapseItem>

              <NCollapseItem name="layers" :title="`按住临时层（${layers.length}/${MAX_LAYERS_PER_PROFILE}）`">
                <div class="row-between" style="margin-bottom: 10px">
                  <span class="muted">
                    按住层触发键（仅支持鼠标中键 / X1 / X2）期间临时启用层内绑定，松开后恢复基础绑定。
                  </span>
                  <NButton
                    size="small"
                    type="primary"
                    :disabled="!viewedProfile || layers.length >= MAX_LAYERS_PER_PROFILE || busy"
                    @click="openLayerCreate"
                  >
                    <template #icon><UiIcon name="plus" :size="14" /></template>
                    新建临时层
                  </NButton>
                </div>
                <div v-if="layers.length === 0" class="muted" style="padding: 4px 0">
                  当前方案还没有按住临时层，可按需创建（例如「Fn 层」）。
                </div>
                <div v-else class="stack" style="gap: 10px">
                  <div v-for="layer in layers" :key="layer.id" class="subcard">
                    <div class="row-between" style="gap: 8px">
                      <div class="tag-row" style="gap: 6px">
                        <strong style="font-size: 13px">{{ layer.name }}</strong>
                        <NTag size="tiny" type="info" :bordered="false">
                          按住 {{ triggerLabel(layer.holdTrigger) }} 生效
                        </NTag>
                        <NTag size="tiny" :bordered="false">
                          层内绑定 {{ layerBindings(layer).length }} 条
                        </NTag>
                        <NTag
                          v-if="engineStore.engineStatus?.activeLayerId === layer.id"
                          size="tiny"
                          type="success"
                        >
                          当前生效
                        </NTag>
                      </div>
                      <div class="btn-row">
                        <NButton size="tiny" type="primary" secondary @click="openLayerBindingNew(layer)">
                          ＋ 添加层内绑定
                        </NButton>
                        <NButton size="tiny" secondary @click="openLayerEdit(layer)">编辑层</NButton>
                        <NButton size="tiny" type="error" secondary @click="confirmDeleteLayer(layer)">
                          删除层
                        </NButton>
                      </div>
                    </div>
                    <div v-if="layerBindings(layer).length > 0" class="table-wrap" style="margin-top: 8px">
                      <table class="data-table">
                        <thead>
                          <tr>
                            <th>触发组合</th>
                            <th>模式</th>
                            <th>执行宏</th>
                            <th>拦截原键</th>
                            <th>操作</th>
                          </tr>
                        </thead>
                        <tbody>
                          <tr v-for="b in layerBindings(layer)" :key="b.id">
                            <td><span class="kbd-badge">{{ triggerLabel(b.trigger) }}</span></td>
                            <td>{{ PLAYBACK_MODE_LABELS[b.mode] }}</td>
                            <td>{{ bindingSummary(b) }}</td>
                            <td>
                              <NTag size="tiny" :type="b.blockOriginal ? 'warning' : 'default'" :bordered="false">
                                {{ b.blockOriginal ? "是" : "否" }}
                              </NTag>
                            </td>
                            <td>
                              <div class="btn-row">
                                <NButton size="tiny" secondary @click="openLayerBindingEdit(layer, b)">
                                  编辑
                                </NButton>
                                <NButton size="tiny" type="error" secondary @click="unbindLayerBinding(layer, b)">
                                  解绑
                                </NButton>
                              </div>
                            </td>
                          </tr>
                        </tbody>
                      </table>
                    </div>
                    <div v-else class="muted small-text" style="margin-top: 8px">
                      该层还没有绑定；按住层触发键时所有触发器回退基础绑定。
                    </div>
                  </div>
                </div>
              </NCollapseItem>

              <NCollapseItem name="autoswitch" title="按应用自动切换">
                <div class="row-between" style="margin-bottom: 12px">
                  <div class="tag-row">
                    <NTag size="small" :type="autoSwitchSummary.enabled ? 'success' : 'default'" :bordered="false">
                      {{ autoSwitchSummary.enabled ? "已启用" : "已禁用" }}
                    </NTag>
                    <NTag v-if="autoSwitchSummary.locked" size="small" type="warning" :bordered="false">
                      手动锁定剩余：{{ autoSwitchSummary.lockText }}
                    </NTag>
                    <span class="muted">
                      前台：{{ autoSwitchSummary.foregroundText }} · 命中：{{ autoSwitchSummary.matchedText }}
                    </span>
                  </div>
                  <NButton
                    v-if="autoSwitchSummary.locked"
                    size="tiny"
                    type="warning"
                    secondary
                    :loading="busy"
                    @click="unlockAutoSwitch"
                  >
                    解除锁定
                  </NButton>
                </div>
                <p class="muted" style="margin: 0 0 12px">
                  为当前方案设置进程名规则。优先级：手动锁定 &gt; 指定应用规则 &gt; 默认方案；自动切换不会抢焦点，也不会改变总开关或急停状态。
                </p>
                <div class="field-block">
                  <div class="field-label">进程名 / 通配模式</div>
                  <NInput
                    v-model:value="ruleProcessNamesInput"
                    type="textarea"
                    :autosize="{ minRows: 2, maxRows: 4 }"
                    placeholder="每行一个，例如：yuanshen.exe&#10;game*.exe"
                  />
                  <div class="muted" style="margin-top: 4px">
                    大小写不敏感，支持 * 和 ? 通配符，可用 || 分隔多个。
                  </div>
                </div>
                <div class="field-block">
                  <div class="field-label">排除路径子串（可选）</div>
                  <NInput
                    v-model:value="ruleExcludePathsInput"
                    type="textarea"
                    :autosize="{ minRows: 2, maxRows: 4 }"
                    placeholder="例如：D:\SteamLibrary"
                  />
                  <div class="muted" style="margin-top: 4px">
                    前台程序完整路径包含任一子串时不匹配本方案。
                  </div>
                </div>
                <div class="btn-row">
                  <NButton size="small" type="primary" secondary :loading="busy" @click="saveAutoSwitchRule">
                    保存规则
                  </NButton>
                  <span class="muted">保存后立即重新评估当前前台应用。</span>
                </div>
              </NCollapseItem>

              <NCollapseItem name="hotkeys" title="方案切换热键">
                <div class="subcard">
                  <div class="kv-row" style="margin-bottom: 8px">
                    <span class="kv-key">上一套 / 下一套</span>
                    <span class="kv-val">
                      <span class="kbd-badge">{{ hotkeyComboLabel(engineStore.settings?.hotkeys.prevProfile) }}</span>
                      <span class="kbd-badge" style="margin-left: 4px">{{ hotkeyComboLabel(engineStore.settings?.hotkeys.nextProfile) }}</span>
                    </span>
                  </div>
                  <div class="kv-row" style="margin-bottom: 10px">
                    <span class="kv-key">直达方案 1～3</span>
                    <span class="kv-val">
                      <span class="kbd-badge">{{ hotkeyComboLabel(engineStore.settings?.hotkeys.directProfiles[0]) }}</span>
                      <span class="kbd-badge" style="margin-left: 4px">{{ hotkeyComboLabel(engineStore.settings?.hotkeys.directProfiles[1]) }}</span>
                      <span class="kbd-badge" style="margin-left: 4px">{{ hotkeyComboLabel(engineStore.settings?.hotkeys.directProfiles[2]) }}</span>
                    </span>
                  </div>
                  <NButton size="tiny" quaternary type="primary" @click="router.push('/settings')">
                    前往设置修改热键 →
                  </NButton>
                </div>
              </NCollapseItem>
            </NCollapse>
          </section>
        </div>
      </section>

      <div v-else class="pane">
        <div class="pane-body muted">暂无方案数据，请确认后端连接后重试。</div>
      </div>
    </div>

    <!-- 新建方案弹窗 -->
    <NModal
      :show="createModalOpen"
      preset="card"
      title="新建方案"
      style="width: 420px"
      @update:show="(v: boolean) => (createModalOpen = v)"
    >
      <div class="stack" style="gap: 12px">
        <div>
          <div class="field-label">方案名称（留空自动命名，重名自动加序号）</div>
          <NInput
            v-model:value="createName"
            placeholder="例如：修图软件方案"
            @keyup.enter="createProfileSubmit"
          />
        </div>
        <label class="small-text" style="display: flex; align-items: center; gap: 8px; cursor: pointer">
          <input
            type="checkbox"
            :checked="createCopySelected"
            @change="createCopySelected = ($event.target as HTMLInputElement).checked"
          />
          复制当前选中方案「{{ viewedProfile?.name }}」的绑定（生成新绑定 UUID，共享宏本体）
        </label>
        <div class="btn-row" style="justify-content: flex-end">
          <NButton secondary @click="createModalOpen = false">取消</NButton>
          <NButton type="primary" :loading="busy" @click="createProfileSubmit">创建</NButton>
        </div>
      </div>
    </NModal>

    <!-- 重命名与备注弹窗 -->
    <NModal
      :show="renameModalOpen"
      preset="card"
      title="编辑方案资料"
      style="width: 420px"
      @update:show="(v: boolean) => (renameModalOpen = v)"
    >
      <div class="stack" style="gap: 12px">
        <div>
          <div class="field-label">方案名称</div>
          <NInput v-model:value="renameModalName" placeholder="方案名称" />
        </div>
        <div>
          <div class="field-label">备注</div>
          <NInput v-model:value="renameModalNotes" type="textarea" placeholder="用途说明（可选）" />
        </div>
        <div class="btn-row" style="justify-content: flex-end">
          <NButton secondary @click="renameModalOpen = false">取消</NButton>
          <NButton
            type="primary"
            :loading="busy"
            @click="saveRename(renameModalName, renameModalNotes)"
          >
            保存
          </NButton>
        </div>
      </div>
    </NModal>

    <HotkeyCaptureModal
      :show="captureHotkeyOpen"
      title="捕获要添加的键盘热键"
      :initial="null"
      :allow-clear="false"
      @update:show="(v: boolean) => (captureHotkeyOpen = v)"
      @confirm="onKeyboardCaptured"
    />

    <!-- 阶段 4：新建/编辑按住临时层 -->
    <NModal
      :show="layerEditorOpen"
      preset="card"
      :title="editingLayer ? `编辑临时层（${viewedProfile?.name ?? ''}）` : `新建临时层（${viewedProfile?.name ?? ''}）`"
      style="width: 460px; max-width: 94vw"
      :mask-closable="false"
      @update:show="(v: boolean) => !v && (layerEditorOpen = false)"
    >
      <div class="stack" style="gap: 12px">
        <div>
          <div class="field-label">层名称（1～40 字符）</div>
          <NInput
            v-model:value="layerFormName"
            placeholder="例如：Fn 层 / 修图层"
            @keyup.enter="submitLayerForm"
          />
        </div>
        <div>
          <div class="field-label">层触发键（按住生效，仅支持鼠标中键/X1/X2）</div>
          <NRadioGroup v-model:value="layerFormHold">
            <NRadio v-for="b in LAYER_HOLD_BUTTONS" :key="b" :value="b">
              {{ LAYER_HOLD_BUTTON_LABELS[b] }}
            </NRadio>
          </NRadioGroup>
        </div>
        <NAlert v-if="layerFormError" type="error" :bordered="false">{{ layerFormError }}</NAlert>
        <NAlert type="info" :bordered="false">
          层触发键会被始终拦截（不传给系统）并成对释放；同一时间仅一层生效，已有层按住时再按另一层触发键会被忽略。层触发键不可与基础绑定、其他层触发键或任意层内绑定重复。
        </NAlert>
        <div class="btn-row" style="justify-content: flex-end">
          <NButton secondary @click="layerEditorOpen = false">取消</NButton>
          <NButton type="primary" :loading="layerFormSubmitting" @click="submitLayerForm">
            保存
          </NButton>
        </div>
      </div>
    </NModal>

    <BindingEditorModal
      :show="bindingEditorOpen"
      :profile="viewedProfile"
      :binding="editingBinding"
      :preset-trigger="presetTrigger"
      :layer="bindingLayerScope"
      @update:show="(v: boolean) => (bindingEditorOpen = v)"
    />
  </div>
</template>
