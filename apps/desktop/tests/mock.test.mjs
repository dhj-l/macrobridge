import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const { createMockTransport } = await import("../src/api/mock.ts");

const makeTransport = () => createMockTransport();
const BS = String.fromCharCode(92);
const RUN_EXE = "C:" + BS + "Tools" + BS + "App.exe";
const RUN_OTHER = "C:" + BS + "Tools" + BS + "Other.exe";
const input = (text) => ({ text });
const parseOpts = () => ({
  trimWhitespace: false,
  clickHoldMs: 10,
  ignorePeripheralEffects: false,
  appliedFixes: [],
});

test("list_adapters 返回两个内置适配器与正确扩展名", async () => {
  const list = await makeTransport().invoke("list_adapters", {});
  assert.deepEqual(list.map((a) => a.id), ["xmbc.simkeys", "ghub.lua.static"]);
  assert.deepEqual(list[0].fileExtensions, ["txt"]);
  assert.deepEqual(list[1].fileExtensions, ["lua", "txt"]);
});

test("detect_source 最多一个 recommended", async () => {
  const d = await makeTransport().invoke("detect_source", { input: input("{CTRL}C") });
  assert.ok(Array.isArray(d) && d.length === 2);
  assert.ok(d.filter((x) => x.recommended).length <= 1);
});

test("初始运行时 masterEnabled=false 与 list_profiles 一致", async () => {
  const t = makeTransport();
  assert.equal((await t.invoke("get_engine_status", {})).masterEnabled, false);
  assert.equal((await t.invoke("list_profiles", {})).masterEnabled, false);
});

test("set_master_enabled 后 list_profiles 与引擎状态同步", async () => {
  const t = makeTransport();
  const st = await t.invoke("set_master_enabled", { enabled: true });
  assert.equal(st.masterEnabled, true);
  assert.equal((await t.invoke("list_profiles", {})).masterEnabled, true);
});

test("返回 DTO 为深拷贝，外部修改不污染 Mock 内部状态", async () => {
  const t = makeTransport();
  const a = await t.invoke("list_profiles", {});
  a.profiles[0].name = "外部篡改";
  assert.notEqual((await t.invoke("list_profiles", {})).profiles[0].name, "外部篡改");
});

test("Lua 部分分支受阻候选契约形态与全局汇总 Warning", async () => {
  const t = makeTransport();
  const src = 'function OnEvent(event, arg)\n if arg == 4 and event == "MOUSE_BUTTON_PRESSED" then\n  repeat PressKey(30) until not IsMouseButtonPressed(4)\n end\nend';
  const out = await t.invoke("parse_source", {
    input: input(src),
    adapterId: "ghub.lua.static",
    options: parseOpts(),
  });
  const blocked = out.candidates.find((c) => c.candidateKey === "pressed:4");
  assert.ok(blocked, "受阻分支仍保留候选供用户查看与降级");
  assert.ok(blocked.diagnostics.some((d) => d.severity === "error"));
  assert.deepEqual(blocked.program.root.steps ?? [], []);
  assert.deepEqual(blocked.previewSteps, []);
  assert.equal(blocked.estimatedLeafActions, 0);
  assert.equal(blocked.xmbcPreview.exportable, false);
  assert.ok(!out.diagnostics.some((d) => d.severity === "error"), "分支 Error 不放入全局 diagnostics");
  assert.ok(out.diagnostics.some((d) => d.severity === "warning" && d.code === "LUA_PARTIAL_BRANCH_BLOCKED"));
  assert.ok(blocked.diagnostics.some((d) => d.suggestedFix));

  // 应用 SuggestedFix 后转为可导入的 holdRepeat 候选并带 downgradeNotes
  const fixedOpts = {
    ...parseOpts(),
    appliedFixes: [{ candidateKey: "pressed:4", kind: "extract_loop_body_as_hold_repeat" }],
  };
  const fixed = await t.invoke("parse_source", {
    input: input(src),
    adapterId: "ghub.lua.static",
    options: fixedOpts,
  });
  const fixedCand = fixed.candidates.find((c) => c.candidateKey === "pressed:4");
  assert.ok(fixedCand && !fixedCand.diagnostics.some((d) => d.severity === "error"));
  assert.equal(fixedCand.defaultBindingSuggestion.mode, "holdRepeat");
  assert.ok(fixedCand.downgradeNotes.length > 0);
});

test("保存候选到宏库不自动绑定、不运行，详情字段完整", async () => {
  const t = makeTransport();
  const before = await t.invoke("get_engine_status", {});
  const m = await t.invoke("save_macro_candidate", {
    req: {
      input: input("{CTRL}C"),
      adapterId: "xmbc.simkeys",
      options: parseOpts(),
      item: { candidateKey: "xmbc:main", name: "测试复制" },
    },
  });
  assert.equal(m.name, "测试复制");
  assert.equal(m.revision, 1);
  assert.equal(m.referenceCount, 0);
  assert.ok((await t.invoke("list_macros", {})).some((x) => x.id === m.id));
  assert.equal((await t.invoke("get_macro", { id: m.id })).id, m.id);
  const after = await t.invoke("get_engine_status", {});
  assert.equal(after.todayTriggerCount, before.todayTriggerCount);
  assert.equal(after.activeTaskCount, before.activeTaskCount);
});

test("保存不存在候选报 CANDIDATE_BLOCKED", async () => {
  await assert.rejects(
    makeTransport().invoke("save_macro_candidate", {
      req: {
        input: input("{CTRL}C"),
        adapterId: "xmbc.simkeys",
        options: parseOpts(),
        item: { candidateKey: "missing:key" },
      },
    }),
    (err) => err?.code === "CANDIDATE_BLOCKED",
  );
});

test("delete_macro 引用保护 MACRO_IN_USE 与强制解绑删除", async () => {
  const t = makeTransport();
  const m = await t.invoke("save_macro_candidate", {
    req: {
      input: input("{CTRL}C"),
      adapterId: "xmbc.simkeys",
      options: parseOpts(),
      item: { candidateKey: "xmbc:main" },
    },
  });
  const pid = (await t.invoke("create_profile", { name: "宏引用测试专用方案" })).id;
  await t.invoke("upsert_binding", {
    profileId: pid,
    binding: {
      id: "b-test-ref",
      trigger: { type: "mouse_button", button: "X1" },
      mode: "onPress",
      blockOriginal: true,
      retriggerPolicy: "ignoreIfRunning",
      repeatIntervalMs: 10,
      intervalIncludesBodyDelay: true,
      macroId: m.id,
      onPressMacroId: null,
      onReleaseMacroId: null,
    },
  });
  await assert.rejects(t.invoke("delete_macro", { id: m.id }), (e) => e?.code === "MACRO_IN_USE");
  await t.invoke("delete_macro", { id: m.id, unbindReferences: true });
  assert.equal((await t.invoke("list_macros", {})).some((x) => x.id === m.id), false);
  const p = (await t.invoke("list_profiles", {})).profiles.find((x) => x.id === pid);
  assert.ok(!p.bindings.some((b) => b.macroId === m.id));
});

test("upsert_binding 重复触发器报 BINDING_TRIGGER_CONFLICT，remove_binding 移除", async () => {
  const t = makeTransport();
  const m = await t.invoke("save_macro_candidate", {
    req: {
      input: input("{CTRL}C"),
      adapterId: "xmbc.simkeys",
      options: parseOpts(),
      item: { candidateKey: "xmbc:main" },
    },
  });
  const pid = (await t.invoke("create_profile", { name: "触发器冲突测试专用方案" })).id;
  const mk = (id) => ({
    id,
    trigger: { type: "mouse_button", button: "X2" },
    mode: "onPress",
    blockOriginal: true,
    retriggerPolicy: "ignoreIfRunning",
    repeatIntervalMs: 10,
    intervalIncludesBodyDelay: true,
    macroId: m.id,
    onPressMacroId: null,
    onReleaseMacroId: null,
  });
  await t.invoke("upsert_binding", { profileId: pid, binding: mk("b1") });
  await assert.rejects(
    t.invoke("upsert_binding", { profileId: pid, binding: mk("b2") }),
    (e) => e?.code === "BINDING_TRIGGER_CONFLICT",
  );
  await t.invoke("remove_binding", { profileId: pid, bindingId: "b1" });
  const p = (await t.invoke("list_profiles", {})).profiles.find((x) => x.id === pid);
  assert.equal(p.bindings.length, 0);
});

test("delete_profile 最后一套拒绝与方案增改排切", async () => {
  const t = makeTransport();
  let lp = await t.invoke("list_profiles", {});
  while (lp.profiles.length > 1) {
    const victim = lp.profiles.find((p) => p.id !== lp.activeProfileId);
    await t.invoke("delete_profile", { id: victim.id });
    lp = await t.invoke("list_profiles", {});
  }
  await assert.rejects(
    t.invoke("delete_profile", { id: lp.activeProfileId }),
    (e) => e?.code === "PROFILE_MIN_REQUIRED",
  );
  await assert.rejects(
    t.invoke("reorder_profiles", { orderedIds: [lp.activeProfileId, lp.activeProfileId] }),
    (e) => e?.code === "CONFIG_SCHEMA_INVALID",
  );
  const p = await t.invoke("create_profile", { name: "方案X" });
  assert.equal(p.name, "方案X");
  const st = await t.invoke("switch_profile", { id: p.id });
  assert.equal(st.activeProfileId, p.id);
  const stRel = await t.invoke("switch_profile_relative", { delta: 1 });
  assert.notEqual(stRel.activeProfileId, p.id);
  await t.invoke("rename_profile", { id: p.id, name: "改名后", notes: "n" });
  assert.equal((await t.invoke("list_profiles", {})).profiles.find((x) => x.id === p.id).name, "改名后");
});

test("emergency_stop 进入急停关闭总开关，手动恢复后清除急停", async () => {
  const t = makeTransport();
  await t.invoke("set_master_enabled", { enabled: true });
  const st = await t.invoke("emergency_stop", {});
  assert.equal(st.emergencyStopped, true);
  assert.equal(st.masterEnabled, false);
  assert.equal((await t.invoke("list_profiles", {})).masterEnabled, false);
  const rec = await t.invoke("set_master_enabled", { enabled: true });
  assert.equal(rec.emergencyStopped, false);
});

test("dry_run_macro 返回轨迹且 macroId 一致", async () => {
  const t = makeTransport();
  const m = await t.invoke("save_macro_candidate", {
    req: { input: input("{CTRL}C"), adapterId: "xmbc.simkeys", options: parseOpts(), item: { candidateKey: "xmbc:main" } },
  });
  const tr = await t.invoke("dry_run_macro", { id: m.id, skipDelays: true });
  assert.equal(tr.macroId, m.id);
  assert.ok(Array.isArray(tr.actions));
});

test("cancel_request 预取消返回 REQUEST_CANCELLED 且消费一次", async () => {
  const t = makeTransport();
  const rid = "req-cancel-001";
  await t.invoke("cancel_request", { requestId: rid });
  const opts = { ...parseOpts(), requestId: rid };
  await assert.rejects(
    t.invoke("parse_source", { input: input("{CTRL}C"), adapterId: "xmbc.simkeys", options: opts }),
    (err) => err?.code === "REQUEST_CANCELLED",
  );
  // Mock 与真实后端一致：取消标记消费一次后不残留。
  const ok = await t.invoke("parse_source", { input: input("{CTRL}C"), adapterId: "xmbc.simkeys", options: opts });
  assert.ok(ok.candidates.length >= 0);
});

test("get_recent_logs 按 seq 降序、clear_runtime_logs 清空", async () => {
  const t = makeTransport();
  const logs = await t.invoke("get_recent_logs", { limit: 50 });
  assert.ok(logs.length <= 50);
  for (let i = 1; i < logs.length; i++) assert.ok(logs[i - 1].seq >= logs[i].seq);
  await t.invoke("clear_runtime_logs", {});
  assert.deepEqual(await t.invoke("get_recent_logs", { limit: 100 }), []);
});

test("事件 listen/unlisten 生命周期与负载推送", async () => {
  const t = makeTransport();
  const received = [];
  const unlisten = await t.listen("engine://status", (p) => received.push(p));
  await t.invoke("set_master_enabled", { enabled: true });
  assert.ok(received.length >= 1 && received.at(-1).masterEnabled === true);
  unlisten();
  const n = received.length;
  await t.invoke("set_master_enabled", { enabled: false });
  assert.equal(received.length, n);
});

test("配置包预览 Token 一次性消费与导入幂等保护", async () => {
  const t = makeTransport();
  await t.invoke("export_config_bundle", { path: "C:\\Mock\\bundle-test.json" });
  const prev = await t.invoke("preview_import_bundle", { path: "C:\\Mock\\bundle-test.json" });
  assert.ok(prev.previewToken && prev.macroCount > 0);
  await t.invoke("commit_import_bundle", {
    previewToken: prev.previewToken,
    resolution: { regenerateIds: true, includeReferencedMacros: false, switchToImportedProfile: false },
  });
  await assert.rejects(
    t.invoke("commit_import_bundle", {
      previewToken: prev.previewToken,
      resolution: { regenerateIds: true, includeReferencedMacros: false, switchToImportedProfile: false },
    }),
    (e) => e?.code === "IMPORT_PREVIEW_NOT_FOUND",
  );
  await assert.rejects(
    t.invoke("export_config_bundle", { path: "  " }),
    (e) => e?.code === "INPUT_FILE_IO",
  );
});

test("自检门控与模拟鼠标动作编号校验", async () => {
  const t = makeTransport();
  await assert.rejects(
    t.invoke("test_simulate_mouse_action", { buttonNumber: 4 }),
    (e) => e?.code === "CONFIG_SCHEMA_INVALID",
  );
  await t.invoke("start_input_self_test", {});
  await t.invoke("test_simulate_mouse_action", { buttonNumber: 4 });
  await assert.rejects(
    t.invoke("test_simulate_mouse_action", { buttonNumber: 9 }),
    (e) => e?.code === "LUA_BAD_API_ARG",
  );
  await t.invoke("stop_input_self_test", {});
  await assert.rejects(
    t.invoke("test_simulate_mouse_action", { buttonNumber: 4 }),
    (e) => e?.code === "CONFIG_SCHEMA_INVALID",
  );
});

test("update_settings 完整对象更新与 get_settings 一致", async () => {
  const t = makeTransport();
  const s = await t.invoke("get_settings", {});
  s.maxConcurrentTasks = 5;
  const updated = await t.invoke("update_settings", { patch: s });
  assert.equal(updated.maxConcurrentTasks, 5);
  assert.equal((await t.invoke("get_settings", {})).maxConcurrentTasks, 5);
});


test("Mock launch_app 写入路径（保存/应用草稿/重编译）未授权拒绝，授权后可写入", async () => {
  const t = makeTransport();
  const before = (await t.invoke("list_macros", {})).length;
  const saveRun = (text) =>
    t.invoke("save_macro_candidate", {
      req: {
        input: input(text),
        adapterId: "xmbc.simkeys",
        options: parseOpts(),
        item: { candidateKey: "xmbc:main" },
      },
    });

  // 未授权（默认关闭 + 空列表）：保存被拒绝且不新增宏
  await assert.rejects(
    saveRun("{RUN:C:/Tools/App.exe}"),
    (err) =>
      err?.code === "EXTERNAL_LAUNCH_NOT_AUTHORIZED" &&
      err?.details?.externalLaunchEnabled === false &&
      err.message.includes(RUN_EXE),
  );
  assert.equal((await t.invoke("list_macros", {})).length, before);

  // 授权 + 开启总开关
  await t.invoke("authorize_external_launch", { path: RUN_EXE });
  await t.invoke("set_external_launch_enabled", { enabled: true });
  const m = await saveRun("{RUN:C:/Tools/App.exe}");
  assert.equal(m.program.root.steps[0].type, "launch_app");
  assert.equal(m.program.root.steps[0].path, RUN_EXE);
  assert.equal((await t.invoke("list_macros", {})).length, before + 1);

  // apply_macro_ir_draft：未授权路径拒绝且 revision 不变；已授权路径成功
  const rev = m.revision;
  await assert.rejects(
    t.invoke("apply_macro_ir_draft", {
      id: m.id,
      draftIr: {
        irVersion: 1,
        root: {
          type: "sequence",
          steps: [{ type: "launch_app", path: RUN_OTHER, style: "normal" }],
        },
      },
    }),
    (err) => err?.code === "EXTERNAL_LAUNCH_NOT_AUTHORIZED" && err?.details?.externalLaunchEnabled === true,
  );
  assert.equal((await t.invoke("get_macro", { id: m.id })).revision, rev);
  const applied = await t.invoke("apply_macro_ir_draft", {
    id: m.id,
    draftIr: {
      irVersion: 1,
      root: {
        type: "sequence",
        steps: [{ type: "launch_app", path: RUN_EXE, style: "hidden" }],
      },
    },
  });
  assert.equal(applied.revision, rev + 1);

  // recompile_macro_from_xmbc：未授权 RUN 拒绝且 revision 不变；已授权路径成功
  const rev2 = applied.revision;
  await assert.rejects(
    t.invoke("recompile_macro_from_xmbc", { id: m.id, source: "{RUN:C:/Tools/Other.exe}" }),
    (err) => err?.code === "EXTERNAL_LAUNCH_NOT_AUTHORIZED",
  );
  assert.equal((await t.invoke("get_macro", { id: m.id })).revision, rev2);
  const recompiled = await t.invoke("recompile_macro_from_xmbc", {
    id: m.id,
    source: "{RUN:C:/Tools/App.exe}",
  });
  assert.equal(recompiled.revision, rev2 + 1);
  assert.equal(recompiled.program.root.steps[0].path, RUN_EXE);
});
