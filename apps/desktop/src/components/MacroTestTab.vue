<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { NAlert, NButton, NEmpty, NSwitch, NTag, useDialog, useMessage } from "naive-ui";
import {
  invokeCommand,
  toApiError,
  type DryRunTraceDto,
  type MacroDetailDto,
  type TestSessionDto,
} from "../api";
import { useEngineStore } from "../stores/engine";
import { formatDurationMs, formatTimeOnly } from "../utils/labels";

const props = defineProps<{
  macro: MacroDetailDto;
}>();

const message = useMessage();
const dialog = useDialog();
const engineStore = useEngineStore();

const skipDelays = ref(true);
const dryRunning = ref(false);
const trace = ref<DryRunTraceDto | null>(null);

async function runDryRun() {
  dryRunning.value = true;
  try {
    const res = await invokeCommand("dry_run_macro", {
      id: props.macro.id,
      skipDelays: skipDelays.value,
    });
    trace.value = res;
    engineStore.recordObservation(props.macro.id, {
      finishedAt: new Date().toISOString(),
      profileName: engineStore.engineStatus?.activeProfileName || "当前方案",
      modeLabel: "模拟预览（Dry Run）",
      resultLabel: res.truncated ? "推演完成（结果截断展示）" : "模拟推演完成",
      resultKind: res.truncated ? "warning" : "info",
      durationMs: res.displayDurationMs,
      sourceLabel: "本机发起 Dry Run",
    });
  } catch (e) {
    const err = toApiError(e);
    message.error(`Dry Run 失败（${err.code}）：${err.message}`);
  } finally {
    dryRunning.value = false;
  }
}

// ===== 真实测试会话 =====
const session = ref<TestSessionDto | null>(null);
const countdownRemainMs = ref(0);
const liveError = ref<{ code: string; message: string } | null>(null);
const startingLive = ref(false);

let countdownDeadline = 0;
let sessionStartedAt = 0;
let countdownTimer: ReturnType<typeof setInterval> | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let lastKnownSession: TestSessionDto | null = null;
const recordedSessionIds = new Set<string>();

const isSessionActive = computed(
  () => session.value?.status === "countingDown" || session.value?.status === "running",
);

function clearLiveTimers() {
  if (countdownTimer) {
    clearInterval(countdownTimer);
    countdownTimer = null;
  }
  if (pollTimer) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
}

function finalizeObservation(status: TestSessionDto["status"], messageText?: string | null) {
  const s = session.value;
  if (!s || recordedSessionIds.has(s.sessionId)) return;
  recordedSessionIds.add(s.sessionId);
  clearLiveTimers();

  const resultLabel =
    status === "completed"
      ? "完成（真实测试）"
      : status === "cancelled"
        ? "用户取消/手动停止"
        : "执行失败（输入发送或引擎错误）";
  const resultKind = status === "completed" ? "success" : status === "cancelled" ? "warning" : "error";
  const durationMs = Math.max(0, Date.now() - sessionStartedAt - s.countdownMs);
  engineStore.recordObservation(props.macro.id, {
    finishedAt: new Date().toISOString(),
    profileName: engineStore.engineStatus?.activeProfileName || "当前方案",
    modeLabel: "真实测试（onPress）",
    resultLabel: messageText ? `${resultLabel}：${messageText}` : resultLabel,
    resultKind,
    durationMs,
    sourceLabel: "真实测试结果",
  });
}

async function pollSessionStatus() {
  try {
    const st = await invokeCommand("get_engine_status", {});
    engineStore.engineStatus = st;
    const active = st.activeTestSession ?? null;
    if (!session.value) return;

    if (active && active.sessionId === session.value.sessionId) {
      lastKnownSession = { ...active };
      session.value = { ...active };
      if (active.status === "running" && sessionStartedAt > 0 && countdownRemainMs.value === 0) {
        countdownRemainMs.value = 0;
      }
    } else if (!active || active.sessionId !== session.value.sessionId) {
      // 后端已不再推送该会话为活动会话：若刚结束则按完成收尾（或保留最后已知终态）
      if (session.value.status === "countingDown" || session.value.status === "running") {
        const fallbackStatus: TestSessionDto["status"] =
          lastKnownSession && lastKnownSession.sessionId === session.value.sessionId
            ? lastKnownSession.status
            : "completed";
        session.value = {
          ...session.value,
          status:
            fallbackStatus === "countingDown" || fallbackStatus === "running"
              ? "completed"
              : fallbackStatus,
        };
      }
    }

    if (
      session.value.status === "completed" ||
      session.value.status === "cancelled" ||
      session.value.status === "failed"
    ) {
      finalizeObservation(session.value.status, session.value.message);
    }
  } catch {
    // 轮询临时失败忽略，下个周期重试
  }
}

function startTrackingTimers() {
  clearLiveTimers();
  countdownTimer = setInterval(() => {
    if (session.value?.status === "countingDown") {
      countdownRemainMs.value = Math.max(0, countdownDeadline - Date.now());
    } else {
      countdownRemainMs.value = 0;
    }
  }, 100);
  pollTimer = setInterval(() => {
    void pollSessionStatus();
  }, 400);
}

async function startLiveTest() {
  liveError.value = null;
  startingLive.value = true;
  try {
    const res = await invokeCommand("test_macro_live", {
      id: props.macro.id,
      countdownMs: 3000,
    });
    session.value = { ...res };
    lastKnownSession = { ...res };
    countdownRemainMs.value = res.countdownMs;
    countdownDeadline = Date.now() + res.countdownMs;
    sessionStartedAt = Date.now();
    startTrackingTimers();
  } catch (e) {
    const err = toApiError(e);
    if (err.code === "ENGINE_EMERGENCY_STOPPED" || err.code === "ENGINE_RATE_LIMIT_TRIPPED") {
      liveError.value = {
        code: err.code,
        message:
          err.code === "ENGINE_EMERGENCY_STOPPED"
            ? "引擎当前处于紧急停止保护状态，已拒绝发起真实测试。请先手动开启顶部总开关恢复。"
            : "引擎当前处于超速率保护停机状态，已拒绝发起真实测试。请检查宏循环间隔后手动恢复总开关。",
      };
    } else {
      liveError.value = { code: err.code, message: err.message };
    }
  } finally {
    startingLive.value = false;
  }
}

async function cancelLive() {
  if (!session.value) return;
  try {
    await invokeCommand("cancel_live_test", { sessionId: session.value.sessionId });
    await pollSessionStatus();
    if (session.value.status === "countingDown" || session.value.status === "running") {
      session.value = { ...session.value, status: "cancelled", message: "用户主动取消测试" };
    }
    if (session.value.status === "cancelled") {
      finalizeObservation("cancelled", session.value.message);
    }
    message.info("真实测试已取消");
  } catch (e) {
    const err = toApiError(e);
    message.warning(`取消测试请求失败：${err.message}`);
  }
}

async function recoverMasterAndClear() {
  try {
    await engineStore.setMasterEnabled(true);
    liveError.value = null;
    message.success("总开关已恢复，可重新发起真实测试");
  } catch (e) {
    message.error(toApiError(e).message);
  }
}

function confirmRecoverMaster() {
  dialog.warning({
    title: "恢复引擎总开关？",
    content: "将开启宏触发总开关（同时解除急停状态，并建立释放屏障）。确认已排查异常原因？",
    positiveText: "开启总开关",
    negativeText: "暂不",
    onPositiveClick: () => {
      void recoverMasterAndClear();
    },
  });
}

watch(
  () => engineStore.engineStatus?.activeTestSession,
  (active) => {
    if (!active || active.macroId !== props.macro.id) return;
    if (!isSessionActive.value && (active.status === "countingDown" || active.status === "running")) {
      // 组件重新挂载时接管仍在进行的测试会话
      session.value = { ...active };
      lastKnownSession = { ...active };
      countdownRemainMs.value = active.countdownMs;
      countdownDeadline = Date.now() + active.countdownMs;
      sessionStartedAt = Date.now();
      startTrackingTimers();
    }
  },
);

onMounted(() => {
  const active = engineStore.engineStatus?.activeTestSession;
  if (active && active.macroId === props.macro.id && (active.status === "countingDown" || active.status === "running")) {
    session.value = { ...active };
    lastKnownSession = { ...active };
    countdownRemainMs.value = active.countdownMs;
    countdownDeadline = Date.now() + active.countdownMs;
    sessionStartedAt = Date.now();
    startTrackingTimers();
  }
});

onBeforeUnmount(() => {
  clearLiveTimers();
});

const history = computed(() => engineStore.getObservations(props.macro.id));
</script>

<template>
  <div class="stack">
    <!-- Dry Run -->
    <div class="panel" style="background: #f8fafc">
      <div class="panel-header">
        <h3 class="panel-title">模拟预览（Dry Run · 不发送任何真实鼠标键盘）</h3>
        <div class="tag-row">
          <span class="small-text">忽略等待时间立即推演</span>
          <NSwitch v-model:value="skipDelays" size="small" />
          <NButton type="primary" size="small" :loading="dryRunning" @click="runDryRun">
            模拟预览（Dry Run）
          </NButton>
        </div>
      </div>
      <div class="muted small-text">
        在引擎纯 DryRun 推演器上按虚拟时间轴推演动作顺序；开启「忽略等待时间」时展示时间轴 timeMs 跳过 Delay 等待，同时保留 virtualTimeMs 供计算时间偏移。
      </div>

      <template v-if="trace">
        <div class="stats-grid" style="margin-top: 12px">
          <div class="stat-card">
            <div class="stat-label">动作总数（actionCount）</div>
            <div class="stat-value">{{ trace.actionCount }}</div>
          </div>
          <div class="stat-card">
            <div class="stat-label">原始虚拟时长（virtualDurationMs）</div>
            <div class="stat-value">{{ trace.virtualDurationMs }} ms</div>
          </div>
          <div class="stat-card">
            <div class="stat-label">展示时长（displayDurationMs）</div>
            <div class="stat-value">{{ trace.displayDurationMs }} ms</div>
          </div>
          <div class="stat-card">
            <div class="stat-label">推演耗时</div>
            <div class="stat-value">{{ (trace.elapsedWallMicros / 1000).toFixed(2) }} ms</div>
          </div>
        </div>

        <div class="tag-row" style="margin-top: 8px">
          <NTag size="small" :type="trace.completed ? 'success' : 'warning'" :bordered="false">
            completed = {{ trace.completed }}
          </NTag>
          <NTag size="small" :type="trace.truncated ? 'error' : 'default'" :bordered="false">
            truncated = {{ trace.truncated }}
          </NTag>
          <span v-if="trace.skipDelays" class="muted small-text">已压缩 Delay 等待（见下方时间偏移标注）</span>
        </div>

        <NAlert v-if="trace.truncated" type="warning" :bordered="false" style="margin-top: 8px">
          动作序列超过展示上限（最多 10,000 条）已截断展示，上方 actionCount 记录真实动作总数。
        </NAlert>

        <ul v-if="trace.notes.length > 0" class="muted small-text" style="margin: 8px 0 0; padding-left: 18px">
          <li v-for="(n, i) in trace.notes" :key="i">{{ n }}</li>
        </ul>

        <div class="table-wrap" style="margin-top: 10px; max-height: 320px">
          <table class="data-table">
            <thead>
              <tr>
                <th style="width: 64px">序号</th>
                <th>展示时间 timeMs</th>
                <th>虚拟时间 virtualTimeMs</th>
                <th v-if="trace.skipDelays">时间偏移（虚拟 - 展示）</th>
                <th>动作摘要</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="a in trace.actions" :key="a.sequence">
                <td class="mono">{{ a.sequence }}</td>
                <td class="mono">{{ a.timeMs }} ms</td>
                <td class="mono">{{ a.virtualTimeMs }} ms</td>
                <td v-if="trace.skipDelays" class="mono small-text">
                  <span v-if="a.virtualTimeMs - a.timeMs > 0" class="text-warning">
                    +{{ a.virtualTimeMs - a.timeMs }} ms（跳过等待）
                  </span>
                  <span v-else class="muted">0</span>
                </td>
                <td>{{ a.summary }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </template>
    </div>

    <!-- 真实测试 -->
    <div class="panel" style="background: #f8fafc">
      <div class="panel-header">
        <h3 class="panel-title">真实测试（向当前焦点窗口发送一次宏）</h3>
        <NButton
          v-if="!isSessionActive"
          type="warning"
          :loading="startingLive"
          @click="startLiveTest"
        >
          真实测试（3 秒倒计时）
        </NButton>
      </div>

      <NAlert type="info" :bordered="false" style="margin-bottom: 10px">
        点击后进入 <strong>3 秒倒计时</strong>（期间可取消），请立即点击切换到记事本或目标测试窗口使其获得焦点。倒计时结束以 <span class="mono">onPress</span> 方式在当前焦点窗口执行一次；执行期间可点击「运行中，点此停止」。急停热键（Ctrl+Alt+Shift+F12）与顶部急停按钮始终有效。
      </NAlert>

      <NAlert v-if="liveError" type="error" :title="`无法开始真实测试（${liveError.code}）`" :bordered="false" style="margin-bottom: 10px">
        <div>{{ liveError.message }}</div>
        <div class="btn-row" style="margin-top: 8px">
          <NButton size="tiny" type="primary" secondary @click="confirmRecoverMaster">恢复总开关</NButton>
          <NButton size="tiny" quaternary @click="liveError = null">关闭提示</NButton>
        </div>
      </NAlert>

      <div v-if="session" class="panel" style="padding: 14px; background: #ffffff">
        <div class="row-between">
          <div class="tag-row">
            <NTag v-if="session.status === 'countingDown'" type="warning" size="large">倒计时中</NTag>
            <NTag v-else-if="session.status === 'running'" type="error" size="large">正在执行</NTag>
            <NTag v-else-if="session.status === 'completed'" type="success" size="large">已完成</NTag>
            <NTag v-else-if="session.status === 'cancelled'" type="info" size="large">已取消</NTag>
            <NTag v-else type="error" size="large">执行失败</NTag>

            <span v-if="session.status === 'countingDown'" style="font-size: 22px; font-weight: 700" class="text-warning mono">
              {{ (countdownRemainMs / 1000).toFixed(1) }} s
            </span>
          </div>

          <NButton
            v-if="session.status === 'countingDown'"
            type="warning"
            secondary
            @click="cancelLive"
          >
            取消倒计时
          </NButton>
          <NButton
            v-else-if="session.status === 'running'"
            type="error"
            strong
            @click="cancelLive"
          >
            运行中，点此停止
          </NButton>
        </div>

        <div class="muted small-text" style="margin-top: 8px">
          会话 ID：<span class="mono">{{ session.sessionId }}</span> · 倒计时配置 {{ session.countdownMs }} ms
          <span v-if="session.message"> · {{ session.message }}</span>
        </div>

        <div v-if="session.status === 'countingDown'" class="text-warning" style="margin-top: 8px; font-size: 13px; font-weight: 600">
          请现在切换到目标记事本 / 测试窗口！若不想继续请立即点击上方「取消倒计时」或按急停热键。
        </div>
      </div>
    </div>

    <!-- 最近 50 次运行摘要 -->
    <div>
      <div class="row-between" style="margin-bottom: 8px">
        <h3 class="panel-title">最近运行摘要（最多 50 条）</h3>
      </div>
      <div class="muted small-text" style="margin-bottom: 8px">
        来源说明：MacroDetailDto 未包含历史运行记录字段，契约也无历史查询 IPC。以下摘要由本前端会话实时观测汇总（本机发起的 Dry Run、真实测试结果，以及通过 engine://tasks-changed 观察到的任务结束生命周期），刷新页面后清空。
      </div>

      <NEmpty v-if="history.length === 0" description="暂无本宏运行观测记录，可先执行上方模拟预览或真实测试" />

      <div v-else class="table-wrap" style="max-height: 360px">
        <table class="data-table">
          <thead>
            <tr>
              <th>时间</th>
              <th>触发方案 / 上下文</th>
              <th>模式</th>
              <th>结果</th>
              <th>耗时</th>
              <th>记录来源</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="h in history" :key="h.id">
              <td class="mono">{{ formatTimeOnly(h.finishedAt) }}</td>
              <td>{{ h.profileName }}</td>
              <td>{{ h.modeLabel }}</td>
              <td>
                <NTag size="tiny" :type="h.resultKind" :bordered="false">{{ h.resultLabel }}</NTag>
              </td>
              <td class="mono">{{ formatDurationMs(h.durationMs) }}</td>
              <td class="muted small-text">{{ h.sourceLabel }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>
