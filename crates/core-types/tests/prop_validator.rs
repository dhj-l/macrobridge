//! `ProgramValidator` 属性测试（proptest 随机参数，不 panic、判定与规格一致）。

use core_types::{IrNode, IrProgram, KeyRef, ProgramValidator};
use proptest::prelude::*;

proptest! {
    #[test]
    fn random_delay_bounds_match_spec(min_ms in 0u32..700_000, max_ms in 0u32..700_000) {
        let p = IrProgram::sequence(vec![IrNode::RandomDelayMs { min_ms, max_ms }]);
        let expect_ok = min_ms <= max_ms && max_ms <= 600_000;
        prop_assert_eq!(ProgramValidator::validate(&p).is_ok(), expect_ok);
    }

    #[test]
    fn nested_repeat_budget_never_overflows(counts in prop::collection::vec(0u32..120_000, 1..12)) {
        let mut node = IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: None,
        };
        for c in &counts {
            node = IrNode::RepeatTimes {
                count: *c,
                steps: vec![node],
            };
        }
        let p = IrProgram::new(node);
        // 只要求：不 panic、必定返回确定性结果
        let r1 = ProgramValidator::validate(&p);
        let r2 = ProgramValidator::validate(&p);
        prop_assert_eq!(r1.is_ok(), r2.is_ok());
    }
}
