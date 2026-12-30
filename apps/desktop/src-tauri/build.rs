fn main() {
    // 清单文件内容变化时强制重跑 build.rs，确保新的 PE 清单被重新嵌入。
    println!("cargo:rerun-if-changed=windows/app.manifest");
    println!("cargo:rerun-if-changed=windows/app.dev.manifest");

    // 正式 Release 构建嵌入 uiAccess="true" 清单（UIAccess 三要素：清单 + 受信任根链签名 + 安全目录）；
    // debug/test 构建嵌入 uiAccess="false" 的开发清单：Windows 实测会拒绝启动未签名或根链未受信任的
    // uiAccess="true" 可执行文件（错误 740），若测试可执行文件也带正式清单，cargo test 将无法运行。
    let manifest = if std::env::var("PROFILE").as_deref() == Ok("release") {
        include_str!("windows/app.manifest")
    } else {
        include_str!("windows/app.dev.manifest")
    };

    let attrs = tauri_build::Attributes::new()
        .windows_attributes(tauri_build::WindowsAttributes::new().app_manifest(manifest));
    tauri_build::try_build(attrs).expect("failed to run tauri-build");
}
