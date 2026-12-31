//! 全项目唯一键名、虚拟键码（VK）、Set 1 扫描码与字符击键映射表（PRD 7.3 / 9.7 / 21.2）。
//!
//! 所有 crate（XMBC、Lua、engine、win-platform）必须复用本模块，不得各自维护冲突的键表。
//! 约定：
//! - `scan_code == 0` 表示扫描码模式下回退 VK（如 F13..F24，以及为避免 0x45 冲突/序列特殊性的 `PAUSE`、`PRTSCN`），
//!   由后端回退 VK 并记一次性 Warning。
//! - `KeyRef::ScanCode` 合法范围为 `1..=255` 任意扫描码，不要求命中键名表；未命中表时 `ResolvedKey.vk = 0`、
//!   `canonical_name = None`（仅用于显式扫描码注入，不可作为键盘触发器，触发器仍要求非 0 VK）。
//! - `InputSink` 键盘发送优先级：显式 `KeyRef::ScanCode` 永远按扫描码（含 `extended` 标志）发送，不受
//!   `SendMeta.keyboard_mode` 覆盖；`Named`/`VirtualKey` 才按 `keyboard_mode` 发送并在 `scan_code == 0` 时回退 VK。

use std::collections::HashMap;
use std::sync::OnceLock;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;
use crate::ir::KeyRef;

/// 物理鼠标键（用于触发器、钩子事件），与动作鼠标键 `MacroMouseButton` 类型分离。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum PhysicalMouseButton {
    #[serde(rename = "Left")]
    Left,
    #[serde(rename = "Middle")]
    Middle,
    #[serde(rename = "Right")]
    Right,
    #[serde(rename = "X1")]
    X1,
    #[serde(rename = "X2")]
    X2,
}

impl PhysicalMouseButton {
    pub const ALL: [Self; 5] = [Self::Left, Self::Middle, Self::Right, Self::X1, Self::X2];

    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Middle => 1,
            Self::Right => 2,
            Self::X1 => 3,
            Self::X2 => 4,
        }
    }

    pub fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::Left),
            1 => Some(Self::Middle),
            2 => Some(Self::Right),
            3 => Some(Self::X1),
            4 => Some(Self::X2),
            _ => None,
        }
    }

    /// 对应 Windows 消息/VK 码（VK_LBUTTON=1, VK_RBUTTON=2, VK_MBUTTON=4, VK_XBUTTON1=5, VK_XBUTTON2=6）。
    pub fn to_vk(self) -> u16 {
        match self {
            Self::Left => 0x01,
            Self::Right => 0x02,
            Self::Middle => 0x04,
            Self::X1 => 0x05,
            Self::X2 => 0x06,
        }
    }

    pub fn from_vk(vk: u16) -> Option<Self> {
        match vk {
            0x01 => Some(Self::Left),
            0x02 => Some(Self::Right),
            0x04 => Some(Self::Middle),
            0x05 => Some(Self::X1),
            0x06 => Some(Self::X2),
            _ => None,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Left => "左键",
            Self::Middle => "中键",
            Self::Right => "右键",
            Self::X1 => "X1（后退）",
            Self::X2 => "X2（前进）",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCategory {
    Letter,
    DigitTop,
    Numpad,
    Function,
    Modifier,
    Navigation,
    Control,
    Lock,
    System,
    Punctuation,
    Media,
    Browser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInfo {
    pub canonical: &'static str,
    pub vk: u16,
    pub scan_code: u16,
    pub extended: bool,
    pub category: KeyCategory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedKey {
    pub vk: u16,
    pub scan_code: u16,
    pub extended: bool,
    pub canonical_name: Option<&'static str>,
}

/// 修饰键固定展开顺序（PRD 8.2：CTRL/ALT/SHIFT/WIN，松开后按逆序）。
pub const PENDING_MODIFIER_ORDER: [&str; 4] = ["LCTRL", "LALT", "LSHIFT", "LWIN"];

struct KeyTable {
    by_name: HashMap<&'static str, KeyInfo>,
    by_alias: HashMap<&'static str, &'static str>,
    by_vk: HashMap<u16, KeyInfo>,
    by_scan: HashMap<(u16, bool), KeyInfo>,
}

fn table() -> &'static KeyTable {
    static TABLE: OnceLock<KeyTable> = OnceLock::new();
    TABLE.get_or_init(build_table)
}

fn build_table() -> KeyTable {
    use KeyCategory::*;
    let mut by_name: HashMap<&'static str, KeyInfo> = HashMap::new();
    let mut entries: Vec<KeyInfo> = Vec::new();

    let mut push = |canonical: &'static str,
                    vk: u16,
                    scan_code: u16,
                    extended: bool,
                    category: KeyCategory| {
        let info = KeyInfo {
            canonical,
            vk,
            scan_code,
            extended,
            category,
        };
        by_name.insert(canonical, info);
        entries.push(info);
    };

    // 26 个字母：VK 0x41..0x5A，Set 1 扫描码按 QWERTY 布局
    const LETTER_SCANS: [(char, u16); 26] = [
        ('A', 0x1E),
        ('B', 0x30),
        ('C', 0x2E),
        ('D', 0x20),
        ('E', 0x12),
        ('F', 0x21),
        ('G', 0x22),
        ('H', 0x23),
        ('I', 0x17),
        ('J', 0x24),
        ('K', 0x25),
        ('L', 0x26),
        ('M', 0x32),
        ('N', 0x31),
        ('O', 0x18),
        ('P', 0x19),
        ('Q', 0x10),
        ('R', 0x13),
        ('S', 0x1F),
        ('T', 0x14),
        ('U', 0x16),
        ('V', 0x2F),
        ('W', 0x11),
        ('X', 0x2D),
        ('Y', 0x15),
        ('Z', 0x2C),
    ];
    for (ch, scan) in LETTER_SCANS {
        let canonical: &'static str = match ch {
            'A' => "A",
            'B' => "B",
            'C' => "C",
            'D' => "D",
            'E' => "E",
            'F' => "F",
            'G' => "G",
            'H' => "H",
            'I' => "I",
            'J' => "J",
            'K' => "K",
            'L' => "L",
            'M' => "M",
            'N' => "N",
            'O' => "O",
            'P' => "P",
            'Q' => "Q",
            'R' => "R",
            'S' => "S",
            'T' => "T",
            'U' => "U",
            'V' => "V",
            'W' => "W",
            'X' => "X",
            'Y' => "Y",
            'Z' => "Z",
            _ => "A",
        };
        push(
            canonical,
            0x41 + u16::from(ch as u8 - b'A'),
            scan,
            false,
            Letter,
        );
    }

    // 主键区数字："0".."9"（注意区别于小键盘 NUM0..NUM9）
    const TOP_DIGITS: [(&str, u16, u16); 10] = [
        ("0", 0x30, 0x0B),
        ("1", 0x31, 0x02),
        ("2", 0x32, 0x03),
        ("3", 0x33, 0x04),
        ("4", 0x34, 0x05),
        ("5", 0x35, 0x06),
        ("6", 0x36, 0x07),
        ("7", 0x37, 0x08),
        ("8", 0x38, 0x09),
        ("9", 0x39, 0x0A),
    ];
    for &(name, vk, scan) in &TOP_DIGITS {
        let canonical: &'static str = match name {
            "0" => "0",
            "1" => "1",
            "2" => "2",
            "3" => "3",
            "4" => "4",
            "5" => "5",
            "6" => "6",
            "7" => "7",
            "8" => "8",
            "9" => "9",
            _ => "0",
        };
        push(canonical, vk, scan, false, DigitTop);
    }

    // 小键盘数字 NUM0..NUM9
    const NUMPAD_DIGITS: [(&str, u16, u16); 10] = [
        ("NUM0", 0x60, 0x52),
        ("NUM1", 0x61, 0x4F),
        ("NUM2", 0x62, 0x50),
        ("NUM3", 0x63, 0x51),
        ("NUM4", 0x64, 0x4B),
        ("NUM5", 0x65, 0x4C),
        ("NUM6", 0x66, 0x4D),
        ("NUM7", 0x67, 0x47),
        ("NUM8", 0x68, 0x48),
        ("NUM9", 0x69, 0x49),
    ];
    for &(name, vk, scan) in &NUMPAD_DIGITS {
        push(name, vk, scan, false, Numpad);
    }

    push("NUMADD", 0x6B, 0x4E, false, Numpad);
    push("NUMSUB", 0x6D, 0x4A, false, Numpad);
    push("NUMMUL", 0x6A, 0x37, false, Numpad);
    push("NUMDEC", 0x6E, 0x53, false, Numpad);
    // RETURN 必须在 NUMENTER 之前入表，保证 by_vk[0x0D] 默认主映射为普通回车（extended=false），
    // 而 NUMENTER 经 by_name("NUMENTER") 与 by_scan[(0x1C, true)] 仍保留 extended=true。
    push("RETURN", 0x0D, 0x1C, false, Control);
    push("NUMENTER", 0x0D, 0x1C, true, Numpad);
    push("NUMDIV", 0x6F, 0x35, true, Numpad);

    // F1..F12 真实 Set 1 扫描码；F13..F24 以 scan_code=0 标记 VK 回退
    const F_SCANS: [u16; 24] = [
        0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0,
    ];
    for (i, scan) in F_SCANS.iter().enumerate() {
        let canonical: &'static str = match i + 1 {
            1 => "F1",
            2 => "F2",
            3 => "F3",
            4 => "F4",
            5 => "F5",
            6 => "F6",
            7 => "F7",
            8 => "F8",
            9 => "F9",
            10 => "F10",
            11 => "F11",
            12 => "F12",
            13 => "F13",
            14 => "F14",
            15 => "F15",
            16 => "F16",
            17 => "F17",
            18 => "F18",
            19 => "F19",
            20 => "F20",
            21 => "F21",
            22 => "F22",
            23 => "F23",
            24 => "F24",
            _ => "F1",
        };
        push(canonical, 0x70 + i as u16, *scan, false, Function);
    }

    // 修饰键
    push("LCTRL", 0xA2, 0x1D, false, Modifier);
    push("RCTRL", 0xA3, 0x1D, true, Modifier);
    push("LALT", 0xA4, 0x38, false, Modifier);
    push("RALT", 0xA5, 0x38, true, Modifier);
    push("LSHIFT", 0xA0, 0x2A, false, Modifier);
    push("RSHIFT", 0xA1, 0x36, false, Modifier);
    push("LWIN", 0x5B, 0x5B, true, Modifier);
    push("RWIN", 0x5C, 0x5C, true, Modifier);
    push("APPS", 0x5D, 0x5D, true, Modifier);

    // 编辑/导航/控制键
    push("SPACE", 0x20, 0x39, false, Control);
    push("ESCAPE", 0x1B, 0x01, false, Control);
    push("TAB", 0x09, 0x0F, false, Control);
    push("BACKSPACE", 0x08, 0x0E, false, Control);
    push("DEL", 0x2E, 0x53, true, Navigation);
    push("INS", 0x2D, 0x52, true, Navigation);
    push("HOME", 0x24, 0x47, true, Navigation);
    push("END", 0x23, 0x4F, true, Navigation);
    push("PGUP", 0x21, 0x49, true, Navigation);
    push("PGDN", 0x22, 0x51, true, Navigation);
    push("UP", 0x26, 0x48, true, Navigation);
    push("DOWN", 0x28, 0x50, true, Navigation);
    push("LEFT", 0x25, 0x4B, true, Navigation);
    push("RIGHT", 0x27, 0x4D, true, Navigation);

    // 锁定与系统键
    push("CAPSLOCK", 0x14, 0x3A, false, Lock);
    push("NUMLOCK", 0x90, 0x45, false, Lock);
    push("SCROLLLOCK", 0x91, 0x46, false, Lock);
    // PRTSCN / PAUSE 扫描码序列特殊（PRTSCN 实际为 E0 2A E0 37 序列，PAUSE 为 E1 1D 45 序列），
    // 直接写单字节扫描码会误触 NUMLOCK(0x45) 或小键盘乘法(0x37)，故 scan_code=0 走 VK 回退。
    push("PRTSCN", 0x2C, 0, true, System);
    push("PAUSE", 0x13, 0, false, System);
    push("BREAK", 0x03, 0, true, System);
    push("CTRLBREAK", 0x03, 0, true, System);

    // 媒体键（VK_MEDIA_* 0xB0..=0xB3）、音量键（VK_VOLUME_* 0xAD..=0xAF）与浏览器键
    // （VK_BROWSER_* 0xA6..=0xAC）：这些是 VK 级多媒体按键，没有稳定的单字节 Set 1 扫描码，
    // 与 PAUSE/PRTSCN 一致统一 scan_code = 0、extended = true，扫描码模式下自动回退 VK 发送。
    push("MEDIANEXT", 0xB0, 0, true, Media);
    push("MEDIAPREV", 0xB1, 0, true, Media);
    push("MEDIASTOP", 0xB2, 0, true, Media);
    push("MEDIAPLAY", 0xB3, 0, true, Media);
    push("VOLUMEMUTE", 0xAD, 0, true, Media);
    push("VOLUMEDOWN", 0xAE, 0, true, Media);
    push("VOLUMEUP", 0xAF, 0, true, Media);
    push("BROWSERBACK", 0xA6, 0, true, Browser);
    push("BROWSERFORWARD", 0xA7, 0, true, Browser);
    push("BROWSERREFRESH", 0xA8, 0, true, Browser);
    push("BROWSERSTOP", 0xA9, 0, true, Browser);
    push("BROWSERSEARCH", 0xAA, 0, true, Browser);
    push("BROWSERFAVORITES", 0xAB, 0, true, Browser);
    push("BROWSERHOME", 0xAC, 0, true, Browser);

    // 常用标点（OEM 键，供 ASCII 普通字符击键转换使用）
    push("SEMICOLON", 0xBA, 0x27, false, Punctuation);
    push("EQUALS", 0xBB, 0x0D, false, Punctuation);
    push("COMMA", 0xBC, 0x33, false, Punctuation);
    push("MINUS", 0xBD, 0x0C, false, Punctuation);
    push("PERIOD", 0xBE, 0x34, false, Punctuation);
    push("SLASH", 0xBF, 0x35, false, Punctuation);
    push("BACKTICK", 0xC0, 0x29, false, Punctuation);
    push("LEFTBRACKET", 0xDB, 0x1A, false, Punctuation);
    push("BACKSLASH", 0xDC, 0x2B, false, Punctuation);
    push("RIGHTBRACKET", 0xDD, 0x1B, false, Punctuation);
    push("APOSTROPHE", 0xDE, 0x28, false, Punctuation);

    let aliases: &[(&'static str, &'static str)] = &[
        ("CTRL", "LCTRL"),
        ("ALT", "LALT"),
        ("SHIFT", "LSHIFT"),
        ("WIN", "LWIN"),
        ("ENTER", "RETURN"),
        ("ESC", "ESCAPE"),
        ("PAGEUP", "PGUP"),
        ("PAGEDOWN", "PGDN"),
        ("BKSP", "BACKSPACE"),
        ("INSERT", "INS"),
        ("DELETE", "DEL"),
        ("NUM+", "NUMADD"),
        ("NUM-", "NUMSUB"),
        ("NUM*", "NUMMUL"),
        ("NUM.", "NUMDEC"),
        ("NUM/", "NUMDIV"),
        ("NUMPADENTER", "NUMENTER"),
        ("CONTROL", "LCTRL"),
        ("ESCAPE", "ESCAPE"),
        ("RETURN", "RETURN"),
        ("SPACE", "SPACE"),
    ];
    let mut by_alias = HashMap::new();
    for &(alias, target) in aliases {
        if alias != target {
            by_alias.insert(alias, target);
        }
    }

    let mut by_vk: HashMap<u16, KeyInfo> = HashMap::new();
    let mut by_scan: HashMap<(u16, bool), KeyInfo> = HashMap::new();
    for info in &entries {
        // RETURN 优先于 NUMENTER 成为 VK 0x0D 的默认主映射（扫描码查表同理区分 extended）
        by_vk.entry(info.vk).or_insert(*info);
        if info.scan_code > 0 {
            by_scan
                .entry((info.scan_code, info.extended))
                .or_insert(*info);
        }
    }

    KeyTable {
        by_name,
        by_alias,
        by_vk,
        by_scan,
    }
}

pub fn canonical_named_key_name(name: &str) -> Option<&'static str> {
    let t = table();
    let upper = name.trim().to_ascii_uppercase();
    if let Some(info) = t.by_name.get(upper.as_str()) {
        return Some(info.canonical);
    }
    if let Some(target) = t.by_alias.get(upper.as_str()) {
        return Some(*target);
    }
    None
}

pub fn key_info_by_name(name: &str) -> Option<&'static KeyInfo> {
    let canonical = canonical_named_key_name(name)?;
    table().by_name.get(canonical)
}

pub fn key_info_by_vk(vk: u16) -> Option<&'static KeyInfo> {
    table().by_vk.get(&vk)
}

pub fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0xA3 | 0xA5
            | 0x5B
            | 0x5C
            | 0x5D
            | 0x21
            | 0x22
            | 0x23
            | 0x24
            | 0x25
            | 0x26
            | 0x27
            | 0x28
            | 0x2D
            | 0x2E
            | 0x6F
            | 0x2C
            | 0x03
            // 浏览器键 0xA6..=0xAC 与音量/媒体键 0xAD..=0xB3
            | 0xA6..=0xB3
    )
}

pub fn is_modifier_vk(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

pub fn is_function_vk(vk: u16) -> bool {
    (0x70..=0x87).contains(&vk)
}

pub fn is_arrow_vk(vk: u16) -> bool {
    matches!(vk, 0x25..=0x28)
}

pub fn is_letter_or_digit_vk(vk: u16) -> bool {
    (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk)
}

/// 解析 `KeyRef` 为可注入的 VK + 扫描码 + 扩展标志；不可解析返回 `None`（供 `ProgramValidator` 使用）。
/// `KeyRef::ScanCode` 接受 `1..=255` 任意扫描码；未命中键名表时返回 `vk: 0`、`canonical_name: None`。
pub fn resolve_key_ref(key: &KeyRef) -> Option<ResolvedKey> {
    match key {
        KeyRef::Named { name } => {
            let info = key_info_by_name(name)?;
            Some(ResolvedKey {
                vk: info.vk,
                scan_code: info.scan_code,
                extended: info.extended,
                canonical_name: Some(info.canonical),
            })
        }
        KeyRef::VirtualKey { code } => {
            if !(1..=254).contains(code) {
                return None;
            }
            let info = key_info_by_vk(*code);
            let (scan_code, extended) = match info {
                Some(i) => (i.scan_code, i.extended || is_extended_vk(*code)),
                None => (0, is_extended_vk(*code)),
            };
            Some(ResolvedKey {
                vk: *code,
                scan_code,
                extended,
                canonical_name: info.map(|i| i.canonical),
            })
        }
        KeyRef::ScanCode { code, extended } => {
            if !(1..=0xFF).contains(code) {
                return None;
            }
            match table().by_scan.get(&(*code, *extended)) {
                Some(info) => Some(ResolvedKey {
                    vk: info.vk,
                    scan_code: *code,
                    extended: *extended,
                    canonical_name: Some(info.canonical),
                }),
                None => Some(ResolvedKey {
                    vk: 0,
                    scan_code: *code,
                    extended: *extended,
                    canonical_name: None,
                }),
            }
        }
    }
}

/// ASCII 字符转 XMBC 语义击键（大写自动带 Shift、小写不带；符号映射到对应物理键+Shift）。
/// 非 ASCII 字符返回 `None`（由调用方走 `type_text`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsciiStroke {
    pub key: KeyRef,
    pub shift: bool,
}

pub fn ascii_char_to_stroke(c: char) -> Option<AsciiStroke> {
    if !c.is_ascii() {
        return None;
    }
    if c.is_ascii_uppercase() {
        let s = [c as u8];
        let name = std::str::from_utf8(&s).ok()?;
        return Some(AsciiStroke {
            key: KeyRef::named(name),
            shift: true,
        });
    }
    if c.is_ascii_lowercase() {
        let upper = c.to_ascii_uppercase();
        let s = [upper as u8];
        let name = std::str::from_utf8(&s).ok()?;
        return Some(AsciiStroke {
            key: KeyRef::named(name),
            shift: false,
        });
    }
    if c.is_ascii_digit() {
        let s = [c as u8];
        let name = std::str::from_utf8(&s).ok()?;
        return Some(AsciiStroke {
            key: KeyRef::named(name),
            shift: false,
        });
    }
    let (name, shift) = match c {
        ' ' => ("SPACE", false),
        '\n' | '\r' => ("RETURN", false),
        '\t' => ("TAB", false),
        '!' => ("1", true),
        '@' => ("2", true),
        '#' => ("3", true),
        '$' => ("4", true),
        '%' => ("5", true),
        '^' => ("6", true),
        '&' => ("7", true),
        '*' => ("8", true),
        '(' => ("9", true),
        ')' => ("0", true),
        '-' => ("MINUS", false),
        '_' => ("MINUS", true),
        '=' => ("EQUALS", false),
        '+' => ("EQUALS", true),
        '[' => ("LEFTBRACKET", false),
        '{' => ("LEFTBRACKET", true),
        ']' => ("RIGHTBRACKET", false),
        '}' => ("RIGHTBRACKET", true),
        '\\' => ("BACKSLASH", false),
        '|' => ("BACKSLASH", true),
        ';' => ("SEMICOLON", false),
        ':' => ("SEMICOLON", true),
        '\'' => ("APOSTROPHE", false),
        '"' => ("APOSTROPHE", true),
        '`' => ("BACKTICK", false),
        '~' => ("BACKTICK", true),
        ',' => ("COMMA", false),
        '<' => ("COMMA", true),
        '.' => ("PERIOD", false),
        '>' => ("PERIOD", true),
        '/' => ("SLASH", false),
        '?' => ("SLASH", true),
        _ => return None,
    };
    Some(AsciiStroke {
        key: KeyRef::named(name),
        shift,
    })
}

fn ghub_aliases() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        let pairs: &[(&str, &str)] = &[
            ("lcontrol", "LCTRL"),
            ("lctrl", "LCTRL"),
            ("rcontrol", "RCTRL"),
            ("rctrl", "RCTRL"),
            ("control", "LCTRL"),
            ("ctrl", "LCTRL"),
            ("lalt", "LALT"),
            ("lmenu", "LALT"),
            ("ralt", "RALT"),
            ("altgr", "RALT"),
            ("alt", "LALT"),
            ("lshift", "LSHIFT"),
            ("rshift", "RSHIFT"),
            ("shift", "LSHIFT"),
            ("lgui", "LWIN"),
            ("lwin", "LWIN"),
            ("win", "LWIN"),
            ("rgui", "RWIN"),
            ("rwin", "RWIN"),
            ("apps", "APPS"),
            ("menu", "APPS"),
            ("return", "RETURN"),
            ("enter", "RETURN"),
            ("escape", "ESCAPE"),
            ("esc", "ESCAPE"),
            ("backspace", "BACKSPACE"),
            ("tab", "TAB"),
            ("space", "SPACE"),
            ("spacebar", "SPACE"),
            ("capslock", "CAPSLOCK"),
            ("numlock", "NUMLOCK"),
            ("scrolllock", "SCROLLLOCK"),
            ("printscreen", "PRTSCN"),
            ("prtsc", "PRTSCN"),
            ("prtscn", "PRTSCN"),
            ("pause", "PAUSE"),
            ("break", "BREAK"),
            ("insert", "INS"),
            ("ins", "INS"),
            ("delete", "DEL"),
            ("del", "DEL"),
            ("home", "HOME"),
            ("end", "END"),
            ("pageup", "PGUP"),
            ("pgup", "PGUP"),
            ("pagedown", "PGDN"),
            ("pgdn", "PGDN"),
            ("up", "UP"),
            ("uparrow", "UP"),
            ("down", "DOWN"),
            ("downarrow", "DOWN"),
            ("left", "LEFT"),
            ("leftarrow", "LEFT"),
            ("right", "RIGHT"),
            ("rightarrow", "RIGHT"),
            ("numpad0", "NUM0"),
            ("numpad1", "NUM1"),
            ("numpad2", "NUM2"),
            ("numpad3", "NUM3"),
            ("numpad4", "NUM4"),
            ("numpad5", "NUM5"),
            ("numpad6", "NUM6"),
            ("numpad7", "NUM7"),
            ("numpad8", "NUM8"),
            ("numpad9", "NUM9"),
            ("numpadenter", "NUMENTER"),
            ("numenter", "NUMENTER"),
            ("numplus", "NUMADD"),
            ("numadd", "NUMADD"),
            ("numsubtract", "NUMSUB"),
            ("numsub", "NUMSUB"),
            ("nummultiply", "NUMMUL"),
            ("nummul", "NUMMUL"),
            ("numdivide", "NUMDIV"),
            ("numdiv", "NUMDIV"),
            ("numdecimal", "NUMDEC"),
            ("numdec", "NUMDEC"),
        ];
        for &(k, v) in pairs {
            m.insert(k, v);
        }
        for i in 0..=9u8 {
            let s: &'static str = match i {
                0 => "num0",
                1 => "num1",
                2 => "num2",
                3 => "num3",
                4 => "num4",
                5 => "num5",
                6 => "num6",
                7 => "num7",
                8 => "num8",
                9 => "num9",
                _ => "num0",
            };
            let target: &'static str = match i {
                0 => "NUM0",
                1 => "NUM1",
                2 => "NUM2",
                3 => "NUM3",
                4 => "NUM4",
                5 => "NUM5",
                6 => "NUM6",
                7 => "NUM7",
                8 => "NUM8",
                9 => "NUM9",
                _ => "NUM0",
            };
            m.insert(s, target);
        }
        m
    })
}

/// G HUB 字符串键名 -> `KeyRef`（PRD 9.7：大小写不敏感，`"1"` 主键区数字，`"num1"` 小键盘 `NUM1`）。
pub fn resolve_ghub_key_name(raw: &str) -> Result<KeyRef, Diagnostic> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Diagnostic::error(
            codes::LUA_UNKNOWN_KEY_NAME,
            "PressKey/ReleaseKey 收到空键名字符串",
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(target) = ghub_aliases().get(lower.as_str()) {
        return Ok(KeyRef::named(target));
    }
    if let Some(canonical) = canonical_named_key_name(trimmed) {
        return Ok(KeyRef::named(canonical));
    }
    Err(Diagnostic::error(
        codes::LUA_UNKNOWN_KEY_NAME,
        format!("未知的罗技 Lua 键名 `{raw}`"),
    )
    .with_suggestion("请使用支持的字符串键名（如 \"a\"、\"lshift\"、\"num1\"、\"f1\"），或改用已知的 Set 1 整数扫描码"))
}

/// G HUB 整数扫描码参数 -> `KeyRef`（Set 1 语义，绝非 VK）。
///
/// - `1..=0x58`（且为已定义键）：主键盘 Set 1 make code，非扩展，如 `30 (0x1E)` -> `A`、`2` -> 主键区 `"1"`。
/// - `0x100 | code`（即 `0x101..=0x1FF` 中已列出的 E0 扩展键）：扩展 Set 1 make code，如 `0x11D` -> `RCTRL`。
/// - 其余整数一律返回 `LUA_UNKNOWN_SCANCODE`。
pub fn resolve_ghub_scancode(code: i64) -> Result<KeyRef, Diagnostic> {
    let name_opt: Option<&str> = match code {
        0x01 => Some("ESCAPE"),
        0x02 => Some("1"),
        0x03 => Some("2"),
        0x04 => Some("3"),
        0x05 => Some("4"),
        0x06 => Some("5"),
        0x07 => Some("6"),
        0x08 => Some("7"),
        0x09 => Some("8"),
        0x0A => Some("9"),
        0x0B => Some("0"),
        0x0C => Some("MINUS"),
        0x0D => Some("EQUALS"),
        0x0E => Some("BACKSPACE"),
        0x0F => Some("TAB"),
        0x10 => Some("Q"),
        0x11 => Some("W"),
        0x12 => Some("E"),
        0x13 => Some("R"),
        0x14 => Some("T"),
        0x15 => Some("Y"),
        0x16 => Some("U"),
        0x17 => Some("I"),
        0x18 => Some("O"),
        0x19 => Some("P"),
        0x1A => Some("LEFTBRACKET"),
        0x1B => Some("RIGHTBRACKET"),
        0x1C => Some("RETURN"),
        0x1D => Some("LCTRL"),
        0x1E => Some("A"),
        0x1F => Some("S"),
        0x20 => Some("D"),
        0x21 => Some("F"),
        0x22 => Some("G"),
        0x23 => Some("H"),
        0x24 => Some("J"),
        0x25 => Some("K"),
        0x26 => Some("L"),
        0x27 => Some("SEMICOLON"),
        0x28 => Some("APOSTROPHE"),
        0x29 => Some("BACKTICK"),
        0x2A => Some("LSHIFT"),
        0x2B => Some("BACKSLASH"),
        0x2C => Some("Z"),
        0x2D => Some("X"),
        0x2E => Some("C"),
        0x2F => Some("V"),
        0x30 => Some("B"),
        0x31 => Some("N"),
        0x32 => Some("M"),
        0x33 => Some("COMMA"),
        0x34 => Some("PERIOD"),
        0x35 => Some("SLASH"),
        0x36 => Some("RSHIFT"),
        0x37 => Some("NUMMUL"),
        0x38 => Some("LALT"),
        0x39 => Some("SPACE"),
        0x3A => Some("CAPSLOCK"),
        0x3B => Some("F1"),
        0x3C => Some("F2"),
        0x3D => Some("F3"),
        0x3E => Some("F4"),
        0x3F => Some("F5"),
        0x40 => Some("F6"),
        0x41 => Some("F7"),
        0x42 => Some("F8"),
        0x43 => Some("F9"),
        0x44 => Some("F10"),
        0x45 => Some("NUMLOCK"),
        0x46 => Some("SCROLLLOCK"),
        0x47 => Some("NUM7"),
        0x48 => Some("NUM8"),
        0x49 => Some("NUM9"),
        0x4A => Some("NUMSUB"),
        0x4B => Some("NUM4"),
        0x4C => Some("NUM5"),
        0x4D => Some("NUM6"),
        0x4E => Some("NUMADD"),
        0x4F => Some("NUM1"),
        0x50 => Some("NUM2"),
        0x51 => Some("NUM3"),
        0x52 => Some("NUM0"),
        0x53 => Some("NUMDEC"),
        0x57 => Some("F11"),
        0x58 => Some("F12"),
        // 扩展 E0 Set 1 编码：0x100 | make_code
        0x11C => Some("NUMENTER"),
        0x11D => Some("RCTRL"),
        0x135 => Some("NUMDIV"),
        0x137 => Some("PRTSCN"),
        0x138 => Some("RALT"),
        0x147 => Some("HOME"),
        0x148 => Some("UP"),
        0x149 => Some("PGUP"),
        0x14B => Some("LEFT"),
        0x14D => Some("RIGHT"),
        0x14F => Some("END"),
        0x150 => Some("DOWN"),
        0x151 => Some("PGDN"),
        0x152 => Some("INS"),
        0x153 => Some("DEL"),
        0x15B => Some("LWIN"),
        0x15C => Some("RWIN"),
        0x15D => Some("APPS"),
        _ => None,
    };
    match name_opt {
        Some(name) => Ok(KeyRef::named(name)),
        None => Err(Diagnostic::error(
            codes::LUA_UNKNOWN_SCANCODE,
            format!("无法识别的 G HUB Set 1 扫描码整数：{code}（0x{code:X}）"),
        )
        .with_suggestion("请改用字符串键名，或使用标准 Set 1 扫描码（扩展键用 0x100 | 扫描码）")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_table_core_mappings_and_extended_flags() {
        let a = resolve_key_ref(&KeyRef::named("a")).unwrap();
        assert_eq!((a.vk, a.scan_code, a.extended), (0x41, 30, false));
        let rctrl = resolve_key_ref(&KeyRef::named("RCTRL")).unwrap();
        assert_eq!(
            (rctrl.vk, rctrl.scan_code, rctrl.extended),
            (0xA3, 0x1D, true)
        );
        let up = resolve_key_ref(&KeyRef::named("UP")).unwrap();
        assert_eq!((up.vk, up.scan_code, up.extended), (0x26, 0x48, true));
        let num_enter = resolve_key_ref(&KeyRef::named("NUMENTER")).unwrap();
        assert_eq!(num_enter.vk, 0x0D);
        assert!(num_enter.extended);
        let f13 = resolve_key_ref(&KeyRef::named("F13")).unwrap();
        assert_eq!(f13.vk, 0x70 + 12);
        assert_eq!(f13.scan_code, 0);

        assert_eq!(canonical_named_key_name("ctrl"), Some("LCTRL"));
        assert_eq!(canonical_named_key_name("ENTER"), Some("RETURN"));
        assert_eq!(canonical_named_key_name("esc"), Some("ESCAPE"));
        assert_eq!(KeyRef::named("ctrl"), KeyRef::named("LCTRL"));

        // VK 扩展判定与扫描码反查
        assert!(is_extended_vk(0xA3));
        assert!(is_extended_vk(0x26));
        assert!(!is_extended_vk(0x41));
        let sc = resolve_key_ref(&KeyRef::scan_code(30, false)).unwrap();
        assert_eq!(sc.vk, 0x41);
        assert_eq!(sc.canonical_name, Some("A"));
        assert!(resolve_key_ref(&KeyRef::scan_code(0, false)).is_none());
        assert!(resolve_key_ref(&KeyRef::virtual_key(0)).is_none());
        assert!(resolve_key_ref(&KeyRef::virtual_key(255)).is_none());
        assert!(resolve_key_ref(&KeyRef::virtual_key(254)).is_some());
    }

    #[test]
    fn ghub_string_and_scancode_are_strictly_distinguished() {
        // 字符串 "1" 是主键区数字键 1；整数 2 是 Set 1 扫描码（也对应主键区 1）；整数 30 是 A（不是 VK 30）
        let s1 = resolve_ghub_key_name("1").unwrap();
        let s30 = resolve_ghub_key_name("30").unwrap_err();
        assert_eq!(s30.code, codes::LUA_UNKNOWN_KEY_NAME);
        assert_eq!(s1, KeyRef::named("1"));

        let sc2 = resolve_ghub_scancode(2).unwrap();
        let sc30 = resolve_ghub_scancode(30).unwrap();
        assert_eq!(sc2, KeyRef::named("1"));
        assert_eq!(sc30, KeyRef::named("A"));
        assert_ne!(sc30, KeyRef::virtual_key(30));

        let num1 = resolve_ghub_key_name("num1").unwrap();
        assert_eq!(num1, KeyRef::named("NUM1"));
        assert_ne!(num1, s1);

        assert_eq!(
            resolve_ghub_key_name("lshift").unwrap(),
            KeyRef::named("LSHIFT")
        );
        assert_eq!(
            resolve_ghub_key_name("SPACE").unwrap(),
            KeyRef::named("SPACE")
        );
        assert_eq!(resolve_ghub_key_name("f1").unwrap(), KeyRef::named("F1"));

        assert_eq!(
            resolve_ghub_scancode(0).unwrap_err().code,
            codes::LUA_UNKNOWN_SCANCODE
        );
        assert_eq!(
            resolve_ghub_scancode(999).unwrap_err().code,
            codes::LUA_UNKNOWN_SCANCODE
        );
        assert_eq!(
            resolve_ghub_scancode(0x11D).unwrap(),
            KeyRef::named("RCTRL")
        );
        assert_eq!(
            resolve_ghub_scancode(0x11C).unwrap(),
            KeyRef::named("NUMENTER")
        );
    }

    #[test]
    fn pause_and_prtscn_use_vk_fallback_without_numlock_collision() {
        let pause = resolve_key_ref(&KeyRef::named("PAUSE")).unwrap();
        assert_eq!(pause.vk, 0x13);
        assert_eq!(
            pause.scan_code, 0,
            "PAUSE 不得使用 0x45 扫描码以免误触 NUMLOCK"
        );

        let prtscn = resolve_key_ref(&KeyRef::named("PRTSCN")).unwrap();
        assert_eq!(prtscn.vk, 0x2C);
        assert_eq!(
            prtscn.scan_code, 0,
            "PRTSCN 多字节序列不得按单字节 0x37 发送"
        );

        let numlock = resolve_key_ref(&KeyRef::named("NUMLOCK")).unwrap();
        assert_eq!(
            (numlock.vk, numlock.scan_code, numlock.extended),
            (0x90, 0x45, false)
        );
        assert!(resolve_key_ref(&KeyRef::scan_code(0x45, false))
            .is_some_and(|r| r.canonical_name == Some("NUMLOCK")));
        // VK 0x0D 默认映射为普通 RETURN（非扩展），而命名 NUMENTER 仍为扩展
        let vk_enter = resolve_key_ref(&KeyRef::virtual_key(0x0D)).unwrap();
        assert_eq!(vk_enter.canonical_name, Some("RETURN"));
        assert!(!vk_enter.extended);
        assert!(num_enter_extended());
    }

    fn num_enter_extended() -> bool {
        resolve_key_ref(&KeyRef::named("NUMENTER"))
            .is_some_and(|r| r.extended && r.scan_code == 0x1C)
    }

    #[test]
    fn scancode_keyref_accepts_any_1_to_255_with_unknown_fallback() {
        for code in [1u16, 30, 0x85, 0xE7, 255] {
            for extended in [false, true] {
                let key = KeyRef::scan_code(code, extended);
                let r = resolve_key_ref(&key).expect("1..=255 scan code is valid");
                assert_eq!(r.scan_code, code);
                assert_eq!(r.extended, extended);
            }
        }
        // 已知扫描码反查成功
        let known = resolve_key_ref(&KeyRef::scan_code(30, false)).unwrap();
        assert_eq!((known.vk, known.canonical_name), (0x41, Some("A")));
        // 表中未定义的扫描码：允许通过校验与显式扫描码发送，vk=0、canonical_name=None
        let unknown = resolve_key_ref(&KeyRef::scan_code(0x76, false)).unwrap();
        assert_eq!(
            (
                unknown.vk,
                unknown.scan_code,
                unknown.extended,
                unknown.canonical_name
            ),
            (0, 0x76, false, None)
        );
        let unknown_ext = resolve_key_ref(&KeyRef::scan_code(0x01, true)).unwrap();
        assert_eq!(unknown_ext.vk, 0);
        assert_eq!(unknown_ext.canonical_name, None);
        assert!(unknown_ext.extended);

        // 边界之外仍拒绝
        assert!(resolve_key_ref(&KeyRef::scan_code(0, false)).is_none());
        assert!(resolve_key_ref(&KeyRef::scan_code(256, false)).is_none());
    }

    #[test]
    fn media_volume_browser_keys_use_vk_fallback_scan_code_zero() {
        // (规范键名, VK, 分号后是否扩展)
        let expected: [(&str, u16); 14] = [
            ("MEDIANEXT", 0xB0),
            ("MEDIAPREV", 0xB1),
            ("MEDIASTOP", 0xB2),
            ("MEDIAPLAY", 0xB3),
            ("VOLUMEMUTE", 0xAD),
            ("VOLUMEDOWN", 0xAE),
            ("VOLUMEUP", 0xAF),
            ("BROWSERBACK", 0xA6),
            ("BROWSERFORWARD", 0xA7),
            ("BROWSERREFRESH", 0xA8),
            ("BROWSERSTOP", 0xA9),
            ("BROWSERSEARCH", 0xAA),
            ("BROWSERFAVORITES", 0xAB),
            ("BROWSERHOME", 0xAC),
        ];
        for (name, vk) in expected {
            assert_eq!(canonical_named_key_name(name), Some(name));
            let info = key_info_by_name(name).expect("键表存在该规范键名");
            assert_eq!(info.vk, vk, "{name}");
            assert_eq!(info.scan_code, 0, "{name} 必须走 VK 回退");
            assert!(info.extended, "{name}");
            let resolved = resolve_key_ref(&KeyRef::named(name)).unwrap();
            assert_eq!(resolved.vk, vk);
            assert_eq!(resolved.scan_code, 0);
            assert!(resolved.extended);
            // VK 反查应映射回同一规范名
            let by_vk = resolve_key_ref(&KeyRef::virtual_key(vk)).unwrap();
            assert_eq!(by_vk.canonical_name, Some(name));
            assert_eq!(by_vk.scan_code, 0);
            assert!(is_extended_vk(vk));
        }
        // 键名大小写不敏感
        assert_eq!(canonical_named_key_name("mediaplay"), Some("MEDIAPLAY"));
        assert_eq!(canonical_named_key_name("VolumeUp"), Some("VOLUMEUP"));
        assert_eq!(canonical_named_key_name("browserBack"), Some("BROWSERBACK"));
        // 键表本身不注册任何 scan_code（scan_code=0 走 VK 回退，避免误触其他物理键）
        assert!(key_info_by_name("MEDIAPLAY").is_some_and(|i| i.scan_code == 0));
    }

    #[test]
    fn ascii_stroke_semantics() {
        let upper_a = ascii_char_to_stroke('A').unwrap();
        assert_eq!(upper_a.key, KeyRef::named("A"));
        assert!(upper_a.shift);
        let lower_a = ascii_char_to_stroke('a').unwrap();
        assert_eq!(lower_a.key, KeyRef::named("A"));
        assert!(!lower_a.shift);
        let bang = ascii_char_to_stroke('!').unwrap();
        assert_eq!(bang.key, KeyRef::named("1"));
        assert!(bang.shift);
        assert!(ascii_char_to_stroke('中').is_none());
    }

    #[test]
    fn physical_mouse_button_vk_roundtrip() {
        for b in PhysicalMouseButton::ALL {
            assert_eq!(PhysicalMouseButton::from_vk(b.to_vk()), Some(b));
            assert_eq!(PhysicalMouseButton::from_index(b.index()), Some(b));
        }
    }
}
