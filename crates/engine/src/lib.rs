//! IR 解释器、调度器与四种播放模式状态机（PRD 6.2 / 10 / 12）。
//!
//! 依赖约束（PRD 6.2）：本 crate 运行时依赖只有 `core-types`。
//! 时钟与输入后端一律通过 `core_types::Clock` / `core_types::InputSink` Trait 注入；
//! 禁止直接调用 `SendInput`、禁止直接调用 `std::thread::sleep`、禁止在热路径 `unwrap`/`expect`/`panic`。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod test_support;

mod dry_run;
mod engine;
mod fixture_runner;
mod interpreter;
mod ledger;
mod prng;

pub use crate::dry_run::dry_run;
pub use crate::engine::EngineCore;
pub use crate::fixture_runner::run_fixture_scenario;
