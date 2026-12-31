//! XMBC 完整配置文件导入预览缓存（阶段 2 V1.1-1）：一次性 token、10 分钟过期、容量上限 8。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use core_types::{
    Diagnostic, XmbcConfigPreviewDto, XmbcPreviewBindingDto, XmbcPreviewProfileDto,
    XmbcPreviewSummaryDto,
};
use source_xmbc::XmbcConfigImportPlan;

use crate::state::lock_or_recover;

const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_CAPACITY: usize = 8;

pub struct CachedXmbcPreview {
    pub plan: XmbcConfigImportPlan,
    pub source_path: String,
    pub file_name: String,
    pub created_at: Instant,
}

#[derive(Default)]
pub struct XmbcPreviewCache {
    inner: Mutex<HashMap<String, CachedXmbcPreview>>,
}

impl XmbcPreviewCache {
    pub fn insert(
        &self,
        plan: XmbcConfigImportPlan,
        source_path: String,
        file_name: String,
    ) -> String {
        let token = profile_store::new_entity_id();
        let mut map = lock_or_recover(&self.inner);
        map.retain(|_, v| v.created_at.elapsed() < CACHE_TTL);
        while map.len() >= CACHE_CAPACITY {
            let oldest = map
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => {
                    map.remove(&k);
                }
                None => break,
            }
        }
        map.insert(
            token.clone(),
            CachedXmbcPreview {
                plan,
                source_path,
                file_name,
                created_at: Instant::now(),
            },
        );
        token
    }

    /// 读取预览并直接生成 DTO（不消费 token）。
    pub fn peek_dto(&self, token: &str) -> Option<XmbcConfigPreviewDto> {
        let map = lock_or_recover(&self.inner);
        let item = map.get(token)?;
        if item.created_at.elapsed() > CACHE_TTL {
            return None;
        }
        Some(build_preview_dto(token.to_string(), item))
    }

    /// 一次性取出（无论成功失败都消费 token，防止重复提交同一预览）。
    pub fn take(&self, token: &str) -> Option<CachedXmbcPreview> {
        let mut map = lock_or_recover(&self.inner);
        let item = map.remove(token)?;
        if item.created_at.elapsed() > CACHE_TTL {
            return None;
        }
        Some(item)
    }
}

pub fn build_preview_dto(token: String, cached: &CachedXmbcPreview) -> XmbcConfigPreviewDto {
    let plan = &cached.plan;
    let mut bindings_total = 0u32;
    let mut macros_total = 0u32;
    let mut blocked_total = 0u32;
    let profiles: Vec<XmbcPreviewProfileDto> = plan
        .profiles
        .iter()
        .map(|p| {
            let bindings: Vec<XmbcPreviewBindingDto> = p
                .bindings
                .iter()
                .map(|b| {
                    let importable = b.importable();
                    bindings_total += 1;
                    if importable {
                        macros_total += 1;
                    } else {
                        blocked_total += 1;
                    }
                    XmbcPreviewBindingDto {
                        key: b.key.clone(),
                        button: b.button.clone(),
                        action_code: b.action_code,
                        desc: b.desc.clone(),
                        keys_source: b.keys_source.clone(),
                        trigger: b.trigger,
                        playback_mode: b.playback_mode,
                        block_original: b.block_original,
                        macro_name: b.macro_name.clone(),
                        importable,
                        disabled_in_xmbc: b.disabled_in_xmbc,
                        default_selected: importable && !b.disabled_in_xmbc,
                        diagnostics: b.diagnostics.clone(),
                    }
                })
                .collect();
            let macro_count = bindings.iter().filter(|b| b.importable).count() as u32;
            XmbcPreviewProfileDto {
                key: p.key.clone(),
                name: p.name.clone(),
                source_layer: p.source_layer,
                source_application: p.source_application.clone(),
                process_rule: p.process_rule.clone(),
                bindings,
                macro_count,
                importable: macro_count > 0,
                diagnostics: p.diagnostics.clone(),
            }
        })
        .collect();
    let mut diagnostics = plan.diagnostics.clone();
    diagnostics.push(Diagnostic::info(
        "XMBC_IMPORT_SAFETY",
        "导入不会自动切换方案、不会运行宏，也不会改变总开关/急停状态；请核对预览并勾选要导入的绑定",
    ));
    XmbcConfigPreviewDto {
        preview_token: token,
        source_path: cached.source_path.clone(),
        file_name: cached.file_name.clone(),
        xmbc_version: plan.xmbc_version.clone(),
        profiles,
        summary: XmbcPreviewSummaryDto {
            profiles: plan.profiles.len() as u32,
            bindings: bindings_total,
            macros: macros_total,
            blocked: blocked_total,
            unsupported: plan.unsupported.len() as u32,
        },
        unsupported: plan.unsupported.clone(),
        diagnostics,
    }
}
