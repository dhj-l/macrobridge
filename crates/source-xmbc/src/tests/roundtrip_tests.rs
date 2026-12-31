use core_types::{IrNode, KeyRef};

use crate::export_xmbc;

use super::{ok_program, parse};

fn assert_root_roundtrip(src: &str) {
    let p1 = ok_program(src);
    let exp = export_xmbc(&p1);
    assert!(
        exp.ok,
        "expected `{src}` to be exportable, diagnostics: {:?}",
        exp.diagnostics
    );
    let text = exp.text.unwrap();
    let outcome2 = parse(&text);
    assert!(
        !outcome2.has_global_errors(),
        "exported text `{text}` failed re-parse: {:?}",
        outcome2.diagnostics
    );
    assert_eq!(outcome2.candidates.len(), 1);
    assert_eq!(
        outcome2.candidates[0].program.root, p1.root,
        "roundtrip root mismatch for `{src}` via `{text}`"
    );
}

#[test]
fn roundtrip_seed1_ctrl_copy_lmbd_root_identical() {
    let p1 = ok_program("{CTRL}C{WAITMS:50}{LMBD}{WAITMS:80}{LMBU}");
    let exp = export_xmbc(&p1);
    assert_eq!(
        exp.text.as_deref(),
        Some("{CTRL}{HOLDMS:10}C{WAITMS:50}{LMBD}{WAITMS:80}{LMBU}")
    );
    assert_root_roundtrip("{CTRL}C{WAITMS:50}{LMBD}{WAITMS:80}{LMBU}");
}

#[test]
fn roundtrip_named_tags_linear_macro_root_identical() {
    assert_root_roundtrip(
        "{DEL}{F5}{SPACE}{RETURN}{ESCAPE}{NUM/}{NUM+}{NUMENTER}{UP}{PAUSE}{PRTSCN}{F24}",
    );
}

#[test]
fn roundtrip_modifier_combinations_on_various_targets_root_identical() {
    assert_root_roundtrip("{CTRL}C{ALT}V{SHIFT}{TAB}{LWIN}R{RCTRL}{F4}{RALT}{APPS}{RSHIFT}{SPACE}");
}

#[test]
fn roundtrip_mouse_and_delay_composition_root_identical() {
    assert_root_roundtrip("{LMBD}{WAITMS:20}{LMBU}{HOLDMS:33}{RMB}{MWUP}{TILTR}{MMB}{MWDN}{TILTL}");
}

#[test]
fn roundtrip_vkc_ext_sc_sce_tags_root_identical() {
    assert_root_roundtrip("{VKC:65}{EXT:37}{SC:30}{SCE:29}{SC:255}{VKC:254}");
}

#[test]
fn roundtrip_random_and_equal_delay_root_identical() {
    assert_root_roundtrip("{WAITMS:10-50}{WAITMS:30-30}{WAITMS:0}{WAIT:2}");
}

#[test]
fn roundtrip_madd_moves_root_identical() {
    assert_root_roundtrip("{MADD:0,0}{MADD:-100,250}{MADD:1000000,-1000000}");
}

#[test]
fn roundtrip_non_ascii_type_text_and_key_tags_root_identical() {
    assert_root_roundtrip("中文{RETURN}测试{CTRL}Aé{SPACE}日本語");
}

#[test]
fn adjacent_type_text_after_absorbed_modifier_tag_merge_semantically_on_export() {
    let p1 = ok_program("测试{CTRL}éK");
    let exp = export_xmbc(&p1);
    assert!(exp.ok);
    let re = parse(exp.text.as_deref().unwrap());
    assert!(!re.has_global_errors());
    // 契约 7.3：非 ASCII 连续字符合并为 type_text；导出时相邻 type_text 间无 ASCII 标签故重新合并为一段，
    // 拼接后的 Unicode 文本完全一致。
    let collect_text = |steps: &[IrNode]| -> String {
        steps
            .iter()
            .filter_map(|s| match s {
                IrNode::TypeText { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    };
    let s1 = p1.root.steps().unwrap();
    let s2 = re.candidates[0].program.root.steps().unwrap();
    assert_eq!(collect_text(s1), collect_text(s2));
    assert_eq!(s1.len() - 1, s2.len());
}

#[test]
fn roundtrip_shift_punctuation_bang_root_identical() {
    assert_root_roundtrip("!");
}

#[test]
fn roundtrip_clear_produced_linear_macro_root_identical() {
    assert_root_roundtrip("{CTRL}{CLEAR}A{HOLDMS:40}{ALT}{CLEAR}{RETURN}");
}

#[test]
fn roundtrip_wheel_multi_clicks_semantic_equivalence() {
    let p1 = core_types::IrProgram::sequence(vec![
        IrNode::MouseWheelVertical { clicks: 3 },
        IrNode::MouseWheelHorizontal { clicks: -2 },
    ]);
    let exp = export_xmbc(&p1);
    assert!(exp.ok);
    assert_eq!(
        exp.text.as_deref(),
        Some("{MWUP}{MWUP}{MWUP}{TILTL}{TILTL}")
    );
    let re = parse(exp.text.as_deref().unwrap());
    let steps = re.candidates[0].program.root.steps().unwrap();
    assert_eq!(steps.len(), 5);
    let sum_v: i32 = steps
        .iter()
        .map(|s| match s {
            IrNode::MouseWheelVertical { clicks } => *clicks,
            _ => 0,
        })
        .sum();
    let sum_h: i32 = steps
        .iter()
        .map(|s| match s {
            IrNode::MouseWheelHorizontal { clicks } => *clicks,
            _ => 0,
        })
        .sum();
    assert_eq!((sum_v, sum_h), (3, -2));
}

#[test]
fn roundtrip_ir_constructed_from_json_with_explicit_hold_root_identical() {
    let raw = serde_json::json!({
        "irVersion": 1,
        "root": {
            "type": "sequence",
            "steps": [
                { "type": "key_down", "key": { "kind": "named", "name": "LCTRL" } },
                { "type": "key_tap", "key": { "kind": "named", "name": "V" }, "holdMs": 25 },
                { "type": "key_up", "key": { "kind": "named", "name": "LCTRL" } },
                { "type": "key_tap", "key": { "kind": "scanCode", "code": 45, "extended": false }, "holdMs": 7 }
            ]
        }
    });
    let p1 = core_types::IrProgram::from_json_value(raw).unwrap();
    let exp = export_xmbc(&p1);
    assert!(exp.ok, "{exp:?}");
    let re = parse(exp.text.as_deref().unwrap());
    assert_eq!(re.candidates[0].program.root, p1.root);
}

#[test]
fn roundtrip_key_label_vkc_for_modifier_tap_roundtrips_virtual_key_target() {
    let p1 = core_types::IrProgram::sequence(vec![IrNode::KeyTap {
        key: KeyRef::virtual_key(0xA2),
        hold_ms: Some(10),
    }]);
    let exp = export_xmbc(&p1);
    assert_eq!(exp.text.as_deref(), Some("{HOLDMS:10}{VKC:162}"));
    let re = parse(exp.text.as_deref().unwrap());
    assert_eq!(re.candidates[0].program.root, p1.root);
}

#[test]
fn candidate_xmbc_preview_matches_export_xmbc_for_exportable_and_non_exportable() {
    for src in [
        "{CTRL}C{LMB}",
        "中文{RETURN}",
        "{LWIN}{SHIFT}{CTRL}K",
        "{CTRL}{ALT}K",
    ] {
        let outcome = parse(src);
        assert!(!outcome.has_global_errors(), "{src}");
        let cand = &outcome.candidates[0];
        let exp = export_xmbc(&cand.program);
        assert_eq!(cand.xmbc_preview.exportable, exp.ok);
        assert_eq!(cand.xmbc_preview.preview_text, exp.text);
    }
}

#[test]
fn roundtrip_media_volume_browser_tags_root_identical() {
    assert_root_roundtrip(
        "{MEDIAPLAY}{MEDIASTOP}{MEDIANEXT}{MEDIAPREV}{VOL+}{VOL-}{MUTE}{BACK}{FORWARD}{STOP}{REFRESH}{WEBHOME}{SEARCH}{FAVORITES}",
    );
    // 显式导出文本必须映射回相同官方标签（含 + / - 的 {VOL+}/{VOL-}）
    let p = ok_program("{VOL+}{VOL-}{MUTE}{WEBHOME}");
    let exp = export_xmbc(&p);
    assert!(exp.ok);
    assert_eq!(
        exp.text.as_deref(),
        Some("{HOLDMS:10}{VOL+}{HOLDMS:10}{VOL-}{HOLDMS:10}{MUTE}{HOLDMS:10}{WEBHOME}")
    );
    // 修饰键 peephole 与普通点击混合往返
    assert_root_roundtrip("{CTRL}{MEDIAPLAY}{VOL+}{SHIFT}{BACK}");
}

#[test]
fn roundtrip_run_series_launch_app_styles_root_identical() {
    let src = r"{RUN:C:\Tools\App.exe}{RUNHID:C:\Tools\Hid.exe}{RUNMAX:C:\Tools\Max.exe}{RUNMIN:C:\Tools\Min.exe}{RUNINA:C:\Tools\NoAct.exe}{WAITMS:20}";
    let p = ok_program(src);
    let exp = export_xmbc(&p);
    assert!(exp.ok, "{:?}", exp.diagnostics);
    assert_eq!(
        exp.text.as_deref(),
        Some(src),
        "launch_app 必须反向导出回同标签与同路径"
    );
    assert_root_roundtrip(src);
    // 导出文本再次解析后与首次 IR 完全一致（含节点顺序与 LaunchStyle）
    let p2 = ok_program(exp.text.as_deref().unwrap());
    assert_eq!(p.root, p2.root);
}
