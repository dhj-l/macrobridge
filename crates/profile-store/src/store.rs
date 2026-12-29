//! 配置目录、原子写入、备份恢复、高版本只读保护与 Schema 迁移（PRD 12.1/13.1/13.2，ADR 0001 2.8）。

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use core_types::error_codes as codes;
use core_types::time::now_iso8601;
use core_types::{ApiError, AppConfig, Diagnostic};
use serde_json::Value;

use crate::{
    corrupt_backup_file_name, ensure_supported_schema_version, new_entity_id, serialize_pretty,
    BACKUP_FILE_NAME, CONFIG_FILE_NAME, CURRENT_SCHEMA_VERSION, TEMP_FILE_NAME,
};

/// 首次启动创建默认配置的提示诊断 code。
pub const CONFIG_DEFAULT_CREATED_CODE: &str = "CONFIG_DEFAULT_CREATED";
/// 主文件损坏后从 `.bak` 成功恢复的提示诊断 code。
pub const CONFIG_RECOVERED_FROM_BACKUP_CODE: &str = "CONFIG_RECOVERED_FROM_BACKUP";

/// 默认配置目录 `%APPDATA%\MacroBridge`；环境变量缺失时回退到用户 Roaming 目录或系统临时目录，不 panic。
/// 注意：单元测试不得使用该目录做写入，一律传 `tempfile::tempdir()` 路径调用 `*_to_dir` / `*_from_dir`。
pub fn app_data_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|s| !s.is_empty()) {
        return PathBuf::from(appdata).join(core_types::APP_DATA_DIR_NAME);
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|s| !s.is_empty()) {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Roaming")
            .join(core_types::APP_DATA_DIR_NAME);
    }
    std::env::temp_dir().join(core_types::APP_DATA_DIR_NAME)
}

/// 构造 `dir/config.corrupt.<timestamp>.json` 证据备份路径。
pub fn corrupt_backup_path(dir: &Path, timestamp_iso: &str) -> PathBuf {
    dir.join(corrupt_backup_file_name(timestamp_iso))
}

fn io_failed(action: &str, path: &Path, err: &io::Error) -> ApiError {
    ApiError::new(
        codes::CONFIG_IO_FAILED,
        format!("{action} 失败（{}）：{err}", path.display()),
    )
}

/// 纯函数 Schema 迁移器：检查 `schemaVersion` 整数版本并升级到当前版本。
///
/// 当前版本为 v1。未来 V1.1 引入 v2 时，在下方阶梯框架中把 `1` 分支改为先执行
/// `value = migrate_v1_to_v2(value)?;` 再落入下一级 `2 => ...`，逐级升级至当前版本。
pub fn migrate(value: Value) -> Result<Value, ApiError> {
    let ver = value
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            ApiError::new(
                codes::CONFIG_SCHEMA_INVALID,
                "配置缺少合法的整数 schemaVersion 字段（必须为正整数）",
            )
        })?;
    let current = u64::from(CURRENT_SCHEMA_VERSION);
    match ver {
        // 当前 v1 即目标版本原样返回；V1.1 新增 v2 时改为：
        // 1 => migrate_v1_to_v2(value).and_then(migrate), 2 if current >= 2 => Ok(value),
        1 => Ok(value),
        v if v > current => Err(ApiError::new(
            codes::CONFIG_VERSION_TOO_NEW,
            format!("配置 schemaVersion={v} 高于当前软件支持的 {current}，拒绝迁移与覆盖"),
        )),
        0 => Err(ApiError::new(
            codes::CONFIG_SCHEMA_INVALID,
            "配置 schemaVersion=0 非法，不支持零或负版本配置",
        )),
        other => Err(ApiError::new(
            codes::CONFIG_SCHEMA_INVALID,
            format!("配置 schemaVersion={other} 无可用迁移路径（当前版本 {current}）"),
        )),
    }
}

/// 判断磁盘上已有的旧 `config.json` 是否为“合法可读的有效旧配置”，只有有效副本才允许覆盖 `.bak`，
/// 避免手动写坏的主文件或结构非法的配置把上一份好备份冲掉（损坏时保留旧 `.bak` 用于恢复）。
/// 注：含悬空宏引用但能通过 `AppConfig::validate(true)` 的旧文件仍可备份，符合契约“保留用户数据不丢”原则。
fn is_valid_existing_config_file(bytes: &[u8]) -> bool {
    let value_ok = serde_json::from_slice::<Value>(bytes)
        .ok()
        .is_some_and(|v| ensure_supported_schema_version(&v).is_ok());
    if !value_ok {
        return false;
    }
    match serde_json::from_slice::<AppConfig>(bytes) {
        Ok(cfg) => {
            cfg.schema_version <= CURRENT_SCHEMA_VERSION
                && !cfg.validate(true).iter().any(Diagnostic::is_error)
        }
        Err(_) => false,
    }
}

fn rename_with_retry(tmp: &Path, target: &Path) -> io::Result<()> {
    // Windows 上杀软/索引器瞬时占用目标文件可能返回 Access denied / PermissionDenied，
    // 做极少量有限重试（最多 4 次尝试，间隔 10ms）后放弃；放弃时 tmp 由调用方清理，原目标保持不动。
    const MAX_ATTEMPTS: usize = 4;
    let mut last_err: Option<io::Error> = None;
    for attempt in 0..MAX_ATTEMPTS {
        match fs::rename(tmp, target) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let retryable = matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::AlreadyExists
                        | io::ErrorKind::WouldBlock
                );
                last_err = Some(e);
                if !retryable || attempt + 1 >= MAX_ATTEMPTS {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("重命名临时配置文件失败（未知原因）")))
}

/// 原子保存配置到 `dir/config.json`（UTF-8 无 BOM、末尾带换行），成功写入前先备份有效旧文件到 `.bak`。
///
/// 前置安全规则：
/// 1. `config.validate(true)` 存在 Error 诊断时拒绝写入（注：`AppConfig::validate` 本身不检查
///    `dangling_references()`，悬空 `macroId` 由加载清理流程与 `remove_macro_references` 负责保证）。
/// 2. 每次写入前都读取磁盘真实 `config.json`：若存在且是合法 JSON 但含整数
///    `schemaVersion > CURRENT_SCHEMA_VERSION`（即便其余字段残缺导致 `AppConfig` 反序列化失败），
///    立即返回 `CONFIG_VERSION_TOO_NEW` 绝不覆盖；读取遇到 `NotFound` 以外的 IO 错误（如权限受限）同样
///    返回 `CONFIG_IO_FAILED` 拒绝写入。JSON 语法本身残缺（非合法 JSON）不视为高版本，允许在用户确认后修复写回。
pub fn save_to_dir(dir: &Path, config: &AppConfig) -> Result<(), ApiError> {
    let errs: Vec<Diagnostic> = config
        .validate(true)
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect();
    if !errs.is_empty() {
        return Err(ApiError::from_diagnostics(errs));
    }

    let target = dir.join(CONFIG_FILE_NAME);
    match fs::read(&target) {
        Ok(existing_bytes) => {
            if let Ok(value) = serde_json::from_slice::<Value>(&existing_bytes) {
                if let Err(err) = ensure_supported_schema_version(&value) {
                    if err.code == codes::CONFIG_VERSION_TOO_NEW {
                        return Err(err);
                    }
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_failed("读取现有配置文件以执行高版本预检", &target, &e)),
    }

    fs::create_dir_all(dir).map_err(|e| io_failed("创建配置目录", dir, &e))?;
    let text = serialize_pretty(config)?;
    let tmp = dir.join(TEMP_FILE_NAME);
    let bak = dir.join(BACKUP_FILE_NAME);

    // 1. 写同目录临时文件并 sync_all（FlushFileBuffers），任何一步失败清理 tmp，不动原目标。
    let write_tmp_result = (|| -> io::Result<()> {
        let _ = fs::remove_file(&tmp);
        let mut file = File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_tmp_result {
        let _ = fs::remove_file(&tmp);
        return Err(io_failed("写入或 flush 临时配置文件", &tmp, &e));
    }
    // 临时文件句柄已在闭包结束时 drop 关闭，Windows 下重命名不会因打开句柄受阻。

    // 2. 仅当旧目标本身是有效可读配置时才更新 `.bak`；`.bak` 更新失败中止本次事务并保留旧目标。
    if target.exists() {
        let old_valid = fs::read(&target)
            .ok()
            .is_some_and(|b| is_valid_existing_config_file(&b));
        if old_valid {
            if let Err(e) = fs::copy(&target, &bak) {
                let _ = fs::remove_file(&tmp);
                return Err(io_failed("更新配置备份文件 .bak", &bak, &e));
            }
        }
    }

    // 3. 同目录原子替换。
    if let Err(e) = rename_with_retry(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(io_failed("原子替换配置文件", &target, &e));
    }
    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

/// 加载结果快照（含恢复与只读状态标记及诊断列表）。
#[derive(Debug, Clone)]
pub struct LoadOutcome {
    pub config: AppConfig,
    pub diagnostics: Vec<Diagnostic>,
    pub recovered_from_backup: bool,
    pub read_only: bool,
}

fn is_future_schema_value(value: &Value) -> bool {
    value
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .is_some_and(|v| v > u64::from(CURRENT_SCHEMA_VERSION))
}

/// 反序列化、迁移、清理悬空引用并做完整结构校验。
/// 返回 `Ok((config, warnings, cleaned_dirty))`；`cleaned_dirty` 表示做了内存修复需写回干净副本。
fn parse_and_clean_config(value: Value) -> Result<(AppConfig, Vec<Diagnostic>, bool), String> {
    let migrated = migrate(value).map_err(|e| e.to_string())?;
    let mut cfg: AppConfig =
        serde_json::from_value(migrated).map_err(|e| format!("AppConfig 结构反序列化失败：{e}"))?;

    let mut diags = Vec::new();
    let mut cleaned_dirty = false;

    let dangling = cfg.dangling_references();
    if !dangling.is_empty() {
        // 按受影响的绑定聚合缺失宏 ID，确保“每个被清理的悬空绑定给一条 Warning”。
        let mut affected: Vec<(String, String, BTreeSet<String>)> = Vec::new();
        for d in &dangling {
            if let Some(entry) = affected
                .iter_mut()
                .find(|(pid, bid, _)| pid == &d.profile_id && bid == &d.binding_id)
            {
                entry.2.insert(d.macro_id.clone());
            } else {
                let mut set = BTreeSet::new();
                set.insert(d.macro_id.clone());
                affected.push((d.profile_id.clone(), d.binding_id.clone(), set));
            }
        }

        let missing_ids: BTreeSet<&str> = dangling.iter().map(|d| d.macro_id.as_str()).collect();
        for mid in missing_ids {
            // 复用 core-types 的精确清理逻辑：非 pair 的 macro_id 命中移除整条绑定；
            // pair 的 onPress/onRelease 命中置 None，两支全 None 移除整条绑定。
            cfg.remove_macro_references(mid);
        }

        for (pid, bid, missing_set) in affected {
            let missing_list = missing_set.into_iter().collect::<Vec<_>>().join(", ");
            let still_exists = cfg
                .profile(&pid)
                .and_then(|p| p.bindings.iter().find(|b| b.id == bid))
                .is_some();
            let detail = if still_exists {
                format!("部分成对引用已置空并保留剩余有效分支（宏 ID：{missing_list}）")
            } else {
                format!("已移除该无效绑定（缺失宏 ID：{missing_list}）")
            };
            diags.push(Diagnostic::warning(
                codes::MACRO_NOT_FOUND,
                format!("方案 `{pid}` 绑定 `{bid}` 引用的宏不存在，{detail}"),
            ));
        }
        cleaned_dirty = true;
    }

    if cfg.profile(&cfg.active_profile_id).is_none() {
        let first_id = cfg.sorted_profiles().first().map(|p| p.id.clone());
        if let Some(new_active) = first_id {
            diags.push(Diagnostic::warning(
                codes::PROFILE_NOT_FOUND,
                format!(
                    "activeProfileId `{}` 不存在于方案列表，已自动切换到首个方案 `{new_active}`",
                    cfg.active_profile_id
                ),
            ));
            cfg.active_profile_id = new_active;
            cleaned_dirty = true;
        }
    }

    let errs: Vec<Diagnostic> = cfg
        .validate(true)
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect();
    if !errs.is_empty() {
        let summary = errs
            .iter()
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect::<Vec<_>>()
            .join("；");
        return Err(format!("配置结构校验未通过：{summary}"));
    }

    Ok((cfg, diags, cleaned_dirty))
}

fn unique_corrupt_path(dir: &Path, timestamp_iso: &str) -> PathBuf {
    let direct = corrupt_backup_path(dir, timestamp_iso);
    if !direct.exists() {
        return direct;
    }
    // 同一秒内多次损坏备份时追加短随机后缀，绝不覆盖先前保留的损坏证据。
    for _ in 0..16 {
        let uid = new_entity_id();
        let short = uid.get(..8).unwrap_or(&uid);
        let candidate = dir.join(corrupt_backup_file_name(&format!(
            "{timestamp_iso}-{short}"
        )));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(corrupt_backup_file_name(&format!(
        "{timestamp_iso}-{}",
        uuid::Uuid::new_v4()
    )))
}

fn new_default_config() -> AppConfig {
    AppConfig::new_default(&now_iso8601(), &new_entity_id())
}

fn load_from_backup(bak: &Path) -> Result<(AppConfig, Vec<Diagnostic>), String> {
    let bytes = fs::read(bak).map_err(|e| format!("读取备份文件 .bak 失败：{e}"))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("备份文件 .bak JSON 解析失败：{e}"))?;
    parse_and_clean_config(value).map(|(cfg, diags, _cleaned_dirty)| (cfg, diags))
}

/// 从 `dir` 加载配置：支持首次运行创建默认配置、主文件损坏先复制证据再尝试 `.bak` 恢复、
/// 高版本 Schema 只读兼容打开且绝不写盘。
///
/// 重要安全约定（PRD 13.2 / ADR 2.8）：
/// - 高版本 `schemaVersion`：绝不覆盖 `config.json`、绝不写 `.bak`，返回内存只读快照且 `read_only = true`；
///   磁盘文件同时受 `save_to_dir` 高版本预检保护。
/// - 主备均损坏：返回默认内存配置 + Error 诊断（`CONFIG_SCHEMA_INVALID`）且 `read_only = true`，
///   磁盘原损坏 `config.json` 保持一字节不动；用户在 UI 确认修复后由上层显式调用 `save_to_dir` 写回。
pub fn load_from_dir(dir: &Path) -> Result<LoadOutcome, ApiError> {
    let target = dir.join(CONFIG_FILE_NAME);
    let bak = dir.join(BACKUP_FILE_NAME);

    let target_bytes = match fs::read(&target) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            return load_with_corrupt_primary(
                dir,
                &target,
                &bak,
                format!("读取主配置文件 IO 失败：{e}"),
            );
        }
    };

    let Some(bytes) = target_bytes else {
        // config.json 不存在：若 .bak 也不存在则为首次运行；若 .bak 存在则走备份恢复流程。
        if !bak.exists() {
            fs::create_dir_all(dir).map_err(|e| io_failed("首次启动创建配置目录", dir, &e))?;
            let cfg = new_default_config();
            save_to_dir(dir, &cfg)?;
            return Ok(LoadOutcome {
                config: cfg,
                diagnostics: vec![Diagnostic::info(
                    CONFIG_DEFAULT_CREATED_CODE,
                    "首次启动已创建默认配置文件（默认方案，持久化 masterEnabled=true）",
                )],
                recovered_from_backup: false,
                read_only: false,
            });
        }
        return load_with_corrupt_primary(
            dir,
            &target,
            &bak,
            "主配置文件 config.json 不存在".to_string(),
        );
    };

    let parsed_value = serde_json::from_slice::<Value>(&bytes);
    if let Ok(value) = &parsed_value {
        if is_future_schema_value(value) {
            // 高版本只读兼容模式：不创建目录以外的任何写入，绝不碰 config.json 与 .bak。
            let snapshot = serde_json::from_value::<AppConfig>(value.clone())
                .unwrap_or_else(|_| new_default_config());
            let ver = value
                .get("schemaVersion")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            return Ok(LoadOutcome {
                config: snapshot,
                diagnostics: vec![Diagnostic::warning(
                    codes::CONFIG_VERSION_TOO_NEW,
                    format!(
                        "配置 schemaVersion={ver} 高于当前软件支持的 {CURRENT_SCHEMA_VERSION}，来自更新版本软件；当前以只读兼容模式打开，禁止保存覆盖磁盘文件，请升级软件"
                    ),
                )],
                recovered_from_backup: false,
                read_only: true,
            });
        }
    }

    let primary_result = match parsed_value {
        Ok(value) => parse_and_clean_config(value),
        Err(e) => Err(format!("主配置文件 JSON 解析失败：{e}")),
    };

    match primary_result {
        Ok((cfg, mut diags, cleaned_dirty)) => {
            if cleaned_dirty {
                // 内存已清理悬空引用/修正激活方案：按正常原子保存流程持久化干净副本，
                // 保存前旧主文件（若反序列化有效）会被备份到 .bak，不丢用户原始数据。
                if let Err(save_err) = save_to_dir(dir, &cfg) {
                    diags.push(Diagnostic::warning(
                        codes::CONFIG_IO_FAILED,
                        format!(
                            "悬空引用已在内存清理，但干净副本写回磁盘失败（原文件未破坏，下次保存会重试）：{save_err}"
                        ),
                    ));
                }
            }
            Ok(LoadOutcome {
                config: cfg,
                diagnostics: diags,
                recovered_from_backup: false,
                read_only: false,
            })
        }
        Err(reason) => load_with_corrupt_primary(dir, &target, &bak, reason),
    }
}

fn load_with_corrupt_primary(
    dir: &Path,
    target: &Path,
    bak: &Path,
    primary_reason: String,
) -> Result<LoadOutcome, ApiError> {
    // 1. 先把损坏原文件复制保留证据（复制而非移走，原文件保留；失败仅告警不中断后续 .bak 恢复）。
    let mut evidence_diags = Vec::new();
    let mut evidence_note = String::new();
    if target.exists() {
        let evidence_path = unique_corrupt_path(dir, &now_iso8601());
        match fs::copy(target, &evidence_path) {
            Ok(_) => {
                evidence_note = format!(
                    "，损坏原文件已另存证据为 {}",
                    evidence_path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default()
                );
            }
            Err(copy_err) => {
                evidence_diags.push(Diagnostic::warning(
                    codes::CONFIG_IO_FAILED,
                    format!(
                        "复制损坏主文件到证据备份文件失败（{}）：{copy_err}；仍继续尝试备份恢复，且不会覆盖原文件",
                        evidence_path.display()
                    ),
                ));
            }
        }
    }

    // 2. 尝试从 .bak 恢复。
    match load_from_backup(bak) {
        Ok((cfg, bak_clean_diags)) => {
            let write_back = save_to_dir(dir, &cfg);
            let mut diags = Vec::new();
            let recovered_diag = match &write_back {
                Ok(()) => Diagnostic::warning(
                    CONFIG_RECOVERED_FROM_BACKUP_CODE,
                    format!("主配置文件损坏，已从备份恢复并原子写回 config.json{evidence_note}"),
                ),
                Err(e) => Diagnostic::error(
                    codes::CONFIG_IO_FAILED,
                    format!(
                        "主配置文件损坏，已从 .bak 恢复配置到内存，但写回 config.json 失败（原文件保持不动，请检查磁盘权限/空间后手动保存）：{e}{evidence_note}"
                    ),
                ),
            };
            diags.push(recovered_diag);
            diags.extend(evidence_diags);
            diags.push(Diagnostic::warning(
                codes::CONFIG_SCHEMA_INVALID,
                format!("主配置文件损坏原因：{primary_reason}"),
            ));
            diags.extend(bak_clean_diags);
            let read_only = write_back.is_err();
            Ok(LoadOutcome {
                config: cfg,
                diagnostics: diags,
                recovered_from_backup: true,
                read_only,
            })
        }
        Err(bak_reason) => {
            // 3. 主备皆失败：返回默认内存配置 + Error 诊断，绝不自动覆盖磁盘原损坏文件。
            let cfg = new_default_config();
            let mut diags = vec![Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "主配置文件与备份文件均损坏或不可用，已生成全新默认内存配置（read_only=true）；为保护数据未自动覆盖磁盘上的原 config.json{evidence_note}。请在用户确认修复后由上层调用 save_to_dir 显式写回"
                ),
            )];
            diags.push(Diagnostic::warning(
                codes::CONFIG_SCHEMA_INVALID,
                format!("损坏详情 — 主文件：{primary_reason}；备份文件：{bak_reason}"),
            ));
            diags.extend(evidence_diags);
            Ok(LoadOutcome {
                config: cfg,
                diagnostics: diags,
                recovered_from_backup: false,
                read_only: true,
            })
        }
    }
}

/// 无后台隐藏线程的配置存储门面（防抖由阶段 2 `app-service` 合并后调用 `save`，退出时调用 `flush`）。
pub struct ConfigStore {
    dir: PathBuf,
}

impl ConfigStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// 基于生产默认目录 `%APPDATA%\MacroBridge` 构造门面（不要在单元测试中调用它写盘）。
    pub fn for_default_app_data() -> Self {
        Self::new(app_data_dir())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn load(&self) -> Result<LoadOutcome, ApiError> {
        load_from_dir(&self.dir)
    }

    pub fn save(&self, config: &AppConfig) -> Result<(), ApiError> {
        save_to_dir(&self.dir, config)
    }

    /// 停机序列同步 flush 入口：所有 `save` 均为同步写盘并已 `sync_all` 落盘，本结构不维护后台缓冲线程，
    /// 因此 `flush` 只需确保配置目录存在（若目录已存在则不触碰任何配置文件）。
    pub fn flush(&self) -> Result<(), ApiError> {
        if self.dir.exists() {
            Ok(())
        } else {
            fs::create_dir_all(&self.dir)
                .map_err(|e| io_failed("flush 时创建配置目录", &self.dir, &e))
        }
    }
}
