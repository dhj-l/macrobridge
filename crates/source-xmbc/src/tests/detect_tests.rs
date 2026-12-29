use core_types::{choose_auto_adapter_id, DetectionResult, MacroSourceAdapter};

use crate::XmbcAdapter;

use super::source;

#[test]
fn detect_typical_ctrl_lmb_waitms_scores_80_to_90_with_evidence() {
    let a = XmbcAdapter::new();
    let d = a.detect(&source("{CTRL}C{WAITMS:50}{LMB}"));
    assert_eq!(d.adapter_id, "xmbc.simkeys");
    assert!(
        (80..=90).contains(&d.confidence),
        "confidence={}",
        d.confidence
    );
    assert!(!d.evidence.is_empty());
    assert!(d
        .evidence
        .iter()
        .any(|e| e.contains("{CTRL}") || e.contains("{LMB}") || e.contains("XMBC")));
}

#[test]
fn detect_pure_tags_wins_choose_auto_adapter_id() {
    let a = XmbcAdapter::new();
    let xm = a.detect(&source("{CTRL}C{CTRL}V{LMB}"));
    let lua = DetectionResult {
        adapter_id: "ghub.lua.static".to_string(),
        confidence: 20,
        evidence: vec![],
    };
    assert_eq!(
        choose_auto_adapter_id(&[xm, lua]),
        Some("xmbc.simkeys".to_string())
    );
}

#[test]
fn detect_lowercase_tags_recognized_high_confidence() {
    let a = XmbcAdapter::new();
    let d = a.detect(&source("{ctrl}{waitms:25}{lmbu}"));
    assert!((80..=90).contains(&d.confidence));
}

#[test]
fn detect_pure_lua_on_event_scores_below_60() {
    let a = XmbcAdapter::new();
    let lua_src =
        "function OnEvent(event, arg)\n  PressKey(\"lctrl\")\n  PressAndReleaseKey(\"c\")\nend";
    let d = a.detect(&source(lua_src));
    assert_eq!(d.adapter_id, "xmbc.simkeys");
    assert!(
        d.confidence < 60,
        "pure Lua must not be high confidence XMBC"
    );
    assert!(!d.evidence.is_empty());
}

#[test]
fn detect_pure_lua_lets_lua_win_auto_selection() {
    let a = XmbcAdapter::new();
    let xm = a.detect(&source("function OnEvent(event, arg) Sleep(100) end"));
    let lua = DetectionResult {
        adapter_id: "ghub.lua.static".to_string(),
        confidence: 90,
        evidence: vec!["function OnEvent".to_string()],
    };
    assert_eq!(
        choose_auto_adapter_id(&[xm, lua]),
        Some("ghub.lua.static".to_string())
    );
}

#[test]
fn detect_mixed_lua_and_xmbc_tags_downweighted_and_lua_wins() {
    let a = XmbcAdapter::new();
    let mixed = "function OnEvent(event, arg)\n-- 备注含 {CTRL}C 标签\nPressKey(\"a\")\nend";
    let xm = a.detect(&source(mixed));
    assert!(
        xm.confidence < 60,
        "mixed confidence should be <60: {}",
        xm.confidence
    );
    let lua = DetectionResult {
        adapter_id: "ghub.lua.static".to_string(),
        confidence: 80,
        evidence: vec![],
    };
    assert_eq!(
        choose_auto_adapter_id(&[xm, lua]),
        Some("ghub.lua.static".to_string())
    );
}

#[test]
fn detect_plain_english_text_without_tags_low_confidence() {
    let a = XmbcAdapter::new();
    let d = a.detect(&source("hello world plain note text"));
    assert!(d.confidence < 60);
    assert!(!d.evidence.is_empty());
}

#[test]
fn detect_unknown_braces_only_not_high_confidence() {
    let a = XmbcAdapter::new();
    let d = a.detect(&source("{FOO}{BAR:1}"));
    assert!(d.confidence < 60);
    assert!(!d.evidence.is_empty());
}

#[test]
fn detect_empty_string_low_confidence_with_evidence() {
    let a = XmbcAdapter::new();
    let d = a.detect(&source(""));
    assert!(d.confidence < 60);
    assert!(!d.evidence.is_empty());
}

#[test]
fn detect_sce_madd_wait_range_variants_high_confidence() {
    let a = XmbcAdapter::new();
    let d = a.detect(&source("{SCE:29}{MADD:10,-20}{WAITMS:20-60}"));
    assert!((80..=90).contains(&d.confidence));
}

#[test]
fn detect_large_input_stays_lightweight_and_finds_leading_tag() {
    let a = XmbcAdapter::new();
    let mut big = String::from("{LMB}");
    big.push_str(&"普通文本abc".repeat(50_000));
    let d = a.detect(&source(&big));
    assert!((80..=90).contains(&d.confidence));
    assert!(!d.evidence.is_empty());
}
