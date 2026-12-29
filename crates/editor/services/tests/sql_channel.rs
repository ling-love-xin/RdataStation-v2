// 责任: 断言通道可用性展示的对外语义（菜单项 / 状态栏文案）。
//
// 只测 services 这一层：通道能力的枚举本身在 model（`editor_model::channel` 已有自己的测试）。
// SQL 语句不做类型前置拦截，因此这里不再有放行/拒绝用例。

use editor_model::channel::ExecChannel;
use rds_editor_services::sql::channel::{
    ChannelAvailability, ChannelAvailabilitySet, menu_items, refresh_item_label, stale_notice,
    status_text,
};

#[test]
fn unconnected_source_stays_selectable_with_a_bare_label() {
    let availability = ChannelAvailabilitySet::blocked("尚未接入");
    let items = menu_items(ExecChannel::Source, false, &availability);

    assert_eq!(items.len(), 3);
    let source = &items[0];
    assert_eq!(source.channel, ExecChannel::Source);
    assert!(source.available, "源库档永远可切（否则用户被锁在联邦里）");
    // 菜单文案只有档名——原因不进下拉（用户裁决；`PopupMenuItem` 也没有悬停位承载）
    assert_eq!(source.label, ExecChannel::Source.label());
    assert!(source.current);
    assert!(!items[1].current && !items[2].current);

    // 未接入的两档：置灰（可用性只走 `available`），原因留给 tooltip 而不是菜单行
    assert!(items[1].reason.is_some());
    assert!(items[2].reason.is_some());
    for item in &items[1..] {
        assert!(!item.available);
        assert_eq!(item.label, item.channel.label());
    }
}

#[test]
fn channels_become_selectable_once_wired() {
    let availability = ChannelAvailabilitySet {
        accelerated: ChannelAvailability::ok(),
        federated: ChannelAvailability::ok(),
    };
    let items = menu_items(ExecChannel::Federated, true, &availability);

    assert!(items.iter().all(|item| item.available));
    assert!(items[2].current);
    // 连接已建立时源库项不再缀提示
    assert_eq!(items[0].label, ExecChannel::Source.label());
}

#[test]
fn status_and_stale_texts_keep_the_readonly_boundary() {
    assert_eq!(status_text(ExecChannel::Source), "通道 源库");
    assert_eq!(
        status_text(ExecChannel::Accelerated),
        "通道 本地加速（外部源只读）"
    );
    assert_eq!(
        status_text(ExecChannel::Federated),
        "通道 联邦（外部源只读）"
    );

    let notice = stale_notice(ExecChannel::Federated, ExecChannel::Source);
    assert!(notice.contains("联邦"));
    assert!(notice.contains("源库"));
}

#[test]
fn refresh_item_only_exists_on_local_channels() {
    assert!(refresh_item_label(ExecChannel::Source).is_none());
    assert_eq!(
        refresh_item_label(ExecChannel::Accelerated),
        Some("重新挂载源库（刷新表清单）")
    );
    assert_eq!(
        refresh_item_label(ExecChannel::Federated),
        Some("重新挂载源库（刷新表清单）")
    );
}
