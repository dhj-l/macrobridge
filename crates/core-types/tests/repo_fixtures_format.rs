//! 验证仓库内 `fixtures/` 种子文件完全符合阶段 0 冻结的 Fixture 与配置 Schema。

use std::fs;
use std::path::PathBuf;

use core_types::error_codes as codes;
use core_types::fixtures::{EngineScenario, GhubLuaFixtureCase, XmbcFixtureCase};
use core_types::AppConfig;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures")
}

#[test]
fn all_seed_fixtures_deserialize_strictly() {
    let base = fixtures_dir();

    let xmbc: Vec<XmbcFixtureCase> = serde_json::from_str(
        &fs::read_to_string(base.join("xmbc/cases.json")).expect("read xmbc cases"),
    )
    .expect("xmbc cases format");
    assert!(xmbc.len() >= 6);

    let lua: Vec<GhubLuaFixtureCase> = serde_json::from_str(
        &fs::read_to_string(base.join("ghub-lua/cases.json")).expect("read lua cases"),
    )
    .expect("lua cases format");
    assert!(lua.len() >= 4);

    let engine: Vec<EngineScenario> = serde_json::from_str(
        &fs::read_to_string(base.join("engine/scenarios.json")).expect("read engine scenarios"),
    )
    .expect("engine scenarios format");
    assert!(engine.len() >= 2);

    let valid_cfg: AppConfig = serde_json::from_str(
        &fs::read_to_string(base.join("config/v1-valid.json")).expect("read v1-valid"),
    )
    .expect("v1-valid config schema");
    assert!(
        valid_cfg.validate(true).is_empty(),
        "v1-valid must pass validation"
    );

    let future_cfg: AppConfig = serde_json::from_str(
        &fs::read_to_string(base.join("config/future-schema.json")).expect("read future-schema"),
    )
    .expect("future-schema structurally valid");
    let errs = future_cfg.validate(true);
    assert!(errs.iter().any(|d| d.code == codes::CONFIG_VERSION_TOO_NEW));

    let corrupt_raw =
        fs::read_to_string(base.join("config/corrupt-truncated.json")).expect("read corrupt");
    assert!(serde_json::from_str::<AppConfig>(&corrupt_raw).is_err());
}
