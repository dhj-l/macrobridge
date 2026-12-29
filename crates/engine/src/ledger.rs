use core_types::keys::resolve_key_ref;
use core_types::{InputAction, KeyRef, MacroMouseButton};

/// 账本持有项：键盘键或鼠标键，统一按首次按下顺序保存以支持全局逆序释放。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LedgerEntry {
    Key(KeyRef),
    Mouse(MacroMouseButton),
}

/// 输入账本（集合语义）：同键重复 `key_down` 仍照常发送给后端，但账本只保留一项。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Ledger {
    pub(crate) entries: Vec<LedgerEntry>,
}

pub(crate) fn normalize_key(key: &KeyRef) -> KeyRef {
    match key {
        KeyRef::Named { name } => KeyRef::named(name),
        other => other.clone(),
    }
}

/// 账本按键等价判定：优先规范化 KeyRef 相等，其次按解析后的非 0 VK 等价（如 LCTRL 与 VK 0xA0），
/// 纯扫描码（VK=0）按扫描码+扩展位比较，避免把不同显式扫描码混为一谈。
pub(crate) fn key_ledger_eq(a: &KeyRef, b: &KeyRef) -> bool {
    if a == b {
        return true;
    }
    if let KeyRef::ScanCode { .. } = a {
        if let (Some(ra), Some(rb)) = (resolve_key_ref(a), resolve_key_ref(b)) {
            if ra.vk == 0 || rb.vk == 0 {
                return ra.scan_code == rb.scan_code && ra.extended == rb.extended;
            }
        }
        return false;
    }
    if let KeyRef::ScanCode { .. } = b {
        return key_ledger_eq(b, a);
    }
    match (resolve_key_ref(a), resolve_key_ref(b)) {
        (Some(ra), Some(rb)) if ra.vk != 0 && rb.vk != 0 => ra.vk == rb.vk,
        _ => false,
    }
}

pub(crate) fn is_modifier_key(key: &KeyRef) -> bool {
    resolve_key_ref(key)
        .map(|r| core_types::keys::is_modifier_vk(r.vk))
        .unwrap_or(false)
}

impl Ledger {
    pub(crate) fn press_key(&mut self, key: &KeyRef) {
        if !self
            .entries
            .iter()
            .any(|e| matches!(e, LedgerEntry::Key(k) if key_ledger_eq(k, key)))
        {
            self.entries.push(LedgerEntry::Key(normalize_key(key)));
        }
    }

    pub(crate) fn release_key(&mut self, key: &KeyRef) -> bool {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| matches!(e, LedgerEntry::Key(k) if key_ledger_eq(k, key)))
        {
            self.entries.remove(pos);
            true
        } else {
            false
        }
    }

    pub(crate) fn press_mouse(&mut self, button: MacroMouseButton) {
        if !self
            .entries
            .iter()
            .any(|e| matches!(e, LedgerEntry::Mouse(b) if *b == button))
        {
            self.entries.push(LedgerEntry::Mouse(button));
        }
    }

    pub(crate) fn release_mouse(&mut self, button: MacroMouseButton) -> bool {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| matches!(e, LedgerEntry::Mouse(b) if *b == button))
        {
            self.entries.remove(pos);
            true
        } else {
            false
        }
    }

    pub(crate) fn modifier_keys(&self) -> Vec<KeyRef> {
        self.entries
            .iter()
            .filter_map(|e| match e {
                LedgerEntry::Key(k) if is_modifier_key(k) => Some(k.clone()),
                _ => None,
            })
            .collect()
    }

    /// 逆序释放全部剩余持有项的动作列表（不改账本本身，由调用方确认发送后清空）。
    pub(crate) fn release_actions_reverse(&self) -> Vec<InputAction> {
        self.entries
            .iter()
            .rev()
            .map(|e| match e {
                LedgerEntry::Key(k) => InputAction::KeyUp { key: k.clone() },
                LedgerEntry::Mouse(b) => InputAction::MouseUp { button: *b },
            })
            .collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
