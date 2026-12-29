//! 内置适配器注册表与自动识别分流（契约 4.1 / 7.7）。

use std::sync::Arc;

use core_types::{
    choose_auto_adapter_id, AdapterInfo, DetectionDto, DetectionResult, MacroSourceAdapter,
    SourceInput,
};
use source_ghub_lua::GhubLuaAdapter;
use source_xmbc::XmbcAdapter;

pub struct AdapterRegistry {
    adapters: Vec<Arc<dyn MacroSourceAdapter>>,
}

impl Default for AdapterRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl AdapterRegistry {
    pub fn new() -> Self {
        Self {
            adapters: vec![
                Arc::new(XmbcAdapter::new()),
                Arc::new(GhubLuaAdapter::new()),
            ],
        }
    }

    pub fn list(&self) -> Vec<AdapterInfo> {
        self.adapters
            .iter()
            .map(|a| AdapterInfo {
                id: a.id().to_string(),
                display_name: a.display_name().to_string(),
                adapter_version: a.version().to_string(),
                file_extensions: match a.id() {
                    source_xmbc::ADAPTER_ID => vec!["txt".to_string()],
                    _ => vec!["lua".to_string(), "txt".to_string()],
                },
            })
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn MacroSourceAdapter>> {
        self.adapters.iter().find(|a| a.id() == id).cloned()
    }

    pub fn run_detect(&self, input: &SourceInput) -> (Vec<DetectionDto>, Option<String>) {
        let raw: Vec<DetectionResult> = self.adapters.iter().map(|a| a.detect(input)).collect();
        let winner = choose_auto_adapter_id(&raw);
        let display_name = |id: &str| {
            self.adapters
                .iter()
                .find(|a| a.id() == id)
                .map(|a| a.display_name().to_string())
                .unwrap_or_else(|| id.to_string())
        };
        let dtos = raw
            .iter()
            .map(|d| DetectionDto {
                adapter_id: d.adapter_id.clone(),
                display_name: display_name(&d.adapter_id),
                confidence: d.confidence,
                evidence: d.evidence.clone(),
                recommended: winner.as_deref() == Some(d.adapter_id.as_str()),
            })
            .collect();
        (dtos, winner)
    }
}
