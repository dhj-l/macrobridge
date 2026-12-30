import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const {
  parseRuleListInput,
  formatRuleListInput,
  validateAutoSwitchSettings,
  formatLockRemaining,
  describeAutoSwitchStatus,
} = await import("../src/utils/autoSwitch.ts");
const { createMockTransport } = await import("../src/api/mock.ts");

test("规则列表输入解析与格式化", () => {
  assert.deepEqual(parseRuleListInput("yuanshen.exe, game*.exe\n\n  chrome.exe ， notepad.exe "), [
    "yuanshen.exe",
    "game*.exe",
    "chrome.exe",
    "notepad.exe",
  ]);
  assert.deepEqual(parseRuleListInput("   \n , "), []);
  assert.equal(formatRuleListInput(["a.exe", "b.exe"]), "a.exe\nb.exe");
  assert.equal(formatRuleListInput(null), "");
});

test("自动切换设置校验范围", () => {
  assert.equal(validateAutoSwitchSettings({ manualLockMinutes: 0, foregroundPollMs: 100 }), null);
  assert.equal(validateAutoSwitchSettings({ manualLockMinutes: 1440, foregroundPollMs: 2000 }), null);
  assert.ok(validateAutoSwitchSettings({ manualLockMinutes: -1, foregroundPollMs: 250 }));
  assert.ok(validateAutoSwitchSettings({ manualLockMinutes: 1441, foregroundPollMs: 250 }));
  assert.ok(validateAutoSwitchSettings({ manualLockMinutes: 1.5, foregroundPollMs: 250 }));
  assert.ok(validateAutoSwitchSettings({ manualLockMinutes: 30, foregroundPollMs: 99 }));
  assert.ok(validateAutoSwitchSettings({ manualLockMinutes: 30, foregroundPollMs: 2001 }));
});

test("锁定倒计时格式化与状态摘要文案", () => {
  assert.equal(formatLockRemaining(null), "一直锁定直到解除");
  assert.equal(formatLockRemaining(undefined), "一直锁定直到解除");
  assert.equal(formatLockRemaining(0), "已到期");
  assert.equal(formatLockRemaining(45), "45 秒");
  assert.equal(formatLockRemaining(90), "1 分 30 秒");
  assert.equal(formatLockRemaining(120), "2 分");
  assert.equal(formatLockRemaining(3660), "1 小时 1 分");

  const profiles = [
    { id: "p1", name: "办公方案" },
    { id: "p2", name: "游戏方案" },
  ];
  const locked = describeAutoSwitchStatus(
    {
      enabled: true,
      locked: true,
      lockRemainingSec: 90,
      currentForegroundProcess: "chrome.exe",
      matchedProfileId: "p1",
    },
    profiles,
  );
  assert.equal(locked.locked, true);
  assert.equal(locked.lockText, "1 分 30 秒");
  assert.equal(locked.matchedText, "办公方案");
  assert.ok(locked.summary.includes("手动锁定剩余：1 分 30 秒"));
  assert.ok(locked.summary.includes("前台：chrome.exe"));

  const unlocked = describeAutoSwitchStatus(
    { enabled: false, locked: false },
    profiles,
  );
  assert.equal(unlocked.enabled, false);
  assert.equal(unlocked.foregroundText, "（未检测到前台应用）");
  assert.equal(unlocked.matchedText, "未命中规则（按默认方案）");
  assert.ok(unlocked.summary.includes("自动切换已禁用"));
});

test("Mock 自动切换状态、手动锁定与规则更新", async () => {
  const t = createMockTransport();
  const initial = await t.invoke("get_auto_switch_status", {});
  assert.equal(initial.enabled, true);
  assert.equal(initial.locked, false);

  const profiles = await t.invoke("list_profiles", {});
  const game = profiles.profiles.find((p) => p.id === "profile-game");
  assert.deepEqual(game.autoSwitchRule.processNames, ["yuanshen.exe"]);

  const updated = await t.invoke("update_profile_auto_switch_rule", {
    profileId: "profile-office",
    rule: {
      processNames: ["chrome.exe", "notepad.exe || code.exe"],
      excludePathSubstrings: ["D:\\Portable"],
    },
  });
  assert.deepEqual(updated.autoSwitchRule.processNames, [
    "chrome.exe",
    "notepad.exe || code.exe",
  ]);
  await assert.rejects(
    t.invoke("update_profile_auto_switch_rule", {
      profileId: "profile-office",
      rule: { processNames: [""], excludePathSubstrings: [] },
    }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );

  // 手动切换后进入锁定；解除锁定恢复
  const switched = await t.invoke("switch_profile", { id: "profile-game" });
  assert.equal(switched.autoSwitchLocked, true);
  const locked = await t.invoke("get_auto_switch_status", {});
  assert.equal(locked.locked, true);
  assert.ok(locked.lockRemainingSec > 0);
  const unlocked = await t.invoke("unlock_auto_switch", {});
  assert.equal(unlocked.locked, false);
  assert.equal(unlocked.lockRemainingSec, undefined);

  const settings = await t.invoke("get_settings", {});
  assert.equal(settings.autoSwitch.enabled, true);
  assert.equal(settings.autoSwitch.manualLockMinutes, 30);
  assert.equal(settings.autoSwitch.foregroundPollMs, 250);
});
