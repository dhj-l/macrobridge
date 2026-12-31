//! 所有来源共用的 `ProgramValidator` 静态校验（PRD 7.4 / 18.2）。
//!
//! 使用显式栈迭代遍历（避免深层 IR 递归导致栈溢出），并使用饱和算术统计最坏展开预算，
//! 恶意大嵌套循环在进入引擎前即被拒绝。

use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;
use crate::external_launch::normalize_external_launch_path;
use crate::ir::{CoordSpace, IrNode, IrProgram, KeyRef};
use crate::keys::resolve_key_ref;
use crate::IR_VERSION;

pub const MAX_IR_NODES: u64 = 50_000;
pub const MAX_IR_DEPTH: u32 = 64;
pub const MAX_REPEAT_COUNT: u32 = 100_000;
pub const MAX_EXPANDED_LEAF_BUDGET: u64 = 1_000_000;
pub const MAX_DELAY_MS: u32 = 600_000;
pub const MAX_HOLD_MS: u32 = 600_000;
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_RELATIVE_MOVE: u32 = 1_000_000;
pub const MAX_WHEEL_CLICKS: u32 = 120;
/// 编译产物估算大小上限（16 MiB），防止大量 64KB 文本节点组合耗尽内存。
pub const MAX_ESTIMATED_PROGRAM_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramStats {
    pub node_count: u32,
    pub container_max_depth: u32,
    pub expanded_leaf_count: u64,
    pub estimated_bytes: u64,
}

pub struct ProgramValidator;

impl ProgramValidator {
    pub fn validate(program: &IrProgram) -> Result<(), Vec<Diagnostic>> {
        Self::validate_with_stats(program).map(|_| ())
    }

    pub fn validate_with_stats(program: &IrProgram) -> Result<ProgramStats, Vec<Diagnostic>> {
        let mut diagnostics = Vec::new();
        if program.ir_version != IR_VERSION {
            diagnostics.push(
                Diagnostic::error(
                    codes::IR_VALIDATION_FAILED,
                    format!(
                        "IR 版本不匹配：irVersion={}，引擎仅支持 irVersion={IR_VERSION}",
                        program.ir_version
                    ),
                )
                .with_node_path(""),
            );
        }

        // 栈元素：(node, path, container_depth, repeat_multiplier)
        let mut stack: Vec<(&IrNode, String, u32, u64)> =
            vec![(&program.root, String::new(), 0, 1)];
        let mut node_count: u64 = 0;
        let mut max_depth: u32 = 0;
        let mut expanded_leaves: u64 = 0;
        let mut estimated_bytes: u64 = 0;
        let mut budget_exceeded_reported = false;

        while let Some((node, path, depth, mult)) = stack.pop() {
            node_count = node_count.saturating_add(1);
            estimated_bytes = estimated_bytes.saturating_add(std::mem::size_of::<IrNode>() as u64);
            if node_count > MAX_IR_NODES {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_NODE_LIMIT_EXCEEDED,
                        format!(
                            "IR 节点总数超过上限 {MAX_IR_NODES}（已发现至少 {node_count} 个节点）"
                        ),
                    )
                    .with_node_path(&path),
                );
                break;
            }

            match node {
                IrNode::Sequence { steps } => {
                    let next_depth = depth.saturating_add(1);
                    max_depth = max_depth.max(next_depth);
                    if next_depth > MAX_IR_DEPTH {
                        diagnostics.push(
                            Diagnostic::error(
                                codes::IR_NODE_LIMIT_EXCEEDED,
                                format!("sequence/repeat_times 嵌套深度超过上限 {MAX_IR_DEPTH}"),
                            )
                            .with_node_path(&path),
                        );
                    }
                    push_children(&mut stack, steps, &path, next_depth, mult);
                }
                IrNode::RepeatTimes { count, steps } => {
                    let next_depth = depth.saturating_add(1);
                    max_depth = max_depth.max(next_depth);
                    if next_depth > MAX_IR_DEPTH {
                        diagnostics.push(
                            Diagnostic::error(
                                codes::IR_NODE_LIMIT_EXCEEDED,
                                format!("sequence/repeat_times 嵌套深度超过上限 {MAX_IR_DEPTH}"),
                            )
                            .with_node_path(&path),
                        );
                    }
                    if *count == 0 {
                        diagnostics.push(
                            Diagnostic::error(
                                codes::IR_VALIDATION_FAILED,
                                "repeat_times.count 必须 >= 1（当前为 0）",
                            )
                            .with_node_path(&path),
                        );
                    } else if *count > MAX_REPEAT_COUNT {
                        diagnostics.push(
                            Diagnostic::error(
                                codes::IR_NODE_LIMIT_EXCEEDED,
                                format!(
                                    "repeat_times.count={count} 超过单次上限 {MAX_REPEAT_COUNT}"
                                ),
                            )
                            .with_node_path(&path),
                        );
                    }
                    let child_mult = mult.saturating_mul(u64::from(*count));
                    push_children(&mut stack, steps, &path, next_depth, child_mult);
                }
                leaf => {
                    expanded_leaves = expanded_leaves.saturating_add(mult);
                    if expanded_leaves > MAX_EXPANDED_LEAF_BUDGET && !budget_exceeded_reported {
                        budget_exceeded_reported = true;
                        diagnostics.push(
                            Diagnostic::error(
                                codes::IR_NODE_LIMIT_EXCEEDED,
                                format!(
                                    "宏一次顶层执行的最坏展开叶子动作数超过预算 {MAX_EXPANDED_LEAF_BUDGET}（疑似嵌套循环失控）"
                                ),
                            )
                            .with_node_path(&path),
                        );
                    }
                    validate_leaf(leaf, &path, &mut estimated_bytes, &mut diagnostics);
                }
            }
        }

        if estimated_bytes > MAX_ESTIMATED_PROGRAM_BYTES {
            diagnostics.push(
                Diagnostic::error(
                    codes::IR_NODE_LIMIT_EXCEEDED,
                    format!(
                        "编译产物估算大小 {estimated_bytes} 字节超过上限 {MAX_ESTIMATED_PROGRAM_BYTES} 字节"
                    ),
                )
                .with_node_path(""),
            );
        }

        if diagnostics.is_empty() {
            Ok(ProgramStats {
                node_count: node_count.min(u64::from(u32::MAX)) as u32,
                container_max_depth: max_depth,
                expanded_leaf_count: expanded_leaves,
                estimated_bytes,
            })
        } else {
            Err(diagnostics)
        }
    }
}

fn push_children<'a>(
    stack: &mut Vec<(&'a IrNode, String, u32, u64)>,
    steps: &'a [IrNode],
    parent_path: &str,
    depth: u32,
    mult: u64,
) {
    for (idx, child) in steps.iter().enumerate().rev() {
        let child_path = if parent_path.is_empty() {
            idx.to_string()
        } else {
            format!("{parent_path}.{idx}")
        };
        stack.push((child, child_path, depth, mult));
    }
}

fn validate_leaf(
    node: &IrNode,
    path: &str,
    estimated_bytes: &mut u64,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match node {
        IrNode::KeyDown { key } | IrNode::KeyUp { key } => {
            validate_key_ref(key, path, diagnostics);
        }
        IrNode::KeyTap { key, hold_ms } => {
            validate_key_ref(key, path, diagnostics);
            validate_hold_ms(*hold_ms, path, diagnostics);
        }
        IrNode::MouseDown { .. } | IrNode::MouseUp { .. } | IrNode::ReleaseModifiers => {}
        IrNode::MouseClick { hold_ms, .. } => {
            validate_hold_ms(*hold_ms, path, diagnostics);
        }
        IrNode::TypeText { text } => {
            *estimated_bytes = estimated_bytes.saturating_add(text.len() as u64);
            if text.len() > MAX_TEXT_BYTES {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!(
                            "type_text 单节点 UTF-8 长度 {} 字节超过上限 {MAX_TEXT_BYTES} 字节",
                            text.len()
                        ),
                    )
                    .with_node_path(path),
                );
            }
        }
        IrNode::MouseMoveRelative { dx, dy } => {
            if dx.unsigned_abs() > MAX_RELATIVE_MOVE || dy.unsigned_abs() > MAX_RELATIVE_MOVE {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!(
                            "mouse_move_relative 单轴绝对值不能超过 {MAX_RELATIVE_MOVE}（当前 dx={dx}, dy={dy}）"
                        ),
                    )
                    .with_node_path(path),
                );
            }
        }
        IrNode::MouseMoveAbsolute { x, y, space } => {
            let ok = x.is_finite()
                && y.is_finite()
                && match space {
                    CoordSpace::GHubNormalized65535 => {
                        (0.0..=65_535.0).contains(x) && (0.0..=65_535.0).contains(y)
                    }
                    CoordSpace::VirtualDesktopPixels => {
                        (*x >= f64::from(i32::MIN) && *x <= f64::from(i32::MAX))
                            && (*y >= f64::from(i32::MIN) && *y <= f64::from(i32::MAX))
                    }
                };
            if !ok {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!("mouse_move_absolute 坐标 ({x}, {y}) 超出 {space:?} 合法范围"),
                    )
                    .with_node_path(path),
                );
            }
        }
        IrNode::MouseWheelVertical { clicks } | IrNode::MouseWheelHorizontal { clicks } => {
            if *clicks == 0 || clicks.unsigned_abs() > MAX_WHEEL_CLICKS {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!(
                            "滚轮 clicks 必须为非 0 且绝对值 <= {MAX_WHEEL_CLICKS}（当前 {clicks}）"
                        ),
                    )
                    .with_node_path(path),
                );
            }
        }
        IrNode::DelayMs { ms } => {
            if *ms > MAX_DELAY_MS {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!("delay_ms={ms} 超过单步上限 {MAX_DELAY_MS}ms"),
                    )
                    .with_node_path(path),
                );
            }
        }
        IrNode::RandomDelayMs { min_ms, max_ms } => {
            if min_ms > max_ms || *max_ms > MAX_DELAY_MS {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!(
                            "random_delay_ms 区间 [{min_ms}, {max_ms}] 不合法（需 minMs<=maxMs 且 maxMs<={MAX_DELAY_MS}）"
                        ),
                    )
                    .with_node_path(path),
                );
            }
        }
        IrNode::LaunchApp { path, .. } => {
            if let Err(reason) = normalize_external_launch_path(path) {
                diagnostics.push(
                    Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!("launch_app.path 非法（{path}）：{reason}"),
                    )
                    .with_node_path(path),
                );
            }
        }
        IrNode::Sequence { .. } | IrNode::RepeatTimes { .. } => {}
    }
}

fn validate_hold_ms(hold_ms: Option<u32>, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if let Some(ms) = hold_ms {
        if ms > MAX_HOLD_MS {
            diagnostics.push(
                Diagnostic::error(
                    codes::IR_VALIDATION_FAILED,
                    format!("holdMs={ms} 超过上限 {MAX_HOLD_MS}ms"),
                )
                .with_node_path(path),
            );
        }
    }
}

fn validate_key_ref(key: &KeyRef, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if resolve_key_ref(key).is_none() {
        diagnostics.push(
            Diagnostic::error(
                codes::IR_VALIDATION_FAILED,
                format!("无法解析的 KeyRef：{key:?}（键名不存在或 VK/扫描码超出合法范围）"),
            )
            .with_node_path(path),
        );
    }
}

/// 统计 IR 节点总数（含 `sequence`/`repeat_times` 容器节点，饱和到 `u32::MAX`），与 `ProgramValidator` 计数口径一致。
pub fn count_ir_nodes(program: &IrProgram) -> u32 {
    let mut count: u64 = 0;
    let mut stack = vec![&program.root];
    while let Some(node) = stack.pop() {
        count = count.saturating_add(1);
        if let Some(steps) = node.steps() {
            for s in steps {
                stack.push(s);
            }
        }
    }
    count.min(u64::from(u32::MAX)) as u32
}

/// 估算一次顶层执行展开的叶子 IR 节点数（饱和到 `u64::MAX`）。
pub fn estimate_leaf_actions(program: &IrProgram) -> u64 {
    let mut sum: u64 = 0;
    let mut stack = vec![(&program.root, 1u64)];
    while let Some((node, mult)) = stack.pop() {
        match node {
            IrNode::Sequence { steps } => {
                for s in steps {
                    stack.push((s, mult));
                }
            }
            IrNode::RepeatTimes { count, steps } => {
                let next_mult = mult.saturating_mul(u64::from(*count));
                for s in steps {
                    stack.push((s, next_mult));
                }
            }
            _ => {
                sum = sum.saturating_add(mult);
            }
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{LaunchStyle, MacroMouseButton};

    fn ok_root(steps: Vec<IrNode>) -> IrProgram {
        IrProgram::sequence(steps)
    }

    fn key(name: &str) -> KeyRef {
        KeyRef::named(name)
    }

    #[test]
    fn valid_program_passes_and_reports_stats() {
        let p = ok_root(vec![
            IrNode::RepeatTimes {
                count: 10,
                steps: vec![
                    IrNode::KeyTap {
                        key: key("A"),
                        hold_ms: Some(5),
                    },
                    IrNode::DelayMs { ms: 20 },
                ],
            },
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: None,
            },
        ]);
        let stats = ProgramValidator::validate_with_stats(&p).unwrap();
        assert_eq!(stats.expanded_leaf_count, 21);
        // 根 sequence（第 1 层容器）内嵌 repeat_times（第 2 层容器）
        assert_eq!(stats.container_max_depth, 2);
        // 1 根 sequence + 1 repeat_times + 2 叶子 + 1 mouse_click = 5 个 IR 节点
        assert_eq!(stats.node_count, 5);
        assert_eq!(estimate_leaf_actions(&p), 21);
    }

    #[test]
    fn exponential_nested_loop_budget_is_rejected_without_overflow() {
        // 100000^3 远大于 1,000,000，但节点总数只有几十万个嵌套层中的几个容器
        let mut inner = ok_root(vec![IrNode::DelayMs { ms: 1 }]).root;
        for _ in 0..5 {
            inner = IrNode::RepeatTimes {
                count: 100_000,
                steps: vec![inner],
            };
        }
        let p = IrProgram::new(inner);
        let errs = ProgramValidator::validate(&p).unwrap_err();
        assert!(errs.iter().any(|d| d.code == codes::IR_NODE_LIMIT_EXCEEDED));
    }

    #[test]
    fn repeat_count_bounds_and_node_count_limit() {
        let zero = ok_root(vec![IrNode::RepeatTimes {
            count: 0,
            steps: vec![],
        }]);
        let errs = ProgramValidator::validate(&zero).unwrap_err();
        assert_eq!(errs[0].code, codes::IR_VALIDATION_FAILED);

        let over_count = ok_root(vec![IrNode::RepeatTimes {
            count: 100_001,
            steps: vec![IrNode::DelayMs { ms: 1 }],
        }]);
        let errs = ProgramValidator::validate(&over_count).unwrap_err();
        assert!(errs.iter().any(|d| d.code == codes::IR_NODE_LIMIT_EXCEEDED));

        let many_nodes = ok_root(vec![IrNode::DelayMs { ms: 1 }; 50_001]);
        let errs = ProgramValidator::validate(&many_nodes).unwrap_err();
        assert!(errs.iter().any(|d| d.code == codes::IR_NODE_LIMIT_EXCEEDED));
    }

    #[test]
    fn depth_limit_boundary_64_passes_65_fails() {
        let build = |n: usize| {
            let mut node = IrNode::DelayMs { ms: 1 };
            for _ in 0..n {
                node = IrNode::Sequence { steps: vec![node] };
            }
            IrProgram::new(node)
        };
        // 64 个 sequence 容器合法
        assert!(ProgramValidator::validate(&build(64)).is_ok());
        assert!(ProgramValidator::validate(&build(65)).is_err());
    }

    #[test]
    fn parameter_and_key_ranges_are_enforced() {
        let bad_cases = vec![
            IrNode::DelayMs { ms: 600_001 },
            IrNode::RandomDelayMs {
                min_ms: 30,
                max_ms: 20,
            },
            IrNode::RandomDelayMs {
                min_ms: 0,
                max_ms: 600_001,
            },
            IrNode::MouseWheelVertical { clicks: 0 },
            IrNode::MouseWheelVertical { clicks: -121 },
            IrNode::MouseWheelHorizontal { clicks: 121 },
            IrNode::MouseMoveRelative {
                dx: 1_000_001,
                dy: 0,
            },
            IrNode::MouseMoveAbsolute {
                x: -1.0,
                y: 10.0,
                space: CoordSpace::GHubNormalized65535,
            },
            IrNode::MouseMoveAbsolute {
                x: 65_536.0,
                y: 10.0,
                space: CoordSpace::GHubNormalized65535,
            },
            IrNode::KeyDown {
                key: KeyRef::VirtualKey { code: 0 },
            },
            IrNode::KeyDown {
                key: KeyRef::VirtualKey { code: 255 },
            },
            IrNode::KeyDown {
                key: KeyRef::named("NOT_A_REAL_KEY_XYZ"),
            },
            IrNode::KeyDown {
                key: KeyRef::ScanCode {
                    code: 0,
                    extended: false,
                },
            },
            IrNode::KeyTap {
                key: key("A"),
                hold_ms: Some(700_000),
            },
        ];
        for node in bad_cases {
            let p = ok_root(vec![node.clone()]);
            let errs = ProgramValidator::validate(&p).unwrap_err();
            assert!(
                errs.iter().any(|d| d.code == codes::IR_VALIDATION_FAILED),
                "expected IR_VALIDATION_FAILED for {node:?}, got {errs:?}"
            );
        }

        // 边界合法值
        assert!(ProgramValidator::validate(&ok_root(vec![
            IrNode::DelayMs { ms: 0 },
            IrNode::DelayMs { ms: 600_000 },
            IrNode::RandomDelayMs {
                min_ms: 5,
                max_ms: 5
            },
            IrNode::MouseWheelVertical { clicks: -120 },
            IrNode::MouseWheelHorizontal { clicks: 120 },
            IrNode::MouseMoveRelative {
                dx: -1_000_000,
                dy: 1_000_000
            },
            IrNode::MouseMoveAbsolute {
                x: -1920.0,
                y: 1080.0,
                space: CoordSpace::VirtualDesktopPixels,
            },
        ]))
        .is_ok());
    }

    #[test]
    fn text_node_byte_limit() {
        let ok_text = "中".repeat(21_000); // 63,000 bytes
        let bad_text = "中".repeat(21_900); // 65,700 bytes > 65,536
        assert!(
            ProgramValidator::validate(&ok_root(vec![IrNode::TypeText { text: ok_text }])).is_ok()
        );
        assert!(
            ProgramValidator::validate(&ok_root(vec![IrNode::TypeText { text: bad_text }]))
                .is_err()
        );
    }

    #[test]
    fn launch_app_path_rules_are_enforced_by_validator() {
        let good = [
            r"C:\Tools\App.exe",
            r"D:\Program Files\My App\APP.EXE",
            r"E:\中文目录\工具.exe",
        ];
        for path in good {
            let p = ok_root(vec![IrNode::LaunchApp {
                path: path.to_string(),
                style: LaunchStyle::Normal,
            }]);
            assert!(ProgramValidator::validate(&p).is_ok(), "{path}");
        }
        let bad = [
            "",
            "notepad.exe",
            r"tools\app.exe",
            r"C:\Tools\app.bat",
            r"C:\Tools\app.exe --flag",
            r"\\server\share\app.exe",
            r"\\?\C:\app.exe",
            r"C:\Tools\..\app.exe",
            "C:\\Bad\"Path\\app.exe",
            "C:\\Bad\nPath\\app.exe",
        ];
        for path in bad {
            let p = ok_root(vec![IrNode::LaunchApp {
                path: path.to_string(),
                style: LaunchStyle::Hidden,
            }]);
            let errs = ProgramValidator::validate(&p).unwrap_err();
            assert!(
                errs.iter().any(|d| d.code == codes::IR_VALIDATION_FAILED),
                "expected IR_VALIDATION_FAILED for {path:?}, got {errs:?}"
            );
        }
        // 节点数/深度限制沿用：嵌套期间 launch_app 照常计数
        let p = ok_root(vec![IrNode::RepeatTimes {
            count: 2,
            steps: vec![IrNode::LaunchApp {
                path: r"C:\Tools\App.exe".to_string(),
                style: LaunchStyle::NoActivate,
            }],
        }]);
        let stats = ProgramValidator::validate_with_stats(&p).unwrap();
        assert_eq!(stats.node_count, 3);
        assert_eq!(stats.expanded_leaf_count, 2);
    }

    #[test]
    fn scancode_1_to_255_passes_validator_without_named_table_hit() {
        for code in [1u16, 0x76, 255] {
            let p = ok_root(vec![
                IrNode::KeyDown {
                    key: KeyRef::scan_code(code, false),
                },
                IrNode::KeyUp {
                    key: KeyRef::scan_code(code, true),
                },
            ]);
            assert!(
                ProgramValidator::validate(&p).is_ok(),
                "code={code} 应通过校验"
            );
        }
        for code in [0u16, 256] {
            let p = ok_root(vec![IrNode::KeyTap {
                key: KeyRef::scan_code(code, false),
                hold_ms: Some(10),
            }]);
            assert!(
                ProgramValidator::validate(&p).is_err(),
                "code={code} 必须拒绝"
            );
        }
        // PAUSE 与 PRTSCN 在 IR 中合法（VK 回退）
        assert!(ProgramValidator::validate(&ok_root(vec![
            IrNode::KeyTap {
                key: key("PAUSE"),
                hold_ms: Some(10),
            },
            IrNode::KeyTap {
                key: key("PRTSCN"),
                hold_ms: Some(10),
            },
        ]))
        .is_ok());
    }
}
