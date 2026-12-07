// 责任: 断言通道门控与写源库判据的对外语义（菜单项 / 状态栏文案 / 语句放行）。
//
// 只测 services 这一层：通道能力的枚举本身在 model（`editor_model::channel` 已有自己的 3 条测试）。

use editor_model::channel::ExecChannel;
use rds_editor_services::sql::channel::{
    menu_items, refresh_item_label, stale_notice, statement_allowed, status_text,
    writes_source_object, ChannelAvailability, ChannelAvailabilitySet,
};

#[test]
fn source_channel_is_the_only_writable_one() {
    assert!(ExecChannel::Source.allows_source_writes());
    assert!(!ExecChannel::Accelerated.allows_source_writes());
    assert!(!ExecChannel::Federated.allows_source_writes());

    // 源库档上一切语句都放行（包括写）
    for sql in ["SELECT 1", "INSERT INTO t VALUES (1)", "DROP TABLE t"] {
        assert!(statement_allowed(ExecChannel::Source, sql).is_ok(), "{sql}");
    }
}

#[test]
fn writes_are_detected_as_source_object_operations() {
    assert!(writes_source_object("INSERT INTO t (a) VALUES (1)"));
    assert!(writes_source_object("UPDATE t SET a = 1"));
    assert!(writes_source_object("DELETE FROM t WHERE id = 1"));
    assert!(writes_source_object("CREATE TABLE t (a INT)"));
    assert!(!writes_source_object("SELECT * FROM t"));
    // 认不出就放行：拒绝是驱动的活，编辑器不替它猜
    assert!(!writes_source_object(""));
    assert!(!writes_source_object("-- 只有注释"));
}

#[test]
fn local_channels_refuse_writes_with_the_channel_specific_reason() {
    for channel in [ExecChannel::Accelerated, ExecChannel::Federated] {
        let reason = statement_allowed(channel, "INSERT INTO t VALUES (1)").unwrap_err();
        assert_eq!(reason, channel.write_refusal_reason());
        assert!(reason.contains(channel.label()));

        // 读语句照常放行
        assert!(statement_allowed(channel, "SELECT * FROM t").is_ok());
    }
}

#[test]
fn unconnected_source_stays_selectable_with_a_hint() {
    let availability = ChannelAvailabilitySet::blocked("尚未接入");
    let items = menu_items(ExecChannel::Source, false, &availability);

    assert_eq!(items.len(), 3);
    let source = &items[0];
    assert_eq!(source.channel, ExecChannel::Source);
    assert!(source.available, "源库档永远可切（否则用户被锁在联邦里）");
    // 提示走 `reason`（菜单里靠置灰表达），文案只有档名——否则下拉里会拖着整句说明
    assert_eq!(source.label, ExecChannel::Source.label());
    assert!(
        source.reason.as_deref().unwrap_or_default().contains("连接未建立"),
        "{:?}",
        source.reason
    );
    assert!(source.current);
    assert!(!items[1].current && !items[2].current);

    // 未接入的两档：置灰且把原因放在 `reason`
    for item in &items[1..] {
        assert!(!item.available);
        assert_eq!(item.label, item.channel.label());
        assert!(
            item.reason.as_deref().unwrap_or_default().contains("尚未接入"),
            "{:?}",
            item.reason
        );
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
    assert_eq!(status_text(ExecChannel::Accelerated), "通道 本地加速（源库只读）");
    assert_eq!(status_text(ExecChannel::Federated), "通道 联邦（源库只读）");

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
