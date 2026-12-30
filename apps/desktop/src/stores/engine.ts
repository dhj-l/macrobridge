import { defineStore } from "pinia";
import { ref } from "vue";
import {
  EVENT_NAMES,
  invokeCommand,
  listenEvent,
  toApiError,
  type AdapterInfo,
  type AppSettings,
  type EngineEventName,
  type EngineStatusDto,
  type EventPayload,
  type LogEntryDto,
  type MacroSummaryDto,
  type PlaybackMode,
  type Profile,
  type ProfileChangedEvent,
  type ProfileSwitchSource,
  type ProfilesStateDto,
  type RunningTaskDto,
  type SelfTestEvent,
  type TasksChangedEvent,
  type UnlistenFn,
} from "../api";
import { dedupeLogsBySeq, pushBoundedFront, ThrottleMerger } from "../utils/throttle";
import { PLAYBACK_MODE_SHORT_LABELS } from "../utils/labels";

export interface MacroRunObservation {
  id: string;
  finishedAt: string;
  profileName: string;
  modeLabel: string;
  resultLabel: string;
  resultKind: "success" | "warning" | "error" | "info";
  durationMs: number;
  sourceLabel: string;
}

interface TrackedTask {
  dto: RunningTaskDto;
  lastElapsed: number;
}

export const useEngineStore = defineStore("engine", () => {
  const engineStatus = ref<EngineStatusDto | null>(null);
  const profiles = ref<Profile[]>([]);
  const profilesActiveId = ref<string>("");
  const profilesMasterEnabled = ref<boolean>(false);
  const macros = ref<MacroSummaryDto[]>([]);
  const adapters = ref<AdapterInfo[]>([]);
  const settings = ref<AppSettings | null>(null);

  const runningTasks = ref<RunningTaskDto[]>([]);
  const tasksMaxConcurrent = ref<number>(8);
  const lastTasksSnapshotAt = ref<number>(Date.now());

  const logs = ref<LogEntryDto[]>([]);
  const selfTestEvents = ref<SelfTestEvent[]>([]);

  const initialized = ref(false);
  const initializing = ref(false);
  const initError = ref<string | null>(null);

  const profileNotice = ref<{ name: string; source: ProfileSwitchSource } | null>(null);
  /** 每次收到 `engine://profile-changed` 递增，供页面感知热键/托盘/界面切方案（即使方案未变）。 */
  const profileChangeSeq = ref(0);

  const observations = ref<Record<string, MacroRunObservation[]>>({});

  let unlisteners: UnlistenFn[] = [];
  let disposed = false;
  let initPromise: Promise<void> | null = null;
  let noticeTimer: ReturnType<typeof setTimeout> | null = null;

  const trackedTasks = new Map<string, TrackedTask>();
  let lastEmergencyAt = 0;
  let lastMasterOffAt = 0;
  let lastRateLimitAt = 0;

  function makeObservationId(): string {
    try {
      return crypto.randomUUID();
    } catch {
      return `obs-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    }
  }

  function recordObservation(
    macroId: string,
    entry: Omit<MacroRunObservation, "id">,
  ): void {
    if (!macroId) return;
    const item: MacroRunObservation = { ...entry, id: makeObservationId() };
    const prev = observations.value[macroId] ?? [];
    observations.value[macroId] = [item, ...prev].slice(0, 50);
  }

  function getObservations(macroId: string): MacroRunObservation[] {
    return observations.value[macroId] ?? [];
  }

  function applyTasksSnapshot(payload: TasksChangedEvent): void {
    runningTasks.value = payload.tasks;
    tasksMaxConcurrent.value = payload.maxConcurrentTasks;
    lastTasksSnapshotAt.value = Date.now();

    const seen = new Set<string>();
    for (const task of payload.tasks) {
      seen.add(task.taskId);
      const prev = trackedTasks.get(task.taskId);
      trackedTasks.set(task.taskId, {
        dto: task,
        lastElapsed: Math.max(task.elapsedMs, prev?.lastElapsed ?? 0),
      });
    }

    // 从活动快照消失的任务记录一条生命周期结束观测（前端观测来源，最多每宏 50 条）
    for (const [taskId, tracked] of [...trackedTasks.entries()]) {
      if (seen.has(taskId)) continue;
      trackedTasks.delete(taskId);
      const t = tracked.dto;
      const now = Date.now();
      let resultLabel = "完成";
      let resultKind: MacroRunObservation["resultKind"] = "success";
      if (now - lastEmergencyAt < 5000 || engineStatus.value?.emergencyStopped) {
        resultLabel = "急停取消";
        resultKind = "error";
      } else if (now - lastRateLimitAt < 5000 || engineStatus.value?.runState === "rateLimited") {
        resultLabel = "超速率保护停机";
        resultKind = "error";
      } else if (now - lastMasterOffAt < 5000) {
        resultLabel = "总开关关闭取消";
        resultKind = "warning";
      } else if (t.state === "stopping") {
        resultLabel = "手动/停止取消";
        resultKind = "warning";
      } else if (t.mode === "holdRepeat") {
        resultLabel = "用户松开取消";
        resultKind = "warning";
      } else if (t.mode === "toggle") {
        resultLabel = "再次按下/手动停止";
        resultKind = "warning";
      } else if (t.mode === "pressReleasePair") {
        resultLabel = "完成（成对会话结束）";
        resultKind = "success";
      }

      if (t.macroId) {
        recordObservation(t.macroId, {
          finishedAt: new Date(now).toISOString(),
          profileName: t.profileName,
          modeLabel: PLAYBACK_MODE_SHORT_LABELS[t.mode as PlaybackMode] ?? t.mode,
          resultLabel,
          resultKind,
          durationMs: tracked.lastElapsed,
          sourceLabel: t.isLiveTest ? "真实测试任务事件" : "引擎任务事件",
        });
      }
    }
  }

  const tasksMerger = new ThrottleMerger<TasksChangedEvent>(100, applyTasksSnapshot);

  function applyProfilesState(dto: ProfilesStateDto): void {
    profiles.value = [...dto.profiles].sort((a, b) => a.order - b.order);
    profilesActiveId.value = dto.activeProfileId;
    profilesMasterEnabled.value = dto.masterEnabled;
  }

  function mergeLogs(entries: LogEntryDto[]): void {
    logs.value = dedupeLogsBySeq(logs.value, entries, 500);
  }

  function clearLogs(): void {
    logs.value = [];
  }

  function clearSelfTestEvents(): void {
    selfTestEvents.value = [];
  }

  function setRunningTasks(tasks: RunningTaskDto[]): void {
    applyTasksSnapshot({
      tasks,
      activeCount: tasks.length,
      maxConcurrentTasks: engineStatus.value?.maxConcurrentTasks ?? tasksMaxConcurrent.value,
    });
  }

  function triggerProfileNotice(name: string, source: ProfileSwitchSource): void {
    profileNotice.value = { name, source };
    if (noticeTimer) clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => {
      profileNotice.value = null;
      noticeTimer = null;
    }, 1500);
  }

  async function subscribeAll(): Promise<void> {
    const register = async <E extends EngineEventName>(
      event: E,
      handler: (payload: EventPayload<E>) => void,
    ) => {
      try {
        const unlisten = await listenEvent(event, handler);
        if (disposed) {
          unlisten();
          return;
        }
        unlisteners.push(unlisten);
      } catch {
        // 单个事件订阅失败不阻塞其余初始化，initError 由命令拉取阶段汇总
      }
    };

    await Promise.all([
      register(EVENT_NAMES.status, (s) => {
        const prevRunState = engineStatus.value?.runState;
        if (s.emergencyStopped && !engineStatus.value?.emergencyStopped) {
          lastEmergencyAt = Date.now();
        }
        if (s.runState === "rateLimited" && prevRunState !== "rateLimited") {
          lastRateLimitAt = Date.now();
        }
        if (!s.masterEnabled && prevRunState === "running") {
          lastMasterOffAt = Date.now();
        }
        engineStatus.value = s;
      }),
      register(EVENT_NAMES.profileChanged, (p: ProfileChangedEvent) => {
        profileChangeSeq.value += 1;
        triggerProfileNotice(p.name, p.source);
        void refreshProfiles().catch(() => undefined);
        void refreshEngineStatus().catch(() => undefined);
      }),
      register(EVENT_NAMES.tasksChanged, (p) => {
        tasksMerger.push(p);
      }),
      register(EVENT_NAMES.logs, (batch) => {
        mergeLogs(batch.entries);
      }),
      register(EVENT_NAMES.selfTest, (ev: SelfTestEvent) => {
        if (ev.kind !== "mouseDown" && ev.kind !== "mouseUp" && ev.kind !== "keyDown" && ev.kind !== "keyUp") {
          return;
        }
        selfTestEvents.value = pushBoundedFront(selfTestEvents.value, ev, 200);
      }),
    ]);
  }

  async function runInitialFetch(): Promise<void> {
    const results = await Promise.allSettled([
      invokeCommand("get_engine_status", {}),
      invokeCommand("list_profiles", {}),
      invokeCommand("get_settings", {}),
      invokeCommand("list_macros", {}),
      invokeCommand("list_adapters", {}),
    ]);

    const [st, pr, se, ma, ad] = results;
    if (st.status === "fulfilled") engineStatus.value = st.value;
    if (pr.status === "fulfilled") applyProfilesState(pr.value);
    if (se.status === "fulfilled") settings.value = se.value;
    if (ma.status === "fulfilled") macros.value = ma.value;
    if (ad.status === "fulfilled") adapters.value = ad.value;

    const failed = results
      .map((r, idx) => {
        if (r.status === "fulfilled") return null;
        const names = ["引擎状态", "方案列表", "全局设置", "宏库列表", "适配器列表"];
        const err = toApiError(r.reason);
        return `${names[idx]}加载失败（${err.code}）：${err.message}`;
      })
      .filter((x): x is string => x !== null);

    initError.value = failed.length > 0 ? failed.join("；") : null;
    initialized.value = true;
  }

  function init(force = false): Promise<void> {
    if (initPromise && !force) return initPromise;
    disposed = false;
    initializing.value = true;
    initPromise = (async () => {
      try {
        await subscribeAll();
        await runInitialFetch();
      } catch (e) {
        initError.value = toApiError(e).message;
        initialized.value = true;
      } finally {
        initializing.value = false;
      }
    })();
    return initPromise;
  }

  function dispose(): void {
    disposed = true;
    for (const u of unlisteners) {
      try {
        u();
      } catch {
        // 忽略卸载时的清理异常
      }
    }
    unlisteners = [];
    tasksMerger.dispose();
    if (noticeTimer) {
      clearTimeout(noticeTimer);
      noticeTimer = null;
    }
    initPromise = null;
  }

  async function refreshEngineStatus(): Promise<EngineStatusDto> {
    const s = await invokeCommand("get_engine_status", {});
    engineStatus.value = s;
    return s;
  }

  async function refreshProfiles(): Promise<void> {
    const p = await invokeCommand("list_profiles", {});
    applyProfilesState(p);
  }

  async function refreshMacros(): Promise<void> {
    macros.value = await invokeCommand("list_macros", {});
  }

  async function refreshSettings(): Promise<AppSettings> {
    const s = await invokeCommand("get_settings", {});
    settings.value = s;
    return s;
  }

  async function switchProfile(id: string): Promise<EngineStatusDto> {
    const s = await invokeCommand("switch_profile", { id });
    engineStatus.value = s;
    profilesActiveId.value = s.activeProfileId;
    return s;
  }

  async function switchProfileRelative(delta: number): Promise<EngineStatusDto> {
    const s = await invokeCommand("switch_profile_relative", { delta });
    engineStatus.value = s;
    profilesActiveId.value = s.activeProfileId;
    return s;
  }

  async function setMasterEnabled(enabled: boolean): Promise<EngineStatusDto> {
    const s = await invokeCommand("set_master_enabled", { enabled });
    engineStatus.value = s;
    return s;
  }

  async function emergencyStop(): Promise<EngineStatusDto> {
    lastEmergencyAt = Date.now();
    const s = await invokeCommand("emergency_stop", {});
    engineStatus.value = s;
    return s;
  }

  return {
    engineStatus,
    profiles,
    profilesActiveId,
    profilesMasterEnabled,
    macros,
    adapters,
    settings,
    runningTasks,
    tasksMaxConcurrent,
    lastTasksSnapshotAt,
    logs,
    selfTestEvents,
    initialized,
    initializing,
    initError,
    profileNotice,
    profileChangeSeq,
    init,
    dispose,
    refreshEngineStatus,
    refreshProfiles,
    refreshMacros,
    refreshSettings,
    switchProfile,
    switchProfileRelative,
    setMasterEnabled,
    emergencyStop,
    applyProfilesState,
    setRunningTasks,
    mergeLogs,
    clearLogs,
    clearSelfTestEvents,
    recordObservation,
    getObservations,
  };
});
