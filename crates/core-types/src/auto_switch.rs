//! 按应用自动切换方案的纯逻辑解析（阶段 1 V1.1-2，无 OS 依赖，便于单测）。
//!
//! 规则优先级：手动锁定（`manual_locked = true`）> 指定应用规则（按方案 `order` 升序取首个匹配）> 默认方案。
//! 本软件自身进程在前台时不触发切换；目标方案与当前激活方案相同返回 `None`（不产生切换）。

use crate::config::{AppSettings, Profile, ProfileAutoSwitchRule};

/// 前台窗口所属进程信息（由 `win-platform` 探测或测试注入）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ForegroundAppInfo {
    /// 进程名（如 `yuanshen.exe`）。
    pub process_name: String,
    /// 进程 exe 完整路径（失败时可为空字符串）。
    pub exe_path: String,
}

/// 自动切换评估输入（纯逻辑）。
pub struct AutoSwitchContext<'a> {
    pub profiles: &'a [Profile],
    pub settings: &'a AppSettings,
    pub foreground: Option<&'a ForegroundAppInfo>,
    pub current_profile_id: &'a str,
    pub manual_locked: bool,
    /// 本软件自身进程名（如 `macrobridge-desktop.exe`），自身在前台时不触发切换。
    pub own_process_name: &'a str,
}

/// 大小写不敏感的通配匹配：`*` 匹配任意长度字符序列，`?` 匹配任意单个字符。
pub fn glob_match_case_insensitive(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_t = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn same_process_name(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let lower = s.trim().to_lowercase();
        lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
    };
    !a.trim().is_empty() && !b.trim().is_empty() && norm(a) == norm(b)
}

/// 判断某方案的自动切换规则是否匹配前台应用（通配与路径排除均需满足）。
pub fn process_rule_matches(rule: &ProfileAutoSwitchRule, foreground: &ForegroundAppInfo) -> bool {
    if rule.process_names.is_empty() {
        return false;
    }
    let process_name = foreground.process_name.trim();
    if process_name.is_empty() {
        return false;
    }
    if !rule.exclude_path_substrings.is_empty() {
        let path_lower = foreground.exe_path.to_lowercase();
        for raw in &rule.exclude_path_substrings {
            let sub = raw.trim().to_lowercase();
            if !sub.is_empty() && path_lower.contains(&sub) {
                return false;
            }
        }
    }
    for raw in &rule.process_names {
        for pat in raw.split("||") {
            let pat = pat.trim();
            if pat.is_empty() {
                continue;
            }
            if glob_match_case_insensitive(pat, process_name) {
                return true;
            }
        }
    }
    false
}

/// 解析自动切换的目标方案 id；`None` 表示不切换（禁用/锁定/无前台信息/自身进程/目标即当前方案）。
pub fn resolve_auto_switch_target(ctx: &AutoSwitchContext<'_>) -> Option<String> {
    if !ctx.settings.auto_switch.enabled || ctx.manual_locked {
        return None;
    }
    let fg = ctx.foreground?;
    let process_name = fg.process_name.trim();
    if process_name.is_empty() {
        return None;
    }
    if same_process_name(process_name, ctx.own_process_name) {
        return None;
    }

    let mut sorted: Vec<&Profile> = ctx.profiles.iter().collect();
    sorted.sort_by(|a, b| {
        a.order
            .cmp(&b.order)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    for profile in &sorted {
        if process_rule_matches(&profile.auto_switch_rule, fg) {
            return if profile.id == ctx.current_profile_id {
                None
            } else {
                Some(profile.id.clone())
            };
        }
    }

    let configured = ctx.settings.auto_switch.default_profile_id.trim();
    let default_id = if !configured.is_empty() && sorted.iter().any(|p| p.id == configured) {
        configured.to_string()
    } else {
        sorted.first()?.id.clone()
    };
    if default_id == ctx.current_profile_id {
        None
    } else {
        Some(default_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppSettings, ProfileAutoSwitchRule};

    fn profile(id: &str, order: i32, process_names: &[&str], excludes: &[&str]) -> Profile {
        Profile {
            id: id.to_string(),
            name: id.to_string(),
            notes: String::new(),
            order,
            bindings: Vec::new(),
            created_at: "2026-12-30T00:00:00Z".to_string(),
            updated_at: "2026-12-30T00:00:00Z".to_string(),
            auto_switch_rule: ProfileAutoSwitchRule {
                process_names: process_names.iter().map(|s| (*s).to_string()).collect(),
                exclude_path_substrings: excludes.iter().map(|s| (*s).to_string()).collect(),
            },
            layers: Vec::new(),
        }
    }

    fn fg(name: &str, path: &str) -> ForegroundAppInfo {
        ForegroundAppInfo {
            process_name: name.to_string(),
            exe_path: path.to_string(),
        }
    }

    fn resolve(
        profiles: &[Profile],
        settings: &AppSettings,
        foreground: Option<&ForegroundAppInfo>,
        current: &str,
        locked: bool,
    ) -> Option<String> {
        resolve_auto_switch_target(&AutoSwitchContext {
            profiles,
            settings,
            foreground,
            current_profile_id: current,
            manual_locked: locked,
            own_process_name: "macrobridge-desktop.exe",
        })
    }

    #[test]
    fn case_insensitive_exact_and_wildcards() {
        assert!(glob_match_case_insensitive("yuanshen.exe", "YuanShen.EXE"));
        assert!(glob_match_case_insensitive("game*.exe", "GameClient.exe"));
        assert!(glob_match_case_insensitive("a?c.exe", "abc.exe"));
        assert!(!glob_match_case_insensitive("a?c.exe", "abbc.exe"));
        assert!(glob_match_case_insensitive("*", "anything.exe"));
        assert!(glob_match_case_insensitive("*.exe", "anything.exe"));
        assert!(!glob_match_case_insensitive("*.exe", "anything.dll"));
        assert!(glob_match_case_insensitive("chrome.exe", "CHROME.EXE"));
    }

    #[test]
    fn multiple_patterns_with_double_pipe_and_exclusion() {
        let p0 = profile("p0", 0, &[], &[]);
        let p = profile("p1", 1, &["game*.exe || chrome.exe"], &["D:\\SteamLibrary"]);
        let profiles = vec![p, p0];
        let settings = AppSettings::default();
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("Chrome.exe", "C:\\Program Files\\Chrome\\chrome.exe")),
                "p0",
                false
            ),
            Some("p1".to_string())
        );
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("GameA.exe", "C:\\Games\\GameA.exe")),
                "p0",
                false
            ),
            Some("p1".to_string())
        );
        // 路径排除命中（大小写不敏感）→ 不匹配规则，回退默认方案 p0（即当前方案 → None）
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("gamea.exe", "d:\\steamlibrary\\steamapps\\gamea.exe")),
                "p0",
                false
            ),
            None
        );
    }

    #[test]
    fn first_matching_profile_by_order_wins_and_default_fallback() {
        let p_late = profile("late", 5, &["game*.exe"], &[]);
        let p_early = profile("early", 1, &["game.exe"], &[]);
        let p_default = profile("default", 0, &[], &[]);
        let mut settings = AppSettings::default();
        let profiles = vec![p_late, p_early, p_default];
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("game.exe", "C:\\x\\game.exe")),
                "default",
                false
            ),
            Some("early".to_string())
        );
        // 无规则匹配 → 默认方案（空配置时取 order 最小 = default）
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("notepad.exe", "C:\\Windows\\notepad.exe")),
                "early",
                false
            ),
            Some("default".to_string())
        );
        // 配置了有效默认方案
        settings.auto_switch.default_profile_id = "late".to_string();
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("notepad.exe", "C:\\Windows\\notepad.exe")),
                "early",
                false
            ),
            Some("late".to_string())
        );
        // 配置了不存在的默认方案 → 回退 order 最小
        settings.auto_switch.default_profile_id = "missing".to_string();
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("notepad.exe", "C:\\Windows\\notepad.exe")),
                "early",
                false
            ),
            Some("default".to_string())
        );
    }

    #[test]
    fn own_process_disabled_locked_same_target_and_empty_rule_behave_safely() {
        let p1 = profile("p1", 0, &["chrome.exe"], &[]);
        let p2 = profile("p2", 1, &[], &[]);
        let profiles = vec![p1, p2];
        let settings = AppSettings::default();
        // 自身进程不触发
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg(
                    "MacroBridge-Desktop.exe",
                    "C:\\Program Files\\MacroBridge\\MacroBridge-Desktop.exe"
                )),
                "p2",
                false
            ),
            None
        );
        // 禁用
        let mut disabled = AppSettings::default();
        disabled.auto_switch.enabled = false;
        assert_eq!(
            resolve(
                &profiles,
                &disabled,
                Some(&fg("chrome.exe", "C:\\chrome.exe")),
                "p2",
                false
            ),
            None
        );
        // 手动锁定
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("chrome.exe", "C:\\chrome.exe")),
                "p2",
                true
            ),
            None
        );
        // 目标与当前相同 → None
        assert_eq!(
            resolve(
                &profiles,
                &settings,
                Some(&fg("chrome.exe", "C:\\chrome.exe")),
                "p1",
                false
            ),
            None
        );
        // 无前台信息 → None
        assert_eq!(resolve(&profiles, &settings, None, "p2", false), None);
        // 空方案列表 → None
        assert_eq!(
            resolve(
                &[],
                &settings,
                Some(&fg("chrome.exe", "C:\\chrome.exe")),
                "p2",
                false
            ),
            None
        );
    }

    #[test]
    fn star_only_pattern_matches_any_non_empty_foreground_process() {
        let p_star = profile("star", 0, &["*"], &[]);
        let settings = AppSettings::default();
        assert_eq!(
            resolve(
                std::slice::from_ref(&p_star),
                &settings,
                Some(&fg("anything.exe", "")),
                "other",
                false
            ),
            Some("star".to_string())
        );
        assert_eq!(
            resolve(
                std::slice::from_ref(&p_star),
                &settings,
                Some(&fg("", "")),
                "other",
                false
            ),
            None
        );
    }

    #[test]
    fn rule_validation_rejects_empty_and_oversized_and_too_many() {
        let mut rule = ProfileAutoSwitchRule::default();
        assert!(rule.validate().is_empty());
        rule.process_names = vec!["".to_string()];
        assert!(rule
            .validate()
            .iter()
            .any(|d| d.code == crate::error_codes::CONFIG_SCHEMA_INVALID));
        rule.process_names = vec!["a.exe || ".to_string()];
        assert!(!rule.validate().is_empty());
        rule.process_names = vec!["a".repeat(300)];
        assert!(!rule.validate().is_empty());
        rule.process_names = (0..33).map(|i| format!("p{i}.exe")).collect();
        assert!(!rule.validate().is_empty());
        rule.process_names = vec!["chrome.exe".to_string()];
        rule.exclude_path_substrings = vec!["   ".to_string()];
        assert!(!rule.validate().is_empty());
    }

    #[test]
    fn settings_auto_switch_defaults_and_validation_ranges() {
        let s = AppSettings::default();
        assert!(s.auto_switch.enabled);
        assert_eq!(s.auto_switch.manual_lock_minutes, 30);
        assert_eq!(s.auto_switch.foreground_poll_ms, 250);
        assert!(s.auto_switch.default_profile_id.is_empty());
        assert!(s.auto_switch.validate().is_empty());

        let mut bad = s.auto_switch.clone();
        bad.manual_lock_minutes = 1441;
        assert!(!bad.validate().is_empty());
        bad.manual_lock_minutes = 0;
        assert!(bad.validate().is_empty(), "0 = 一直锁定直到解除应合法");
        bad.foreground_poll_ms = 99;
        assert!(!bad.validate().is_empty());
        bad.foreground_poll_ms = 2001;
        assert!(!bad.validate().is_empty());
        bad.foreground_poll_ms = 100;
        assert!(bad.validate().is_empty());
        bad.foreground_poll_ms = 2000;
        assert!(bad.validate().is_empty());
    }

    #[test]
    fn legacy_config_json_without_auto_switch_fields_loads_defaults() {
        let legacy_profile = serde_json::json!({
            "id": "p1", "name": "旧方案", "notes": "", "order": 0, "bindings": [],
            "createdAt": "2026-12-29T00:00:00Z", "updatedAt": "2026-12-29T00:00:00Z"
        });
        let p: Profile = serde_json::from_value(legacy_profile).unwrap();
        assert!(p.auto_switch_rule.is_empty());

        let mut settings_value = serde_json::to_value(AppSettings::default()).unwrap();
        settings_value.as_object_mut().unwrap().remove("autoSwitch");
        let parsed: AppSettings = serde_json::from_value(settings_value).unwrap();
        assert!(parsed.auto_switch.enabled);
        assert_eq!(parsed.auto_switch.manual_lock_minutes, 30);
        assert_eq!(parsed.auto_switch.foreground_poll_ms, 250);
        assert_eq!(parsed.auto_switch.default_profile_id, "");
    }
}
