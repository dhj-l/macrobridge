// 从 Rust `core-types` 导出 JSON Schema，并机器生成 `apps/desktop/src/types/api.ts`。
// 用法：
//   node scripts/generate-api.mjs           # 生成并写入文件
//   node scripts/generate-api.mjs --check   # 仅校验已提交文件是否与 Rust 契约一致（CI 用）

import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { compile } = require("json-schema-to-typescript");

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(scriptDir, "..");
const schemaPath = path.join(root, "docs", "schema", "api.schema.json");
const tsPath = path.join(root, "apps", "desktop", "src", "types", "api.ts");
const footerPath = path.join(scriptDir, "api-footer.ts");

export function runRustSchemaExport() {
  const psScript = path.join(scriptDir, "cargo-msvc.ps1");
  const raw = execFileSync(
    "powershell",
    [
      "-NoProfile",
      "-ExecutionPolicy",
      "Bypass",
      "-File",
      psScript,
      "run",
      "-q",
      "-p",
      "core-types",
      "--example",
      "export_schema",
    ],
    {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      env: { ...process.env, RUSTFLAGS: process.env.RUSTFLAGS || "" },
    },
  );
  return JSON.parse(raw);
}

export async function buildExpectedOutputs() {
  const schema = runRustSchemaExport();
  const schemaJson = JSON.stringify(schema, null, 2) + "\n";

  const bannerComment = [
    "// 本文件由 `pnpm api:generate` 从 `core-types`（serde + schemars）自动生成，阶段 0 冻结。",
    "// 禁止手工修改：要调整契约必须先向总指挥 Agent 申请，修改 Rust 类型后重新生成。",
  ].join("\n");

  let ts = await compile(schema, "MacroBridgeTypesIndex", {
    additionalProperties: false,
    unreachableDefinitions: true,
    unknownAny: true,
    bannerComment,
    style: {
      bracketSpacing: true,
      printWidth: 100,
      semi: true,
      singleQuote: false,
      tabWidth: 2,
      trailingComma: "none",
      useTabs: false,
    },
  });

  // 移除仅用于汇集 definitions 的根占位接口，保留全部具名类型、CommandContractMap、EventContractMap
  const rootRe = /export interface MacroBridgeTypesIndex \{[\s\S]*?\n\}\n?/;
  if (!rootRe.test(ts)) {
    throw new Error("生成的 TypeScript 中未找到 MacroBridgeTypesIndex 占位接口，无法安全剥离");
  }
  ts = ts.replace(rootRe, "");
  const footer = fs.readFileSync(footerPath, "utf8").trim();
  const finalTs = (ts.trimEnd() + "\n\n" + footer + "\n").replace(/\r\n/g, "\n");
  return { schemaJson, ts: finalTs };
}

export async function generate() {
  const { schemaJson, ts } = await buildExpectedOutputs();
  fs.mkdirSync(path.dirname(schemaPath), { recursive: true });
  fs.writeFileSync(schemaPath, schemaJson.replace(/\r\n/g, "\n"), "utf8");
  fs.writeFileSync(tsPath, ts, "utf8");
  console.log(`[api] 已生成 ${path.relative(root, tsPath)} 与 ${path.relative(root, schemaPath)}`);
}

export async function check() {
  const { schemaJson, ts } = await buildExpectedOutputs();
  const expectedSchema = schemaJson.replace(/\r\n/g, "\n");
  const actualSchema = fs.existsSync(schemaPath)
    ? fs.readFileSync(schemaPath, "utf8").replace(/\r\n/g, "\n")
    : "";
  const actualTs = fs.existsSync(tsPath)
    ? fs.readFileSync(tsPath, "utf8").replace(/\r\n/g, "\n")
    : "";

  let ok = true;
  if (actualSchema !== expectedSchema) {
    ok = false;
    console.error("[api:check] 失败：docs/schema/api.schema.json 与 Rust core-types 不一致。");
  }
  if (actualTs !== ts) {
    ok = false;
    console.error("[api:check] 失败：apps/desktop/src/types/api.ts 与 Rust core-types 不一致。");
  }
  if (!ok) {
    console.error("请运行 `pnpm api:generate` 重新生成，并确认该契约变更已获总指挥 Agent 审批。");
    process.exit(1);
  }
  console.log("[api:check] 通过：api.ts 与 JSON Schema 和 Rust core-types 完全同步。");
}

const invokedDirectly = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invokedDirectly) {
  if (process.argv.includes("--check")) {
    await check();
  } else {
    await generate();
  }
}
