#!/usr/bin/env node
// 同步更新 MacroBridge 版本号：
//   Cargo.toml [workspace.package].version
//   Cargo.lock 中全部 workspace 成员包版本
//   package.json / apps/desktop/package.json / apps/desktop/src-tauri/tauri.conf.json
//
// 用法：
//   node scripts/bump-version.mjs --show
//   node scripts/bump-version.mjs --validate 0.2.0
//   node scripts/bump-version.mjs --next patch|minor|major
//   node scripts/bump-version.mjs --set 0.2.0
//   node scripts/bump-version.mjs --check

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SEMVER_RE = /^(\d+)\.(\d+)\.(\d+)$/;
const VERSION_FILES = [
  "Cargo.toml",
  "Cargo.lock",
  "package.json",
  "apps/desktop/package.json",
  "apps/desktop/src-tauri/tauri.conf.json",
];

function fail(message) {
  console.error(`[bump-version] ${message}`);
  process.exit(1);
}

function abs(rel) {
  return path.join(root, rel);
}

function readText(rel) {
  return fs.readFileSync(abs(rel), "utf8");
}

function writeText(rel, text) {
  fs.writeFileSync(abs(rel), text, "utf8");
}

function parseVersion(raw) {
  const m = String(raw ?? "").trim().match(SEMVER_RE);
  if (!m) fail(`版本号必须为 X.Y.Z 格式：${raw}`);
  return { major: Number(m[1]), minor: Number(m[2]), patch: Number(m[3]) };
}

function normalizeVersion(raw) {
  const cleaned = String(raw ?? "").trim().replace(/^[vV]/, "");
  parseVersion(cleaned);
  return cleaned;
}

function compareVersionText(a, b) {
  const pa = parseVersion(a);
  const pb = parseVersion(b);
  return pa.major - pb.major || pa.minor - pb.minor || pa.patch - pb.patch;
}

function readWorkspaceVersion() {
  const cargo = readText("Cargo.toml");
  const m = cargo.match(/\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m);
  if (!m) fail("无法从 Cargo.toml 的 [workspace.package] 读取 version");
  return normalizeVersion(m[1]);
}

function workspacePackageNames() {
  const names = new Set();
  const collect = (cargoRel) => {
    if (!fs.existsSync(abs(cargoRel))) return;
    const text = readText(cargoRel);
    const m = text.match(/\[package\][\s\S]*?^name\s*=\s*"([^"]+)"/m);
    if (m) names.add(m[1]);
  };
  const cratesDir = abs("crates");
  if (fs.existsSync(cratesDir)) {
    for (const entry of fs.readdirSync(cratesDir, { withFileTypes: true })) {
      if (entry.isDirectory()) collect(`crates/${entry.name}/Cargo.toml`);
    }
  }
  collect("apps/desktop/src-tauri/Cargo.toml");
  return names;
}

function updateCargoToml(text, version) {
  const re = /(\[workspace\.package\][\s\S]*?^version\s*=\s*")([^"]+)(")/m;
  if (!re.test(text)) fail("Cargo.toml 中未找到 [workspace.package] version");
  return text.replace(re, `$1${version}$3`);
}

function updateJsonVersion(rel, version) {
  const text = readText(rel);
  let data;
  try {
    data = JSON.parse(text);
  } catch (error) {
    fail(`${rel} 不是合法 JSON：${error.message}`);
  }
  data.version = version;
  writeText(rel, `${JSON.stringify(data, null, 2)}\n`);
}

function updateCargoLock(text, version, workspaceNames) {
  const blocks = text.split(/(?=^\[\[package\]\]\s*$)/m);
  let changed = false;
  const updated = blocks
    .map((block) => {
      if (!block.startsWith("[[package]]")) return block;
      const nameMatch = block.match(/^name = "([^"]+)"$/m);
      if (!nameMatch || !workspaceNames.has(nameMatch[1])) return block;
      if (/^source = /m.test(block)) return block;
      if (!/^version = "[^"]+"$/m.test(block)) return block;
      const next = block.replace(/^version = "[^"]+"$/m, `version = "${version}"`);
      if (next !== block) changed = true;
      return next;
    })
    .join("");
  return changed ? updated : text;
}

function writeAllVersions(version) {
  const cargoText = readText("Cargo.toml");
  writeText("Cargo.toml", updateCargoToml(cargoText, version));
  updateJsonVersion("package.json", version);
  updateJsonVersion("apps/desktop/package.json", version);
  updateJsonVersion("apps/desktop/src-tauri/tauri.conf.json", version);
  const lockText = readText("Cargo.lock");
  const names = workspacePackageNames();
  const nextLock = updateCargoLock(lockText, version, names);
  if (nextLock === lockText && !names.size) fail("未找到任何 workspace 包，无法更新 Cargo.lock");
  writeText("Cargo.lock", nextLock);
}

function checkConsistency() {
  const expected = readWorkspaceVersion();
  const errors = [];
  for (const rel of ["package.json", "apps/desktop/package.json", "apps/desktop/src-tauri/tauri.conf.json"]) {
    let data;
    try {
      data = JSON.parse(readText(rel));
    } catch (error) {
      errors.push(`${rel} 不是合法 JSON：${error.message}`);
      continue;
    }
    if (data.version !== expected) {
      errors.push(`${rel} version=${JSON.stringify(data.version)}，期望 ${expected}`);
    }
  }
  const lock = readText("Cargo.lock");
  const blocks = lock.split(/(?=^\[\[package\]\]\s*$)/m);
  const names = workspacePackageNames();
  for (const block of blocks) {
    if (!block.startsWith("[[package]]")) continue;
    const nameMatch = block.match(/^name = "([^"]+)"$/m);
    if (!nameMatch || !names.has(nameMatch[1])) continue;
    if (/^source = /m.test(block)) continue;
    const versionMatch = block.match(/^version = "([^"]+)"$/m);
    if (!versionMatch) {
      errors.push(`Cargo.lock 包 ${nameMatch[1]} 缺少 version`);
    } else if (versionMatch[1] !== expected) {
      errors.push(`Cargo.lock 包 ${nameMatch[1]} version=${versionMatch[1]}，期望 ${expected}`);
    }
  }
  return { expected, errors };
}

function latestTagVersion() {
  try {
    const out = execFileSync("git", ["tag", "--list", "v*"], {
      cwd: root,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
    const versions = out
      .split(/\r?\n/)
      .map((line) => line.trim())
      .map((tag) => {
        const m = tag.match(/^v(\d+\.\d+\.\d+)$/);
        return m ? m[1] : null;
      })
      .filter(Boolean)
      .sort(compareVersionText);
    return versions.length ? versions[versions.length - 1] : null;
  } catch {
    return null;
  }
}

function bumpVersion(base, kind) {
  const { major, minor, patch } = parseVersion(base);
  if (kind === "major") return `${major + 1}.0.0`;
  if (kind === "minor") return `${major}.${minor + 1}.0`;
  if (kind === "patch") return `${major}.${minor}.${patch + 1}`;
  fail(`未知递增方式：${kind}（可选 patch / minor / major）`);
}

function nextVersion(kind) {
  const current = readWorkspaceVersion();
  const latest = latestTagVersion();
  const base = latest && compareVersionText(latest, current) > 0 ? latest : current;
  return bumpVersion(base, kind);
}

const args = process.argv.slice(2);
const command = args[0];
const argument = args[1];

switch (command) {
  case "--show":
    console.log(readWorkspaceVersion());
    break;
  case "--validate":
    console.log(normalizeVersion(argument));
    break;
  case "--next":
    console.log(nextVersion((argument || "patch").toLowerCase()));
    break;
  case "--set": {
    const version = normalizeVersion(argument);
    writeAllVersions(version);
    const { errors } = checkConsistency();
    if (errors.length) fail(`写入后一致性校验失败：\n${errors.join("\n")}`);
    console.log(version);
    break;
  }
  case "--check": {
    const { expected, errors } = checkConsistency();
    if (errors.length) fail(`版本号文件不一致：\n${errors.join("\n")}`);
    console.log(`版本一致: ${expected}`);
    break;
  }
  default:
    fail(
      "用法：node scripts/bump-version.mjs --show | --validate <X.Y.Z> | --next <patch|minor|major> | --set <X.Y.Z> | --check",
    );
}
