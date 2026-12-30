<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref, watch } from "vue";
import {
  NAlert,
  NButton,
  NInputNumber,
  NModal,
  NRadio,
  NRadioGroup,
  NSelect,
  NSwitch,
  useDialog,
  useMessage,
} from "naive-ui";
import {
  invokeCommand,
  toApiError,
  type Binding,
  type HotkeyCombo,
  type PhysicalMouseButton,
  type PlaybackMode,
  type Profile,
  type ProfileLayer,
  type RetriggerPolicy,
  type TriggerSpec,
} from "../api";
import { useEngineStore } from "../stores/engine";
import {
  assembleBinding,
  defaultBlockOriginalForHotkey,
  defaultBlockOriginalForMouse,
  hasAnyModifier,
  isFunctionLikeKey,
  validateBindingDraft,
  type BindingFormState,
} from "../utils/bindingRules";
import { bindingConflictListForScope, defaultLayerBindingButton } from "../utils/layers";
import {
  PLAYBACK_MODE_DESCRIPTIONS,
  PLAYBACK_MODE_LABELS,
  PLAYBACK_MODE_SHORT_LABELS,
  RETRIGGER_POLICY_LABELS,
  hotkeyComboLabel,
} from "../utils/labels";
import { extractDiagnostics } from "../utils/diagnostics";
import {
  estimateProgramDurationMs,
  HOLD_REPEAT_WARNING_THRESHOLD_MS,
} from "../utils/macroDuration";
import HotkeyCaptureModal from "./HotkeyCaptureModal.vue";
import DiagnosticList from "./DiagnosticList.vue";

const props = defineProps<{
  show: boolean;
  profile: Profile | null;
  binding: Binding | null;
  presetTrigger?: TriggerSpec | null;
  /** 阶段 4：非空表示编辑该按住临时层（Fn 层）内的绑定，否则为基础层绑定。 */
  layer?: ProfileLayer | null;
}>();

const emit = defineEmits<{
  "update:show": [value: boolean];
  saved: [];
}>();

const engineStore = useEngineStore();
const message = useMessage();
const dialog = useDialog();

const form = reactive<BindingFormState>({
  id: "",
  trigger: { type: "mouse_button", button: "X2" },
  mode: "onPress",
  macroId: null,
  onPressMacroId: null,
  onReleaseMacroId: null,
  blockOriginal: true,
  retriggerPolicy: "ignoreIfRunning",
  repeatIntervalMs: 10,
  intervalIncludesBodyDelay: true,
});

const saving = ref(false);
const submitted = ref(false);
const estimatedDurationMs = ref<number | null>(null);
let durationFetchSeq = 0;
let modalAlive = true;
const serverError = ref<{ code: string; message: string; diagnostics: ReturnType<typeof extractDiagnostics> } | null>(null);
const captureVisible = ref(false);
let confirmedPrimaryButton = false;

const macroOptions = computed(() =>
  engineStore.macros.map((m) => ({
    label: `${m.name}（${
      m.executionMode === "luaRuntime"
        ? "Lua 沙箱运行时"
        : m.sourceKind === "xmbc"
          ? "XMBC"
          : m.sourceKind === "ghubLua"
            ? "Lua"
            : m.sourceKind === "recorded"
              ? "按键录制"
              : "手动"
    }）`,
    value: m.id,
  })),
);

const knownMacroIds = computed(() =>
  engineStore.macros.length > 0 ? engineStore.macros.map((m) => m.id) : undefined,
);

const mouseOptions: { label: string; value: PhysicalMouseButton }[] = [
  { label: "X1（后退侧键）", value: "X1" },
  { label: "X2（前进侧键）", value: "X2" },
  { label: "中键 Middle", value: "Middle" },
  { label: "⚠ 左键 Left（防误触）", value: "Left" },
  { label: "⚠ 右键 Right（防误触）", value: "Right" },
];

const retriggerOptions = (Object.keys(RETRIGGER_POLICY_LABELS) as RetriggerPolicy[]).map((k) => ({
  label: RETRIGGER_POLICY_LABELS[k],
  value: k,
}));

const modeOrder: PlaybackMode[] = ["onPress", "holdRepeat", "toggle", "pressReleasePair"];

const triggerKind = computed<"mouse_button" | "keyboard_hotkey">({
  get: () => form.trigger.type,
  set: (val) => {
    if (val === "mouse_button" && form.trigger.type !== "mouse_button") {
      form.trigger = { type: "mouse_button", button: "X2" };
      form.blockOriginal = defaultBlockOriginalForMouse("X2");
    } else if (val === "keyboard_hotkey" && form.trigger.type !== "keyboard_hotkey") {
      const next: TriggerSpec = {
        type: "keyboard_hotkey",
        ctrl: true,
        alt: true,
        shift: false,
        win: false,
        key: { kind: "named", name: "F8" },
      };
      form.trigger = next;
      form.blockOriginal = true;
    }
  },
});

const mouseButtonValue = computed<PhysicalMouseButton>(() =>
  form.trigger.type === "mouse_button" ? form.trigger.button : "X2",
);

const currentHotkeyLabel = computed(() =>
  form.trigger.type === "keyboard_hotkey"
    ? hotkeyComboLabel(form.trigger)
    : "",
);

function onMouseButtonChange(v: unknown) {
  if (typeof v !== "string") return;
  const btn = v as PhysicalMouseButton;
  form.trigger = { type: "mouse_button", button: btn };
  form.blockOriginal = defaultBlockOriginalForMouse(btn);
}

const validation = computed(() =>
  validateBindingDraft(
    form,
    bindingConflictListForScope(props.profile, props.layer ?? null),
    knownMacroIds.value,
  ),
);

const scopeLabel = computed(() =>
  props.layer
    ? `方案「${props.profile?.name ?? ""}」临时层「${props.layer.name}」`
    : `方案「${props.profile?.name ?? ""}」`,
);

const modalTitle = computed(
  () =>
    `${props.binding ? "编辑绑定" : "新建绑定"}（${scopeLabel.value}）`,
);

const visibleErrors = computed(() =>
  submitted.value ? validation.value.errors : [],
);

watch(
  () => props.show,
  (visible) => {
    if (!visible) return;
    submitted.value = false;
    serverError.value = null;
    confirmedPrimaryButton = false;

    const src = props.binding;
    const preset = props.presetTrigger;
    if (src) {
      form.id = src.id;
      form.trigger = JSON.parse(JSON.stringify(src.trigger)) as TriggerSpec;
      form.mode = src.mode;
      form.macroId = src.macroId ?? null;
      form.onPressMacroId = src.onPressMacroId ?? null;
      form.onReleaseMacroId = src.onReleaseMacroId ?? null;
      form.blockOriginal = src.blockOriginal;
      form.retriggerPolicy = src.retriggerPolicy;
      form.repeatIntervalMs = src.repeatIntervalMs ?? 10;
      form.intervalIncludesBodyDelay = src.intervalIncludesBodyDelay ?? true;
    } else {
      form.id = crypto.randomUUID();
      const t: TriggerSpec = preset
        ? (JSON.parse(JSON.stringify(preset)) as TriggerSpec)
        : {
            type: "mouse_button",
            button: props.layer ? defaultLayerBindingButton(props.layer) : "X2",
          };
      form.trigger = t;
      form.mode = "onPress";
      form.macroId = null;
      form.onPressMacroId = null;
      form.onReleaseMacroId = null;
      form.retriggerPolicy = "ignoreIfRunning";
      form.repeatIntervalMs = 10;
      form.intervalIncludesBodyDelay = true;
      if (t.type === "mouse_button") {
        form.blockOriginal = defaultBlockOriginalForMouse(t.button);
      } else {
        form.blockOriginal = defaultBlockOriginalForHotkey(t);
      }
    }
  },
  { immediate: true },
);

// 异步获取所选宏 program 并估算完整执行耗时（带请求序号与卸载保护，防止竞态写回过期结果）。
async function refreshEstimatedDuration(): Promise<void> {
  const id = form.mode === "pressReleasePair" ? null : form.macroId;
  const mySeq = ++durationFetchSeq;
  if (!id) {
    estimatedDurationMs.value = null;
    return;
  }
  try {
    const detail = await invokeCommand("get_macro", { id });
    if (!modalAlive || mySeq !== durationFetchSeq) return;
    estimatedDurationMs.value = estimateProgramDurationMs(detail.program);
  } catch {
    if (!modalAlive || mySeq !== durationFetchSeq) return;
    estimatedDurationMs.value = null;
  }
}

watch(
  () => [props.show, form.mode, form.macroId] as const,
  ([show]) => {
    if (!show) return;
    void refreshEstimatedDuration();
  },
  { immediate: true },
);

const showHoldRepeatDurationWarning = computed(
  () =>
    form.mode === "holdRepeat" &&
    estimatedDurationMs.value !== null &&
    estimatedDurationMs.value > HOLD_REPEAT_WARNING_THRESHOLD_MS,
);

function secondsText(ms: number | null): string {
  return ((ms ?? 0) / 1000).toFixed(1);
}

onBeforeUnmount(() => {
  modalAlive = false;
  durationFetchSeq += 1;
});

function onBlockOriginalUpdate(val: boolean) {
  if (!val) {
    form.blockOriginal = false;
    return;
  }
  const isPrimaryMouse =
    form.trigger.type === "mouse_button" &&
    (form.trigger.button === "Left" || form.trigger.button === "Right");
  if (isPrimaryMouse && !confirmedPrimaryButton) {
    const label = form.trigger.type === "mouse_button" && form.trigger.button === "Left" ? "左键" : "右键";
    dialog.warning({
      title: `确认拦截鼠标${label}的原按键？`,
      content: `开启后，物理鼠标${label}的正常点击将被软件拦截并交给宏处理，不再直接传给系统。若宏配置异常，您的鼠标${label}可能无法正常点击。\n恢复方法：随时点击顶部总开关（关闭即“宏已暂停”）或红色“紧急停止”按钮，即可立即恢复鼠标${label}正常使用。`,
      positiveText: "我已了解风险，确认开启",
      negativeText: "取消",
      onPositiveClick: () => {
        confirmedPrimaryButton = true;
        form.blockOriginal = true;
      },
    });
    return;
  }
  form.blockOriginal = true;
}

function onCapturedHotkey(combo: HotkeyCombo | null) {
  if (!combo) return;
  form.trigger = {
    type: "keyboard_hotkey",
    ctrl: combo.ctrl,
    alt: combo.alt,
    shift: combo.shift,
    win: combo.win,
    key: combo.key,
  };
  form.blockOriginal = defaultBlockOriginalForHotkey(combo);
  if (!hasAnyModifier(combo) && isFunctionLikeKey(combo.key)) {
    message.info("无修饰键功能键热键已默认关闭“拦截原键”（blockOriginal=false）");
  }
}

function closeModal() {
  emit("update:show", false);
}

function asNullableString(v: unknown): string | null {
  return typeof v === "string" && v ? v : null;
}

async function saveBinding() {
  submitted.value = true;
  serverError.value = null;
  if (!props.profile) {
    message.error("未找到所属方案");
    return;
  }
  if (validation.value.errors.length > 0) return;

  const binding = assembleBinding(form);
  saving.value = true;
  try {
    await invokeCommand("upsert_binding", {
      profileId: props.profile.id,
      binding,
      ...(props.layer ? { layerId: props.layer.id } : {}),
    });
    await engineStore.refreshProfiles();
    message.success(
      `绑定已保存（${PLAYBACK_MODE_LABELS[binding.mode]}${props.layer ? "，属于临时层" : ""}），已热更新到引擎`,
    );
    emit("saved");
    closeModal();
  } catch (e) {
    const err = toApiError(e);
    serverError.value = {
      code: err.code,
      message:
        err.code === "BINDING_TRIGGER_CONFLICT"
          ? `触发器冲突：${err.message}`
          : err.code === "CONFIG_SCHEMA_INVALID"
            ? `绑定参数校验未通过：${err.message}`
            : err.message,
      diagnostics: extractDiagnostics(err.details),
    };
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <NModal
    :show="show"
    preset="card"
    :title="modalTitle"
    style="width: 680px; max-width: 94vw"
    :mask-closable="false"
    @update:show="(v: boolean) => !v && closeModal()"
  >
    <div class="stack" style="gap: 14px">
      <!-- 触发器 -->
      <div class="panel" style="padding: 12px 14px; box-shadow: none">
        <div class="field-label">触发方式</div>
        <NRadioGroup v-model:value="triggerKind" size="small" style="margin-bottom: 10px">
          <NRadio value="mouse_button" style="margin-right: 16px">鼠标按键触发</NRadio>
          <NRadio value="keyboard_hotkey">键盘组合热键触发</NRadio>
        </NRadioGroup>

        <div v-if="form.trigger.type === 'mouse_button'" class="form-row" style="margin-bottom: 0">
          <span class="small-text muted">鼠标键：</span>
          <NSelect
            style="width: 260px"
            :value="mouseButtonValue"
            :options="mouseOptions"
            @update:value="onMouseButtonChange"
          />
          <span v-if="form.trigger.button === 'Left' || form.trigger.button === 'Right'" class="text-warning small-text">
            ⚠ 左/右键属于日常核心按键，请谨慎开启拦截
          </span>
        </div>

        <div v-else class="form-row" style="margin-bottom: 0">
          <span class="kbd-badge">{{ currentHotkeyLabel }}</span>
          <NButton size="small" secondary @click="captureVisible = true">重新捕获按键</NButton>
          <span class="muted">触发器在本方案内必须唯一（同一按键/热键只能绑定一条规则）</span>
        </div>
      </div>

      <!-- 播放模式 -->
      <div>
        <div class="field-label">播放模式</div>
        <NRadioGroup :value="form.mode" @update:value="(v: PlaybackMode) => (form.mode = v)">
          <div
            v-for="m in modeOrder"
            :key="m"
            style="
              border: 1px solid #e2e8f0;
              border-radius: 8px;
              padding: 9px 12px;
              margin-bottom: 8px;
            "
            :style="form.mode === m ? { borderColor: '#2563eb', background: '#eff6ff' } : {}"
          >
            <NRadio :value="m">
              <div>
                <strong>{{ PLAYBACK_MODE_DESCRIPTIONS[m].title }}</strong>
              </div>
              <div class="muted">{{ PLAYBACK_MODE_DESCRIPTIONS[m].desc }}</div>
              <div class="small-text muted">{{ PLAYBACK_MODE_DESCRIPTIONS[m].example }}</div>
            </NRadio>
          </div>
        </NRadioGroup>
      </div>

      <NAlert
        v-if="showHoldRepeatDurationWarning"
        type="warning"
        title="按住循环模式提示"
        :bordered="false"
      >
        该宏完整执行约需 {{ secondsText(estimatedDurationMs) }} 秒，按住循环需一直按住，中途松开会立即停止；若是一次性连招建议选「单击执行一次」或「开关切换」。
      </NAlert>

      <!-- 宏选择 -->
      <div v-if="form.mode !== 'pressReleasePair'" class="field-block" style="margin-bottom: 0">
        <span class="field-label">绑定宏（可输入名称搜索）</span>
        <NSelect
          filterable
          clearable
          placeholder="从宏库选择一个宏（正文与触发分离，可自由绑定）"
          :value="form.macroId"
          :options="macroOptions"
          @update:value="(v: unknown) => (form.macroId = asNullableString(v))"
        />
      </div>

      <div v-else class="stack" style="gap: 10px">
        <div class="field-block" style="margin-bottom: 0">
          <span class="field-label">按下执行宏（可选，至少与下方选一个）</span>
          <NSelect
            filterable
            clearable
            placeholder="物理按下时执行（如保持按键按下）"
            :value="form.onPressMacroId"
            :options="macroOptions"
            @update:value="(v: unknown) => (form.onPressMacroId = asNullableString(v))"
          />
        </div>
        <div class="field-block" style="margin-bottom: 0">
          <span class="field-label">松开执行宏（可选，至少与上方选一个）</span>
          <NSelect
            filterable
            clearable
            placeholder="物理松开时执行（随后无条件释放会话剩余按键）"
            :value="form.onReleaseMacroId"
            :options="macroOptions"
            @update:value="(v: unknown) => (form.onReleaseMacroId = asNullableString(v))"
          />
        </div>
      </div>

      <!-- 参数 -->
      <div class="panel" style="padding: 12px 14px; box-shadow: none">
        <div class="kv-row" style="align-items: center">
          <div>
            <div style="font-weight: 600; font-size: 13px">拦截原按键（blockOriginal）</div>
            <div class="muted">开启后原始鼠标点击/按键不再传给目标软件，仅执行宏动作</div>
          </div>
          <NSwitch :value="form.blockOriginal" @update:value="onBlockOriginalUpdate" />
        </div>

        <template v-if="form.mode === 'onPress'">
          <div style="margin-top: 12px">
            <div class="field-label">重触发策略（运行中再次按下时）</div>
            <NSelect
              :value="form.retriggerPolicy"
              :options="retriggerOptions"
              @update:value="(v: unknown) => { if (v === 'ignoreIfRunning' || v === 'restart') form.retriggerPolicy = v }"
            />
          </div>
        </template>

        <template v-if="form.mode === 'holdRepeat' || form.mode === 'toggle'">
          <div style="margin-top: 12px">
            <div class="field-label">
              循环间隔 repeatIntervalMs（1～5000 ms，默认 10）— {{ PLAYBACK_MODE_SHORT_LABELS[form.mode] }}
            </div>
            <NInputNumber
              :value="form.repeatIntervalMs"
              :min="1"
              :max="5000"
              :precision="0"
              style="width: 200px"
              @update:value="(v: number | null) => (form.repeatIntervalMs = v)"
            />
            <div
              v-if="form.repeatIntervalMs !== null && form.repeatIntervalMs < 10"
              class="text-warning small-text"
              style="margin-top: 4px; font-weight: 600"
            >
              ⚠ 极高频率，部分程序可能丢键
            </div>
          </div>
          <div class="kv-row" style="align-items: center; margin-top: 12px">
            <div>
              <div style="font-weight: 600; font-size: 13px">间隔包含宏正文耗时（intervalIncludesBodyDelay）</div>
              <div class="muted">
                开启：每轮目标周期 = max(正文耗时, 间隔)，正文已有 Sleep 时不会被额外拉长；关闭：每轮结束后再额外等待该间隔
              </div>
            </div>
            <NSwitch
              :value="form.intervalIncludesBodyDelay"
              @update:value="(v: boolean) => (form.intervalIncludesBodyDelay = v)"
            />
          </div>
        </template>
      </div>

      <NAlert v-if="validation.warnings.length > 0" type="warning" title="安全提示" :bordered="false">
        <ul style="margin: 0; padding-left: 18px">
          <li v-for="(w, i) in validation.warnings" :key="i">{{ w }}</li>
        </ul>
      </NAlert>

      <NAlert v-if="visibleErrors.length > 0" type="error" title="保存前请修正以下问题" :bordered="false">
        <ul style="margin: 0; padding-left: 18px">
          <li v-for="(err, i) in visibleErrors" :key="i">{{ err }}</li>
        </ul>
      </NAlert>

      <NAlert
        v-if="serverError"
        type="error"
        :title="`保存失败（${serverError.code}）— 弹窗保持打开，原绑定未变`"
        :bordered="false"
      >
        <div>{{ serverError.message }}</div>
        <DiagnosticList v-if="serverError.diagnostics.length" :diagnostics="serverError.diagnostics" compact />
      </NAlert>

      <div class="row-between">
        <span class="muted">
          宏本体来自宏库，绑定规则只保存在{{ layer ? `临时层「${layer.name}」` : `当前方案「${profile?.name}」` }}中。
        </span>
        <div class="btn-row">
          <NButton secondary @click="closeModal">取消</NButton>
          <NButton type="primary" :loading="saving" @click="saveBinding">保存绑定</NButton>
        </div>
      </div>
    </div>

    <HotkeyCaptureModal
      :show="captureVisible"
      title="捕获键盘热键触发器"
      :initial="form.trigger.type === 'keyboard_hotkey' ? form.trigger : null"
      :allow-clear="false"
      @update:show="(v: boolean) => (captureVisible = v)"
      @confirm="onCapturedHotkey"
    />
  </NModal>
</template>
