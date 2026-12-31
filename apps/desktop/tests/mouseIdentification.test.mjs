import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const mi = await import("../src/utils/mouseIdentification.ts");
const { createMockTransport } = await import("../src/api/mock.ts");

function makeFakeTimers() {
  let now = 0;
  let seq = 0;
  const timers = new Map();
  return {
    now: () => now,
    setTimer: (fn, ms) => {
      seq += 1;
      timers.set(seq, { at: now + Math.max(0, ms), fn });
      return seq;
    },
    clearTimer: (id) => {
      timers.delete(id);
    },
    advance(ms) {
      const target = now + ms;
      for (;;) {
        let nextId = null;
        let nextAt = Infinity;
        for (const [id, t] of timers) {
          if (t.at <= target && (t.at < nextAt || (t.at === nextAt && nextId !== null && id < nextId))) {
            nextAt = t.at;
            nextId = id;
          }
        }
        if (nextId === null) break;
        const t = timers.get(nextId);
        timers.delete(nextId);
        now = t.at;
        t.fn();
      }
      now = target;
    },
    pendingCount: () => timers.size,
  };
}

test("识别模式生命周期：开启后每 5 秒续期一次，停止时清理心跳定时器并调用关闭", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });

  await lc.start();
  assert.equal(lc.isActive(), true);
  assert.equal(lc.isHeartbeatScheduled(), true);
  assert.deepEqual(calls, [true]);
  assert.equal(fake.pendingCount(), 1);

  fake.advance(4999);
  assert.deepEqual(calls, [true], "未满 5 秒不应续期");
  fake.advance(1);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true], "满 5 秒应续期一次");
  assert.equal(fake.pendingCount(), 1, "续期后重新安排下一次心跳");

  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true, true]);
  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true, true, true]);

  await lc.stop();
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0, "停止后不得残留心跳定时器");
  assert.deepEqual(calls, [true, true, true, true, false]);

  // 重复 stop 幂等；停止后继续推进时间不得再续期。
  await lc.stop();
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true, true, true, false]);
  assert.equal(fake.pendingCount(), 0);
});

test("识别模式生命周期：开启失败时清理定时器并回调 onError，不留幽灵心跳", async () => {
  const fake = makeFakeTimers();
  const errors = [];
  let attempts = 0;
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: async () => {
      attempts += 1;
      throw new Error("boom");
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
    onError: (e) => errors.push(e),
  });
  await lc.start();
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0);
  assert.equal(errors.length, 1);
  fake.advance(15000);
  await Promise.resolve();
  assert.equal(attempts, 1, "失败后不得继续心跳续期");
});

async function flushMicrotasks() {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
}

test("识别模式消除假开启：start 被拒（IDENT_FOREGROUND_NOT_ACTIVE）或返回未生效时 active=false 且不建心跳", async () => {
  for (const mode of ["reject", "notEffective"]) {
    const fake = makeFakeTimers();
    const errors = [];
    const failed = [];
    let attempts = 0;
    const lc = mi.createMouseIdentificationLifecycle({
      setEnabled: async (on) => {
        if (on) attempts += 1;
        if (mode === "reject") {
          throw { code: mi.IDENT_FOREGROUND_NOT_ACTIVE, message: "主窗口未处于系统前台，已保持默认鼠标行为" };
        }
        return on ? { enabled: false } : null;
      },
      setTimer: fake.setTimer,
      clearTimer: fake.clearTimer,
      onError: (e) => errors.push(e),
      onEnableFailed: (e) => failed.push(e),
    });
    await lc.start();
    await flushMicrotasks();
    assert.equal(lc.isActive(), false);
    assert.equal(lc.isHeartbeatScheduled(), false);
    assert.equal(fake.pendingCount(), 0);
    assert.equal(errors.length, 1);
    assert.equal(failed.length, 1);
    fake.advance(30000);
    await flushMicrotasks();
    assert.equal(attempts, 1, "开启失败后不得残留心跳继续请求");
  }
});

test("识别模式控制器：心跳续期返回 IDENT_FOREGROUND_NOT_ACTIVE 时同步 userEnabled=false、active=false 且不刷屏", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  const errors = [];
  let rejectHeartbeat = false;
  const controller = mi.createMouseIdentificationController({
    setEnabled: async (on) => {
      calls.push(on);
      if (on && rejectHeartbeat) {
        throw { code: mi.IDENT_FOREGROUND_NOT_ACTIVE, message: "主窗口未处于系统前台，已保持默认鼠标行为" };
      }
      return null;
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
    onError: (e) => errors.push(e),
  });

  await controller.setPageEnabled(true);
  assert.equal(controller.state().active, true);
  assert.equal(controller.state().userEnabled, true);

  rejectHeartbeat = true;
  fake.advance(5000);
  await flushMicrotasks();
  assert.equal(controller.state().active, false);
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().paused, false);
  assert.match(controller.state().notice, /主窗口未处于系统前台，已保持默认鼠标行为/);
  assert.equal(errors.length, 1);
  assert.equal(fake.pendingCount(), 0, "心跳失败必须清理下一次心跳定时器");

  const callsAfterFail = [...calls];
  fake.advance(60000);
  await flushMicrotasks();
  assert.deepEqual(calls, callsAfterFail, "失败后不得继续心跳请求");
  assert.equal(errors.length, 1, "失败后不得持续弹窗刷屏");

  // 系统前台恢复后由用户手动重新开启可恢复。
  rejectHeartbeat = false;
  await controller.setUserEnabled(true);
  assert.equal(controller.state().active, true);
  assert.equal(controller.state().userEnabled, true);
  assert.equal(controller.state().notice, "");
  await controller.dispose();
});

test("识别模式控制器：用户手动开启被后端前台检查拒绝时开关回落 userEnabled=false 并显示明确原因", async () => {
  const fake = makeFakeTimers();
  const errors = [];
  const controller = mi.createMouseIdentificationController({
    setEnabled: async (on) => {
      if (on) {
        throw { code: mi.IDENT_FOREGROUND_NOT_ACTIVE, message: "主窗口未处于系统前台，已保持默认鼠标行为" };
      }
      return null;
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
    onError: (e) => errors.push(e),
  });

  await controller.setPageEnabled(true);
  await flushMicrotasks();
  assert.deepEqual(controller.state(), {
    userEnabled: false,
    active: false,
    paused: false,
    notice: "主窗口未处于系统前台，已保持默认鼠标行为",
  });
  assert.equal(errors.length, 1);
  assert.equal(fake.pendingCount(), 0);

  // 后续前台/焦点抖动不会自动重开或再次报错。
  controller.setWindowForeground(false, true);
  controller.setWindowForeground(true, true);
  await flushMicrotasks();
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().active, false);
  assert.equal(errors.length, 1);
  await controller.dispose();
});

test("识别模式生命周期：start 未完成即 stop 时以最后意图为准，不残留开启状态", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  let releaseStart = null;
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: (on) => {
      calls.push(on);
      if (on && !releaseStart) {
        return new Promise((resolve) => {
          releaseStart = resolve;
        });
      }
      return Promise.resolve();
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  const startPromise = lc.start();
  assert.equal(lc.isActive(), true);
  const stopPromise = lc.stop();
  await stopPromise;
  releaseStart();
  await startPromise;
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0);
  assert.deepEqual(calls, [true, false]);
  fake.advance(20000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false], "停止后旧心跳不得再续期");
});

test("识别模式生命周期：失焦/隐藏立即停止且不再续期，恢复后可重新 start", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  await lc.start();
  assert.equal(lc.isActive(), true);
  assert.equal(lc.isHeartbeatScheduled(), true);

  // 失焦：立即 stop（调用 setEnabled(false)、清心跳），后续超过心跳间隔不再发 enable。
  lc.setFocused(false);
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0, "失焦后不得残留心跳定时器");
  assert.deepEqual(calls, [true, false]);
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false], "失焦停止后不得再续期");

  // 后台调用 start 无效；恢复聚焦后重新 start 恢复心跳。
  await lc.start();
  assert.equal(lc.isActive(), false);
  assert.deepEqual(calls, [true, false]);
  lc.setFocused(true);
  await lc.start();
  assert.equal(lc.isActive(), true);
  assert.equal(lc.isHeartbeatScheduled(), true);
  assert.deepEqual(calls, [true, false, true]);
  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false, true, true]);

  // 文档隐藏（visibilitychange hidden）同样立即停止且不再续期。
  lc.setVisible(false);
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0);
  assert.deepEqual(calls, [true, false, true, true, false]);
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false, true, true, false]);
  lc.setVisible(true);
  await lc.start();
  assert.equal(lc.isActive(), true);
  assert.deepEqual(calls, [true, false, true, true, false, true]);
});

test("识别模式生命周期：start 在途时失焦/停止，Promise 晚到不得复活心跳", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  let releaseStart = null;
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: (on) => {
      calls.push(on);
      if (on && !releaseStart) {
        return new Promise((resolve) => {
          releaseStart = resolve;
        });
      }
      return Promise.resolve();
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  const startPromise = lc.start();
  assert.equal(lc.isActive(), true);
  lc.setFocused(false);
  assert.equal(lc.isActive(), false);
  assert.deepEqual(calls, [true, false]);
  releaseStart();
  await startPromise;
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0);
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false], "晚到的 start Promise 不得重新打开或留下心跳");
});

test("识别模式控制器：失焦暂停/恢复，外部切方案/总开关/急停关闭且不自动重开，手动重开恢复", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  const controller = mi.createMouseIdentificationController({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  await controller.setPageEnabled(true);
  assert.deepEqual(calls, [true]);
  assert.equal(controller.state().active, true);
  assert.equal(controller.state().userEnabled, true);
  assert.equal(controller.state().paused, false);

  // 失焦：立即 stop，页面开关保持开并标记暂停；心跳停止后推进时间不续期。
  controller.setWindowForeground(false, true);
  assert.equal(controller.state().active, false);
  assert.equal(controller.state().userEnabled, true);
  assert.equal(controller.state().paused, true);
  assert.deepEqual(calls, [true, false]);
  assert.equal(fake.pendingCount(), 0);
  fake.advance(20000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false]);

  // 回到前台：自动恢复（无需反复手动开关）。
  controller.setWindowForeground(true, true);
  await Promise.resolve();
  assert.equal(controller.state().active, true);
  assert.equal(controller.state().paused, false);
  assert.deepEqual(calls, [true, false, true]);

  // 外部切方案：开关关闭、心跳停止、提示可见；不自动重开。
  controller.notifyProfileChanged();
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().active, false);
  assert.match(controller.state().notice, /方案切换/);
  assert.deepEqual(calls, [true, false, true, false]);
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false, true, false], "外部关闭后心跳不得复活识别模式");
  assert.equal(controller.state().userEnabled, false);

  // 手动重新打开：清提示并恢复心跳。
  await controller.setUserEnabled(true);
  assert.equal(controller.state().userEnabled, true);
  assert.equal(controller.state().active, true);
  assert.equal(controller.state().notice, "");
  assert.deepEqual(calls, [true, false, true, false, true]);
  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false, true, false, true, true]);

  // 总开关变化 / 急停：同样关闭且不自动重开。
  controller.notifyMasterChanged();
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().active, false);
  assert.match(controller.state().notice, /总开关变化/);
  await controller.setUserEnabled(true);
  assert.equal(controller.state().active, true);
  controller.notifyEmergencyStopped();
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().active, false);
  assert.match(controller.state().notice, /急停/);

  // 后台手动打开：开关可开但不发 enable/不建心跳；回前台后自动恢复。
  controller.setWindowForeground(false, true);
  const callsBeforeBackgroundEnable = calls.length;
  await controller.setUserEnabled(true);
  assert.equal(controller.state().userEnabled, true);
  assert.equal(controller.state().active, false);
  assert.equal(controller.state().paused, true);
  assert.equal(calls.length, callsBeforeBackgroundEnable, "后台不得发送 enable/心跳");
  controller.setWindowForeground(true, true);
  await Promise.resolve();
  assert.equal(controller.state().active, true);
  assert.ok(calls.length > callsBeforeBackgroundEnable);

  await controller.dispose();
  assert.equal(controller.state().active, false);
  fake.advance(30000);
  await Promise.resolve();
  assert.equal(controller.state().active, false);
  assert.equal(fake.pendingCount(), 0);
});

test("识别模式控制器：store 切方案/总开关事件触发外部关闭且心跳停止，手动重开恢复", async () => {
  const { createPinia, setActivePinia } = await import("pinia");
  const { watch } = await import("vue");
  const { setIpcTransport } = await import("../src/api/index.ts");
  const { useEngineStore } = await import("../src/stores/engine.ts");
  setActivePinia(createPinia());
  const transport = createMockTransport();
  setIpcTransport(transport);
  const store = useEngineStore();
  await store.init();

  const fake = makeFakeTimers();
  const calls = [];
  const controller = mi.createMouseIdentificationController({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  const stopProfileWatch = watch(
    () => store.profileChangeSeq,
    (next, prev) => {
      if (next !== prev) controller.notifyProfileChanged();
    },
    { flush: "sync" },
  );
  const stopMasterWatch = watch(
    () => store.engineStatus?.masterEnabled,
    (next, prev) => {
      if (prev !== undefined && next !== prev) controller.notifyMasterChanged();
    },
    { flush: "sync" },
  );

  await controller.setPageEnabled(true);
  assert.deepEqual(calls, [true]);

  // 触发 store 的 profile-changed（Mock switch_profile 会 emit 该事件）→ 外部自动关闭。
  const other = await transport.invoke("create_profile", { name: "识别模式测试方案" });
  await store.refreshProfiles();
  await store.switchProfile(other.id);
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().active, false);
  assert.match(controller.state().notice, /方案切换/);
  const callsAfterDisable = [...calls];
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, callsAfterDisable, "切方案外部关闭后心跳不得自动重开");

  // 手动重新打开后恢复心跳。
  await controller.setUserEnabled(true);
  assert.equal(controller.state().active, true);
  assert.equal(controller.state().notice, "");

  // 总开关状态变化同样触发外部关闭。
  await store.setMasterEnabled(true);
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().active, false);
  assert.match(controller.state().notice, /总开关变化/);
  const callsAfterMaster = [...calls];
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, callsAfterMaster);

  stopProfileWatch();
  stopMasterWatch();
  await controller.dispose();
  store.dispose();
});

test("暂停宏触发按钮流程：内部标记跳过外部关闭并立即 reassert，识别保持开启且心跳恢复", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  let masterEnabled = true;
  const controller = mi.createMouseIdentificationController({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  let coordinator = null;
  coordinator = mi.createMasterPauseCoordinator({
    setMasterEnabled: async (enabled) => {
      const prev = masterEnabled;
      masterEnabled = enabled;
      // 模拟组件 watcher：只有应传播的外部开关变化才调用 notifyMasterChanged。
      if (coordinator.shouldPropagateMasterChange(enabled, prev)) {
        controller.notifyMasterChanged();
      }
    },
    reassertIdentification: () => controller.reassert(),
  });

  await controller.setPageEnabled(true);
  assert.deepEqual(calls, [true]);
  assert.equal(controller.state().active, true);

  await coordinator.pauseForRecognition();
  assert.equal(masterEnabled, false, "按钮必须确实关闭总开关");
  assert.equal(controller.state().userEnabled, true, "按钮关闭总开关不得关闭识别开关");
  assert.equal(controller.state().active, true, "识别模式必须保持生效");
  assert.equal(controller.state().notice, "", "不得出现总开关变化自动关闭提示");
  assert.equal(controller.state().paused, false);
  assert.equal(coordinator.isInternalPause(), false, "流程结束后内部标记必须复位");
  // 初始开启 + reassert 重新声明（后端关闭总开关时强制关闭识别后立即恢复）
  assert.deepEqual(calls, [true, true]);
  assert.equal(fake.pendingCount(), 1, "reassert 后心跳定时器仍在");
  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true, true], "等待 >5s 后心跳继续发送 enable 续期");
  assert.equal(controller.state().active, true);
});

test("暂停宏触发协调器：其他来源总开关变化仍传播并关闭识别", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  const controller = mi.createMouseIdentificationController({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  const coordinator = mi.createMasterPauseCoordinator({
    setMasterEnabled: async () => undefined,
    reassertIdentification: () => controller.reassert(),
  });

  await controller.setPageEnabled(true);
  // 顶栏/托盘/热键直接产生 true→false：内部标记为 false，必须传播。
  assert.equal(coordinator.shouldPropagateMasterChange(false, true), true);
  controller.notifyMasterChanged();
  assert.equal(controller.state().userEnabled, false);
  assert.equal(controller.state().active, false);
  assert.match(controller.state().notice, /总开关/);

  // false→true 同样传播（并保持内部标记清理）。
  assert.equal(coordinator.shouldPropagateMasterChange(true, false), true);
  await controller.setUserEnabled(true);
  assert.equal(coordinator.shouldPropagateMasterChange(true, false), true);
  controller.notifyMasterChanged();
  assert.equal(controller.state().userEnabled, false);
});

test("暂停宏触发协调器：关闭总开关失败时复位内部标记且不误关识别", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  const controller = mi.createMouseIdentificationController({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  let reassertCalls = 0;
  const coordinator = mi.createMasterPauseCoordinator({
    setMasterEnabled: async () => {
      throw new Error("boom");
    },
    reassertIdentification: async () => {
      reassertCalls += 1;
      await controller.reassert();
    },
  });

  await controller.setPageEnabled(true);
  assert.deepEqual(calls, [true]);
  await assert.rejects(coordinator.pauseForRecognition(), /boom/);
  assert.equal(reassertCalls, 0, "失败不得执行 reassert");
  assert.equal(coordinator.isInternalPause(), false);
  assert.equal(coordinator.isRunning(), false);
  assert.equal(controller.state().userEnabled, true);
  assert.equal(controller.state().active, true);
  assert.equal(controller.state().notice, "");
  // 标记已复位：之后其他来源的 false→true/false 变化仍正常传播。
  assert.equal(coordinator.shouldPropagateMasterChange(false, true), true);
  // 心跳仍按原周期工作。
  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true]);
});

test("contextmenu 守卫：开启期间取消默认行为，关闭后恢复允许，dispose 后彻底移除监听", () => {
  const listeners = new Set();
  const target = {
    addEventListener(type, fn) {
      assert.equal(type, "contextmenu");
      listeners.add(fn);
    },
    removeEventListener(type, fn) {
      assert.equal(type, "contextmenu");
      listeners.delete(fn);
    },
  };
  const dispatch = () => {
    const ev = { prevented: false, preventDefault() { this.prevented = true; } };
    for (const fn of [...listeners]) fn(ev);
    return ev.prevented;
  };

  let active = true;
  const dispose = mi.attachContextMenuGuard(target, () => active);
  assert.equal(listeners.size, 1);
  assert.equal(dispatch(), true, "开启识别模式时 contextmenu 默认行为被取消");

  active = false;
  assert.equal(dispatch(), false, "关闭识别模式后恢复允许右键菜单");

  active = true;
  dispose();
  dispose(); // 重复 dispose 幂等
  assert.equal(listeners.size, 0);
  assert.equal(dispatch(), false, "移除监听后不再拦截");
});

test("Mock set_mouse_identification_mode 幂等且仅在状态翻转时写日志；状态含 uiAccess=false", async () => {
  const t = createMockTransport();
  const logs = [];
  await t.listen("engine://logs", (batch) => logs.push(...batch.entries));

  const st = await t.invoke("get_engine_status", {});
  assert.equal(st.uiAccess, false);

  await t.invoke("set_mouse_identification_mode", { enabled: true });
  await t.invoke("set_mouse_identification_mode", { enabled: true });
  assert.equal(
    logs.filter((l) => l.message.includes("已开启鼠标按键识别模式")).length,
    1,
  );
  await t.invoke("set_mouse_identification_mode", { enabled: false });
  await t.invoke("set_mouse_identification_mode", { enabled: false });
  assert.equal(
    logs.filter((l) => l.message.includes("已关闭鼠标按键识别模式")).length,
    1,
  );
});
