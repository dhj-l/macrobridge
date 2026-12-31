use core_types::{IrNode, KeyRef, ParseOptions, Severity};

use super::{down_named, err_code, ok_steps, parse, parse_with_options, tap_named};

#[test]
fn vkc_min_1_valid() {
    assert_eq!(
        ok_steps("{VKC:1}"),
        vec![IrNode::KeyTap {
            key: KeyRef::virtual_key(1),
            hold_ms: Some(10)
        }]
    );
}

#[test]
fn vkc_max_254_valid() {
    assert_eq!(
        ok_steps("{VKC:254}"),
        vec![IrNode::KeyTap {
            key: KeyRef::virtual_key(254),
            hold_ms: Some(10)
        }]
    );
}

#[test]
fn vkc_zero_bad_param() {
    assert_eq!(err_code("{VKC:0}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_255_bad_param() {
    assert_eq!(err_code("{VKC:255}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_negative_bad_param() {
    assert_eq!(err_code("{VKC:-1}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_empty_param_bad_param() {
    assert_eq!(err_code("{VKC:}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_nonnumeric_bad_param() {
    assert_eq!(err_code("{VKC:abc}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_float_bad_param() {
    assert_eq!(err_code("{VKC:65.5}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_missing_colon_bad_param() {
    assert_eq!(err_code("{VKC}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_multiple_colons_bad_param() {
    assert_eq!(err_code("{VKC:65:66}"), "XMBC_BAD_PARAM");
}

#[test]
fn vkc_plus_sign_and_whitespace_accepted_by_i64_parse() {
    assert_eq!(
        ok_steps("{VKC: +65 }"),
        vec![IrNode::KeyTap {
            key: KeyRef::virtual_key(65),
            hold_ms: Some(10)
        }]
    );
}

#[test]
fn ext_maps_to_virtual_key_not_scancode() {
    assert_eq!(
        ok_steps("{EXT:29}"),
        vec![IrNode::KeyTap {
            key: KeyRef::virtual_key(29),
            hold_ms: Some(10)
        }]
    );
}

#[test]
fn ext_range_1_254_enforced() {
    assert_eq!(err_code("{EXT:0}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{EXT:255}"), "XMBC_BAD_PARAM");
    assert_eq!(
        ok_steps("{EXT:254}")[0],
        IrNode::KeyTap {
            key: KeyRef::virtual_key(254),
            hold_ms: Some(10)
        }
    );
}

#[test]
fn sc_min_1_and_max_255_valid_scan_code() {
    assert_eq!(
        ok_steps("{SC:1}{SC:255}"),
        vec![
            IrNode::KeyTap {
                key: KeyRef::scan_code(1, false),
                hold_ms: Some(10)
            },
            IrNode::KeyTap {
                key: KeyRef::scan_code(255, false),
                hold_ms: Some(10)
            },
        ]
    );
}

#[test]
fn sc_zero_bad_param() {
    assert_eq!(err_code("{SC:0}"), "XMBC_BAD_PARAM");
}

#[test]
fn sc_256_bad_param() {
    assert_eq!(err_code("{SC:256}"), "XMBC_BAD_PARAM");
}

#[test]
fn sc_negative_bad_param() {
    assert_eq!(err_code("{SC:-30}"), "XMBC_BAD_PARAM");
}

#[test]
fn sc_missing_colon_bad_param() {
    assert_eq!(err_code("{SC}"), "XMBC_BAD_PARAM");
}

#[test]
fn sc_empty_bad_param() {
    assert_eq!(err_code("{SC:}"), "XMBC_BAD_PARAM");
}

#[test]
fn sc_nonnumeric_bad_param() {
    assert_eq!(err_code("{SC:xyz}"), "XMBC_BAD_PARAM");
}

#[test]
fn sce_255_valid_extended_true() {
    assert_eq!(
        ok_steps("{SCE:255}"),
        vec![IrNode::KeyTap {
            key: KeyRef::scan_code(255, true),
            hold_ms: Some(10)
        }]
    );
}

#[test]
fn sce_zero_and_256_bad_param() {
    assert_eq!(err_code("{SCE:0}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{SCE:256}"), "XMBC_BAD_PARAM");
}

#[test]
fn sce_missing_colon_bad_param() {
    assert_eq!(err_code("{SCE}"), "XMBC_BAD_PARAM");
}

#[test]
fn wait_zero_seconds_ok() {
    assert_eq!(ok_steps("{WAIT:0}"), vec![IrNode::DelayMs { ms: 0 }]);
}

#[test]
fn wait_600_seconds_ok_600000ms() {
    assert_eq!(
        ok_steps("{WAIT:600}"),
        vec![IrNode::DelayMs { ms: 600_000 }]
    );
}

#[test]
fn wait_601_seconds_over_limit_bad_param() {
    assert_eq!(err_code("{WAIT:601}"), "XMBC_BAD_PARAM");
}

#[test]
fn wait_negative_seconds_bad_param() {
    assert_eq!(err_code("{WAIT:-1}"), "XMBC_BAD_PARAM");
}

#[test]
fn wait_decimal_seconds_bad_param() {
    assert_eq!(err_code("{WAIT:0.5}"), "XMBC_BAD_PARAM");
}

#[test]
fn wait_missing_colon_bad_param() {
    assert_eq!(err_code("{WAIT}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_zero_valid() {
    assert_eq!(ok_steps("{WAITMS:0}"), vec![IrNode::DelayMs { ms: 0 }]);
}

#[test]
fn waitms_max_600000_valid() {
    assert_eq!(
        ok_steps("{WAITMS:600000}"),
        vec![IrNode::DelayMs { ms: 600_000 }]
    );
}

#[test]
fn waitms_600001_over_limit_bad_param() {
    assert_eq!(err_code("{WAITMS:600001}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_negative_bad_param() {
    assert_eq!(err_code("{WAITMS:-1}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_empty_param_bad_param() {
    assert_eq!(err_code("{WAITMS:}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_nonnumeric_bad_param() {
    assert_eq!(err_code("{WAITMS:abc}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_missing_colon_bad_param() {
    assert_eq!(err_code("{WAITMS}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms100_official_help_typo_rejected_unknown_tag() {
    assert_eq!(err_code("{WAITMS100}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn waitms_random_basic_range_valid() {
    assert_eq!(
        ok_steps("{WAITMS:20-80}"),
        vec![IrNode::RandomDelayMs {
            min_ms: 20,
            max_ms: 80
        }]
    );
}

#[test]
fn waitms_random_equal_bounds_valid() {
    assert_eq!(
        ok_steps("{WAITMS:0-0}{WAITMS:600000-600000}"),
        vec![
            IrNode::RandomDelayMs {
                min_ms: 0,
                max_ms: 0
            },
            IrNode::RandomDelayMs {
                min_ms: 600_000,
                max_ms: 600_000
            },
        ]
    );
}

#[test]
fn waitms_random_x_greater_than_y_bad_param() {
    assert_eq!(err_code("{WAITMS:101-100}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_random_negative_start_bad_param() {
    assert_eq!(err_code("{WAITMS:-10-50}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_random_negative_end_bad_param() {
    assert_eq!(err_code("{WAITMS:10--5}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_random_multiple_dash_separators_bad_param() {
    assert_eq!(err_code("{WAITMS:10-20-30}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_random_missing_operand_bad_param() {
    assert_eq!(err_code("{WAITMS:10-}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{WAITMS:-20}"), "XMBC_BAD_PARAM");
}

#[test]
fn waitms_random_over_600000_bound_bad_param() {
    assert_eq!(err_code("{WAITMS:0-600001}"), "XMBC_BAD_PARAM");
}

#[test]
fn hold_seconds_to_ms_and_next_only() {
    assert_eq!(
        ok_steps("{HOLD:1}AB"),
        vec![
            IrNode::KeyTap {
                key: KeyRef::named("A"),
                hold_ms: Some(1000)
            },
            IrNode::KeyTap {
                key: KeyRef::named("B"),
                hold_ms: Some(10)
            },
        ]
    );
}

#[test]
fn hold_0_and_600_boundaries_ok() {
    assert_eq!(
        ok_steps("{HOLD:0}A"),
        vec![IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: Some(0)
        }]
    );
    assert_eq!(
        ok_steps("{HOLD:600}A"),
        vec![IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: Some(600_000)
        }]
    );
}

#[test]
fn hold_601_and_negative_and_decimal_bad_param() {
    assert_eq!(err_code("{HOLD:601}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{HOLD:-1}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{HOLD:0.5}"), "XMBC_BAD_PARAM");
}

#[test]
fn holdms_zero_and_600000_bounds_ok() {
    assert_eq!(
        ok_steps("{HOLDMS:0}A{HOLDMS:600000}B"),
        vec![
            IrNode::KeyTap {
                key: KeyRef::named("A"),
                hold_ms: Some(0)
            },
            IrNode::KeyTap {
                key: KeyRef::named("B"),
                hold_ms: Some(600_000)
            },
        ]
    );
}

#[test]
fn holdms_600001_bad_param() {
    assert_eq!(err_code("{HOLDMS:600001}"), "XMBC_BAD_PARAM");
}

#[test]
fn holdms_missing_colon_bad_param() {
    assert_eq!(err_code("{HOLDMS}"), "XMBC_BAD_PARAM");
}

#[test]
fn holdms_overwritten_by_subsequent_hold_tags() {
    let steps = ok_steps("{HOLDMS:500}{HOLD:1}A");
    assert_eq!(
        steps,
        vec![IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: Some(1000)
        }]
    );
}

#[test]
fn holdms_unconsumed_at_eof_dropped_without_diagnostics() {
    let outcome = super::parse("A{HOLDMS:123}");
    assert!(!outcome.has_global_errors());
    assert!(
        outcome.diagnostics.is_empty(),
        "unconsumed hold must be silent: {outcome:?}"
    );
    assert_eq!(outcome.candidates[0].program.root.steps().unwrap().len(), 1);
}

#[test]
fn holdms_consumed_by_punctuation_and_space_too() {
    let steps = ok_steps("{HOLDMS:40}-{HOLDMS:30} ");
    assert_eq!(
        steps[0],
        IrNode::KeyTap {
            key: KeyRef::named("MINUS"),
            hold_ms: Some(40)
        }
    );
    assert_eq!(
        steps[1],
        IrNode::KeyTap {
            key: KeyRef::named("SPACE"),
            hold_ms: Some(30)
        }
    );
}

#[test]
fn madd_basic_and_zero_and_plus_sign() {
    assert_eq!(
        ok_steps("{MADD:10,-20}{MADD:0,0}{MADD:+5,+6}"),
        vec![
            IrNode::MouseMoveRelative { dx: 10, dy: -20 },
            IrNode::MouseMoveRelative { dx: 0, dy: 0 },
            IrNode::MouseMoveRelative { dx: 5, dy: 6 },
        ]
    );
}

#[test]
fn madd_exact_plus_minus_1m_boundary_ok() {
    assert_eq!(
        ok_steps("{MADD:-1000000,1000000}"),
        vec![IrNode::MouseMoveRelative {
            dx: -1_000_000,
            dy: 1_000_000
        }]
    );
}

#[test]
fn madd_axis_exceeding_abs_1m_bad_param() {
    assert_eq!(err_code("{MADD:1000001,0}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{MADD:0,-1000001}"), "XMBC_BAD_PARAM");
}

#[test]
fn madd_missing_comma_bad_param() {
    assert_eq!(err_code("{MADD:10}"), "XMBC_BAD_PARAM");
}

#[test]
fn madd_extra_comma_or_segment_bad_param() {
    assert_eq!(err_code("{MADD:1,2,3}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{MADD:1,}"), "XMBC_BAD_PARAM");
}

#[test]
fn madd_non_integer_or_float_bad_param() {
    assert_eq!(err_code("{MADD:a,b}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{MADD:1.5,2}"), "XMBC_BAD_PARAM");
}

#[test]
fn madd_missing_colon_bad_param() {
    assert_eq!(err_code("{MADD}"), "XMBC_BAD_PARAM");
}

#[test]
fn option_click_hold_ms_default_and_custom_applied_explicitly() {
    let custom = ParseOptions {
        click_hold_ms: 25,
        ..ParseOptions::default()
    };
    let outcome = parse_with_options("{LMB}A", &custom);
    assert!(!outcome.has_global_errors());
    let steps = outcome.candidates[0].program.root.steps().unwrap();
    assert_eq!(
        steps,
        [
            IrNode::MouseClick {
                button: core_types::MacroMouseButton::Left,
                hold_ms: Some(25)
            },
            IrNode::KeyTap {
                key: KeyRef::named("A"),
                hold_ms: Some(25)
            }
        ]
    );
}

#[test]
fn option_click_hold_ms_zero_allowed() {
    let opts = ParseOptions {
        click_hold_ms: 0,
        ..ParseOptions::default()
    };
    let outcome = parse_with_options("A", &opts);
    assert!(!outcome.has_global_errors());
    assert_eq!(
        outcome.candidates[0].program.root.steps().unwrap()[0],
        IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: Some(0)
        }
    );
}

#[test]
fn option_click_hold_ms_over_600000_rejected_bad_param() {
    let opts = ParseOptions {
        click_hold_ms: 600_001,
        ..ParseOptions::default()
    };
    let outcome = parse_with_options("A", &opts);
    assert!(outcome.candidates.is_empty());
    assert!(outcome
        .diagnostics
        .iter()
        .any(|d| d.is_error() && d.code == "XMBC_BAD_PARAM"));
    assert!(outcome.diagnostics[0].suggestion.is_some());
}

#[test]
fn run_tags_require_absolute_exe_paths_and_never_return_legacy_disabled_code() {
    // 裸 exe 名/带参数/相对路径 -> 路径非法（绝不返回旧的 XMBC_RUN_DISABLED）
    assert_eq!(err_code("{RUN:notepad.exe}"), "XMBC_RUN_PATH_INVALID");
    assert_eq!(err_code("{run:cmd.exe /c calc}"), "XMBC_RUN_PATH_INVALID");
    assert_eq!(
        err_code("{RUN:C:\\Tools\\app.exe --flag}"),
        "XMBC_RUN_PATH_INVALID"
    );
    assert_eq!(
        err_code("{RUN:\\\\server\\share\\app.exe}"),
        "XMBC_RUN_PATH_INVALID"
    );
    assert_eq!(err_code("{RUN:relative\\app.exe}"), "XMBC_RUN_PATH_INVALID");
    assert_eq!(
        err_code("{RUN:C:\\Tools\\app.bat}"),
        "XMBC_RUN_PATH_INVALID"
    );
    assert_eq!(
        err_code("{RUNHID:C:\\Tools\\app.txt}"),
        "XMBC_RUN_PATH_INVALID"
    );
    // 缺少参数/空路径 -> XMBC_BAD_PARAM
    assert_eq!(err_code("{RUN}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{RUN:}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{RUNMIN:   }"), "XMBC_BAD_PARAM");
    for tag in ["{RUN:notepad.exe}", "{RUN}", "{RUN:}"] {
        assert_ne!(err_code(tag), "XMBC_RUN_DISABLED", "{tag}");
    }
}

#[test]
fn run_styles_compile_to_launch_app_with_warning() {
    use core_types::{IrNode, LaunchStyle};
    let cases = [
        ("{RUN:C:\\Tools\\App.exe}", LaunchStyle::Normal),
        ("{RUNHID:C:\\Tools\\App.exe}", LaunchStyle::Hidden),
        ("{RUNMAX:C:\\Tools\\App.exe}", LaunchStyle::Maximized),
        ("{RUNMIN:C:\\Tools\\App.exe}", LaunchStyle::Minimized),
        ("{RUNINA:C:\\Tools\\App.exe}", LaunchStyle::NoActivate),
    ];
    for (src, style) in cases {
        let outcome = parse(src);
        assert!(
            !outcome.has_global_errors(),
            "{src} diagnostics: {:?}",
            outcome.diagnostics
        );
        assert_eq!(outcome.candidates.len(), 1);
        let cand = &outcome.candidates[0];
        assert!(
            !cand.has_errors(),
            "{src} candidate: {:?}",
            cand.diagnostics
        );
        assert_eq!(
            ok_steps(src),
            vec![IrNode::LaunchApp {
                path: "C:\\Tools\\App.exe".to_string(),
                style,
            }],
            "{src}"
        );
        let warning = cand
            .diagnostics
            .iter()
            .find(|d| d.code == "XMBC_RUN_REQUIRES_AUTHORIZATION")
            .unwrap_or_else(|| panic!("{src} 缺少授权提示 Warning: {:?}", cand.diagnostics));
        assert_eq!(warning.severity, Severity::Warning);
        assert!(warning.suggestion.is_some());
    }
    // 小写标签头与正斜杠路径规范化
    assert_eq!(
        ok_steps("{runhid:c:/Program Files/My App/app.EXE}"),
        vec![IrNode::LaunchApp {
            path: "c:\\Program Files\\My App\\app.EXE".to_string(),
            style: LaunchStyle::Hidden,
        }]
    );
    // 中文路径与空格允许
    assert_eq!(
        ok_steps("{RUN:D:\\工具 目录\\应用.exe}"),
        vec![IrNode::LaunchApp {
            path: "D:\\工具 目录\\应用.exe".to_string(),
            style: LaunchStyle::Normal,
        }]
    );
    // 多个 RUN 节点只追加一条 Warning
    let outcome = parse("{RUN:C:\\A\\a.exe}{RUNHID:C:\\B\\b.exe}");
    let warnings: Vec<_> = outcome.candidates[0]
        .diagnostics
        .iter()
        .filter(|d| d.code == "XMBC_RUN_REQUIRES_AUTHORIZATION")
        .collect();
    assert_eq!(warnings.len(), 1);
}

#[test]
fn runadm_is_always_rejected_with_dedicated_code() {
    for src in [
        "{RUNADM:C:\\Tools\\App.exe}",
        "{runadm:C:/Tools/App.exe}",
        "{RUNADM}",
        "{RUNADM:notepad.exe}",
    ] {
        assert_eq!(err_code(src), "XMBC_RUNADM_UNSUPPORTED", "{src}");
        let outcome = parse(src);
        assert!(outcome.candidates.is_empty());
        let d = outcome
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
            .unwrap();
        assert!(d.suggestion.is_some(), "{src}");
    }
}

#[test]
fn press_release_mouse_target_and_param_forms_bad_param() {
    assert_eq!(err_code("{PRESS}{LMB}{RELEASE}{LMB}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{release:x}"), "XMBC_BAD_PARAM");
    // 配对强校验：{PRESS}abc 未释放任何键，结束时必须报 XMBC_BAD_PARAM；成对释放后才有合法 IR。
    assert_eq!(err_code("{PRESS}abc"), "XMBC_BAD_PARAM");
    assert_eq!(
        ok_steps("{PRESS}abc{WAITMS:100}{RELEASE}cba"),
        vec![
            down_named("A"),
            down_named("B"),
            down_named("C"),
            IrNode::DelayMs { ms: 100 },
            super::up_named("C"),
            super::up_named("B"),
            super::up_named("A"),
        ]
    );
}

#[test]
fn cb_clipboard_unsupported() {
    assert_eq!(err_code("{CB:copy}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{cb:文本}"), "XMBC_UNSUPPORTED_TAG");
}

#[test]
fn volume_and_mute_tags_are_now_supported_as_named_keys() {
    assert_eq!(ok_steps("{VOL+}"), vec![tap_named("VOLUMEUP", 10)]);
    assert_eq!(ok_steps("{VOL-}"), vec![tap_named("VOLUMEDOWN", 10)]);
    assert_eq!(ok_steps("{MUTE}"), vec![tap_named("VOLUMEMUTE", 10)]);
    // 带参数的写法仍被拒绝（具名按键标签不接受参数），不会误当成未知标签
    assert_eq!(err_code("{VOL+:1}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{MUTE:1}"), "XMBC_BAD_PARAM");
}

#[test]
fn brightness_official_unsupported_tags() {
    assert_eq!(err_code("{BRIGHTNESS+}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{BRIGHTNESS-}"), "XMBC_UNSUPPORTED_TAG");
}

#[test]
fn axis_mouse_move_unsupported_even_with_valid_params() {
    assert_eq!(err_code("{MXADD:10}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{MYADD:-5}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{MXSET:100}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{MYSET:200}"), "XMBC_UNSUPPORTED_TAG");
}

#[test]
fn axis_mouse_move_without_colon_still_unsupported_not_bad_param() {
    assert_eq!(err_code("{MXADD}"), "XMBC_UNSUPPORTED_TAG");
}

#[test]
fn lock_state_switch_tags_unsupported() {
    assert_eq!(err_code("{NUMLOCKON}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{NUMLOCKOFF}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{CAPSLOCKON}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{CAPSLOCKOFF}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{SCROLLLOCKON}"), "XMBC_UNSUPPORTED_TAG");
    assert_eq!(err_code("{SCROLLLOCKOFF}"), "XMBC_UNSUPPORTED_TAG");
}

#[test]
fn unknown_tags_distinct_from_unsupported_and_param_errors() {
    assert_eq!(err_code("{FOO}"), "XMBC_UNKNOWN_TAG");
    assert_eq!(err_code("{MEDIA}"), "XMBC_UNKNOWN_TAG");
    assert_eq!(err_code("{WEB}"), "XMBC_UNKNOWN_TAG");
}
