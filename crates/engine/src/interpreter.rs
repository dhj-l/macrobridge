//! 显式帧栈 IR 游标解释（无递归调用、不展开 `repeat_times` 内存）。

use core_types::{CoordSpace, InputAction, IrNode, KeyRef, LaunchStyle, MacroMouseButton};

use crate::ledger::Ledger;

/// 解析树路径（根为 `""`，容器子项索引序列）。返回值生命周期只绑定 `root`。
pub(crate) fn resolve_node<'a>(root: &'a IrNode, path: &[u32]) -> Option<&'a IrNode> {
    let mut cur = root;
    for seg in path {
        cur = match cur {
            IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                steps.get(*seg as usize)?
            }
            _ => return None,
        };
    }
    Some(cur)
}

#[derive(Debug, Clone)]
pub(crate) enum Frame {
    /// `Sequence`（`remaining == None`）或 `RepeatTimes`（`remaining == Some(剩余次数)`）。
    Container {
        path: Vec<u32>,
        next: usize,
        remaining: Option<u32>,
    },
    /// 非容器根节点的单次访问。
    OnceNode { path: Vec<u32>, done: bool },
    /// `key_tap` 保持结束后的 `key_up` 子步骤。
    KeyUp { key: KeyRef },
    /// `mouse_click` 保持结束后的 `mouse_up` 子步骤。
    MouseUp { button: MacroMouseButton },
    /// `type_text` 逐字符输出游标（字节偏移，不克隆整段文本）。
    Text { path: Vec<u32>, offset: usize },
}

pub(crate) fn frames_for_root(root: &IrNode) -> Vec<Frame> {
    match root {
        IrNode::Sequence { .. } => vec![Frame::Container {
            path: Vec::new(),
            next: 0,
            remaining: None,
        }],
        IrNode::RepeatTimes { count, .. } => {
            if *count == 0 {
                Vec::new()
            } else {
                vec![Frame::Container {
                    path: Vec::new(),
                    remaining: Some(*count),
                    next: 0,
                }]
            }
        }
        _ => vec![Frame::OnceNode {
            path: Vec::new(),
            done: false,
        }],
    }
}

/// 当前任务正在等待的挂起原因（由解释器单步产出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepPause {
    None,
    /// `delay_ms(0)` 或 tap hold 0：协作让出到下一次 `tick`。
    YieldNow,
    /// 睡眠指定毫秒（到期微秒由调度器计算）。
    SleepMs(u32),
    /// 时间片预算耗尽（512 单位或 2ms）：立即让出到下一次 `tick`。
    SliceBudget,
    /// 当前正文/程序自然执行完毕。
    BodyFinished,
}

fn child_container_path(parent: &[u32], child_idx: usize) -> Vec<u32> {
    let mut p = Vec::with_capacity(parent.len() + 1);
    p.extend_from_slice(parent);
    p.push(child_idx as u32);
    p
}

/// 处理单个非容器叶子 IR 节点；返回 `StepPause::None` 表示可继续同片执行下一叶子。
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_leaf(
    frames: &mut Vec<Frame>,
    ledger: &mut Ledger,
    batch: &mut Vec<InputAction>,
    step_count: &mut u64,
    node: &IrNode,
    node_path: &[u32],
    default_hold_ms: u32,
    mut rand_ms: impl FnMut(u32, u32) -> u32,
    on_launch: &mut impl FnMut(&str, LaunchStyle),
) -> StepPause {
    *step_count = step_count.saturating_add(1);
    match node {
        IrNode::KeyDown { key } => {
            let key = crate::ledger::normalize_key(key);
            batch.push(InputAction::KeyDown { key: key.clone() });
            ledger.press_key(&key);
            StepPause::None
        }
        IrNode::KeyUp { key } => {
            let key = crate::ledger::normalize_key(key);
            batch.push(InputAction::KeyUp { key: key.clone() });
            ledger.release_key(&key);
            StepPause::None
        }
        IrNode::KeyTap { key, hold_ms } => {
            let key = crate::ledger::normalize_key(key);
            batch.push(InputAction::KeyDown { key: key.clone() });
            ledger.press_key(&key);
            frames.push(Frame::KeyUp { key });
            let hold = hold_ms.unwrap_or(default_hold_ms);
            if hold == 0 {
                StepPause::YieldNow
            } else {
                StepPause::SleepMs(hold)
            }
        }
        IrNode::MouseDown { button } => {
            batch.push(InputAction::MouseDown { button: *button });
            ledger.press_mouse(*button);
            StepPause::None
        }
        IrNode::MouseUp { button } => {
            batch.push(InputAction::MouseUp { button: *button });
            ledger.release_mouse(*button);
            StepPause::None
        }
        IrNode::MouseClick { button, hold_ms } => {
            batch.push(InputAction::MouseDown { button: *button });
            ledger.press_mouse(*button);
            frames.push(Frame::MouseUp { button: *button });
            let hold = hold_ms.unwrap_or(default_hold_ms);
            if hold == 0 {
                StepPause::YieldNow
            } else {
                StepPause::SleepMs(hold)
            }
        }
        IrNode::TypeText { text } => {
            if text.is_empty() {
                return StepPause::None;
            }
            frames.push(Frame::Text {
                path: node_path.to_vec(),
                offset: 0,
            });
            StepPause::None
        }
        IrNode::MouseMoveRelative { dx, dy } => {
            batch.push(InputAction::MouseMoveRelative { dx: *dx, dy: *dy });
            StepPause::None
        }
        IrNode::MouseMoveAbsolute { x, y, space } => {
            let space = match space {
                CoordSpace::GHubNormalized65535 => CoordSpace::GHubNormalized65535,
                CoordSpace::VirtualDesktopPixels => CoordSpace::VirtualDesktopPixels,
            };
            batch.push(InputAction::MouseMoveAbsolute {
                x: *x,
                y: *y,
                space,
            });
            StepPause::None
        }
        IrNode::MouseWheelVertical { clicks } => {
            batch.push(InputAction::MouseWheelVertical { clicks: *clicks });
            StepPause::None
        }
        IrNode::MouseWheelHorizontal { clicks } => {
            batch.push(InputAction::MouseWheelHorizontal { clicks: *clicks });
            StepPause::None
        }
        IrNode::DelayMs { ms } => {
            if *ms == 0 {
                StepPause::YieldNow
            } else {
                StepPause::SleepMs(*ms)
            }
        }
        IrNode::RandomDelayMs { min_ms, max_ms } => {
            let ms = rand_ms(*min_ms, *max_ms);
            if ms == 0 {
                StepPause::YieldNow
            } else {
                StepPause::SleepMs(ms)
            }
        }
        IrNode::LaunchApp { path, style } => {
            // 引擎绝不调用任何 OS API：只发出宿主通知，由 app-service 在后台线程复核授权后异步启动。
            on_launch(path.as_str(), *style);
            StepPause::None
        }
        IrNode::ReleaseModifiers => {
            let keys = ledger.modifier_keys();
            for k in keys.into_iter().rev() {
                ledger.release_key(&k);
                batch.push(InputAction::KeyUp { key: k });
            }
            StepPause::None
        }
        IrNode::Sequence { .. } | IrNode::RepeatTimes { .. } => StepPause::None,
    }
}

/// 单步推进一个工作单元（叶子动作、子步骤、Delay 或文本字符）；容器进出在内部循环完成不耗工作预算。
/// 返回 `(StepPause, 是否耗用了 1 个工作预算单位)`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn step_work_unit(
    root: &IrNode,
    frames: &mut Vec<Frame>,
    ledger: &mut Ledger,
    batch: &mut Vec<InputAction>,
    step_count: &mut u64,
    default_hold_ms: u32,
    rand_ms: &mut impl FnMut(u32, u32) -> u32,
    on_launch: &mut impl FnMut(&str, LaunchStyle),
) -> (StepPause, bool) {
    // 纯容器往返（如 repeat 空序列）也必须受结构步预算约束，防 `repeat 100000 { repeat ... {} }` 卡死单步。
    let mut structural_steps = 0usize;
    loop {
        structural_steps += 1;
        if structural_steps >= 256 {
            return (StepPause::None, true);
        }
        let Some(top_idx) = frames.len().checked_sub(1) else {
            return (StepPause::BodyFinished, false);
        };
        match frames.get(top_idx) {
            Some(Frame::KeyUp { key }) => {
                let key = key.clone();
                frames.pop();
                batch.push(InputAction::KeyUp { key: key.clone() });
                ledger.release_key(&key);
                return (StepPause::None, true);
            }
            Some(Frame::MouseUp { button }) => {
                let button = *button;
                frames.pop();
                batch.push(InputAction::MouseUp { button });
                ledger.release_mouse(button);
                return (StepPause::None, true);
            }
            Some(Frame::Text { path, offset }) => {
                let (path, offset) = (path.clone(), *offset);
                let next_char = match resolve_node(root, &path) {
                    Some(IrNode::TypeText { text }) => {
                        text.get(offset..).and_then(|s| s.chars().next())
                    }
                    _ => None,
                };
                match next_char {
                    Some(ch) => {
                        if let Some(Frame::Text { offset, .. }) = frames.get_mut(top_idx) {
                            *offset = offset.saturating_add(ch.len_utf8());
                        }
                        batch.push(InputAction::TypeChar { ch });
                        return (StepPause::None, true);
                    }
                    None => {
                        frames.pop();
                        continue;
                    }
                }
            }
            Some(Frame::OnceNode { path, done }) => {
                let path = path.clone();
                if *done {
                    frames.pop();
                    continue;
                }
                if let Some(Frame::OnceNode { done, .. }) = frames.get_mut(top_idx) {
                    *done = true;
                }
                let Some(node) = resolve_node(root, &path) else {
                    frames.pop();
                    continue;
                };
                match node {
                    IrNode::Sequence { .. } | IrNode::RepeatTimes { .. } => {
                        frames.pop();
                        let mut init = frames_for_root(node);
                        // 非空根容器不会进入 OnceNode；防御性处理直接展开根容器帧。
                        frames.append(&mut init);
                        continue;
                    }
                    _ => {
                        let pause = execute_leaf(
                            frames,
                            ledger,
                            batch,
                            step_count,
                            node,
                            &path,
                            default_hold_ms,
                            &mut *rand_ms,
                            on_launch,
                        );
                        return (pause, true);
                    }
                }
            }
            Some(Frame::Container { .. }) => {
                let (next_child, container_done, path, repeat_left) = match frames.get_mut(top_idx)
                {
                    Some(Frame::Container {
                        path,
                        next,
                        remaining,
                    }) => {
                        let Some(node) = resolve_node(root, path) else {
                            return (StepPause::BodyFinished, false);
                        };
                        let len = match node {
                            IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                                steps.len()
                            }
                            _ => 0,
                        };
                        if *next < len {
                            let idx = *next;
                            *next += 1;
                            (Some(idx), false, path.clone(), *remaining)
                        } else {
                            (None, true, path.clone(), *remaining)
                        }
                    }
                    _ => (None, true, Vec::new(), None),
                };

                if container_done {
                    frames.pop();
                    if let Some(rem) = repeat_left {
                        if rem > 1 {
                            frames.push(Frame::Container {
                                path,
                                next: 0,
                                remaining: Some(rem - 1),
                            });
                        }
                    }
                    continue;
                }

                let Some(child_idx) = next_child else {
                    continue;
                };
                // 重新取父容器解析结果以获取子节点引用（root 不可变借用，与 frames 可变借用不相交）。
                let parent_path = path;
                let child_node = resolve_node(root, &parent_path).and_then(|n| match n {
                    IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                        steps.get(child_idx)
                    }
                    _ => None,
                });
                let Some(child) = child_node else {
                    continue;
                };
                match child {
                    IrNode::Sequence { .. } => {
                        frames.push(Frame::Container {
                            path: child_container_path(&parent_path, child_idx),
                            next: 0,
                            remaining: None,
                        });
                        continue;
                    }
                    IrNode::RepeatTimes { count, .. } => {
                        if *count > 0 {
                            frames.push(Frame::Container {
                                path: child_container_path(&parent_path, child_idx),
                                next: 0,
                                remaining: Some(*count),
                            });
                        }
                        continue;
                    }
                    _ => {
                        let child_path = match child {
                            IrNode::TypeText { .. } => {
                                child_container_path(&parent_path, child_idx)
                            }
                            _ => Vec::new(),
                        };
                        let pause = execute_leaf(
                            frames,
                            ledger,
                            batch,
                            step_count,
                            child,
                            &child_path,
                            default_hold_ms,
                            &mut *rand_ms,
                            on_launch,
                        );
                        return (pause, true);
                    }
                }
            }
            None => return (StepPause::BodyFinished, false),
        }
    }
}
