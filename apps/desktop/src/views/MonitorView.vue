<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { NButton, NSelect, NSwitch, NTag, useDialog, useMessage } from "naive-ui";
import {
  invokeCommand,
  toApiError,
  type LogLevel,
  type RunningTaskDto,
} from "../api";
import { useEngineStore } from "../stores/engine";
import {
  PLAYBACK_MODE_LABELS,
  formatDurationMs,
  formatTimeOnly,
  logLevelLabel,
  logLevelTagType,
  triggerLabel,
} from "../utils/labels";

const engineStore = useEngineStore();
const message = useMessage();
const dialog = useDialog();

const levelFilter = ref<"all" | LogLevel>("all");
const levelOptions = [
  { label: "全部级别", value: "all" },
  { label: "仅错误", value: "error" },
  { label: "仅警告", value: "warning" },
  { label: "仅信息", value: "info" },
  { label: "仅调试", value: "debug" },
];

const detailedMode = ref(false);
const detailedRemainSec = ref(0);
let detailedDeadline = 0;
let detailedTimer: ReturnType<typeof setInterval> | null = null;

const nowTick = ref(Date.now());
let localSnapshotAt = Date.now();
let pollTimer: ReturnType<typeof setInterval> | null = null;
let tickTimer: ReturnType<typeof setInterval> | null = null;

const runningTasks = computed(() => engineStore.runningTasks);

function displayElapsed(t: RunningTaskDto): number {
  if (t.state !== "running") return t.elapsedMs;
  return t.elapsedMs + Math.max(0, nowTick.value - localSnapshotAt);
}

watch(
  () => engineStore.runningTasks,
  () => {
    localSnapshotAt = Date.now();
    nowTick.value = Date.now();
  },
);

async function refreshTasksAndStatus() {
  try {
    const list = await invokeCommand("list_running_tasks", {});
    engineStore.setRunningTasks(list);
    localSnapshotAt = Date.now();
  } catch {
    // 后台低频刷新失败静默重试
  }
}

async function loadInitialLogs() {
  try {
    const entries = await invokeCommand("get_recent_logs", { limit: 100 });
    engineStore.mergeLogs(entries);
  } catch (e) {
    const err = toApiError(e);
    message.warning(`加载近期日志失败：${err.message}`);
  }
}

onMounted(() => {
  if (!engineStore.initialized && !engineStore.initializing) {
    void engineStore.init();
  }
  void refreshTasksAndStatus();
  void loadInitialLogs();

  // 页面可见时低频轮询刷新任务时长与统计；事件推送仍走 10Hz 节流合并
  pollTimer = setInterval(() => {
    if (typeof document === "undefined" || document.visibilityState === "visible") {
      void refreshTasksAndStatus();
      void engineStore.refreshEngineStatus().catch(() => undefined);
    }
  }, 2000);

  tickTimer = setInterval(() => {
    nowTick.value = Date.now();
  }, 500);
});

onBeforeUnmount(() => {
  if (pollTimer) clearInterval(pollTimer);
  if (tickTimer) clearInterval(tickTimer);
  stopDetailedTimers();
});

async function stopTask(t: RunningTaskDto) {
  try {
    await invokeCommand("stop_task", { taskId: t.taskId });
    await refreshTasksAndStatus();
    message.success(`已向任务「${t.macroName}」发送停止指令，其持有的按键将被释放`);
  } catch (e) {
    const err = toApiError(e);
    message.error(`停止任务失败：${err.message}`);
  }
}

async function clearLogs() {
  try {
    await invokeCommand("clear_runtime_logs", {});
    engineStore.clearLogs();
    message.success("已清空内存日志显示（磁盘滚动日志不受影响）");
  } catch (e) {
    const err = toApiError(e);
    message.error(`清空日志失败：${err.message}`);
  }
}

function stopDetailedTimers() {
  if (detailedTimer) {
    clearInterval(detailedTimer);
    detailedTimer = null;
  }
}

function turnOffDetailed(auto = false) {
  detailedMode.value = false;
  detailedRemainSec.value = 0;
  stopDetailedTimers();
  if (auto) {
    message.info("详细诊断模式已开启满 5 分钟，已按隐私保护规则自动关闭");
  }
}

function onDetailedSwitch(val: boolean) {
  if (!val) {
    turnOffDetailed(false);
    return;
  }
  dialog.warning({
    title: "开启详细诊断模式 — 隐私与安全警告",
    content:
      "详细诊断模式将展示包含 debug 级别在内的完整调试 Trace、seq 序号与内部代码标识，可能暴露更细的按键操作时序与使用习惯。\n\n请勿在输入密码、支付信息等敏感场景开启。开启后最长持续 5 分钟将自动关闭。\n\n（说明：冻结 IPC 契约未提供后端日志级别切换命令，此处控制前端诊断展示范围并严格执行 5 分钟自动关闭。）",
    positiveText: "我已了解风险，开启 5 分钟",
    negativeText: "取消",
    onPositiveClick: () => {
      detailedMode.value = true;
      detailedDeadline = Date.now() + 5 * 60 * 1000;
      detailedRemainSec.value = 5 * 60;
      stopDetailedTimers();
      detailedTimer = setInterval(() => {
        const remain = Math.max(0, Math.ceil((detailedDeadline - Date.now()) / 1000));
        detailedRemainSec.value = remain;
        if (remain <= 0) {
          turnOffDetailed(true);
        }
      }, 1000);
    },
  });
}

const filteredLogs = computed(() =>
  engineStore.logs.filter((l) => {
    if (levelFilter.value !== "all") return l.level === levelFilter.value;
    if (!detailedMode.value && l.level === "debug") return false;
    return true;
  }),
);

function detailedRemainText(): string {
  const m = Math.floor(detailedRemainSec.value / 60);
  const s = detailedRemainSec.value % 60;
  return `${m} 分 ${String(s).padStart(2, "0")} 秒`;
}
</script>

<template>
  <div class="page page--scroll">
    <div class="page-header">
      <div class="page-heading">
        <h1 class="page-title">运行监控</h1>
        <p class="page-subtitle">
          实时查看正在执行的宏任务、限流统计与运行日志。
        </p>
      </div>
    </div>

    <!-- 实时统计条 -->
    <div class="stat-strip">
      <div class="stat-cell">
        <div class="stat-cell-label">活动任务 / 并发上限</div>
        <div class="stat-cell-value">
          {{ engineStore.engineStatus?.activeTaskCount ?? runningTasks.length }}
          <small>/ {{ engineStore.engineStatus?.maxConcurrentTasks ?? engineStore.tasksMaxConcurrent }}</small>
        </div>
      </div>
      <div class="stat-cell">
        <div class="stat-cell-label">今日触发次数</div>
        <div class="stat-cell-value">{{ engineStore.engineStatus?.todayTriggerCount ?? 0 }}</div>
      </div>
      <div class="stat-cell">
        <div class="stat-cell-label">被安全限流次数</div>
        <div class="stat-cell-value" :class="{ 'text-danger': (engineStore.engineStatus?.rateLimitedCount ?? 0) > 0 }">
          {{ engineStore.engineStatus?.rateLimitedCount ?? 0 }}
        </div>
      </div>
      <div class="stat-cell">
        <div class="stat-cell-label">自触发过滤事件数</div>
        <div class="stat-cell-value">{{ engineStore.engineStatus?.selfInjectedFilteredCount ?? 0 }}</div>
      </div>
    </div>

    <!-- 运行中任务 -->
    <div class="panel">
      <div class="monitor-panel-head">
        <div>
          <h2 class="panel-title" style="margin: 0">
            正在运行的任务
            <span class="pane-sub">{{ runningTasks.length }}</span>
          </h2>
          <p class="panel-sub">停止任务会立即取消执行并释放它持有的按键。</p>
        </div>
        <NButton size="small" secondary @click="refreshTasksAndStatus">立即刷新</NButton>
      </div>

      <div v-if="runningTasks.length === 0" class="monitor-empty">
        <strong>当前没有正在运行的宏任务</strong>
        在「方案配置」中开启顶部的宏触发总开关，并按下已绑定的按键即可触发；任务会实时显示在这里。
      </div>

      <div v-else class="table-wrap" style="max-height: 320px">
        <table class="data-table">
          <thead>
            <tr>
              <th>宏名称</th>
              <th>所属方案</th>
              <th>触发器</th>
              <th>模式</th>
              <th>已运行</th>
              <th>轮数 / 步数</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="t in runningTasks" :key="t.taskId">
              <td>
                <strong>{{ t.macroName }}</strong>
                <div class="tag-row" style="margin-top: 2px">
                  <NTag v-if="t.isLiveTest" size="tiny" type="info" :bordered="false">真实测试</NTag>
                  <NTag v-if="t.state === 'stopping'" size="tiny" type="warning" :bordered="false">停止中</NTag>
                </div>
              </td>
              <td>{{ t.profileName }}</td>
              <td>{{ triggerLabel(t.trigger) }}</td>
              <td>{{ PLAYBACK_MODE_LABELS[t.mode] }}</td>
              <td class="mono">{{ formatDurationMs(displayElapsed(t)) }}</td>
              <td class="mono">{{ t.roundCount }} 轮 / {{ t.stepCount }} 步</td>
              <td>
                <NButton size="small" type="error" secondary @click="stopTask(t)">停止任务</NButton>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- 日志 -->
    <div class="panel">
      <div class="monitor-panel-head">
        <div>
          <h2 class="panel-title" style="margin: 0">
            运行日志
            <span class="pane-sub">{{ filteredLogs.length }} / 500 条</span>
          </h2>
          <p class="panel-sub">最近运行与错误记录；默认隐藏调试级别。</p>
        </div>
        <div class="log-toolbar">
          <NSelect v-model:value="levelFilter" size="small" style="width: 150px" :options="levelOptions" />
          <NButton size="small" secondary @click="clearLogs">清空显示</NButton>
        </div>
      </div>

      <div class="subcard row-between" style="margin-bottom: 12px">
        <div>
          <strong class="small-text">详细诊断模式</strong>
          <span class="muted small-text"> · 开启前提示隐私风险，最长 5 分钟自动关闭</span>
        </div>
        <div class="tag-row">
          <span v-if="detailedMode" class="text-warning small-text">剩余 {{ detailedRemainText() }} 自动关闭</span>
          <NSwitch :value="detailedMode" size="small" @update:value="onDetailedSwitch" />
        </div>
      </div>

      <div v-if="filteredLogs.length === 0" class="muted" style="padding: 20px 0; text-align: center">
        暂无匹配的内存日志
      </div>

      <div v-else class="table-wrap" style="max-height: 380px">
        <table class="data-table">
          <thead>
            <tr>
              <th style="width: 90px">时间</th>
              <th style="width: 72px">级别</th>
              <th v-if="detailedMode" style="width: 170px">代码标识</th>
              <th>日志消息</th>
              <th v-if="detailedMode" style="width: 90px">seq</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="log in filteredLogs" :key="log.seq">
              <td class="mono small-text">{{ formatTimeOnly(log.timestamp) }}</td>
              <td>
                <NTag size="tiny" :type="logLevelTagType(log.level)" :bordered="false">
                  {{ logLevelLabel(log.level) }}
                </NTag>
              </td>
              <td v-if="detailedMode" class="mono small-text">{{ log.code || "-" }}</td>
              <td>{{ log.message }}</td>
              <td v-if="detailedMode" class="mono small-text">{{ log.seq }}</td>
            </tr>
          </tbody>
        </table>
      </div>

      <div class="log-privacy">
        隐私说明：默认不记录 <span class="mono">type_text</span> 的用户键入文本明文（仅记录长度摘要）；高频连点按秒聚合；磁盘滚动日志独立保存（最多 5 个文件 × 5 MiB）。
      </div>
    </div>
  </div>
</template>
