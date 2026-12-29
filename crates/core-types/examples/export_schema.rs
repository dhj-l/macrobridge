//! 导出 IPC 契约 JSON Schema（供 `scripts/generate-api.mjs` 与 CI 一致性校验调用）。

use std::io::{self, Write};

fn main() {
    let schema = core_types::ipc::collect_all_schemas();
    let text = match serde_json::to_string_pretty(&schema) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to serialize schema: {e}");
            std::process::exit(1);
        }
    };
    let mut stdout = io::stdout().lock();
    if writeln!(stdout, "{text}").is_err() {
        std::process::exit(1);
    }
}
