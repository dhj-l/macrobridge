//! 输入源码文本的编码识别与严格解码、大小上限检查（PRD 8.1 / 9.1 / 3.1）。
//!
//! 支持 UTF-8、UTF-8 BOM、UTF-16 LE（BOM）、UTF-16 BE（BOM）严格解码（不替换非法字节）；
//! 无 BOM 且非 UTF-8 时可使用调用方传入的 Windows ANSI 代码页编码（`encoding_rs::Encoding`）解码并给出 Warning。

use encoding_rs::Encoding;

use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;
use crate::{MAX_SOURCE_BYTES, MAX_SOURCE_UTF16_UNITS};

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedSource {
    pub text: String,
    pub encoding_label: String,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check_source_bytes_size(len: usize) -> Result<(), Diagnostic> {
    if len > MAX_SOURCE_BYTES {
        Err(Diagnostic::error(
            codes::INPUT_TOO_LARGE,
            format!("源文件大小 {len} 字节超过 2 MiB 上限（{MAX_SOURCE_BYTES} 字节）"),
        ))
    } else {
        Ok(())
    }
}

pub fn check_source_text_size(text: &str) -> Result<(), Diagnostic> {
    let units = text.encode_utf16().count();
    if units > MAX_SOURCE_UTF16_UNITS {
        Err(Diagnostic::error(
            codes::INPUT_TOO_LARGE,
            format!("源文本长度 {units} 个 UTF-16 码元超过 2 MiB（{MAX_SOURCE_UTF16_UNITS}）上限"),
        ))
    } else {
        Ok(())
    }
}

/// `ansi_fallback`：无 BOM 且严格 UTF-8 解码失败时使用的系统 ANSI 编码（由 `app-service`/`win-platform`
/// 读取 `GetACP` 后映射到 `encoding_rs::Encoding` 传入）。传 `None` 时非 UTF-8 直接报 `INPUT_ENCODING_INVALID`。
pub fn decode_source_bytes(
    bytes: &[u8],
    ansi_fallback: Option<&'static Encoding>,
) -> Result<DecodedSource, Diagnostic> {
    check_source_bytes_size(bytes.len())?;
    decode_source_bytes_inner(bytes, ansi_fallback)
}

/// 与 `decode_source_bytes` 相同，但允许调用方指定独立字节上限（如 XMBC 配置导入 10 MiB，
/// 与源码 2 MiB 上限分开）。超过 `max_bytes` 时返回 `INPUT_TOO_LARGE` 诊断，由调用方转换为专用错误码。
pub fn decode_source_bytes_with_limit(
    bytes: &[u8],
    ansi_fallback: Option<&'static Encoding>,
    max_bytes: usize,
) -> Result<DecodedSource, Diagnostic> {
    if bytes.len() > max_bytes {
        return Err(Diagnostic::error(
            codes::INPUT_TOO_LARGE,
            format!("文件大小 {} 字节超过上限 {max_bytes} 字节", bytes.len()),
        ));
    }
    decode_source_bytes_inner(bytes, ansi_fallback)
}

fn decode_source_bytes_inner(
    bytes: &[u8],
    ansi_fallback: Option<&'static Encoding>,
) -> Result<DecodedSource, Diagnostic> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return match std::str::from_utf8(rest) {
            Ok(s) => Ok(DecodedSource {
                text: s.to_owned(),
                encoding_label: "utf-8-bom".to_string(),
                diagnostics: Vec::new(),
            }),
            Err(e) => Err(Diagnostic::error(
                codes::INPUT_ENCODING_INVALID,
                format!("文件声明 UTF-8 BOM 但内容不是合法 UTF-8：{e}"),
            )),
        };
    }

    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let text = decode_utf16_strict(rest, true)?;
        return Ok(DecodedSource {
            text,
            encoding_label: "utf-16-le".to_string(),
            diagnostics: Vec::new(),
        });
    }

    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let text = decode_utf16_strict(rest, false)?;
        return Ok(DecodedSource {
            text,
            encoding_label: "utf-16-be".to_string(),
            diagnostics: Vec::new(),
        });
    }

    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok(DecodedSource {
            text: s.to_owned(),
            encoding_label: "utf-8".to_string(),
            diagnostics: Vec::new(),
        });
    }

    if let Some(enc) = ansi_fallback {
        let (decoded, _, had_errors) = enc.decode(bytes);
        if had_errors {
            return Err(Diagnostic::error(
                codes::INPUT_ENCODING_INVALID,
                format!("按系统 ANSI 编码 {} 解码存在非法字节序列", enc.name()),
            ));
        }
        let warning = Diagnostic::warning(
            codes::INPUT_ENCODING_ANSI_FALLBACK,
            format!(
                "文本非 UTF-8/UTF-16 编码，已按 Windows 系统 ANSI 代码页（{}）转换为 Unicode",
                enc.name()
            ),
        );
        return Ok(DecodedSource {
            text: decoded.into_owned(),
            encoding_label: format!("ansi-{}", enc.name()),
            diagnostics: vec![warning],
        });
    }

    Err(Diagnostic::error(
        codes::INPUT_ENCODING_INVALID,
        "文本无 BOM 且不是合法 UTF-8，无法确定编码",
    ))
}

fn decode_utf16_strict(body: &[u8], little_endian: bool) -> Result<String, Diagnostic> {
    if !body.len().is_multiple_of(2) {
        return Err(Diagnostic::error(
            codes::INPUT_ENCODING_INVALID,
            "UTF-16 文件有效载荷字节数为奇数，编码损坏",
        ));
    }
    let mut units = Vec::with_capacity(body.len() / 2);
    for pair in body.as_chunks::<2>().0 {
        let unit = if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        };
        units.push(unit);
    }
    String::from_utf16(&units).map_err(|e| {
        Diagnostic::error(
            codes::INPUT_ENCODING_INVALID,
            format!("UTF-16 含未配对代理项，解码失败：{e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_supported_encodings_decode_exactly() {
        let text = "{CTRL}C中文";
        let utf8 = text.as_bytes().to_vec();
        assert_eq!(decode_source_bytes(&utf8, None).unwrap().text, text);

        let mut bom8 = vec![0xEF, 0xBB, 0xBF];
        bom8.extend_from_slice(&utf8);
        assert_eq!(
            decode_source_bytes(&bom8, None).unwrap().encoding_label,
            "utf-8-bom"
        );

        let mut le = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            le.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_source_bytes(&le, None).unwrap().text, text);

        let mut be = vec![0xFE, 0xFF];
        for u in text.encode_utf16() {
            be.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(decode_source_bytes(&be, None).unwrap().text, text);
    }

    #[test]
    fn ansi_fallback_and_invalid_sequences() {
        // CP1252 的 0xE9 = é（非 UTF-8）
        let bytes = b"caf\xE9";
        assert!(decode_source_bytes(bytes, None).is_err());
        let dec = decode_source_bytes(bytes, Some(encoding_rs::WINDOWS_1252)).unwrap();
        assert_eq!(dec.text, "café");
        assert_eq!(dec.diagnostics.len(), 1);
        assert_eq!(dec.diagnostics[0].code, codes::INPUT_ENCODING_ANSI_FALLBACK);

        // 显式 UTF-8 BOM 但坏字节 -> 报错不替换
        let mut bad_bom = vec![0xEF, 0xBB, 0xBF, 0xFF];
        assert_eq!(
            decode_source_bytes(&bad_bom, Some(encoding_rs::WINDOWS_1252))
                .unwrap_err()
                .code,
            codes::INPUT_ENCODING_INVALID
        );
        bad_bom.clear();

        // UTF-16 奇数长度报错
        let odd_le = [0xFF, 0xFE, 0x41];
        assert_eq!(
            decode_source_bytes(&odd_le, None).unwrap_err().code,
            codes::INPUT_ENCODING_INVALID
        );

        // 超 2 MiB
        let big = vec![0u8; MAX_SOURCE_BYTES + 1];
        assert_eq!(
            decode_source_bytes(&big, None).unwrap_err().code,
            codes::INPUT_TOO_LARGE
        );
    }
}
