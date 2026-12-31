//! 配置包导出、导入预览构造、事务性合并与宏引用完整性辅助（PRD 12.1/12.2/13.3/18.2）。

use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use core_types::error_codes as codes;
use core_types::time::now_iso8601;
use core_types::{
    unique_name, ApiError, AppConfig, Binding, ConfigBundle, Diagnostic, ImportPreviewDto,
    ImportPreviewProfileDto, ImportResolutionDto, MacroDefinition, MacroReference, PlaybackMode,
    Profile, MAX_BINDINGS_PER_PROFILE, MAX_MACROS, MAX_PROFILES,
};
use serde::{Deserialize, Serialize};

use crate::new_entity_id;

/// 配置包导入合并结果摘要（`merge_bundle` 成功返回）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportMergeSummary {
    pub imported_macro_ids: Vec<String>,
    pub imported_profile_ids: Vec<String>,
    pub imported_binding_count: u32,
    pub remapped_macro_count: u32,
    pub diagnostics: Vec<Diagnostic>,
}

fn u32_saturating(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn non_empty_opt(v: &Option<String>) -> bool {
    v.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// 导出配置包（`exportFormat = "macrobridge.bundle"`, `exportVersion = 1`），不含本机日志与临时运行状态。
///
/// 选取规则：
/// - `profile_ids = None`：导出 `config.macros` 全部宏与 `config.profiles` 全部方案；
/// - `profile_ids = Some(ids)`：导出这些 ID 对应的方案（按 `config.profiles` 现有顺序去重选取，
///   不存在的 ID 忽略），以及这些方案绑定直接引用的所有存在于 `config.macros` 的宏，保证包内引用自闭合
///   （未被选中的孤立宏不导出；外部链接由导入预览的 `missingMacroRefs` / `resolvableExternalMacroRefs` 标出）。
pub fn export_bundle(
    config: &AppConfig,
    profile_ids: Option<&[String]>,
) -> Result<ConfigBundle, ApiError> {
    let (macros, profiles): (BTreeMap<String, MacroDefinition>, Vec<Profile>) = match profile_ids {
        None => (config.macros.clone(), config.profiles.clone()),
        Some(ids) => {
            let profiles: Vec<Profile> = config
                .profiles
                .iter()
                .filter(|p| ids.iter().any(|id| id == &p.id))
                .cloned()
                .collect();
            let mut needed_ids: BTreeSet<String> = BTreeSet::new();
            for p in &profiles {
                for b in &p.bindings {
                    for mid in b.required_macro_ids() {
                        needed_ids.insert(mid.to_string());
                    }
                }
            }
            let mut macros = BTreeMap::new();
            for mid in needed_ids {
                if let Some(m) = config.macros.get(&mid) {
                    macros.insert(m.id.clone(), m.clone());
                }
            }
            (macros, profiles)
        }
    };

    // V1.2 安全边界：`ConfigBundle` 不携带任何本机设置，尤其是外部程序启动授权
    // （`externalLaunchEnabled` / `externalLaunchAllowedPaths`）。导出时显式清零一份克隆，
    // 保证未来即便为 bundle 扩展设置字段也绝不会把本机高风险授权带出。
    let mut exported_settings = config.settings.clone();
    exported_settings.external_launch_enabled = false;
    exported_settings.external_launch_allowed_paths.clear();
    debug_assert!(!exported_settings.external_launch_enabled);
    debug_assert!(exported_settings.external_launch_allowed_paths.is_empty());

    let bundle = ConfigBundle::new(macros, profiles, &now_iso8601());
    bundle
        .validate_header()
        .map_err(ApiError::from_diagnostics)?;
    Ok(bundle)
}

fn bundle_contains_macro(bundle: &ConfigBundle, macro_id: &str) -> bool {
    bundle.macros.contains_key(macro_id) || bundle.macros.values().any(|m| m.id == macro_id)
}

/// 纯函数构造导入预览（不触碰磁盘、不写缓存；由 `app-service` 将快照放入 `ImportPreviewCache` 并回填 token）。
///
/// `duplicate_macro_count` 定义为：包内与现有 `existing_config.macros` 的宏 **ID 相同** 的宏数量
/// （同名不同 ID 不算重复，因为宏库以 ID 区分宏本体，导入时默认生成新 ID 合并为独立宏）。
pub fn build_import_preview(
    bundle: &ConfigBundle,
    existing_config: &AppConfig,
    preview_token: String,
) -> Result<ImportPreviewDto, ApiError> {
    bundle
        .validate_header()
        .map_err(ApiError::from_diagnostics)?;

    let mut diagnostics = Vec::new();
    for m in bundle.macros.values() {
        for d in m.validate(true).into_iter().filter(Diagnostic::is_error) {
            diagnostics.push(d);
        }
    }

    let binding_count: usize = bundle.profiles.iter().map(|p| p.bindings.len()).sum();
    let duplicate_macro_count = bundle
        .macros
        .iter()
        .filter(|(key, m)| {
            existing_config.macros.contains_key(key.as_str())
                || existing_config.macros.contains_key(&m.id)
        })
        .count();

    let mut missing: BTreeSet<String> = BTreeSet::new();
    let mut resolvable: BTreeSet<String> = BTreeSet::new();
    for p in &bundle.profiles {
        for b in &p.bindings {
            for mid in b.required_macro_ids() {
                if bundle_contains_macro(bundle, mid) {
                    continue;
                }
                if existing_config.macros.contains_key(mid) {
                    resolvable.insert(mid.to_string());
                } else {
                    missing.insert(mid.to_string());
                }
            }
        }
    }

    let missing_macro_refs: Vec<String> = missing.into_iter().collect();
    let resolvable_external_macro_refs: Vec<String> = resolvable.into_iter().collect();

    // V1.2 安全边界：导入配置包后一律重置本机外部程序启动授权，绝不继承他人授权。
    diagnostics.push(Diagnostic::info(
        "BUNDLE_EXTERNAL_LAUNCH_RESET",
        "导入配置包不会继承外部程序启动授权：导入提交后本机「外部程序启动」总开关将强制关闭、允许列表清空，需重新显式两步确认授权",
    ));
    if !missing_macro_refs.is_empty() {
        diagnostics.push(Diagnostic::warning(
            codes::MACRO_NOT_FOUND,
            format!(
                "导入方案引用了 {} 个配置包与本机宏库中均不存在的外部宏（{}）；确认导入时将安全移除失去执行宏的绑定或置空缺失的成对分支，不会留下悬空引用",
                missing_macro_refs.len(),
                missing_macro_refs.join(", ")
            ),
        ));
    }
    if !resolvable_external_macro_refs.is_empty() {
        diagnostics.push(Diagnostic::info(
            "BUNDLE_EXTERNAL_MACRO_REFS",
            format!(
                "有 {} 个外部引用宏不在配置包内，但本机宏库已存在同 ID 宏（{}），导入时将直接复用本机现有宏",
                resolvable_external_macro_refs.len(),
                resolvable_external_macro_refs.join(", ")
            ),
        ));
    }

    let profiles = bundle
        .profiles
        .iter()
        .map(|p| ImportPreviewProfileDto {
            id: p.id.clone(),
            name: p.name.clone(),
            binding_count: u32_saturating(p.bindings.len()),
        })
        .collect();

    let macro_names = bundle.macros.values().map(|m| m.name.clone()).collect();

    Ok(ImportPreviewDto {
        preview_token,
        exported_at: bundle.exported_at.clone(),
        macro_count: u32_saturating(bundle.macros.len()),
        profile_count: u32_saturating(bundle.profiles.len()),
        binding_count: u32_saturating(binding_count),
        duplicate_macro_count: u32_saturating(duplicate_macro_count),
        profiles,
        macro_names,
        missing_macro_refs,
        resolvable_external_macro_refs,
        diagnostics,
    })
}

/// 将单个引用字段重映射到包内导入宏的新 ID；非包内外部引用若本机已有则保留，缺失则置 `None` 并记入 `missing`。
fn remap_binding_ref(
    field: &mut Option<String>,
    old_to_new: &HashMap<String, String>,
    local_macros: &BTreeMap<String, MacroDefinition>,
    missing: &mut BTreeSet<String>,
) {
    let Some(mid) = field.clone() else {
        return;
    };
    if let Some(mapped) = old_to_new.get(&mid) {
        *field = Some(mapped.clone());
    } else if local_macros.contains_key(&mid) {
        // 契约 7.6：外部引用宏若本机宏库已有同 ID 宏，保留引用复用本机宏。
    } else {
        *field = None;
        missing.insert(mid);
    }
}

fn binding_has_usable_target(b: &Binding) -> bool {
    match b.mode {
        PlaybackMode::PressReleasePair => {
            non_empty_opt(&b.on_press_macro_id) || non_empty_opt(&b.on_release_macro_id)
        }
        PlaybackMode::OnPress | PlaybackMode::HoldRepeat | PlaybackMode::Toggle => {
            non_empty_opt(&b.macro_id)
        }
    }
}

/// 事务性合并配置包到 `config`（纯内存函数，不直接写磁盘）。
///
/// 事务语义：
/// - 全部逻辑在 `config` 的克隆副本 `working` 上执行，仅当 header 校验、包内宏 IR 校验、容量上限、
///   外部引用清理以及合并后 `AppConfig::validate(true)` 全部无 Error 通过后才 `*config = working`；
///   任何失败返回 `Err` 时原 `config` 保持逐字段完全不变。
/// - 推荐 `app-service` 落盘同事务顺序（保证内存与磁盘同事务生效）：
///   1. `let mut next = current_config.clone();`
///   2. `let summary = merge_bundle(&mut next, &bundle, &resolution)?;`
///   3. `save_to_dir(&dir, &next)?;`（落盘失败则不替换正式内存配置）
///   4. 原子替换 `current_config = next` 并热更新引擎路由快照。
///
/// 合并规则：
/// - `regenerate_ids`（默认 `true`）为每个导入宏分配新 UUID 并重映射绑定内
///   `macroId` / `onPressMacroId` / `onReleaseMacroId`；`regenerate_ids = false` 时无冲突复用原 ID，
///   与本机已有宏 ID 冲突时保守生成新 ID 而不覆盖本机宏（记诊断并计入 `remapped_macro_count`）。
/// - 包外外部引用宏：本机 `config.macros` 已存在同 ID 宏则保留引用（复用）；本机也不存在则置 `None`，
///   非 pair 模式 `macroId` 丢失或 pair 两支全空则移除整条绑定，pair 仅剩一支则保留，均记 `MACRO_NOT_FOUND` Warning。
/// - 方案名用 `core_types::unique_name` 追加 ` (2)` 避免重名；新绑定生成新 UUID；
///   现有方案 `order` 归一化为 `0..n-1`（按 `sorted_profiles()` 相对顺序），导入方案排在现有方案之后递增。
/// - 默认不修改 `active_profile_id`（仅 `resolution.switch_to_imported_profile = true` 且有导入方案时
///   切到首个导入方案 ID）；绝不修改 `master_enabled`，绝不触发任何宏播放。
pub fn merge_bundle(
    config: &mut AppConfig,
    bundle: &ConfigBundle,
    resolution: &ImportResolutionDto,
) -> Result<ImportMergeSummary, ApiError> {
    bundle
        .validate_header()
        .map_err(ApiError::from_diagnostics)?;

    // 1. 包内宏 IR 与基本 Schema 校验（非法 IR 直接拒绝导入）。
    let mut macro_errs = Vec::new();
    for m in bundle.macros.values() {
        macro_errs.extend(m.validate(true).into_iter().filter(Diagnostic::is_error));
    }
    if !macro_errs.is_empty() {
        return Err(ApiError::from_diagnostics(macro_errs));
    }

    let mut working = config.clone();
    // V1.2 安全边界：导入配置包强制重置本机外部程序启动授权（总开关关闭、允许列表清空），
    // 绝不继承配置包来源方或旧本机的授权；后续如需启动外部程序必须重新显式授权。
    let had_external_launch_grant = working.settings.external_launch_enabled
        || !working.settings.external_launch_allowed_paths.is_empty();
    working.settings.external_launch_enabled = false;
    working.settings.external_launch_allowed_paths.clear();

    // 2. 容量上限前置拒绝（绝不导入一半）。
    if working.macros.len().saturating_add(bundle.macros.len()) > MAX_MACROS {
        return Err(ApiError::new(
            codes::MACRO_LIMIT_EXCEEDED,
            format!(
                "合并后宏数量将超过上限 {MAX_MACROS}（现有 {}，包内 {}）",
                working.macros.len(),
                bundle.macros.len()
            ),
        ));
    }
    if working.profiles.len().saturating_add(bundle.profiles.len()) > MAX_PROFILES {
        return Err(ApiError::new(
            codes::PROFILE_LIMIT_EXCEEDED,
            format!(
                "合并后方案数量将超过上限 {MAX_PROFILES}（现有 {}，包内 {}）",
                working.profiles.len(),
                bundle.profiles.len()
            ),
        ));
    }
    for p in &bundle.profiles {
        if p.bindings.len() > MAX_BINDINGS_PER_PROFILE {
            return Err(ApiError::new(
                codes::BINDING_LIMIT_EXCEEDED,
                format!(
                    "配置包中方案 `{}` 含 {} 条绑定，超过单方案上限 {MAX_BINDINGS_PER_PROFILE}",
                    p.name,
                    p.bindings.len()
                ),
            ));
        }
    }

    // 3. 宏 ID 映射与宏本体插入。
    let mut old_to_new: HashMap<String, String> = HashMap::new();
    let mut used_target_ids: HashSet<String> = working.macros.keys().cloned().collect();
    let mut imported_macro_ids = Vec::with_capacity(bundle.macros.len());
    let mut remapped_macro_count: u32 = 0;
    let mut diagnostics = Vec::new();
    if had_external_launch_grant {
        diagnostics.push(Diagnostic::info(
            "BUNDLE_EXTERNAL_LAUNCH_RESET",
            "导入配置包已强制重置本机外部程序启动授权（总开关关闭、允许列表清空），未继承任何外部授权",
        ));
    }

    for (map_key, m) in &bundle.macros {
        let target_id = if resolution.regenerate_ids {
            new_entity_id()
        } else if !used_target_ids.contains(&m.id) {
            m.id.clone()
        } else {
            new_entity_id()
        };

        if target_id != m.id {
            remapped_macro_count = remapped_macro_count.saturating_add(1);
            if !resolution.regenerate_ids {
                diagnostics.push(Diagnostic::warning(
                    "MACRO_ID_REMAPPED",
                    format!(
                        "导入宏 `{}` 的原 ID `{}` 与本机已有宏 ID 冲突，已生成新 ID `{}` 而不覆盖现有宏",
                        m.name, m.id, target_id
                    ),
                ));
            }
        }

        used_target_ids.insert(target_id.clone());
        old_to_new.insert(m.id.clone(), target_id.clone());
        old_to_new
            .entry(map_key.clone())
            .or_insert_with(|| target_id.clone());

        let mut def = m.clone();
        def.id = target_id.clone();
        // 保留宏名称、origin、revision 等元数据；宏库按 ID 区分本体，允许同名。
        working.macros.insert(target_id.clone(), def);
        imported_macro_ids.push(target_id);
    }

    if working.macros.len() > MAX_MACROS {
        return Err(ApiError::new(
            codes::MACRO_LIMIT_EXCEEDED,
            format!("合并后宏数量超过上限 {MAX_MACROS}"),
        ));
    }

    // 4. 现有方案 order 按 sorted_profiles() 归一化为 0..n-1。
    let normalized_orders: Vec<(String, i32)> = working
        .sorted_profiles()
        .into_iter()
        .enumerate()
        .map(|(idx, p)| {
            let order = i32::try_from(idx).unwrap_or(i32::MAX);
            (p.id.clone(), order)
        })
        .collect();
    for (pid, ord) in normalized_orders {
        if let Some(p) = working.profiles.iter_mut().find(|p| p.id == pid) {
            p.order = ord;
        }
    }

    // 5. 导入方案与绑定。
    let mut existing_names: Vec<String> = working.profiles.iter().map(|p| p.name.clone()).collect();
    let mut next_order = i32::try_from(working.profiles.len()).unwrap_or(i32::MAX);
    let now = now_iso8601();
    let mut imported_profile_ids = Vec::with_capacity(bundle.profiles.len());
    let mut imported_binding_count: u32 = 0;

    for p in &bundle.profiles {
        let new_profile_id = new_entity_id();
        let new_name = unique_name(&existing_names, &p.name, "导入的方案");
        existing_names.push(new_name.clone());

        let mut kept_bindings: Vec<Binding> = Vec::with_capacity(p.bindings.len());
        for b in &p.bindings {
            let mut nb = b.clone();
            nb.id = new_entity_id();
            let mut missing: BTreeSet<String> = BTreeSet::new();
            remap_binding_ref(&mut nb.macro_id, &old_to_new, &working.macros, &mut missing);
            remap_binding_ref(
                &mut nb.on_press_macro_id,
                &old_to_new,
                &working.macros,
                &mut missing,
            );
            remap_binding_ref(
                &mut nb.on_release_macro_id,
                &old_to_new,
                &working.macros,
                &mut missing,
            );

            if !binding_has_usable_target(&nb) {
                if !missing.is_empty() {
                    diagnostics.push(Diagnostic::warning(
                        codes::MACRO_NOT_FOUND,
                        format!(
                            "导入方案 `{}` 的绑定 `{}` 引用的外部宏（{}）在本机与包内均不存在，已移除失去执行宏的该绑定",
                            p.name,
                            b.id,
                            missing.into_iter().collect::<Vec<_>>().join(", ")
                        ),
                    ));
                }
                continue;
            }

            if !missing.is_empty() {
                diagnostics.push(Diagnostic::warning(
                    codes::MACRO_NOT_FOUND,
                    format!(
                        "导入方案 `{}` 的成对绑定 `{}` 引用的外部宏（{}）不存在，已将缺失分支置空并保留剩余有效分支",
                        p.name,
                        b.id,
                        missing.into_iter().collect::<Vec<_>>().join(", ")
                    ),
                ));
            }
            kept_bindings.push(nb);
        }

        if kept_bindings.len() > MAX_BINDINGS_PER_PROFILE {
            return Err(ApiError::new(
                codes::BINDING_LIMIT_EXCEEDED,
                format!("导入方案 `{new_name}` 绑定数超过上限 {MAX_BINDINGS_PER_PROFILE}"),
            ));
        }

        imported_binding_count =
            imported_binding_count.saturating_add(u32_saturating(kept_bindings.len()));
        // 阶段 4：临时层随方案一起导入并做同样的宏引用重映射（层触发键与层结构保留）。
        let mut kept_layers: Vec<core_types::ProfileLayer> = Vec::new();
        for layer in &p.layers {
            let mut layer_bindings: Vec<Binding> = Vec::new();
            for b in &layer.bindings {
                let mut nb = b.clone();
                nb.id = new_entity_id();
                let mut missing: BTreeSet<String> = BTreeSet::new();
                remap_binding_ref(&mut nb.macro_id, &old_to_new, &working.macros, &mut missing);
                remap_binding_ref(
                    &mut nb.on_press_macro_id,
                    &old_to_new,
                    &working.macros,
                    &mut missing,
                );
                remap_binding_ref(
                    &mut nb.on_release_macro_id,
                    &old_to_new,
                    &working.macros,
                    &mut missing,
                );
                if !binding_has_usable_target(&nb) {
                    if !missing.is_empty() {
                        diagnostics.push(Diagnostic::warning(
                            codes::MACRO_NOT_FOUND,
                            format!(
                                "导入方案 `{}` 临时层 `{}` 的绑定 `{}` 引用的外部宏（{}）在本机与包内均不存在，已移除该绑定",
                                p.name,
                                layer.name,
                                b.id,
                                missing.into_iter().collect::<Vec<_>>().join(", ")
                            ),
                        ));
                    }
                    continue;
                }
                if !missing.is_empty() {
                    diagnostics.push(Diagnostic::warning(
                        codes::MACRO_NOT_FOUND,
                        format!(
                            "导入方案 `{}` 临时层 `{}` 的成对绑定 `{}` 引用的外部宏（{}）不存在，已将缺失分支置空",
                            p.name,
                            layer.name,
                            b.id,
                            missing.into_iter().collect::<Vec<_>>().join(", ")
                        ),
                    ));
                }
                layer_bindings.push(nb);
            }
            if layer_bindings.len() > MAX_BINDINGS_PER_PROFILE {
                return Err(ApiError::new(
                    codes::BINDING_LIMIT_EXCEEDED,
                    format!(
                        "导入方案 `{new_name}` 临时层 `{}` 绑定数超过上限 {MAX_BINDINGS_PER_PROFILE}",
                        layer.name
                    ),
                ));
            }
            let mut layer_clone = layer.clone();
            layer_clone.bindings = layer_bindings;
            kept_layers.push(layer_clone);
        }
        let new_profile = Profile {
            id: new_profile_id.clone(),
            name: new_name,
            notes: p.notes.clone(),
            order: next_order,
            bindings: kept_bindings,
            created_at: now.clone(),
            updated_at: now.clone(),
            auto_switch_rule: p.auto_switch_rule.clone(),
            layers: kept_layers,
        };
        next_order = next_order.saturating_add(1);
        working.profiles.push(new_profile);
        imported_profile_ids.push(new_profile_id);
    }

    // 6. 激活方案与总开关：默认不动 active_profile_id 与 master_enabled。
    if resolution.switch_to_imported_profile {
        if let Some(first_id) = imported_profile_ids.first() {
            working.active_profile_id = first_id.clone();
        }
    }

    // 7. 合并后完整校验，失败不写回原 config（事务回滚）。
    let errs: Vec<Diagnostic> = working
        .validate(true)
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect();
    if !errs.is_empty() {
        return Err(ApiError::from_diagnostics(errs));
    }

    *config = working;
    Ok(ImportMergeSummary {
        imported_macro_ids,
        imported_profile_ids,
        imported_binding_count,
        remapped_macro_count,
        diagnostics,
    })
}

/// 宏被绑定引用的次数（与 `AppConfig::macro_references` 记录条数一致；同一成对绑定两支都引用同一宏计 2 处引用）。
pub fn reference_count(config: &AppConfig, macro_id: &str) -> u32 {
    u32_saturating(config.macro_references(macro_id).len())
}

/// 删除宏并按参数处理引用（供 `app-service` 的 `delete_macro` 直接复用）：
/// - 宏不存在返回 `MACRO_NOT_FOUND`；
/// - 存在引用且 `unbind_references == false` 返回 `MACRO_IN_USE`（`details.references` 带引用列表），原配置不变；
/// - `unbind_references == true` 调用 `AppConfig::remove_macro_references` 清理所有相关绑定后删除宏，返回被解除的引用列表。
pub fn remove_macro_with_references(
    config: &mut AppConfig,
    macro_id: &str,
    unbind_references: bool,
) -> Result<Vec<MacroReference>, ApiError> {
    if !config.macros.contains_key(macro_id) {
        return Err(ApiError::new(
            codes::MACRO_NOT_FOUND,
            format!("要删除的宏 `{macro_id}` 不存在"),
        ));
    }
    let refs = config.macro_references(macro_id);
    if !refs.is_empty() && !unbind_references {
        return Err(ApiError::new(
            codes::MACRO_IN_USE,
            format!(
                "宏 `{macro_id}` 仍被 {} 处方案绑定引用，请先解除引用或确认解除引用后删除",
                refs.len()
            ),
        )
        .with_details(serde_json::json!({ "references": refs.clone() })));
    }
    if unbind_references {
        config.remove_macro_references(macro_id);
    }
    config.macros.remove(macro_id);
    Ok(refs)
}
