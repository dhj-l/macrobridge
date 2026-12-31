//! 吞键配对与键盘修饰键跟踪纯状态机（PRD 11.2 / 12.3，无 Win32 调用、无 unsafe，可充分自动单测）。
//!
//! 核心不变量：
//! 1. 鼠标被吞 Down 记录 `suppressed_mouse_mask` 对应位，配对 Up 按位闭合吞掉（即便中途总开关状态变化）；
//!    收到显式清理（切方案/急停/关总开关）时 `clear_all_suppression()` 清位并放行后续物理 Release。
//! 2. 键盘只吞触发主键，修饰键本身一律放行并只更新修饰键状态；主键被吞后按 256 位位掩码配对，
//!    即使修饰键先松开导致四布尔不再匹配，主键 Up 仍能被吞掉，绝不漏配对导致卡键或漏松开。
//! 3. 所有被吞事件（无论 Down 还是 Up）仍由调用方投递 `HookEvent` 给引擎——吞键只针对 `CallNextHookEx` 返回值。

use core_types::keys::{is_modifier_vk, PhysicalMouseButton};
use core_types::RuntimeRoutingTable;

const BIT_LCTRL: u16 = 1 << 0;
const BIT_RCTRL: u16 = 1 << 1;
const BIT_LSHIFT: u16 = 1 << 2;
const BIT_RSHIFT: u16 = 1 << 3;
const BIT_LALT: u16 = 1 << 4;
const BIT_RALT: u16 = 1 << 5;
const BIT_LWIN: u16 = 1 << 6;
const BIT_RWIN: u16 = 1 << 7;

const CTRL_MASK: u16 = BIT_LCTRL | BIT_RCTRL;
const SHIFT_MASK: u16 = BIT_LSHIFT | BIT_RSHIFT;
const ALT_MASK: u16 = BIT_LALT | BIT_RALT;
const WIN_MASK: u16 = BIT_LWIN | BIT_RWIN;

/// 当前修饰键四布尔快照（左右任一侧按下即视为该修饰键按下）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModifierSnapshot {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

fn modifier_bit_for_vk(vk: u16) -> Option<u16> {
    if !is_modifier_vk(vk) {
        return None;
    }
    match vk {
        0xA2 | 0x11 => Some(BIT_LCTRL),  // VK_LCONTROL / VK_CONTROL
        0xA3 => Some(BIT_RCTRL),         // VK_RCONTROL
        0xA0 | 0x10 => Some(BIT_LSHIFT), // VK_LSHIFT / VK_SHIFT
        0xA1 => Some(BIT_RSHIFT),        // VK_RSHIFT
        0xA4 | 0x12 => Some(BIT_LALT),   // VK_LMENU / VK_MENU
        0xA5 => Some(BIT_RALT),          // VK_RMENU
        0x5B => Some(BIT_LWIN),          // VK_LWIN
        0x5C => Some(BIT_RWIN),          // VK_RWIN
        _ => None,
    }
}

/// 吞键配对纯状态机。实例仅在专用钩子线程内（`thread_local!`）访问，热路径零锁零分配。
#[derive(Debug, Clone)]
pub struct SuppressionState {
    suppressed_mouse_mask: u8,
    /// 方案页「按键识别模式」独立吞键位掩码（仅 Right/Middle/X1/X2），绝不与 `suppressed_mouse_mask` 混用。
    ident_suppressed_mouse_mask: u8,
    swallowed_keys: [u64; 4],
    modifier_bits: u16,
    /// 阶段 4：当前按住的临时层触发键（同一时间最多一层；物理 Up/显式清理时清空）。
    active_layer_trigger: Option<PhysicalMouseButton>,
}

impl SuppressionState {
    pub const fn new() -> Self {
        Self {
            suppressed_mouse_mask: 0,
            ident_suppressed_mouse_mask: 0,
            swallowed_keys: [0; 4],
            modifier_bits: 0,
            active_layer_trigger: None,
        }
    }

    /// 阶段 4：当前生效的临时层触发鼠标键（无层生效为 None）。
    pub fn active_layer_trigger(&self) -> Option<PhysicalMouseButton> {
        self.active_layer_trigger
    }

    /// 切方案/总开关关闭/急停/绑定变更时的显式清理：清空所有已吞鼠标位与键盘位。
    ///
    /// 清理后尚未到达的物理 Release 会直接放行给系统（因掩码位已清除），保证系统绝不残留被吞未闭合的键。
    /// 修饰键四布尔状态**保留**，因为物理 Ctrl/Alt 等仍可能按在手指下，下一次组合键查表仍需真实修饰状态。
    pub fn clear_all_suppression(&mut self) {
        self.suppressed_mouse_mask = 0;
        self.ident_suppressed_mouse_mask = 0;
        self.swallowed_keys = [0; 4];
        self.active_layer_trigger = None;
    }

    pub fn suppressed_mouse_mask(&self) -> u8 {
        self.suppressed_mouse_mask
    }

    pub fn ident_suppressed_mouse_mask(&self) -> u8 {
        self.ident_suppressed_mouse_mask
    }

    /// 清空临时层触发键状态（开启/处于按键识别模式时调用，避免识别消费分支吞掉 Up 导致层状态残留）。
    pub fn clear_layer_trigger(&mut self) {
        self.active_layer_trigger = None;
    }

    /// 仅清空「按键识别模式」独立吞键位掩码（前台门控丢失/退出识别时调用），不影响正常 `blockOriginal` 掩码。
    pub fn clear_ident_suppression(&mut self) {
        self.ident_suppressed_mouse_mask = 0;
    }

    pub fn is_mouse_ident_suppressed(&self, button: PhysicalMouseButton) -> bool {
        (self.ident_suppressed_mouse_mask & (1_u8 << button.index())) != 0
    }

    /// 按键识别模式纯状态机：只处理 `Right / Middle / X1 / X2`（左键永不屏蔽，保证界面始终可点）。
    /// - Down：置识别位并吞（返回 true）；
    /// - Up：仅在该位已置位时清位并吞（闭合配对），否则放行（返回 false）。
    pub fn on_mouse_button_ident(&mut self, button: PhysicalMouseButton, is_down: bool) -> bool {
        if button == PhysicalMouseButton::Left {
            return false;
        }
        let mask = 1_u8 << button.index();
        if is_down {
            self.ident_suppressed_mouse_mask |= mask;
            true
        } else {
            let was_suppressed = (self.ident_suppressed_mouse_mask & mask) != 0;
            if was_suppressed {
                self.ident_suppressed_mouse_mask &= !mask;
            }
            was_suppressed
        }
    }

    pub fn is_mouse_suppressed(&self, button: PhysicalMouseButton) -> bool {
        (self.suppressed_mouse_mask & (1_u8 << button.index())) != 0
    }

    pub fn is_key_suppressed(&self, vk: u16) -> bool {
        if vk >= 256 {
            return false;
        }
        let idx = usize::from(vk);
        (self.swallowed_keys[idx >> 6] & (1_u64 << (idx & 63))) != 0
    }

    pub fn swallowed_keyboard_count(&self) -> usize {
        self.swallowed_keys
            .iter()
            .map(|w| w.count_ones() as usize)
            .sum()
    }

    pub fn modifier_snapshot(&self) -> ModifierSnapshot {
        ModifierSnapshot {
            ctrl: (self.modifier_bits & CTRL_MASK) != 0,
            alt: (self.modifier_bits & ALT_MASK) != 0,
            shift: (self.modifier_bits & SHIFT_MASK) != 0,
            win: (self.modifier_bits & WIN_MASK) != 0,
        }
    }

    /// 录制门控期间只更新物理修饰键状态（不吞键、不写吞键掩码），保证录制结束后热键匹配仍准确。
    pub fn track_modifier_only(&mut self, vk: u16, is_down: bool) {
        if let Some(mod_bit) = modifier_bit_for_vk(vk) {
            if is_down {
                self.modifier_bits |= mod_bit;
            } else {
                self.modifier_bits &= !mod_bit;
            }
        }
    }

    /// 处理鼠标键 Down/Up，返回是否吞掉本次原始事件（`CallNextHookEx` 是否返回 1）。
    ///
    /// 阶段 4 语义：层触发键（Middle/X1/X2 且存在于路由 layers）在 triggers_enabled 时**始终吞掉**并成对闭合掩码；
    /// 仅在当前无活跃层时激活该层，已有层按住时再按另一层触发键被忽略（仍吞掉以避免原侧键导航）；
    /// 普通按键命中当前层的层绑定则按层绑定 blockOriginal 决定，未覆盖的触发器回退基础绑定。
    pub fn on_mouse_button(
        &mut self,
        button: PhysicalMouseButton,
        is_down: bool,
        routing: &RuntimeRoutingTable,
    ) -> bool {
        let mask = 1_u8 << button.index();
        if is_down {
            if routing.triggers_enabled && routing.is_layer_hold_button(button) {
                if self.active_layer_trigger.is_none() {
                    self.active_layer_trigger = Some(button);
                }
                self.suppressed_mouse_mask |= mask;
                return true;
            }
            let should_swallow = if routing.triggers_enabled {
                let layer_route = self
                    .active_layer_trigger
                    .and_then(|hold| routing.layer_for_hold_button(hold))
                    .and_then(|layer| layer.lookup_mouse(button))
                    .or_else(|| routing.lookup_mouse(button));
                layer_route
                    .map(|route| route.binding.block_original)
                    .unwrap_or(false)
            } else {
                false
            };
            if should_swallow {
                self.suppressed_mouse_mask |= mask;
            }
            should_swallow
        } else {
            if self.active_layer_trigger == Some(button) {
                self.active_layer_trigger = None;
            }
            let was_suppressed = (self.suppressed_mouse_mask & mask) != 0;
            if was_suppressed {
                self.suppressed_mouse_mask &= !mask;
            }
            was_suppressed
        }
    }

    /// 鼠标滚轮从不因 `blockOriginal` 绑定而吞掉。
    pub fn on_mouse_wheel(&mut self) -> bool {
        false
    }

    /// 处理键盘 Down/Up，返回是否吞掉本次原始事件；修饰键本身只更新状态、绝不吞掉。
    pub fn on_keyboard(&mut self, vk: u16, is_down: bool, routing: &RuntimeRoutingTable) -> bool {
        if let Some(mod_bit) = modifier_bit_for_vk(vk) {
            if is_down {
                self.modifier_bits |= mod_bit;
            } else {
                self.modifier_bits &= !mod_bit;
            }
            return false;
        }
        if vk >= 256 {
            return false;
        }
        let idx = usize::from(vk);
        let word = idx >> 6;
        let bit = 1_u64 << (idx & 63);

        if is_down {
            // 已吞按住期间的系统自动重复 Down 继续吞，防止按住期间重复字符漏进目标窗口。
            if (self.swallowed_keys[word] & bit) != 0 {
                return true;
            }
            let mods = self.modifier_snapshot();
            let should_swallow = if routing.triggers_enabled {
                let layer_route = self
                    .active_layer_trigger
                    .and_then(|hold| routing.layer_for_hold_button(hold))
                    .and_then(|layer| {
                        layer.lookup_keyboard(vk, mods.ctrl, mods.alt, mods.shift, mods.win)
                    });
                layer_route
                    .or_else(|| {
                        routing.lookup_keyboard(vk, mods.ctrl, mods.alt, mods.shift, mods.win)
                    })
                    .map(|route| route.binding.block_original)
                    .unwrap_or(false)
            } else {
                false
            };
            if should_swallow {
                self.swallowed_keys[word] |= bit;
            }
            should_swallow
        } else {
            // Up 仅按被吞掩码闭合：即便修饰键已先松开也照样吞掉该配对 Up。
            if (self.swallowed_keys[word] & bit) != 0 {
                self.swallowed_keys[word] &= !bit;
                true
            } else {
                false
            }
        }
    }
}

impl Default for SuppressionState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::collections::HashMap;

    use core_types::{Binding, PlaybackMode, RuntimeRoute, TriggerSpec};

    use super::*;

    pub(crate) fn make_route(trigger: TriggerSpec, block_original: bool) -> RuntimeRoute {
        let mut binding = Binding::new("test-binding", trigger, PlaybackMode::OnPress);
        binding.block_original = block_original;
        RuntimeRoute {
            binding,
            macro_name: "测试宏".to_string(),
            program: None,
            on_press_program: None,
            on_release_program: None,
            runtime_macro_id: None,
            layer_id: None,
        }
    }

    pub(crate) fn base_routing(triggers_enabled: bool) -> RuntimeRoutingTable {
        RuntimeRoutingTable {
            profile_id: "p-test".to_string(),
            profile_name: "测试方案".to_string(),
            generation: 1,
            triggers_enabled,
            ignore_third_party_injected_triggers: false,
            mouse_routes: [None, None, None, None, None],
            keyboard_routes: HashMap::new(),
            layers: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::test_support::{base_routing, make_route};
    use super::*;
    use core_types::{HotkeyLookupKey, KeyRef, RuntimeLayerRoute, TriggerSpec};

    #[test]
    fn mouse_swallowed_down_and_up_pair_both_swallowed_and_cleared() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
        assert!(s.is_mouse_suppressed(PhysicalMouseButton::X1));
        assert_eq!(
            s.suppressed_mouse_mask(),
            1 << PhysicalMouseButton::X1.index()
        );
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
        assert!(!s.is_mouse_suppressed(PhysicalMouseButton::X1));
        assert!(!s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
    }

    #[test]
    fn mouse_unbound_or_block_false_passes_both_down_and_up() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.mouse_routes[PhysicalMouseButton::Left.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::Left),
            false,
        ));
        assert!(!s.on_mouse_button(PhysicalMouseButton::Left, true, &r));
        assert!(!s.on_mouse_button(PhysicalMouseButton::Left, false, &r));
        assert!(!s.on_mouse_button(PhysicalMouseButton::Right, true, &r));
        assert!(!s.on_mouse_button(PhysicalMouseButton::Right, false, &r));
        assert_eq!(s.suppressed_mouse_mask(), 0);
    }

    #[test]
    fn mouse_master_disabled_never_swallows_new_down() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(false);
        r.mouse_routes[PhysicalMouseButton::X2.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X2),
            true,
        ));
        assert!(!s.on_mouse_button(PhysicalMouseButton::X2, true, &r));
        assert_eq!(s.suppressed_mouse_mask(), 0);
        assert!(!s.on_mouse_button(PhysicalMouseButton::X2, false, &r));
    }

    #[test]
    fn mouse_clear_all_suppression_releases_pair_on_profile_switch() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.mouse_routes[PhysicalMouseButton::Middle.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
            true,
        ));
        assert!(s.on_mouse_button(PhysicalMouseButton::Middle, true, &r));
        // 模拟切方案/急停显式清理：清位后物理 Up 放行给系统（不吞），不残留系统卡键。
        s.clear_all_suppression();
        assert!(!s.is_mouse_suppressed(PhysicalMouseButton::Middle));
        assert!(!s.on_mouse_button(PhysicalMouseButton::Middle, false, &r));
    }

    #[test]
    fn mouse_up_closes_pair_via_mask_even_after_triggers_disabled_without_clear() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.mouse_routes[PhysicalMouseButton::X2.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X2),
            true,
        ));
        assert!(s.on_mouse_button(PhysicalMouseButton::X2, true, &r));
        r.triggers_enabled = false;
        assert!(s.on_mouse_button(PhysicalMouseButton::X2, false, &r));
        assert_eq!(s.suppressed_mouse_mask(), 0);
    }

    #[test]
    fn keyboard_ctrl_shift_f8_swallows_only_f8_not_modifiers() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x77,
                ctrl: true,
                alt: false,
                shift: true,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: false,
                    shift: true,
                    win: false,
                    key: KeyRef::named("F8"),
                },
                true,
            ),
        );

        assert!(!s.on_keyboard(0xA2, true, &r)); // LCTRL 不吞
        assert!(!s.on_keyboard(0xA0, true, &r)); // LSHIFT 不吞
        assert!(s.modifier_snapshot().ctrl && s.modifier_snapshot().shift);
        assert!(s.on_keyboard(0x77, true, &r));
        assert!(s.is_key_suppressed(0x77));
        assert!(s.on_keyboard(0x77, false, &r));
        assert!(!s.is_key_suppressed(0x77));
        assert!(!s.on_keyboard(0xA0, false, &r));
        assert!(!s.on_keyboard(0xA2, false, &r));
        assert_eq!(s.modifier_snapshot(), ModifierSnapshot::default());
    }

    #[test]
    fn keyboard_modifier_released_before_main_key_still_swallows_paired_up() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x77,
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F8"),
                },
                true,
            ),
        );

        assert!(!s.on_keyboard(0x11, true, &r)); // 通用 VK_CONTROL
        assert!(s.on_keyboard(0x77, true, &r));
        // 先松开 Ctrl，再松 F8：F8 必须靠掩码闭合继续吞掉。
        assert!(!s.on_keyboard(0x11, false, &r));
        assert!(!s.modifier_snapshot().ctrl);
        assert!(s.on_keyboard(0x77, false, &r));
        assert_eq!(s.swallowed_keyboard_count(), 0);
        // 没有 Ctrl 时新按下 F8 不匹配路由，不再吞。
        assert!(!s.on_keyboard(0x77, true, &r));
    }

    #[test]
    fn keyboard_extra_modifier_mismatch_does_not_swallow_by_exact_lookup() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x77,
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F8"),
                },
                true,
            ),
        );
        assert!(!s.on_keyboard(0xA2, true, &r));
        assert!(!s.on_keyboard(0xA0, true, &r)); // 额外按住 Shift
        assert!(!s.on_keyboard(0x77, true, &r));
        assert!(!s.is_key_suppressed(0x77));
        assert!(!s.on_keyboard(0x77, false, &r));
    }

    #[test]
    fn keyboard_unbound_and_block_false_passes() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        assert!(!s.on_keyboard(0x78, true, &r)); // 未绑定 F9
        assert!(!s.on_keyboard(0x78, false, &r));

        r.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x78,
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: false,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F9"),
                },
                false,
            ),
        );
        assert!(!s.on_keyboard(0x78, true, &r));
        assert!(!s.on_keyboard(0x78, false, &r));
    }

    #[test]
    fn keyboard_clear_all_suppression_clears_mask_but_preserves_modifier_tracking() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x77,
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F8"),
                },
                true,
            ),
        );
        assert!(!s.on_keyboard(0xA2, true, &r));
        assert!(s.on_keyboard(0x77, true, &r));
        assert_eq!(s.swallowed_keyboard_count(), 1);

        s.clear_all_suppression();
        assert_eq!(s.swallowed_keyboard_count(), 0);
        assert!(s.modifier_snapshot().ctrl, "清理吞键不应清空物理修饰键状态");
        // 后续物理 Up 放行（掩码已清）。
        assert!(!s.on_keyboard(0x77, false, &r));
        // 由于 Ctrl 仍被跟踪为按下，新的 Ctrl+F8 Down 仍能正确匹配并吞掉。
        assert!(s.on_keyboard(0x77, true, &r));
        assert!(!s.on_keyboard(0xA2, false, &r));
        assert!(
            s.on_keyboard(0x77, false, &r),
            "修饰状态更新后配对 Up 仍靠掩码吞掉"
        );
    }

    #[test]
    fn keyboard_swallowed_autorepeat_down_also_swallowed_until_up() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x41,
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("A"),
                },
                true,
            ),
        );
        assert!(!s.on_keyboard(0xA2, true, &r));
        assert!(s.on_keyboard(0x41, true, &r));
        assert!(s.on_keyboard(0x41, true, &r), "按住自动重复 Down 继续吞");
        r.triggers_enabled = false;
        assert!(
            s.on_keyboard(0x41, true, &r),
            "已吞键在关开关未清理前重复 Down 不漏出"
        );
        assert!(s.on_keyboard(0x41, false, &r));
        assert_eq!(s.swallowed_keyboard_count(), 0);
        assert!(!s.on_keyboard(0x41, false, &r));
    }

    #[test]
    fn mouse_and_keyboard_suppression_are_independent() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        r.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x70,
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: false,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F1"),
                },
                true,
            ),
        );
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
        assert!(s.on_keyboard(0x70, true, &r));
        assert_eq!(s.swallowed_keyboard_count(), 1);
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
        assert_eq!(s.swallowed_keyboard_count(), 1);
        assert!(s.is_key_suppressed(0x70));
        assert!(s.on_keyboard(0x70, false, &r));
        assert_eq!(s.swallowed_keyboard_count(), 0);
        assert!(!s.on_mouse_wheel());
    }

    #[test]
    fn ident_mode_swallows_right_middle_x1_x2_with_paired_up_and_never_left() {
        let mut s = SuppressionState::new();
        let routing = base_routing(true);
        for button in [
            PhysicalMouseButton::Right,
            PhysicalMouseButton::Middle,
            PhysicalMouseButton::X1,
            PhysicalMouseButton::X2,
        ] {
            assert!(
                s.on_mouse_button_ident(button, true),
                "{button:?} Down 应被识别模式吞掉"
            );
            assert!(s.is_mouse_ident_suppressed(button));
            assert!(
                s.on_mouse_button_ident(button, false),
                "{button:?} 配对 Up 应被吞掉"
            );
            assert!(!s.is_mouse_ident_suppressed(button));
            assert!(
                !s.on_mouse_button_ident(button, false),
                "未配对的 Up 不得误吞"
            );
            // 识别掩码与正常 blockOriginal 掩码完全独立。
            assert_eq!(s.suppressed_mouse_mask(), 0);
            assert!(!s.on_mouse_button(button, true, &routing));
        }
        // 左键永不屏蔽。
        assert!(!s.on_mouse_button_ident(PhysicalMouseButton::Left, true));
        assert!(!s.is_mouse_ident_suppressed(PhysicalMouseButton::Left));
        assert!(!s.on_mouse_button_ident(PhysicalMouseButton::Left, false));
        assert_eq!(s.ident_suppressed_mouse_mask(), 0);
    }

    #[test]
    fn ident_mask_is_independent_from_normal_mask_and_cleared_by_clear_all() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        r.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        // 正常吞键位与识别位互不干扰。
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
        assert_eq!(
            s.suppressed_mouse_mask(),
            1 << PhysicalMouseButton::X1.index()
        );
        assert!(!s.on_mouse_button_ident(PhysicalMouseButton::X2, false));
        assert!(s.on_mouse_button_ident(PhysicalMouseButton::Right, true));
        assert_eq!(
            s.ident_suppressed_mouse_mask(),
            1 << PhysicalMouseButton::Right.index()
        );
        assert_eq!(
            s.suppressed_mouse_mask(),
            1 << PhysicalMouseButton::X1.index()
        );

        // 显式清理同时清空两个掩码：物理 Up 全部放行，不残留系统卡键。
        s.clear_all_suppression();
        assert_eq!(s.suppressed_mouse_mask(), 0);
        assert_eq!(s.ident_suppressed_mouse_mask(), 0);
        assert!(!s.on_mouse_button_ident(PhysicalMouseButton::Right, false));
        assert!(!s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
    }

    #[test]
    fn layer_hold_trigger_always_swallowed_and_overlay_routes_override_base() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        // 基础：X2 block=false，Middle block=true
        r.mouse_routes[PhysicalMouseButton::X2.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X2),
            false,
        ));
        r.mouse_routes[PhysicalMouseButton::Middle.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
            true,
        ));
        // 层 1：hold=X1，X2 覆盖为 block=true
        let mut layer = RuntimeLayerRoute {
            layer_id: "layer-1".into(),
            layer_name: "层1".into(),
            hold_button: PhysicalMouseButton::X1,
            mouse_routes: [None, None, None, None, None],
            keyboard_routes: HashMap::new(),
        };
        layer.mouse_routes[PhysicalMouseButton::X2.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X2),
            true,
        ));
        r.layers.push(layer);

        // 层触发键始终吞（即使没有基础绑定 / blockOriginal=false）
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
        assert_eq!(s.active_layer_trigger(), Some(PhysicalMouseButton::X1));
        assert!(s.is_mouse_suppressed(PhysicalMouseButton::X1));
        // 层内覆盖：X2 按层绑定 block=true 吞
        assert!(s.on_mouse_button(PhysicalMouseButton::X2, true, &r));
        assert!(s.on_mouse_button(PhysicalMouseButton::X2, false, &r));
        // 层未覆盖的 Middle 回退基础绑定 block=true 吞
        assert!(s.on_mouse_button(PhysicalMouseButton::Middle, true, &r));
        assert!(s.on_mouse_button(PhysicalMouseButton::Middle, false, &r));
        // 松开层触发键：恢复基础，X2 回退基础 block=false 不吞
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
        assert_eq!(s.active_layer_trigger(), None);
        assert_eq!(s.suppressed_mouse_mask(), 0);
        assert!(!s.on_mouse_button(PhysicalMouseButton::X2, true, &r));
        assert!(!s.on_mouse_button(PhysicalMouseButton::X2, false, &r));
    }

    #[test]
    fn second_layer_trigger_while_layer_held_is_ignored_and_paired_cleanup() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        for (btn, id) in [
            (PhysicalMouseButton::X1, "layer-1"),
            (PhysicalMouseButton::X2, "layer-2"),
        ] {
            r.layers.push(RuntimeLayerRoute {
                layer_id: id.into(),
                layer_name: id.into(),
                hold_button: btn,
                mouse_routes: [None, None, None, None, None],
                keyboard_routes: HashMap::new(),
            });
        }
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
        assert_eq!(s.active_layer_trigger(), Some(PhysicalMouseButton::X1));
        // 已有层按住时再按另一层触发键：忽略激活但仍吞并记录掩码
        assert!(s.on_mouse_button(PhysicalMouseButton::X2, true, &r));
        assert_eq!(s.active_layer_trigger(), Some(PhysicalMouseButton::X1));
        // 两个层触发键 Up 都成对吞掉并清位
        assert!(s.on_mouse_button(PhysicalMouseButton::X2, false, &r));
        assert_eq!(s.active_layer_trigger(), Some(PhysicalMouseButton::X1));
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
        assert_eq!(s.active_layer_trigger(), None);
        assert_eq!(s.suppressed_mouse_mask(), 0);
        // 快速连按：反复 down/up 不残留掩码/层状态
        for _ in 0..3 {
            assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
            assert!(s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
        }
        assert_eq!(s.suppressed_mouse_mask(), 0);
        assert_eq!(s.active_layer_trigger(), None);
    }

    #[test]
    fn layer_keyboard_binding_overrides_base_and_clear_resets_layer_state() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        let f8 = HotkeyLookupKey {
            vk: 0x77,
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
        };
        let trigger = TriggerSpec::KeyboardHotkey {
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
            key: KeyRef::named("F8"),
        };
        r.keyboard_routes
            .insert(f8, make_route(trigger.clone(), false));
        let mut layer = RuntimeLayerRoute {
            layer_id: "layer-k".into(),
            layer_name: "键盘层".into(),
            hold_button: PhysicalMouseButton::Middle,
            mouse_routes: [None, None, None, None, None],
            keyboard_routes: HashMap::new(),
        };
        layer.keyboard_routes.insert(f8, make_route(trigger, true));
        r.layers.push(layer);

        assert!(!s.on_keyboard(0xA2, true, &r));
        // 基础层 F8 block=false 不吞
        assert!(!s.on_keyboard(0x77, true, &r));
        assert!(!s.on_keyboard(0x77, false, &r));
        // 按住层触发键 Middle → 层内 F8 block=true 吞
        assert!(s.on_mouse_button(PhysicalMouseButton::Middle, true, &r));
        assert!(s.on_keyboard(0x77, true, &r));
        assert!(s.is_key_suppressed(0x77));
        assert!(s.on_keyboard(0x77, false, &r));
        // 显式清理（切方案/急停/关总开关）清空层状态与掩码
        assert!(s.on_mouse_button(PhysicalMouseButton::Middle, true, &r));
        s.clear_all_suppression();
        assert_eq!(s.active_layer_trigger(), None);
        assert_eq!(s.suppressed_mouse_mask(), 0);
        // 清理后物理 Up 放行且不残留
        assert!(!s.on_mouse_button(PhysicalMouseButton::Middle, false, &r));
        assert!(!s.on_keyboard(0x77, true, &r));
    }

    #[test]
    fn runtime_route_binding_still_swallows_original_with_paired_up_and_clear() {
        let mut s = SuppressionState::new();
        let mut r = base_routing(true);
        let mut route = make_route(TriggerSpec::mouse(PhysicalMouseButton::X1), true);
        route.runtime_macro_id = Some("runtime-macro-1".to_string());
        route.program = None;
        r.mouse_routes[PhysicalMouseButton::X1.index()] = Some(route);
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
        assert_eq!(s.suppressed_mouse_mask(), 0);
        assert!(s.on_mouse_button(PhysicalMouseButton::X1, true, &r));
        s.clear_all_suppression();
        assert!(!s.on_mouse_button(PhysicalMouseButton::X1, false, &r));
    }

    #[test]
    fn modifier_snapshot_handles_left_right_and_generic_vks() {
        let mut s = SuppressionState::new();
        let r = base_routing(true);
        assert!(!s.on_keyboard(0xA2, true, &r)); // LCTRL
        assert!(!s.on_keyboard(0xA3, true, &r)); // RCTRL 同时按下
        assert!(s.modifier_snapshot().ctrl);
        assert!(!s.on_keyboard(0xA2, false, &r)); // 松开 LCTRL，但 RCTRL 仍在
        assert!(s.modifier_snapshot().ctrl);
        assert!(!s.on_keyboard(0xA3, false, &r));
        assert!(!s.modifier_snapshot().ctrl);

        assert!(!s.on_keyboard(0xA5, true, &r)); // RALT
        assert!(!s.on_keyboard(0x5B, true, &r)); // LWIN
        assert!(s.modifier_snapshot().alt && s.modifier_snapshot().win);
        assert!(!s.on_keyboard(0xA5, false, &r));
        assert!(!s.on_keyboard(0x5B, false, &r));
        assert!(!s.modifier_snapshot().alt && !s.modifier_snapshot().win);

        // 修饰键即便绑定为 blockOriginal 也一律不吞。
        assert!(!s.on_keyboard(0xA2, true, &r));
        assert!(!s.on_keyboard(0xA2, false, &r));
    }
}
