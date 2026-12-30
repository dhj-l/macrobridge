<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { NButton, NSwitch, NTag, useMessage } from "naive-ui";
import {
  EVENT_NAMES,
  invokeCommand,
  listenEvent,
  toApiError,
  type Binding,
  type MacroSummaryDto,
  type PhysicalMouseButton,
  type Profile,
} from "../api";
import { useEngineStore } from "../stores/engine";
import { PLAYBACK_MODE_LABELS } from "../utils/labels";
import {
  KEY_FLASH_BUTTONS,
  KeyFlashController,
  applyKeyFlashEvent,
  createEmptyKeyFlashSnapshot,
  createKeyFlashLifecycle,
  keyFlashButtonLabel,
  type KeyFlashButton,
  type KeyFlashEventLike,
  type KeyFlashLifecycle,
  type KeyFlashSnapshot,
} from "../utils/keyFlash";
import {
  createMasterPauseCoordinator,
  createMouseIdentificationController,
} from "../utils/mouseIdentification";

const props = defineProps<{
  profile: Profile | null;
  macros: MacroSummaryDto[];
}>();

const emit = defineEmits<{
  configure: [button: PhysicalMouseButton];
  "flash-card": [button: KeyFlashButton, active: boolean];
  "ident-mode": [active: boolean];
}>();

const engineStore = useEngineStore();
const message = useMessage();

const enabled = ref(true);
const identEnabled = ref(true);
const identPausedByFocus = ref(false);
const identNotice = ref("");
const state = ref<KeyFlashSnapshot>(createEmptyKeyFlashSnapshot());
const lastPressed = ref<KeyFlashButton | null>(null);
const hovered = ref<KeyFlashButton | null>(null);
const pausingMaster = ref(false);
const pausedForRecognition = ref(false);

const controller = new KeyFlashController({
  onChange: (snapshot, changedButtons) => {
    const prevHighlighted = state.value.highlighted;
    state.value = snapshot;
    for (const button of changedButtons) {
      if (prevHighlighted[button] !== snapshot.highlighted[button]) {
        emit("flash-card", button, snapshot.highlighted[button]);
      }
    }
  },
});

let lifecycle: KeyFlashLifecycle | null = null;

function ensureLifecycle(): KeyFlashLifecycle {
  if (!lifecycle) {
    lifecycle = createKeyFlashLifecycle({
      listen: (handler) =>
        listenEvent(EVENT_NAMES.keyFlash, (ev) => handler(ev as KeyFlashEventLike)),
      setEnabled: (on) => invokeCommand("set_key_flash_enabled", { enabled: on }),
      onEvent: (ev) => {
        const result = applyKeyFlashEvent(controller, ev);
        if (result.handled && result.isDown && result.button) {
          lastPressed.value = result.button;
        }
      },
      onError: (e) => {
        const err = toApiError(e);
        message.error(`鼠标按键位置高亮开关失败：${err.message}（${err.code}）`);
      },
    });
  }
  return lifecycle;
}

async function startSession(): Promise<void> {
  await ensureLifecycle().start();
}

async function stopSession(): Promise<void> {
  if (lifecycle) await lifecycle.stop();
  const prev = state.value.highlighted;
  controller.reset();
  const snap = controller.snapshot();
  state.value = snap;
  for (const button of KEY_FLASH_BUTTONS) {
    if (prev[button] && !snap.highlighted[button]) {
      emit("flash-card", button, false);
    }
  }
}

// ===== 按键识别模式（默认开启；仅主窗口前台且停留本页时生效；失焦/切应用立即停止） =====
const windowFocused = ref(true);
const documentVisible = ref(true);

const identController = createMouseIdentificationController({
  setEnabled: (on) =>
    invokeCommand("set_mouse_identification_mode", { enabled: on }),
  onError: (e) => {
    const err = toApiError(e);
    message.error(`鼠标按键识别模式开关失败：${err.message}（${err.code}）`);
  },
  onChange: (st) => {
    identEnabled.value = st.userEnabled;
    identPausedByFocus.value = st.paused;
    identNotice.value = st.notice;
    emit("ident-mode", st.active);
  },
});

// 「暂时暂停宏触发以便安全识别」按钮：本次总开关关闭不视为外部切换，成功后立即重新声明识别模式。
const masterPauseCoordinator = createMasterPauseCoordinator({
  setMasterEnabled: (enabled) => engineStore.setMasterEnabled(enabled),
  reassertIdentification: () => identController.reassert(),
});

function handleWindowBlur(): void {
  windowFocused.value = false;
  identController.setWindowForeground(windowFocused.value, documentVisible.value);
}

function handleWindowFocus(): void {
  windowFocused.value = true;
  identController.setWindowForeground(windowFocused.value, documentVisible.value);
}

function handleVisibilityChange(): void {
  const visible =
    typeof document === "undefined" ? true : document.visibilityState !== "hidden";
  if (visible === documentVisible.value) return;
  documentVisible.value = visible;
  identController.setWindowForeground(windowFocused.value, documentVisible.value);
}

watch(
  enabled,
  (on) => {
    if (on) void startSession();
    else void stopSession();
    void identController.setPageEnabled(on);
  },
  { flush: "sync" },
);

watch(
  identEnabled,
  (on) => {
    void identController.setUserEnabled(on);
  },
  { flush: "sync" },
);

// 外部自动关闭（热键/托盘/界面切方案、总开关切换、急停）：关闭开关并停止心跳，绝不自动重开。
watch(
  () => engineStore.profileChangeSeq,
  (next, prev) => {
    if (next !== prev) identController.notifyProfileChanged();
  },
  { flush: "sync" },
);

watch(
  () => engineStore.engineStatus?.activeProfileId,
  (next, prev) => {
    if (prev !== undefined && next !== prev) identController.notifyProfileChanged();
  },
  { flush: "sync" },
);

watch(
  () => engineStore.engineStatus?.masterEnabled,
  (next, prev) => {
    if (next === undefined) return;
    // 安全识别按钮发起的总开关关闭不触发外部关闭；其他来源（顶栏/托盘/热键/急停）照旧关闭识别。
    if (!masterPauseCoordinator.shouldPropagateMasterChange(next, prev)) return;
    identController.notifyMasterChanged();
  },
  { flush: "sync" },
);

watch(
  () => engineStore.engineStatus?.emergencyStopped,
  (next, prev) => {
    if (prev !== undefined && next && !prev) identController.notifyEmergencyStopped();
  },
  { flush: "sync" },
);

onMounted(() => {
  window.addEventListener("blur", handleWindowBlur);
  window.addEventListener("focus", handleWindowFocus);
  document.addEventListener("visibilitychange", handleVisibilityChange);
  windowFocused.value = true;
  documentVisible.value =
    typeof document === "undefined" ? true : document.visibilityState !== "hidden";
  identController.setWindowForeground(windowFocused.value, documentVisible.value);
  if (enabled.value) void startSession();
  void identController.setPageEnabled(enabled.value);
});

onBeforeUnmount(() => {
  window.removeEventListener("blur", handleWindowBlur);
  window.removeEventListener("focus", handleWindowFocus);
  document.removeEventListener("visibilitychange", handleVisibilityChange);
  // 离开页面/卸载时兜底关闭识别模式并清理心跳定时器（后端重复关闭幂等）。
  void identController.dispose();
  void stopSession();
  controller.dispose();
});

function bindingFor(button: PhysicalMouseButton): Binding | null {
  const profile = props.profile;
  if (!profile) return null;
  return (
    profile.bindings.find(
      (b) => b.trigger.type === "mouse_button" && b.trigger.button === button,
    ) ?? null
  );
}

const slotBindings = computed<Record<KeyFlashButton, Binding | null>>(() => ({
  Left: bindingFor("Left"),
  Right: bindingFor("Right"),
  Middle: bindingFor("Middle"),
  X1: bindingFor("X1"),
  X2: bindingFor("X2"),
}));

const boundCount = computed(
  () => KEY_FLASH_BUTTONS.filter((b) => Boolean(slotBindings.value[b])).length,
);

function macroName(id: string | null | undefined): string {
  if (!id) return "未分配";
  const found = props.macros.find((m) => m.id === id);
  return found ? found.name : `未知宏（${id.slice(0, 8)}…）`;
}

function bindingMacroSummary(b: Binding): string {
  if (b.mode === "pressReleasePair") {
    return `按下：${macroName(b.onPressMacroId)} / 松开：${macroName(b.onReleaseMacroId)}`;
  }
  return macroName(b.macroId);
}

const boundList = computed(() =>
  KEY_FLASH_BUTTONS.filter((b) => Boolean(slotBindings.value[b])).map((button) => {
    const b = slotBindings.value[button]!;
    return {
      button,
      summary: `${bindingMacroSummary(b)} · ${PLAYBACK_MODE_LABELS[b.mode]}`,
    };
  }),
);

const infoButton = computed<KeyFlashButton | null>(
  () => hovered.value ?? lastPressed.value ?? null,
);

const infoBinding = computed<Binding | null>(() =>
  infoButton.value ? slotBindings.value[infoButton.value] : null,
);

const masterOn = computed(
  () =>
    engineStore.engineStatus?.masterEnabled ??
    engineStore.profilesMasterEnabled ??
    false,
);

watch(masterOn, (on) => {
  if (on) pausedForRecognition.value = false;
});

async function pauseMasterForRecognition(): Promise<void> {
  if (pausingMaster.value) return;
  pausingMaster.value = true;
  try {
    // 内部标记 → 关闭总开关 → 立即重新声明识别模式并重置心跳；失败会自动复位标记。
    await masterPauseCoordinator.pauseForRecognition();
    pausedForRecognition.value = true;
    message.info(
      "已暂时关闭宏触发总开关以便安全识别；识别模式保持开启，识别完需要手动重新开启宏总开关。",
    );
  } catch (e) {
    const err = toApiError(e);
    message.error(`关闭宏触发总开关失败：${err.message}（${err.code}）`);
  } finally {
    pausingMaster.value = false;
  }
}

function slotClasses(button: KeyFlashButton): Record<string, boolean> {
  return {
    "is-bound": Boolean(slotBindings.value[button]),
    "is-highlighted": state.value.highlighted[button],
    "is-pressed": state.value.pressed[button],
    "is-hovered": hovered.value === button,
  };
}

function onSlotClick(button: PhysicalMouseButton): void {
  emit("configure", button);
}
</script>

<template>
  <section class="mkf-card" aria-label="鼠标按键位置指示">
    <div class="mkf-header">
      <div>
        <h3 class="mkf-title">鼠标按键位置指示</h3>
        <p class="mkf-subtitle">直接按一下你鼠标上的按键，对应位置就会亮起来</p>
      </div>
      <div class="mkf-header-controls">
        <span class="mkf-switch-label">实时高亮</span>
        <NSwitch v-model:value="enabled" size="small" />
      </div>
    </div>

    <div class="mkf-ident-row">
      <div class="mkf-ident-text">
        <span class="mkf-ident-label">屏蔽鼠标默认行为（仅识别按键，不触发宏）</span>
        <span class="mkf-ident-hint">
          仅当 MacroBridge 窗口在前台且停留在本页时屏蔽右键 / 中键 / X1 / X2 的默认行为：不弹右键菜单、不触发浏览器前进后退或中键滚动，也绝不会触发已绑定的宏；切到其他应用、窗口失焦或最小化会自动恢复正常；左键保持正常方便点界面。
        </span>
      </div>
      <NSwitch
        :value="identEnabled"
        :disabled="!enabled"
        size="small"
        @update:value="(v: boolean) => (identEnabled = v)"
      />
    </div>

    <div v-if="!enabled" class="mkf-disabled-note">
      实时高亮已关闭：已停止接收物理按键事件并联动关闭「屏蔽鼠标默认行为」；重新开启后继续显示并恢复识别保护。
    </div>
    <div v-else-if="identNotice" class="mkf-ident-note">{{ identNotice }}</div>
    <div v-else-if="identEnabled && identPausedByFocus" class="mkf-ident-note">
      窗口当前不在前台：按键识别屏蔽已暂停，回到本窗口后会自动恢复（无需手动重新开关）。
    </div>

    <div class="mkf-body">
      <div class="mkf-svg-wrap">
        <svg
          class="mkf-svg"
          viewBox="0 0 620 340"
          role="img"
          aria-label="鼠标按键位置示意图（顶视图与侧视图）"
          xmlns="http://www.w3.org/2000/svg"
        >
          <!-- ===== 顶视图：左键 / 中键（滚轮） / 右键 ===== -->
          <path
            class="mkf-body-shape"
            d="M 165 40 C 205 40 235 78 238 140 C 240 168 240 192 238 216 C 232 256 202 286 165 286 C 128 286 98 256 92 216 C 90 192 90 168 92 140 C 95 78 125 40 165 40 Z"
          />

          <g
            class="mkf-slot"
            :class="slotClasses('Left')"
            data-button="Left"
            role="button"
            tabindex="0"
            @click="onSlotClick('Left')"
            @keydown.enter.prevent="onSlotClick('Left')"
            @mouseenter="hovered = 'Left'"
            @mouseleave="hovered = null"
          >
            <path class="mkf-shape" d="M 96 148 L 96 86 Q 100 46 162 43 L 162 148 Z" />
            <rect class="mkf-hit" x="94" y="46" width="68" height="104" />
            <text class="mkf-text-main" x="129" y="88" text-anchor="middle" font-size="16">左键</text>
            <text class="mkf-text-sub" x="129" y="105" text-anchor="middle" font-size="11.5">Left</text>
            <template v-if="slotBindings.Left">
              <rect class="mkf-badge-bg" x="106" y="115" width="46" height="19" rx="9.5" />
              <text class="mkf-badge-text" x="129" y="128.5" text-anchor="middle" font-size="12">已绑</text>
            </template>
            <text v-else class="mkf-text-sub" x="129" y="129" text-anchor="middle" font-size="12.5">未绑定</text>
          </g>

          <g
            class="mkf-slot"
            :class="slotClasses('Right')"
            data-button="Right"
            role="button"
            tabindex="0"
            @click="onSlotClick('Right')"
            @keydown.enter.prevent="onSlotClick('Right')"
            @mouseenter="hovered = 'Right'"
            @mouseleave="hovered = null"
          >
            <path class="mkf-shape" d="M 234 148 L 234 86 Q 230 46 168 43 L 168 148 Z" />
            <rect class="mkf-hit" x="168" y="46" width="68" height="104" />
            <text class="mkf-text-main" x="201" y="88" text-anchor="middle" font-size="16">右键</text>
            <text class="mkf-text-sub" x="201" y="105" text-anchor="middle" font-size="11.5">Right</text>
            <template v-if="slotBindings.Right">
              <rect class="mkf-badge-bg" x="178" y="115" width="46" height="19" rx="9.5" />
              <text class="mkf-badge-text" x="201" y="128.5" text-anchor="middle" font-size="12">已绑</text>
            </template>
            <text v-else class="mkf-text-sub" x="201" y="129" text-anchor="middle" font-size="12.5">未绑定</text>
          </g>

          <g
            class="mkf-slot"
            :class="slotClasses('Middle')"
            data-button="Middle"
            role="button"
            tabindex="0"
            @click="onSlotClick('Middle')"
            @keydown.enter.prevent="onSlotClick('Middle')"
            @mouseenter="hovered = 'Middle'"
            @mouseleave="hovered = null"
          >
            <rect class="mkf-shape" x="147" y="46" width="36" height="78" rx="18" />
            <rect class="mkf-hit" x="139" y="44" width="52" height="82" />
            <line class="mkf-wheel-line" x1="157" y1="58" x2="173" y2="58" />
            <line class="mkf-wheel-line" x1="157" y1="64" x2="173" y2="64" />
            <text class="mkf-text-main" x="165" y="85" text-anchor="middle" font-size="13.5">中键</text>
            <template v-if="slotBindings.Middle">
              <rect class="mkf-badge-bg" x="147" y="92" width="36" height="17" rx="8.5" />
              <text class="mkf-badge-text" x="165" y="104.5" text-anchor="middle" font-size="10.5">已绑</text>
            </template>
            <text v-else class="mkf-text-sub" x="165" y="104" text-anchor="middle" font-size="10.5">未绑定</text>
          </g>

          <text class="mkf-caption" x="165" y="314" text-anchor="middle">顶视图（前部朝上）</text>

          <!-- ===== 侧视图：X1 后退（靠后） / X2 前进（靠前） ===== -->
          <text class="mkf-caption-strong" x="452" y="28" text-anchor="middle">侧视图（侧键放大标注）</text>
          <path
            class="mkf-body-shape"
            d="M 330 250 C 328 196 342 154 380 134 C 424 112 500 110 542 136 C 570 153 584 188 582 222 C 581 238 570 250 552 250 Z"
          />
          <text class="mkf-caption" x="328" y="272" text-anchor="start">后端（手心）</text>
          <text class="mkf-caption" x="588" y="272" text-anchor="end">前端（左右键 / 滚轮）→</text>

          <g
            class="mkf-slot"
            :class="slotClasses('X1')"
            data-button="X1"
            role="button"
            tabindex="0"
            @click="onSlotClick('X1')"
            @keydown.enter.prevent="onSlotClick('X1')"
            @mouseenter="hovered = 'X1'"
            @mouseleave="hovered = null"
          >
            <rect class="mkf-shape" x="384" y="152" width="72" height="46" rx="10" />
            <rect class="mkf-hit" x="380" y="148" width="80" height="54" />
            <text class="mkf-text-main" x="302" y="62" text-anchor="start" font-size="15">X1 后退侧键</text>
            <text class="mkf-text-sub" x="302" y="80" text-anchor="start" font-size="12">（靠后 · 手心侧）</text>
            <template v-if="slotBindings.X1">
              <rect class="mkf-badge-bg" x="302" y="88" width="46" height="19" rx="9.5" />
              <text class="mkf-badge-text" x="325" y="101.5" text-anchor="middle" font-size="11.5">已绑</text>
            </template>
            <text v-else class="mkf-text-sub" x="302" y="102" text-anchor="start" font-size="12">未绑定</text>
            <line class="mkf-leader" x1="360" y1="110" x2="410" y2="150" />
            <text class="mkf-text-main" x="420" y="182" text-anchor="middle" font-size="14">X1</text>
          </g>

          <g
            class="mkf-slot"
            :class="slotClasses('X2')"
            data-button="X2"
            role="button"
            tabindex="0"
            @click="onSlotClick('X2')"
            @keydown.enter.prevent="onSlotClick('X2')"
            @mouseenter="hovered = 'X2'"
            @mouseleave="hovered = null"
          >
            <rect class="mkf-shape" x="472" y="152" width="72" height="46" rx="10" />
            <rect class="mkf-hit" x="468" y="148" width="80" height="54" />
            <text class="mkf-text-main" x="472" y="62" text-anchor="start" font-size="15">X2 前进侧键</text>
            <text class="mkf-text-sub" x="472" y="80" text-anchor="start" font-size="12">（靠前 · 滚轮侧）</text>
            <template v-if="slotBindings.X2">
              <rect class="mkf-badge-bg" x="472" y="88" width="46" height="19" rx="9.5" />
              <text class="mkf-badge-text" x="495" y="101.5" text-anchor="middle" font-size="11.5">已绑</text>
            </template>
            <text v-else class="mkf-text-sub" x="472" y="102" text-anchor="start" font-size="12">未绑定</text>
            <line class="mkf-leader" x1="520" y1="110" x2="508" y2="150" />
            <text class="mkf-text-main" x="508" y="182" text-anchor="middle" font-size="14">X2</text>
          </g>
        </svg>
      </div>

      <aside class="mkf-side">
        <div class="mkf-last small-text">
          最近按下：<strong>{{ lastPressed ? keyFlashButtonLabel(lastPressed) : "暂无" }}</strong>
        </div>

        <div class="mkf-info-panel">
          <template v-if="infoButton">
            <div class="mkf-info-title">{{ keyFlashButtonLabel(infoButton) }}</div>
            <template v-if="infoBinding">
              <div class="kv-row">
                <span class="kv-key">状态</span>
                <span class="kv-val">
                  <NTag size="tiny" type="success" :bordered="false">已绑定</NTag>
                </span>
              </div>
              <div class="kv-row">
                <span class="kv-key">宏名称</span>
                <span class="kv-val">{{ bindingMacroSummary(infoBinding) }}</span>
              </div>
              <div class="kv-row">
                <span class="kv-key">播放模式</span>
                <span class="kv-val">{{ PLAYBACK_MODE_LABELS[infoBinding.mode] }}</span>
              </div>
              <div class="kv-row">
                <span class="kv-key">是否拦截原键</span>
                <span class="kv-val">
                  <NTag size="tiny" :type="infoBinding.blockOriginal ? 'warning' : 'default'" :bordered="false">
                    {{ infoBinding.blockOriginal ? "拦截原键" : "放行原键" }}
                  </NTag>
                </span>
              </div>
            </template>
            <template v-else>
              <div class="kv-row">
                <span class="kv-key">状态</span>
                <span class="kv-val">未绑定</span>
              </div>
              <div class="muted small-text" style="margin-top: 6px">
                点击图上该位置可直接打开绑定配置。
              </div>
            </template>
          </template>
          <template v-else>
            <div class="muted small-text">
              将鼠标悬停或点击图上任意位置查看绑定详情（当前方案已绑定 {{ boundCount }}/5 个位置）。
            </div>
            <div v-for="item in boundList" :key="item.button" class="small-text" style="margin-top: 4px">
              <strong>{{ keyFlashButtonLabel(item.button) }}</strong>：{{ item.summary }}
            </div>
            <div v-if="boundList.length === 0" class="muted small-text" style="margin-top: 4px">
              当前方案尚未绑定任何鼠标按键。
            </div>
          </template>
        </div>

        <div class="mkf-hints small-text muted">
          <div>· 滚轮、键盘按键与鼠标移动不在 5 个标准槽位内，不会点亮图示位置。</div>
          <div>· 只响应真实物理鼠标按键；宏自身模拟点击与第三方注入默认忽略。</div>
          <div>· 宏软件在后台时按鼠标同样会高亮（底层为全局低级鼠标钩子）。</div>
          <div v-if="identEnabled">
            · 识别模式已开启（仅本窗口在前台且停留在本页时生效）：右键 / 中键 / X1 / X2 只高亮，不传给系统也不触发宏；切到其他应用会自动恢复默认行为；左键保持正常方便点界面。离开本页或超过 20 秒未续期会自动恢复，切换方案/总开关后会关闭识别模式需手动重新开启。
          </div>
          <div v-else>
            · 旁路观察，不改变宏是否执行：顶栏宏触发总开关为「启用」时，按下已绑定按键仍会正常触发宏。
          </div>
          <div>· 点击图上位置可直接打开绑定配置；已有绑定时进入编辑。</div>
        </div>

        <div class="mkf-master-row">
          <NButton
            size="tiny"
            secondary
            type="warning"
            :disabled="!masterOn || pausingMaster"
            :loading="pausingMaster"
            @click="pauseMasterForRecognition"
          >
            暂时暂停宏触发以便安全识别
          </NButton>
          <span v-if="!masterOn" class="muted small-text">宏触发总开关当前已关闭，可安全识别。</span>
          <span v-else-if="pausedForRecognition" class="muted small-text">
            识别完需要手动重新开启宏总开关。
          </span>
        </div>
      </aside>
    </div>
  </section>
</template>

<style scoped>
.mkf-card {
  margin-bottom: 12px;
  padding: 12px 14px;
  border: 1px solid #bfdbfe;
  border-radius: 10px;
  background: linear-gradient(180deg, #eff6ff 0%, #ffffff 55%);
}

.mkf-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 8px;
}

.mkf-title {
  margin: 0;
  font-size: 14px;
  font-weight: 700;
  color: #0f172a;
}

.mkf-subtitle {
  margin: 3px 0 0;
  font-size: 12px;
  color: #64748b;
}

.mkf-header-controls {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.mkf-switch-label {
  font-size: 12px;
  color: #475569;
}

.mkf-ident-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
  margin-bottom: 8px;
  padding: 8px 10px;
  border: 1px solid #bae6fd;
  border-radius: 8px;
  background: #f0f9ff;
}

.mkf-ident-text {
  flex: 1 1 260px;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.mkf-ident-label {
  font-size: 12.5px;
  font-weight: 600;
  color: #0c4a6e;
}

.mkf-ident-hint {
  font-size: 11.5px;
  line-height: 1.5;
  color: #475569;
}

.mkf-disabled-note {
  margin-bottom: 8px;
  padding: 6px 10px;
  border-radius: 6px;
  background: #f1f5f9;
  color: #64748b;
  font-size: 12px;
}

.mkf-ident-note {
  margin-bottom: 8px;
  padding: 6px 10px;
  border-radius: 6px;
  background: #fef3c7;
  color: #92400e;
  font-size: 12px;
}

.mkf-body {
  display: flex;
  align-items: flex-start;
  gap: 14px;
  flex-wrap: wrap;
}

.mkf-svg-wrap {
  flex: 1 1 380px;
  min-width: 0;
  max-width: 620px;
}

.mkf-svg {
  display: block;
  width: 100%;
  height: auto;
  user-select: none;
}

.mkf-body-shape {
  fill: #f8fafc;
  stroke: #cbd5e1;
  stroke-width: 1.4;
}

.mkf-slot {
  cursor: pointer;
  outline: none;
}

.mkf-hit {
  fill: transparent;
  stroke: none;
  pointer-events: all;
}

.mkf-shape {
  fill: #f1f5f9;
  stroke: #94a3b8;
  stroke-width: 1.6;
  stroke-dasharray: 5 4;
  transition:
    fill 140ms ease,
    stroke 140ms ease,
    filter 140ms ease,
    transform 110ms ease;
  transform-box: fill-box;
  transform-origin: center;
}

.mkf-slot.is-bound .mkf-shape {
  fill: #dbeafe;
  stroke: #2563eb;
  stroke-width: 2;
  stroke-dasharray: none;
}

.mkf-slot.is-hovered .mkf-shape {
  stroke: #3b82f6;
  filter: drop-shadow(0 0 4px rgba(59, 130, 246, 0.35));
}

.mkf-slot.is-highlighted .mkf-shape {
  fill: #3b82f6;
  stroke: #1d4ed8;
  stroke-width: 2.4;
  stroke-dasharray: none;
  filter: drop-shadow(0 0 10px rgba(37, 99, 235, 0.75));
}

.mkf-slot.is-pressed .mkf-shape {
  fill: #2563eb;
  transform: scale(0.97) translateY(1px);
}

.mkf-text-main {
  fill: #0f172a;
  font-weight: 600;
  pointer-events: none;
}

.mkf-text-sub {
  fill: #64748b;
  pointer-events: none;
}

.mkf-badge-bg {
  fill: #2563eb;
  pointer-events: none;
}

.mkf-badge-text {
  fill: #ffffff;
  font-weight: 600;
  pointer-events: none;
}

.mkf-slot.is-highlighted .mkf-text-main {
  fill: #ffffff;
}

.mkf-slot.is-highlighted .mkf-text-sub {
  fill: #dbeafe;
}

.mkf-slot.is-highlighted .mkf-badge-bg {
  fill: #ffffff;
}

.mkf-slot.is-highlighted .mkf-badge-text {
  fill: #1d4ed8;
}

.mkf-wheel-line {
  stroke: #94a3b8;
  stroke-width: 1.4;
  stroke-linecap: round;
  pointer-events: none;
}

.mkf-slot.is-highlighted .mkf-wheel-line {
  stroke: #dbeafe;
}

.mkf-leader {
  stroke: #94a3b8;
  stroke-width: 1.2;
  stroke-dasharray: 3 3;
  pointer-events: none;
}

.mkf-caption {
  fill: #94a3b8;
  font-size: 11.5px;
}

.mkf-caption-strong {
  fill: #64748b;
  font-size: 12px;
  font-weight: 600;
}

.mkf-side {
  flex: 1 1 210px;
  min-width: 200px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.mkf-last {
  padding: 6px 10px;
  border-radius: 8px;
  background: #eff6ff;
  border: 1px solid #bfdbfe;
  color: #1e3a8a;
}

.mkf-info-panel {
  padding: 8px 10px;
  border-radius: 8px;
  background: #ffffff;
  border: 1px solid #e2e8f0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.mkf-info-title {
  font-size: 13px;
  font-weight: 700;
  color: #0f172a;
  margin-bottom: 2px;
}

.mkf-hints {
  display: flex;
  flex-direction: column;
  gap: 2px;
  line-height: 1.55;
}

.mkf-master-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
</style>
