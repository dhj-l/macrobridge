import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const {
  formatRecordingElapsed,
  formatIgnoredBreakdown,
  validateRecordingOptions,
  parseIgnoredKeysInput,
  describeRecordingState,
} = await import("../src/utils/recorder.ts");
const { createMockTransport } = await import("../src/api/mock.ts");

test("录制时长格式化与丢弃统计中文化", () => {
  assert.equal(formatRecordingElapsed(0), "00:00");
  assert.equal(formatRecordingElapsed(65_000), "01:05");
  assert.equal(formatRecordingElapsed(3_661_000), "1:01:01");
  assert.equal(formatRecordingElapsed(-5), "00:00");
  assert.equal(formatIgnoredBreakdown({}), "无");
  assert.equal(formatIgnoredBreakdown(null), "无");
  assert.equal(
    formatIgnoredBreakdown({ alt_combo: 2, ignored_key: 1, unknown_kind: 3, wheel: 0 }),
    "Alt 组合热键 ×2、配置忽略键 ×1、unknown_kind ×3",
  );
});

test("录制选项校验与忽略键解析", () => {
  assert.equal(
    validateRecordingOptions({ mergeGapMs: 0, maxDurationMs: 1_000, maxActions: 1 }),
    null,
  );
  assert.equal(
    validateRecordingOptions({ mergeGapMs: 200, maxDurationMs: 3_600_000, maxActions: 20_000 }),
    null,
  );
  assert.ok(validateRecordingOptions({ mergeGapMs: 201, maxDurationMs: 1_000, maxActions: 1 }));
  assert.ok(validateRecordingOptions({ mergeGapMs: 30, maxDurationMs: 999, maxActions: 1 }));
  assert.ok(validateRecordingOptions({ mergeGapMs: 30, maxDurationMs: 1_000, maxActions: 0 }));
  assert.deepEqual(parseIgnoredKeysInput("F8, Esc\n\n Tab ，F9"), ["F8", "Esc", "Tab", "F9"]);
  assert.deepEqual(parseIgnoredKeysInput("  "), []);
});

test("录制状态摘要文案", () => {
  const idle = describeRecordingState(null);
  assert.equal(idle.statusLabel, "空闲");
  assert.equal(idle.summary, "尚未开始录制");
  const recording = describeRecordingState({
    recording: true,
    hasRecording: false,
    elapsedMs: 61_000,
    actionCount: 2,
    ignoredCount: 1,
    ignoredBreakdown: { injected: 1 },
    ignoredKeys: [],
    ignoredMouseButtons: [],
    warnings: [],
    truncated: false,
    mergeGapMs: 30,
    maxDurationMs: 600_000,
    maxActions: 5_000,
  });
  assert.equal(recording.statusLabel, "录制中");
  assert.equal(recording.elapsedText, "01:01");
  assert.equal(recording.ignoredText, "注入/自身事件 ×1");
  const truncated = describeRecordingState({
    recording: false,
    hasRecording: true,
    elapsedMs: 1_000,
    actionCount: 2,
    ignoredCount: 0,
    ignoredBreakdown: {},
    ignoredKeys: [],
    ignoredMouseButtons: [],
    warnings: ["达到上限"],
    truncated: true,
    mergeGapMs: 30,
    maxDurationMs: 1_000,
    maxActions: 2,
  });
  assert.equal(truncated.statusLabel, "已自动停止（达到上限）");
  assert.equal(truncated.statusType, "warning");
});

test("Mock 录制流程：开始/状态/停止/保存/一次性缓冲与选项校验", async () => {
  const t = createMockTransport();
  const initial = await t.invoke("get_recording_state", {});
  assert.equal(initial.recording, false);
  assert.equal(initial.hasRecording, false);

  await assert.rejects(
    t.invoke("start_recording", { options: { mergeGapMs: 500 } }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );
  await assert.rejects(
    t.invoke("stop_recording", {}),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );

  const started = await t.invoke("start_recording", {
    options: { mergeGapMs: 25, maxDurationMs: 10_000, maxActions: 50, ignoredKeys: ["F8"] },
  });
  assert.equal(started.recording, true);
  assert.equal(started.mergeGapMs, 25);
  assert.equal(started.maxActions, 50);
  await assert.rejects(
    t.invoke("start_recording", {}),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );
  await assert.rejects(
    t.invoke("save_recorded_macro", { name: "录制中" }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );

  const summary = await t.invoke("stop_recording", {});
  assert.equal(summary.actionCount, 3);
  assert.equal(summary.ignoredCount, 2);
  assert.equal(summary.mergeGapMs, 25);
  const afterStop = await t.invoke("get_recording_state", {});
  assert.equal(afterStop.recording, false);
  assert.equal(afterStop.hasRecording, true);
  assert.equal(afterStop.actionCount, 3);

  const detail = await t.invoke("save_recorded_macro", { name: "我的录制" });
  assert.equal(detail.name, "我的录制");
  assert.equal(detail.origin.sourceKind, "recorded");
  assert.equal(detail.origin.adapterId, "recorded");
  assert.equal(detail.recording.actionCount, 3);
  assert.equal(detail.program.root.steps.length, 3);
  assert.equal(detail.program.root.steps[0].type, "repeat_times");
  assert.equal(detail.program.root.steps[0].count, 2);

  const cleared = await t.invoke("get_recording_state", {});
  assert.equal(cleared.hasRecording, false);
  await assert.rejects(
    t.invoke("save_recorded_macro", { name: "再来一次" }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );
  await assert.rejects(
    t.invoke("stop_recording", {}),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );

  const list = await t.invoke("list_macros", {});
  const row = list.find((m) => m.id === detail.id);
  assert.equal(row.sourceKind, "recorded");
  const exp = await t.invoke("export_macro_xmbc", { id: detail.id });
  assert.equal(exp.ok, true);
  const dry = await t.invoke("dry_run_macro", { id: detail.id, skipDelays: true });
  assert.equal(dry.completed, true);
  assert.ok(dry.actionCount > 0);

  // 同名再次保存自动去重
  await t.invoke("start_recording", {});
  await t.invoke("stop_recording", {});
  const detail2 = await t.invoke("save_recorded_macro", { name: "我的录制" });
  assert.equal(detail2.name, "我的录制 (2)");
});
