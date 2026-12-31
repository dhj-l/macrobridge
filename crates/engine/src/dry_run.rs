use std::time::Instant;

use core_types::{
    DryRunActionDto, DryRunTraceDto, IrProgram, LaunchStyle, MAX_DRY_RUN_TRACE_ITEMS,
};

use crate::interpreter::{frames_for_root, step_work_unit, StepPause};
use crate::ledger::Ledger;
use crate::prng::SplitMix64;

const DRY_RUN_PRNG_SEED: u64 = 0x4D42_4452_595F_0001;
/// 防恶意未校验输入的安全硬上限：即使 type_text 等叶子展开成大量动作也不会无限推演。
const HARD_ACTION_LIMIT: u64 = 1_100_000;
const HARD_STEP_LIMIT: u64 = 2_000_000;

/// 纯虚拟时钟 Dry Run 推演：绝不调用 `InputSink` / `SendInput`，绝不 `thread::sleep`。
pub fn dry_run(program: &IrProgram, skip_delays: bool, click_hold_ms: u32) -> DryRunTraceDto {
    let wall_start = Instant::now();
    let mut frames = frames_for_root(&program.root);
    let mut ledger = Ledger::default();
    let mut rng = SplitMix64::new(DRY_RUN_PRNG_SEED);
    let mut rand_range = |min: u32, max: u32| rng.range_inclusive(min, max);

    let mut virtual_ms: u64 = 0;
    let mut display_ms: u64 = 0;
    let mut action_count: u64 = 0;
    let mut step_calls: u64 = 0;
    let mut actions = Vec::new();
    let mut completed = false;
    let mut limit_reason: Option<&str> = None;
    let mut launch_app_count: u64 = 0;

    loop {
        if action_count >= HARD_ACTION_LIMIT {
            limit_reason = Some("达到 Dry Run 动作模拟硬上限（1,100,000 条），提前停止推演");
            break;
        }
        if step_calls >= HARD_STEP_LIMIT {
            limit_reason = Some("达到 Dry Run 指令步数硬上限，提前停止推演");
            break;
        }
        step_calls = step_calls.saturating_add(1);
        let mut batch = Vec::new();
        let mut step_count = 0u64;
        let mut on_launch = |_path: &str, _style: LaunchStyle| {
            launch_app_count = launch_app_count.saturating_add(1);
        };
        let (pause, _consumed) = step_work_unit(
            &program.root,
            &mut frames,
            &mut ledger,
            &mut batch,
            &mut step_count,
            click_hold_ms,
            &mut rand_range,
            &mut on_launch,
        );

        for action in batch {
            let next_seq = action_count;
            action_count = action_count.saturating_add(1);
            if actions.len() < MAX_DRY_RUN_TRACE_ITEMS {
                actions.push(DryRunActionDto {
                    sequence: next_seq.min(u64::from(u32::MAX)) as u32,
                    time_ms: display_ms,
                    virtual_time_ms: virtual_ms,
                    summary: action.label_zh(),
                    action,
                });
            }
        }

        match pause {
            StepPause::BodyFinished => {
                completed = true;
                break;
            }
            StepPause::SleepMs(ms) => {
                let delta_ms = u64::from(ms);
                virtual_ms = virtual_ms.saturating_add(delta_ms);
                if !skip_delays {
                    display_ms = display_ms.saturating_add(delta_ms);
                }
            }
            StepPause::YieldNow => {}
            StepPause::SliceBudget | StepPause::None => {}
        }
    }

    let virtual_duration_ms = virtual_ms;
    // skip_delays=true 时所有 Delay 压缩为 0 展示偏移，因此 display_ms 恒等于最后一条动作的展示 time_ms；
    // skip_delays=false 时 display_ms 与 virtual_ms 同步累加全部延迟，恒有 display_duration_ms == virtual_duration_ms。
    let display_duration_ms = display_ms;
    let truncated = action_count > actions.len() as u64;

    let mut notes = vec![
        "Dry Run 为纯虚拟时钟推演，未调用任何真实 InputSink / SendInput，也未执行线程睡眠".to_string(),
        if skip_delays {
            format!(
                "skipDelays=true：Delay/随机延迟与单击保持间隔仅累计到 virtual_time_ms（共 {virtual_duration_ms}ms），展示时间轴 time_ms 不推进延迟偏移（time_ms=0，display_duration_ms={display_duration_ms}ms）"
            )
        } else {
            "skipDelays=false：time_ms 与 virtual_time_ms 完全一致，display_duration_ms 等于包含全部延迟的 virtual_duration_ms"
                .to_string()
        },
        format!("random_delay_ms 使用固定确定性种子 {DRY_RUN_PRNG_SEED} 在闭区间 [minMs, maxMs] 取值"),
        "text 输入按字符拆分为 TypeChar，摘要仅展示字符码点 label_zh()，不包含 type_text 明文字符串".to_string(),
    ];
    if launch_app_count > 0 {
        notes.push(format!(
            "Dry Run 绝不启动外部程序：launch_app 节点仅计数占位（共 {launch_app_count} 次），未调用任何 OS API"
        ));
    }
    if let Some(reason) = limit_reason {
        notes.push(reason.to_string());
    }
    if truncated {
        notes.push(format!(
            "动作明细仅保留前 {MAX_DRY_RUN_TRACE_ITEMS} 条，action_count={action_count} 为实际模拟动作总数"
        ));
    }
    if !ledger.is_empty() && completed {
        notes.push(format!(
            "推演结束时宏正文仍持有 {} 项未显式松开的输入（运行时 onPress 模式会自动兜底释放）",
            ledger.entries.len()
        ));
    }

    DryRunTraceDto {
        // macro_id 留空字符串：app-service 在调用后覆盖为真实宏 ID。
        macro_id: String::new(),
        skip_delays,
        completed,
        truncated,
        virtual_duration_ms,
        display_duration_ms,
        elapsed_wall_micros: wall_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
        action_count,
        actions,
        notes,
    }
}
