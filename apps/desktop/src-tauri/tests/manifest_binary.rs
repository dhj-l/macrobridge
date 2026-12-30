//! 验证编译产出的真实 `macrobridge-desktop.exe` PE 清单：
//! - 所有构建都包含 `level="asInvoker"` 与 Common-Controls v6；
//! - 正式 Release 构建额外包含 `uiAccess="true"`（debug/test 构建使用 `uiAccess="false"` 开发清单，
//!   因为 Windows 会拒绝启动未签名/根链未受信任的 uiAccess="true" 可执行文件，错误 740）。
//!
//! Release 产物的 uiAccess="true" 由 `scripts/check-exe-manifest.ps1` 与 `scripts/build-signed-release.ps1` 强制校验。

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn compiled_desktop_binary_embeds_expected_manifest() {
    let exe = env!("CARGO_BIN_EXE_macrobridge-desktop");
    let bytes = std::fs::read(exe).expect("读取编译产出的 macrobridge-desktop 可执行文件失败");
    assert!(
        bytes.len() > 1024 * 1024,
        "可执行文件体积异常：{} 字节",
        bytes.len()
    );

    let mut required: Vec<&[u8]> = vec![
        &b"level=\"asInvoker\""[..],
        &b"Microsoft.Windows.Common-Controls"[..],
    ];
    if cfg!(debug_assertions) {
        required.push(&b"uiAccess=\"false\""[..]);
    } else {
        required.push(&b"uiAccess=\"true\""[..]);
    }
    for needle in required {
        assert!(
            contains(&bytes, needle),
            "二进制 {exe} 中未找到清单片段 {}",
            String::from_utf8_lossy(needle)
        );
    }
    assert!(
        !contains(&bytes, b"requireAdministrator"),
        "日常双击启动不得声明 requireAdministrator"
    );
}
