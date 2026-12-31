<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import {
  NAlert,
  NButton,
  NInput,
  NInputNumber,
  NModal,
  NTag,
  useMessage,
} from "naive-ui";
import { invokeCommand, toApiError, type RecordingStateDto, type RecordingSummaryDto } from "../api";
import { useEngineStore } from "../stores/engine";
import {
  describeRecordingState,
  parseIgnoredKeysInput,
  validateRecordingOptions,
} from "../utils/recorder";
import { isTauriEnv } from "../utils/platform";
import DiagnosticList from "./DiagnosticList.vue";

const props = defineProps<{
  show: boolean;
}>();

const emit = defineEmits<{
  "update:show": [value: boolean];
  recorded: [];
}>();

const message = useMessage();
const engineStore = useEngineStore();

const mergeGapMs = ref(30);
const maxDurationMs = ref(600_000);
const maxActions = ref(5_000);
const ignoredKeysInput = ref("");
const macroName = ref("");
const state = ref<RecordingStateDto | null>(null);
const lastSummary = ref<RecordingSummaryDto | null>(null);
const busy = ref(false);
const errorInfo = ref<{ code: string; message: string } | null>(null);
let pollTimer: ReturnType<typeof setInterval> | null = null;
let visibilityHandler: (() => void) | null = null;

const view = computed(() => describeRecordingState(state.value));
const countingDown = computed(() => view.value.phase === "countingDown");
const recording = computed(() => view.value.phase === "recording");
const active = computed(() => countingDown.value || recording.value);
const stopButtonLabel = computed(() => (countingDown.value ? "取消倒计时" : "停止录制"));

function stopPolling() {
  if (pollTimer) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
}

async function refreshState() {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  try {
    const s = await invokeCommand("get_recording_state", {});
    state.value = s;
    if (s.phase !== "countingDown" && s.phase !== "recording") stopPolling();
    if (s.phase === "stopped" && s.truncated && !lastSummary.value) {
      message.warning("录制已达到时长或动作数上限，已自动停止，可保存当前结果");
    }
  } catch {
    // 状态轮询失败不打断录制
  }
}

function startPolling() {
  stopPolling();
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  pollTimer = setInterval(() => {
    void refreshState();
  }, 200);
}

async function startRecording() {
  errorInfo.value = null;
  const optErr = validateRecordingOptions({
    mergeGapMs: mergeGapMs.value ?? 30,
    maxDurationMs: maxDurationMs.value ?? 600_000,
    maxActions: maxActions.value ?? 5_000,
  });
  if (optErr) {
    errorInfo.value = { code: "CONFIG_SCHEMA_INVALID", message: optErr };
    return;
  }
  busy.value = true;
  try {
    lastSummary.value = null;
    const s = await invokeCommand("start_recording", {
      options: {
        mergeGapMs: mergeGapMs.value,
        maxDurationMs: maxDurationMs.value,
        maxActions: maxActions.value,
        ignoredKeys: parseIgnoredKeysInput(ignoredKeysInput.value),
      },
    });
    state.value = s;
    message.info(
      isTauriEnv()
        ? "已开始 3 秒倒计时，结束后自动录制；录制期间不会触发既有宏，可按 Ctrl+Alt+Shift+F11 停止录制"
        : "已开始 3 秒倒计时（Mock：浏览器模式不会采集真实键鼠，停止时返回演示动作）",
    );
    startPolling();
  } catch (e) {
    const err = toApiError(e);
    errorInfo.value = { code: err.code, message: err.message };
  } finally {
    busy.value = false;
  }
}

async function stopRecording() {
  errorInfo.value = null;
  busy.value = true;
  const wasCountingDown = countingDown.value;
  try {
    const summary = await invokeCommand("stop_recording", {});
    lastSummary.value = summary;
    await refreshState();
    stopPolling();
    if (wasCountingDown) {
      message.info("已取消录制倒计时（未产生录制结果）");
    } else {
      message.success(`已停止录制：${summary.actionCount} 个动作 / ${summary.durationMs} ms`);
    }
  } catch (e) {
    const err = toApiError(e);
    errorInfo.value = { code: err.code, message: err.message };
  } finally {
    busy.value = false;
  }
}

async function saveMacro() {
  errorInfo.value = null;
  const name = macroName.value.trim();
  if (!name) {
    errorInfo.value = { code: "CONFIG_SCHEMA_INVALID", message: "请输入录制宏名称" };
    return;
  }
  busy.value = true;
  try {
    const detail = await invokeCommand("save_recorded_macro", { name });
    await Promise.all([engineStore.refreshMacros(), engineStore.refreshProfiles()]);
    message.success(`已保存录制宏「${detail.name}」`);
    lastSummary.value = null;
    state.value = null;
    macroName.value = "";
    emit("recorded");
    emit("update:show", false);
  } catch (e) {
    const err = toApiError(e);
    errorInfo.value = { code: err.code, message: err.message };
  } finally {
    busy.value = false;
  }
}

watch(
  () => props.show,
  (v) => {
    if (v) {
      errorInfo.value = null;
      if (typeof document !== "undefined") {
        visibilityHandler = () => {
          if (document.visibilityState === "hidden") stopPolling();
          else if (state.value && (state.value.recording || state.value.phase === "countingDown"))
            startPolling();
        };
        document.addEventListener("visibilitychange", visibilityHandler);
      }
      void refreshState().then(() => {
        if (state.value && (state.value.recording || state.value.phase === "countingDown"))
          startPolling();
      });
    } else {
      stopPolling();
      if (visibilityHandler && typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", visibilityHandler);
        visibilityHandler = null;
      }
    }
  },
);

onBeforeUnmount(() => {
  stopPolling();
  if (visibilityHandler && typeof document !== "undefined") {
    document.removeEventListener("visibilitychange", visibilityHandler);
    visibilityHandler = null;
  }
});
</script>

<template>
  <NModal
    :show="show"
    preset="card"
    title="按键录制器（录制为宏）"
    style="width: 760px; max-width: 94vw"
    :mask-closable="false"
    @update:show="(v: boolean) => emit('update:show', v)"
  >
    <div class="stack" style="gap: 12px">
      <NAlert type="info" :bordered="false">
        点击「开始录制」后先进入 3 秒可取消倒计时，倒计时结束自动开始录制；录制期间物理按键照常送达系统与目标应用，
        但<strong>不会触发任何既有宏</strong>。全局停止热键 <strong>{{ view.stopHotkeyText }}</strong>（急停热键
        Ctrl+Alt+Shift+F12 会取消并丢弃本次录制）；点击本窗口按钮的鼠标操作不会录入，切到目标应用后正常录制。
        组合键/长按（如 Shift+A、Ctrl+C）按真实顺序生成 key_down/key_up 保留修饰键效果；鼠标短按为 mouse_click，
        长按为 mouse_down+延时+mouse_up；滚轮录制为垂直滚轮动作（横向滚轮当前版本不采集）；系统组合热键
        Alt+Tab/Alt+F4/Win 等与未抬起的按下会被忽略并统计。录制不会改变总开关/急停状态。
      </NAlert>

      <div class="panel" style="padding: 10px 12px; box-shadow: none">
        <div class="field-label">录制选项</div>
        <div class="stats-grid" style="margin-top: 6px">
          <div class="field-block" style="margin-bottom: 0">
            <div class="small-text muted">合并间隔 ms（0～200，默认 30）</div>
            <NInputNumber v-model:value="mergeGapMs" :min="0" :max="200" :precision="0" size="small" />
          </div>
          <div class="field-block" style="margin-bottom: 0">
            <div class="small-text muted">最大录制时长 ms（1000～3600000，默认 600000）</div>
            <NInputNumber v-model:value="maxDurationMs" :min="1000" :max="3600000" :precision="0" size="small" />
          </div>
          <div class="field-block" style="margin-bottom: 0">
            <div class="small-text muted">最大动作数（1～20000，默认 5000）</div>
            <NInputNumber v-model:value="maxActions" :min="1" :max="20000" :precision="0" size="small" />
          </div>
        </div>
        <div class="field-block" style="margin-top: 8px; margin-bottom: 0">
          <div class="small-text muted">额外始终忽略的按键名（逗号/换行分隔，如 Tab、Esc、F8；留空仅忽略内置系统热键）</div>
          <NInput v-model:value="ignoredKeysInput" size="small" placeholder="例如：F8, Esc" />
        </div>
      </div>

      <NAlert v-if="countingDown" type="warning" :bordered="false">
        倒计时 {{ view.countdownText }}：倒计时期间不录制任何事件，也不触发宏；可点击「取消倒计时」或按
        {{ view.stopHotkeyText }} 取消。
      </NAlert>
      <NAlert v-else-if="recording" type="error" :bordered="false">
        正在录制：不会触发既有宏；按全局停止热键 {{ view.stopHotkeyText }} 停止并保留结果；按
        Ctrl+Alt+Shift+F12（急停）会取消并丢弃本次录制。
      </NAlert>

      <div class="btn-row">
        <NButton
          type="primary"
          :loading="busy"
          :disabled="active"
          @click="startRecording"
        >
          开始录制
        </NButton>
        <NButton
          type="warning"
          secondary
          :loading="busy"
          :disabled="!active"
          @click="stopRecording"
        >
          {{ stopButtonLabel }}
        </NButton>
        <NTag :type="view.statusType" size="small">{{ view.statusLabel }}</NTag>
        <span class="muted small-text">{{ view.summary }}</span>
      </div>

      <NAlert v-if="errorInfo" type="error" :title="`操作未完成（${errorInfo.code}）`" :bordered="false">
        {{ errorInfo.message }}
      </NAlert>

      <div v-if="state" class="panel" style="padding: 10px 12px; box-shadow: none">
        <div class="stats-grid">
          <div class="stat-card" style="padding: 8px">
            <div class="stat-label">录制时长</div>
            <div class="stat-value" style="font-size: 18px">{{ view.elapsedText }}</div>
          </div>
          <div class="stat-card" style="padding: 8px">
            <div class="stat-label">有效动作</div>
            <div class="stat-value" style="font-size: 18px">{{ state.actionCount }}</div>
          </div>
          <div class="stat-card" style="padding: 8px">
            <div class="stat-label">忽略事件</div>
            <div class="stat-value" style="font-size: 18px">{{ state.ignoredCount }}</div>
          </div>
          <div class="stat-card" style="padding: 8px">
            <div class="stat-label">上限</div>
            <div class="stat-value" style="font-size: 14px">
              {{ state.maxActions }} 动作 / {{ Math.round(state.maxDurationMs / 1000) }} 秒
            </div>
          </div>
        </div>
        <div class="small-text" style="margin-top: 8px">
          忽略统计：{{ view.ignoredText }}
        </div>
        <div class="small-text muted">
          全局停止热键：{{ view.stopHotkeyText }}（急停 Ctrl+Alt+Shift+F12 会取消录制）
        </div>
        <div v-if="state.ignoredKeys.length > 0 || state.ignoredMouseButtons.length > 0" class="small-text muted">
          被忽略按键：
          {{ [...state.ignoredKeys.map((k) => JSON.stringify(k)), ...state.ignoredMouseButtons].join("、") }}
        </div>
        <NAlert v-if="state.truncated" type="warning" :bordered="false" style="margin-top: 8px">
          已达到录制上限并自动停止：当前结果已截断，可直接保存（标记为 truncated）或重新录制。
        </NAlert>
        <DiagnosticList
          v-if="state.warnings.length > 0"
          :diagnostics="state.warnings.map((w, i) => ({ severity: 'warning', code: `RECORDING_WARN_${i}`, message: w }))"
        />
        <div v-if="lastSummary" class="small-text muted" style="margin-top: 6px">
          最近一次停止摘要：{{ lastSummary.actionCount }} 个动作 / {{ lastSummary.durationMs }} ms · 忽略
          {{ lastSummary.ignoredCount }} 次
        </div>
      </div>

      <div class="panel" style="padding: 10px 12px; box-shadow: none">
        <div class="field-label">保存为宏</div>
        <div class="form-row" style="margin-bottom: 0">
          <NInput
            v-model:value="macroName"
            style="flex: 1 1 220px"
            placeholder="输入宏名称（例如：我的连招）"
            :disabled="!(state?.hasRecording ?? false)"
            @keyup.enter="saveMacro"
          />
          <NButton
            type="primary"
            secondary
            :loading="busy"
            :disabled="!(state?.hasRecording ?? false) || macroName.trim().length === 0"
            @click="saveMacro"
          >
            保存为宏
          </NButton>
        </div>
        <div class="muted small-text" style="margin-top: 6px">
          保存后宏来源标记为「按键录制」（sourceKind=recorded），保留录制时长/动作数/丢弃统计/警告元数据；
          录制缓冲会被清空，防止重复保存同一段内容。保存的宏可继续在步骤编辑中修改、导出 XMBC 或 DryRun。
        </div>
      </div>
    </div>
  </NModal>
</template>
