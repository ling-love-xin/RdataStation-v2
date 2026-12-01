// 责任: 只读锁判据的行为合同——四维独立、只报第一条、徽标必须说清原因。

use rds_editor_model::limits::{FileTier, HUGE_FILE_BYTES};
use rds_editor_model::readonly::{LockCause, ReadOnly};

#[test]
fn nothing_locked_means_editable_and_no_badge() {
    let open = ReadOnly::NONE;
    assert!(!open.locked());
    assert!(open.can_edit());
    assert_eq!(open.first(), None);
    assert_eq!(open.status_text(), None, "可编辑时不摆只读徽标");
}

#[test]
fn each_dimension_locks_on_its_own() {
    let project = ReadOnly::NONE.with_project(true);
    assert!(project.locked() && !project.can_edit());
    assert_eq!(project.first(), Some(LockCause::Project));

    let view_only = ReadOnly::NONE.with_view_only(true);
    assert_eq!(view_only.first(), Some(LockCause::ViewOnly));

    let connection = ReadOnly::NONE.with_connection(true);
    assert_eq!(connection.first(), Some(LockCause::Connection));

    let user = ReadOnly::NONE.with_user(true);
    assert!(user.locked() && !user.can_edit());
    assert_eq!(user.first(), Some(LockCause::User));

    let too_large = ReadOnly::from_tier(FileTier::for_size(HUGE_FILE_BYTES));
    assert!(too_large.locked());
    assert_eq!(too_large.first(), Some(LockCause::TooLarge));
}

#[test]
fn project_outranks_every_other_cause() {
    // 项目锁是用户能自己解开的那一条：它和大文件同时成立时先说项目。
    let both = ReadOnly::from_tier(FileTier::Huge).with_project(true);
    assert_eq!(both.first(), Some(LockCause::Project), "项目优先于超大文件");
    assert_eq!(both.status_text(), Some("只读 · 项目只读模式"));

    let all = ReadOnly::NONE
        .with_project(true)
        .with_view_only(true)
        .with_connection(true);
    assert_eq!(all.first(), Some(LockCause::Project), "全开也只报第一条");
}

#[test]
fn too_large_defers_its_reason_to_the_tier_segment() {
    // 档位段已经写了"超大文件"，徽标不再重复原因
    let huge = ReadOnly::from_tier(FileTier::Huge);
    assert_eq!(huge.status_text(), Some("只读"));
    assert_eq!(LockCause::TooLarge.text(), "超大文件未加载内容");

    let large = ReadOnly::from_tier(FileTier::Large);
    assert!(large.can_edit(), "大文件仍可写，只是关重能力");
    assert_eq!(large.status_text(), None);
}

#[test]
fn badge_names_the_cause_when_nothing_else_can() {
    assert_eq!(
        ReadOnly::NONE.with_view_only(true).status_text(),
        Some("只读 · 查看态文档")
    );
    assert_eq!(
        ReadOnly::NONE.with_connection(true).status_text(),
        Some("只读 · 连接为只读")
    );
    // 用户自己切的开关要说出"是你自己切的"，不能冒充"查看态文档"
    assert_eq!(
        ReadOnly::NONE.with_user(true).status_text(),
        Some("只读 · 手动切换")
    );
}

#[test]
fn user_lock_does_not_impersonate_a_view_only_document() {
    // 两维同时成立时说查看态（文档本身的属性压过用户自己的开关）；
    // 关掉查看态之后，用户那一维必须还在——不能顺手被一起清掉。
    let both = ReadOnly::NONE.with_view_only(true).with_user(true);
    assert_eq!(both.first(), Some(LockCause::ViewOnly));

    let user_only = both.with_view_only(false);
    assert_eq!(user_only.first(), Some(LockCause::User));
    assert!(user_only.user, "关别的维不该动用户开关");
    assert_eq!(user_only.status_text(), Some("只读 · 手动切换"));
}

#[test]
fn cause_texts_are_never_empty() {
    for cause in [
        LockCause::Project,
        LockCause::TooLarge,
        LockCause::ViewOnly,
        LockCause::User,
        LockCause::Connection,
    ] {
        assert!(!cause.text().is_empty(), "原因要给界面展示，不能空");
    }
}

#[test]
fn dimensions_stay_independent() {
    // 关掉一维不该顺手关掉另一维（旧实现把连接只读折进项目锁，就是这里出的错）
    let both = ReadOnly::NONE.with_project(true).with_connection(true);
    let project_only = both.with_connection(false);
    assert_eq!(project_only.first(), Some(LockCause::Project));
    assert!(!project_only.connection);
    assert!(both.connection);
}
