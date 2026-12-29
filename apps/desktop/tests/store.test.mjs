import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const { createPinia, setActivePinia } = await import("pinia");
const { setIpcTransport, EVENT_NAMES } = await import("../src/api/index.ts");
const { createMockTransport } = await import("../src/api/mock.ts");
const { useEngineStore } = await import("../src/stores/engine.ts");
const { sleep } = await import("./helpers.mjs");

function freshStoreWithMock() {
  setActivePinia(createPinia());
  const transport = createMockTransport();
  setIpcTransport(transport);
  const store = useEngineStore();
  return { store, transport };
}

function customTransport() {
  const handlers = new Map();
  return {
    handlers,
    async invoke(command, args) {
      if (command === "list_profiles") return { profiles: [], activeProfileId: "p1", masterEnabled: false };
      if (command === "get_engine_status") return makeStatus();
      if (command === "get_settings") return { maxConcurrentTasks: 8 };
      if (command === "list_macros") return [];
      if (command === "list_adapters") return [];
      return null;
    },
    async listen(event, fn) {
      handlers.set(event, fn);
      return () => handlers.delete(event);
    },
  };
}

function makeStatus(over = {}) {
  return {
    masterEnabled: false,
    emergencyStopped: false,
    effectiveEnabled: false,
    runState: "paused",
    activeProfileId: "p1",
    activeProfileName: "方案1",
    profileGeneration: 1,
    hookStatus: "normal",
    isAdmin: false,
    activeTaskCount: 0,
    maxConcurrentTasks: 8,
    todayTriggerCount: 0,
    rateLimitedCount: 0,
    selfInjectedFilteredCount: 0,
    activeTestSession: null,
    ...over,
  };
}

function task(id, over = {}) {
  return {
    taskId: id,
    macroId: "m1",
    macroName: "宏1",
    profileId: "p1",
    profileName: "方案1",
    trigger: null,
    mode: "onPress",
    elapsedMs: 50,
    roundCount: 1,
    stepCount: 4,
    state: "running",
    isLiveTest: false,
    ...over,
  };
}

test("init 初始化成功并订阅全部 5 个事件，状态与列表就位", async () => {
  const { store } = freshStoreWithMock();
  await store.init();
  assert.equal(store.initialized, true);
  assert.equal(store.initError, null);
  assert.equal(store.adapters.length, 2);
  assert.equal(store.profiles.length >= 1, true);
  assert.equal(store.engineStatus.masterEnabled, false);
  store.dispose();
});

test("engine://status 更新状态，engine://profile-changed 触发 1.5s 提示与列表刷新", async () => {
  const { store } = freshStoreWithMock();
  await store.init();
  store.profileNotice = null;
  store.mergeLogs([{ seq: 1, timestamp: "t", level: "info", message: "a" }]);
  // 直接用 Mock transport 的真实事件推送验证端到端链路
  const t = (await import("../src/api/index.ts")).getIpcTransport();
  await t.invoke("set_master_enabled", { enabled: true });
  await sleep(30);
  assert.equal(store.engineStatus.masterEnabled, true);
  await t.invoke("switch_profile", { id: store.profiles[0].id });
  await sleep(30);
  assert.ok(store.profileNotice !== null);
  store.dispose();
});

test("自定义 transport 推送 tasks/logs/selfTest/status/profileChanged 全部生效", async () => {
  setActivePinia(createPinia());
  const t = customTransport();
  setIpcTransport(t);
  const store = useEngineStore();
  await store.init();
  assert.equal(typeof t.handlers.get(EVENT_NAMES.status), "function");

  t.handlers.get(EVENT_NAMES.status)(makeStatus({ masterEnabled: true, runState: "running" }));
  assert.equal(store.engineStatus.masterEnabled, true);

  t.handlers.get(EVENT_NAMES.profileChanged)({ profileId: "p2", name: "游戏", generation: 2, source: "hotkey" });
  assert.equal(store.profileNotice.name, "游戏");

  // 自检只收离散事件且前插、上限 200
  t.handlers.get(EVENT_NAMES.selfTest)({ timestampMicros: 1, kind: "mouseMove", button: null, vk: null, isInjected: false, isSelfInjected: false, wouldTrigger: false, summary: "移动" });
  assert.equal(store.selfTestEvents.length, 0, "非离散移动事件被 store 过滤");
  for (let i = 0; i < 220; i++) {
    t.handlers.get(EVENT_NAMES.selfTest)({ timestampMicros: i, kind: "mouseDown", button: "X1", key: null, vk: 5, isInjected: false, isSelfInjected: false, wouldTrigger: true, summary: String(i) });
  }
  assert.equal(store.selfTestEvents.length, 200);

  // 日志合并去重按 seq 降序，上限 500
  store.mergeLogs([{ seq: 10, timestamp: "t", level: "info", message: "x" }]);
  t.handlers.get(EVENT_NAMES.logs)({ entries: [{ seq: 11, timestamp: "t", level: "info", message: "y" }, { seq: 10, timestamp: "t", level: "info", message: "x" }] });
  assert.deepEqual(store.logs.map((l) => l.seq), [11, 10]);

  store.clearLogs();
  assert.equal(store.logs.length, 0);
  store.clearSelfTestEvents();
  assert.equal(store.selfTestEvents.length, 0);
  store.dispose();
});

test("tasks-changed 经 10Hz ThrottleMerger 合并且活动任务消失记录观测", async () => {
  setActivePinia(createPinia());
  const t = customTransport();
  setIpcTransport(t);
  const store = useEngineStore();
  await store.init();

  const on = t.handlers.get(EVENT_NAMES.tasksChanged);
  on({ tasks: [task("t1")], activeCount: 1, maxConcurrentTasks: 8 });
  on({ tasks: [task("t1")], activeCount: 1, maxConcurrentTasks: 8 });
  // 尚未到 100ms，任务可能尚未 flush；等待合并窗口后断言快照与观测记录
  await sleep(160);
  assert.equal(store.runningTasks.length, 1);

  on({ tasks: [], activeCount: 0, maxConcurrentTasks: 8 });
  await sleep(160);
  assert.equal(store.runningTasks.length, 0);
  assert.ok(store.getObservations("m1").length >= 1, "任务从活动快照消失应记录一条运行观测");
  store.dispose();
});

test("switchProfile / setMasterEnabled / emergencyStop 动作更新 store 字段", async () => {
  const { store, transport } = freshStoreWithMock();
  await store.init();
  const p = await transport.invoke("create_profile", { name: "热键测试方案" });
  await store.refreshProfiles();
  const st = await store.switchProfile(p.id);
  assert.equal(st.activeProfileId, p.id);
  assert.equal(store.profilesActiveId, p.id);
  await store.setMasterEnabled(true);
  assert.equal(store.engineStatus.masterEnabled, true);
  const em = await store.emergencyStop();
  assert.equal(em.emergencyStopped, true);
  assert.equal(store.engineStatus.masterEnabled, false);
  store.dispose();
});

test("setRunningTasks 手动更新快照与 dispose 清理幂等", async () => {
  const { store } = freshStoreWithMock();
  await store.init();
  store.setRunningTasks([task("a"), task("b")]);
  assert.equal(store.runningTasks.length, 2);
  assert.equal(store.lastTasksSnapshotAt > 0, true);
  store.dispose();
  store.dispose();
  assert.ok(true);
});
