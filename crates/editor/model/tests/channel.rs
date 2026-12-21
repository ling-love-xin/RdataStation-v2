// 责任: 执行通道三档的能力边界（写源库 / 事务 / 本机跑）与短码往返。

use rds_editor_model::channel::ExecChannel;

#[test]
fn capabilities_match_the_prototype() {
    assert!(ExecChannel::Source.allows_source_writes());
    assert!(ExecChannel::Source.allows_transactions());
    assert!(!ExecChannel::Source.runs_locally());
    for channel in [ExecChannel::Accelerated, ExecChannel::Federated] {
        assert!(!channel.allows_source_writes(), "{} 不能写源库", channel.label());
        assert!(!channel.allows_transactions());
        assert!(channel.runs_locally(), "这两档的语句在 DuckDB 上跑");
    }
}

#[test]
fn codes_round_trip_and_unknown_falls_back_to_source() {
    for channel in ExecChannel::ALL {
        assert_eq!(ExecChannel::from_code(channel.code()), channel);
    }
    assert_eq!(ExecChannel::from_code("nonsense"), ExecChannel::Source);
}

/// 【S10】标签只看来源二值：源库 / 分析；三档名字（`badge`）仍归通道自己
#[test]
fn origin_is_the_two_value_projection_and_badge_keeps_the_three_tiers() {
    assert_eq!(ExecChannel::Source.origin(), "源库");
    for channel in [ExecChannel::Accelerated, ExecChannel::Federated] {
        assert_eq!(channel.origin(), "分析", "{} 跑在本机 DuckDB", channel.label());
    }
    assert_eq!(ExecChannel::Source.badge(), "源库");
    assert_eq!(ExecChannel::Accelerated.badge(), "加速");
    assert_eq!(ExecChannel::Federated.badge(), "联邦");
}

#[test]
fn write_refusal_names_the_channel_and_the_way_out() {
    let reason = ExecChannel::Federated.write_refusal_reason();
    assert!(reason.contains("联邦"), "{reason}");
    assert!(reason.contains("不能写源库"), "{reason}");
    assert!(reason.contains("请切回源库"), "{reason}");
    // 不写"只读挂载"：Oracle 这类扫描器不支持的连接是会话层拒，文案不能说得比实现更具体
    assert!(!reason.contains("挂载"), "{reason}");
}
