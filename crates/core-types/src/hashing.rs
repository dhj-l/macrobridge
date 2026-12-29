//! 源码规范化与 SHA-256 指纹（PRD 7.1 `sourceHash` 统一计算规则，适配器与存储层共用）。

use std::fmt::Write;

use sha2::{Digest, Sha256};

/// 规范化规则：统一 `\r\n` 与单独 `\r` 为 `\n`，去除文件末尾换行符（不改动普通空格与行首空格）。
pub fn normalize_source_for_hash(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed_end = unified.trim_end_matches('\n');
    trimmed_end.to_string()
}

pub fn source_sha256_hex(text: &str) -> String {
    let normalized = normalize_source_for_hash(text);
    let digest = Sha256::digest(normalized.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_lf_hash_identical() {
        assert_eq!(
            normalize_source_for_hash("{CTRL}C\r\n{CTRL}V\n"),
            normalize_source_for_hash("{CTRL}C\n{CTRL}V")
        );
        assert_eq!(source_sha256_hex("abc\r\n"), source_sha256_hex("abc\n"));
        assert_ne!(source_sha256_hex("abc"), source_sha256_hex(" abc"));
        assert_eq!(source_sha256_hex("").len(), 64);
    }
}
