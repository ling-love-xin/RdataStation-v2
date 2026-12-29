// 责任: editor-model 的 L1 单测（文件档位边界与逐能力降级表）。

use rds_editor_model::limits::{CapabilityPlan, FileTier, HUGE_FILE_BYTES, LARGE_FILE_BYTES};

#[test]
fn tier_boundaries_are_inclusive_on_the_lower_end() {
    assert_eq!(FileTier::for_size(0), FileTier::Normal);
    assert_eq!(FileTier::for_size(LARGE_FILE_BYTES - 1), FileTier::Normal);
    assert_eq!(
        FileTier::for_size(LARGE_FILE_BYTES),
        FileTier::Large,
        "正好 50 MiB 就降档"
    );
    assert_eq!(FileTier::for_size(HUGE_FILE_BYTES - 1), FileTier::Large);
    assert_eq!(
        FileTier::for_size(HUGE_FILE_BYTES),
        FileTier::Huge,
        "正好 200 MiB 就只读"
    );
    assert_eq!(FileTier::for_size(u64::MAX), FileTier::Huge);
}

#[test]
fn thresholds_are_the_documented_values() {
    assert_eq!(LARGE_FILE_BYTES, 50 * 1024 * 1024);
    assert_eq!(HUGE_FILE_BYTES, 200 * 1024 * 1024);
}

#[test]
fn normal_keeps_every_capability() {
    let plan = FileTier::Normal.plan();
    assert!(
        plan.highlight && plan.folding && plan.completion && plan.diagnostics && plan.statements
    );
    assert!(!plan.is_none());
}

#[test]
fn large_only_turns_off_the_per_keystroke_capabilities() {
    let plan = FileTier::Large.plan();
    assert!(plan.highlight, "看还是要看得清");
    assert!(plan.statements, "数语句很便宜");
    assert!(!plan.folding, "折叠每键全扫");
    assert!(!plan.completion, "补全要问目录");
    assert!(!plan.diagnostics);
    assert!(!plan.is_none());
}

#[test]
fn huge_turns_everything_off_and_opens_read_only() {
    let plan = FileTier::Huge.plan();
    assert!(plan.is_none(), "内容没进会话，一个能力都不开");
    assert!(FileTier::Huge.read_only());
    assert!(FileTier::Huge.needs_notice(), "只读原因必须说出来");
    assert!(!FileTier::Normal.read_only());
    assert!(!FileTier::Large.read_only());
    assert!(!FileTier::Large.needs_notice());
}

#[test]
fn notices_name_the_degradation_that_actually_happens() {
    // 文案只能承诺本版真实关掉的那件事：`Large` 关的是打字期诊断；
    // 写"已关闭补全"就是假话（补全在新栈还没有消费点）
    assert_eq!(FileTier::Normal.notice(), None, "常规文件不必多说一句");
    let large = FileTier::Large.notice().expect("大文件有话要说");
    assert!(large.contains("诊断"), "大文件关的是诊断：{large}");
    assert!(
        !large.contains("补全"),
        "补全本版没有消费点，不能写进去：{large}"
    );

    let huge = FileTier::Huge.notice().expect("超大文件必须解释");
    assert!(
        huge.contains("未加载"),
        "超大文件的第一事实是内容没加载：{huge}"
    );
}

#[test]
fn labels_are_stable_words_for_the_status_bar() {
    assert_eq!(FileTier::Normal.label(), "常规");
    assert_eq!(FileTier::Large.label(), "大文件");
    assert_eq!(FileTier::Huge.label(), "超大文件");
}

#[test]
fn none_plan_is_the_off_switch_and_the_default() {
    assert!(CapabilityPlan::NONE.is_none());
    assert_eq!(CapabilityPlan::default(), CapabilityPlan::NONE);
}
