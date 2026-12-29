//! 罗技 G HUB 两套鼠标按钮编号的显式独立映射（PRD 9.2，严禁混用或隐式转换）。

use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;
use crate::ir::MacroMouseButton;
use crate::keys::PhysicalMouseButton;

/// 默认动作按钮映射：`PressMouseButton(1..=5)` 对应 左/中/右/X1/X2。
pub const GHUB_DEFAULT_ACTION_MAP: [MacroMouseButton; 5] = [
    MacroMouseButton::Left,
    MacroMouseButton::Middle,
    MacroMouseButton::Right,
    MacroMouseButton::X1,
    MacroMouseButton::X2,
];

/// 事件回调 `arg` 编号 -> 物理触发鼠标键。
/// G HUB 事件顺序：1 Left, 2 Right, 3 Middle, 4 X1, 5 X2（与动作参数顺序不同！）。
pub fn map_ghub_event_arg_to_trigger_mouse(arg: i64) -> Result<PhysicalMouseButton, Diagnostic> {
    match arg {
        1 => Ok(PhysicalMouseButton::Left),
        2 => Ok(PhysicalMouseButton::Right),
        3 => Ok(PhysicalMouseButton::Middle),
        4 => Ok(PhysicalMouseButton::X1),
        5 => Ok(PhysicalMouseButton::X2),
        _ => Err(Diagnostic::error(
            codes::LUA_BAD_API_ARG,
            format!("事件回调 arg={arg} 超出支持的鼠标事件编号 1..=5"),
        )
        .with_suggestion("MVP 仅支持 1..=5 的标准鼠标按键事件参数")),
    }
}

/// 动作函数参数编号（`PressMouseButton`/`ReleaseMouseButton`/`PressAndReleaseMouseButton`）
/// -> IR 动作鼠标键。官方动作顺序：1 Left, 2 Middle, 3 Right, 4 X1, 5 X2。
pub fn map_ghub_action_button(button: i64) -> Result<MacroMouseButton, Diagnostic> {
    map_ghub_action_button_with_map(button, None)
}

/// 支持高级设置覆盖 `actionMap` 的动作按钮映射（`action_map` 若提供必须为 5 项，对应编号 1..=5）。
pub fn map_ghub_action_button_with_map(
    button: i64,
    action_map: Option<&[MacroMouseButton]>,
) -> Result<MacroMouseButton, Diagnostic> {
    if !(1..=5).contains(&button) {
        return Err(Diagnostic::error(
            codes::LUA_BAD_API_ARG,
            format!("鼠标动作函数按钮参数 n={button} 必须是 1..=5 的常量整数"),
        )
        .with_suggestion("动作函数参数约定：1=左键, 2=中键, 3=右键, 4=X1, 5=X2（注意与事件 arg 的 2/3 顺序不同）"));
    }
    if let Some(map) = action_map {
        if map.len() != 5 {
            return Err(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "ghubActionButtonMap 覆盖表长度必须为 5（当前 {}）",
                    map.len()
                ),
            ));
        }
        if let Some(b) = map.get((button - 1) as usize) {
            return Ok(*b);
        }
    }
    if let Some(b) = GHUB_DEFAULT_ACTION_MAP.get((button - 1) as usize) {
        return Ok(*b);
    }
    Err(Diagnostic::error(
        codes::LUA_BAD_API_ARG,
        format!("无法解析动作按钮编号 {button}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anti_confusion_invariants() {
        // PRD 9.2 强制防混淆断言
        assert_eq!(
            map_ghub_event_arg_to_trigger_mouse(2).unwrap(),
            PhysicalMouseButton::Right
        );
        assert_eq!(map_ghub_action_button(2).unwrap(), MacroMouseButton::Middle);
        assert_eq!(
            map_ghub_event_arg_to_trigger_mouse(3).unwrap(),
            PhysicalMouseButton::Middle
        );
        assert_eq!(map_ghub_action_button(3).unwrap(), MacroMouseButton::Right);

        assert_eq!(
            map_ghub_event_arg_to_trigger_mouse(1).unwrap(),
            PhysicalMouseButton::Left
        );
        assert_eq!(map_ghub_action_button(1).unwrap(), MacroMouseButton::Left);
        assert_eq!(
            map_ghub_event_arg_to_trigger_mouse(4).unwrap(),
            PhysicalMouseButton::X1
        );
        assert_eq!(map_ghub_action_button(4).unwrap(), MacroMouseButton::X1);
        assert_eq!(
            map_ghub_event_arg_to_trigger_mouse(5).unwrap(),
            PhysicalMouseButton::X2
        );
        assert_eq!(map_ghub_action_button(5).unwrap(), MacroMouseButton::X2);

        assert_eq!(
            map_ghub_event_arg_to_trigger_mouse(0).unwrap_err().code,
            codes::LUA_BAD_API_ARG
        );
        assert_eq!(
            map_ghub_action_button(6).unwrap_err().code,
            codes::LUA_BAD_API_ARG
        );

        let override_map = [
            MacroMouseButton::X2,
            MacroMouseButton::X1,
            MacroMouseButton::Middle,
            MacroMouseButton::Right,
            MacroMouseButton::Left,
        ];
        assert_eq!(
            map_ghub_action_button_with_map(1, Some(&override_map)).unwrap(),
            MacroMouseButton::X2
        );
        assert!(map_ghub_action_button_with_map(1, Some(&override_map[..3])).is_err());
    }
}
