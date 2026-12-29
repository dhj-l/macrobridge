//! 纯 Rust UTF-16 NUL 结尾宽字符串转换辅助（不含任何 unsafe 代码）。

use std::path::Path;

/// 将 Rust `&str` 转为以 NUL 结尾的 UTF-16 缓冲区；若内含 `\0` 字符则返回 `None` 以防 Win32 提前截断。
pub(crate) fn to_wide_null(s: &str) -> Option<Vec<u16>> {
    if s.encode_utf16().any(|u| u == 0) {
        return None;
    }
    let mut out: Vec<u16> = s.encode_utf16().collect();
    out.push(0);
    Some(out)
}

/// 将 `Path`（可能包含非 UTF-8 的 Windows WTF-8 代码单元）原样转为以 NUL 结尾的 UTF-16。
pub(crate) fn path_to_wide_null(path: &Path) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    let mut out: Vec<u16> = path.as_os_str().encode_wide().collect();
    if out.contains(&0) {
        return None;
    }
    out.push(0);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn wide_null_appends_terminator_and_supports_chinese() {
        let w = to_wide_null("宏A").unwrap();
        assert_eq!(w.len(), 3);
        assert_eq!(*w.last().unwrap(), 0);
        assert_eq!(String::from_utf16(&w[..2]).unwrap(), "宏A");
    }

    #[test]
    fn wide_null_rejects_embedded_nul() {
        assert!(to_wide_null("abc\0def").is_none());
    }

    #[test]
    fn path_wide_preserves_non_utf8_code_units() {
        let os = OsString::from_wide(&[0xD800, 0x41, 0x0000]);
        let p = Path::new(&os);
        assert!(path_to_wide_null(p).is_none());

        let ok_os = OsString::from_wide(&[0xD800, 0x41]);
        let ok_path = Path::new(&ok_os);
        let w = path_to_wide_null(ok_path).unwrap();
        assert_eq!(w, vec![0xD800, 0x41, 0x0000]);
    }
}
