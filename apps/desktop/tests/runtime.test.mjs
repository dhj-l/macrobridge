import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const { createMockTransport } = await import("../src/api/mock.ts");
const { candidateCompatibility } = await import("../src/utils/diagnostics.ts");

const parseOpts = () => ({
  trimWhitespace: false,
  clickHoldMs: 10,
  ignorePeripheralEffects: false,
  appliedFixes: [],
});

const runtimeSource = `-- 女皇测试脚本 | 沙箱运行时
local BINDINGS = { [5] = "e3aq", [4] = "eq" }
function OnEvent(event, arg)
  local n = 0
  while n < 1 do
    PressAndReleaseKey("q")
    n = n + 1
  end
end
`;

test("复杂 Lua 脚本返回沙箱运行时候选（Mock）", async () => {
  const t = createMockTransport();
  const out = await t.invoke("parse_source", {
    input: { text: runtimeSource, fileName: "test_runtime.lua" },
    adapterId: "ghub.lua.static",
    options: parseOpts(),
  });
  assert.equal(out.candidates.length, 1);
  const cand = out.candidates[0];
  assert.equal(cand.candidateKey, "runtime:main");
  assert.equal(cand.executionMode, "luaRuntime");
  assert.equal(cand.suggestedName, "女皇测试脚本");
  assert.deepEqual(cand.program.root.steps, []);
  assert.deepEqual(cand.previewSteps, []);
  assert.equal(cand.estimatedLeafActions, 0);
  assert.equal(cand.xmbcPreview.exportable, false);
  assert.ok(cand.diagnostics.some((d) => d.code === "LUA_RUNTIME_MODE" && d.severity === "warning"));
  assert.ok(!cand.diagnostics.some((d) => d.severity === "error"));
  const compat = candidateCompatibility(cand);
  assert.equal(compat.label, "G HUB Lua 运行时脚本（沙箱）");
});

test("运行时宏保存/导出/DryRun/测试/步骤编辑守卫（Mock）", async () => {
  const t = createMockTransport();
  const saved = await t.invoke("save_macro_candidate", {
    req: {
      input: { text: runtimeSource, fileName: "test_runtime.lua" },
      adapterId: "ghub.lua.static",
      options: parseOpts(),
      item: { candidateKey: "runtime:main", name: "运行时女皇" },
    },
  });
  assert.equal(saved.name, "运行时女皇");
  assert.equal(saved.executionMode, "luaRuntime");
  assert.equal(saved.sourceText, runtimeSource);
  assert.deepEqual(saved.program.root.steps, []);
  const listed = await t.invoke("list_macros", {});
  const row = listed.find((m) => m.id === saved.id);
  assert.equal(row.executionMode, "luaRuntime");
  assert.equal(row.nodeCount, 1); // 仅空 sequence 占位根节点

  const exp = await t.invoke("export_macro_xmbc", { id: saved.id });
  assert.equal(exp.ok, false);
  assert.equal(exp.text, null);
  assert.ok(exp.diagnostics.some((d) => d.code === "XMBC_EXPORT_UNSUPPORTED"));

  const dry = await t.invoke("dry_run_macro", { id: saved.id, skipDelays: true });
  assert.equal(dry.completed, false);
  assert.equal(dry.actionCount, 0);
  assert.ok(dry.notes.some((n) => n.includes("无法静态 DryRun")));

  await assert.rejects(
    t.invoke("test_macro_live", { id: saved.id, countdownMs: 0 }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );
  await assert.rejects(
    t.invoke("apply_macro_ir_draft", {
      id: saved.id,
      draftIr: { irVersion: 1, root: { type: "sequence", steps: [] } },
    }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );
});
