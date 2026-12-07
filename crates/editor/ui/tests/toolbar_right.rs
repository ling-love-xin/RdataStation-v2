// 责任: 工具栏右对齐簇内容模型的行为合同——三格各自何时出现、文案取自哪个事实、只读提示两种态。
//
// 全部是纯函数断言（`chrome::toolbar_right::build` 不碰窗口、不碰 `Button`），
// 窗口级的"真画出来了没有"由 `tests/panel_view.rs` 的 `the_toolbar_right_cluster_...` 负责。

use editor_model::channel::ExecChannel;
use editor_model::ids::{ConnRef, KernelRef};
use editor_model::readonly::ReadOnly;
use editor_model::session::{ExecTarget, RunSpec};
use rds_editor_ui::chrome::toolbar_right::{self, ChannelOption};
use rds_editor_ui::chrome::ExecCandidate;

#[test]
fn no_binding_hides_the_channel_but_still_offers_the_connection_slot() {
    // 未绑定：通道不谈（"在哪跑"无从谈起），连接格反而**必须还在**——
    // 它是这份文档就地绑定的唯一入口（启动那份空白 SQL、没选连接的新建查询、直接开的 .sql 都属这档）
    let cluster = toolbar_right::build(
        None,
        Some(ExecChannel::Source),
        Some("sales"),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert!(cluster.channel().is_none(), "没有执行器就不谈在哪跑");
    assert!(!cluster.connection_bound(), "未绑定就该说自己未绑定");
    assert_eq!(cluster.connection().text(), "选择连接");
    assert_eq!(
        cluster.connection().tooltip(),
        "未绑定执行器：点这里选一条连接"
    );
    assert!(!cluster.user_lock());
    assert!(!cluster.locked(), "全部放行时不按下");
    assert!(
        cluster.lock_clickable(),
        "未绑定不影响只读开关（它只看那四维）"
    );
    assert_eq!(cluster.lock_tooltip(), "编辑（点击切换为只读）");
}

#[test]
fn an_unbound_session_can_open_the_picker_from_the_connection_slot() {
    // 未绑定时没有"当前这一条"，所以只要有一条可用连接就点得开；选中即走 `session.bind`
    let candidates = vec![
        ExecCandidate::for_connection("conn-1", "销售库", true),
        ExecCandidate::for_connection("conn-2", "供应库", false),
    ];
    let live =
        toolbar_right::build(None, None, None, ReadOnly::NONE, Vec::new()).with_executor(&candidates, None);
    assert!(live.connection_switchable(), "有一条可用就得能点开");
    let model = live.executor().expect("候选已推");
    assert!(
        model.bound().is_none(),
        "未绑定时不该有任何一行被标成勾选态"
    );
    assert_eq!(model.rows()[0].label, "销售库", "可用行排在置灰行前面");

    let dead = toolbar_right::build(None, None, None, ReadOnly::NONE, Vec::new()).with_executor(
        &[ExecCandidate::for_connection("conn-2", "供应库", false)],
        None,
    );
    assert!(!dead.connection_switchable(), "全离线时不做下拉");
    assert_eq!(dead.connection().text(), "选择连接");
}

#[test]
fn a_bound_connection_names_itself_and_appends_the_schema_when_bound() {
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));

    let bare = toolbar_right::build(Some(&target), Some(ExecChannel::Source), None, ReadOnly::NONE, Vec::new());
    assert_eq!(bare.channel().expect("通道格").text(), "源库");
    assert_eq!(
        bare.channel().expect("通道格").tooltip(),
        "执行通道：源库",
        "提示要说清这格是通道"
    );
    // 连接槽用的是 `ExecTarget::label()` 的原文：不编连接显示名
    assert_eq!(bare.connection().text(), "连接 conn-1");
    assert_eq!(
        bare.connection().tooltip(),
        "当前连接：连接 conn-1"
    );

    let bound = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Federated),
        Some("sales"),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(bound.channel().expect("通道格").text(), "联邦", "通道跟着事实走");
    assert_eq!(
        bound.connection().text(),
        "连接 conn-1 · sales",
        "绑了 schema 就拼在后面（与状态栏同一口径）"
    );
}

#[test]
fn a_process_or_kernel_target_uses_its_own_label() {
    let process = ExecTarget::Process(RunSpec::new("python"));
    let cluster = toolbar_right::build(
        Some(&process),
        None,
        None,
        ReadOnly::NONE.with_user(true),
        Vec::new(),
    );
    assert!(cluster.channel().is_none(), "没给通道就不摆通道格");
    assert_eq!(cluster.connection().text(), "python");
    assert!(cluster.user_lock());
    assert!(cluster.locked(), "用户手动只读也算锁着");
    assert!(cluster.lock_clickable(), "只有 user 一维时可点（点它自己解开）");
    assert_eq!(cluster.lock_tooltip(), "只读（点击切回编辑）");

    let kernel = ExecTarget::Kernel(KernelRef::new("k-7"));
    let cluster = toolbar_right::build(Some(&kernel), Some(ExecChannel::Source), None, ReadOnly::NONE, Vec::new());
    assert_eq!(cluster.connection().text(), "内核 k-7");
}

#[test]
fn a_lock_owned_by_another_dimension_makes_the_toggle_unclickable() {
    // 项目锁 / 过大 / 查看态 / 连接任一维锁着：点这个开关解不了锁，必须置灰并说明原因
    for lock in [
        ReadOnly::NONE.with_project(true),
        ReadOnly::NONE.with_view_only(true),
        ReadOnly::from_tier(editor_model::limits::FileTier::Huge),
        ReadOnly::NONE.with_connection(true),
    ] {
        let cluster = toolbar_right::build(None, None, None, lock, Vec::new());
        assert!(cluster.locked(), "任一维锁着 → 按下：{lock:?}");
        assert!(!cluster.lock_clickable(), "用户维没锁时点它无效：{lock:?}");
        assert!(
            cluster.lock_tooltip().contains("无法切换"),
            "tooltip 要说清是文档状态锁定：{}",
            cluster.lock_tooltip()
        );
    }
}

#[test]
fn a_blank_schema_is_not_rendered_as_a_binding() {    // 上游 `with_schema` 已把空白串归一成 `None`；纯函数层也自护，
    // 免得出现 `连接 conn-1 · ` 这种尾巴
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));
    for blank in [Some(""), Some("   ")] {
        let cluster = toolbar_right::build(
            Some(&target),
            Some(ExecChannel::Source),
            blank,
            ReadOnly::NONE,
            Vec::new(),
        );
        assert_eq!(cluster.connection().text(), "连接 conn-1");
    }
}
/// C1：通道格从"只显示"升级成下拉——可选项由宿主推来，全灰时退回纯显示
#[test]
fn the_channel_slot_becomes_a_dropdown_only_when_something_is_reachable() {
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));
    let options = vec![
        ChannelOption {
            label: "源库".to_string(),
            channel: ExecChannel::Source,
            available: true,
        },
        ChannelOption {
            label: "本地加速（尚未接入）".to_string(),
            channel: ExecChannel::Accelerated,
            available: false,
        },
        ChannelOption {
            label: "联邦（尚未接入）".to_string(),
            channel: ExecChannel::Federated,
            available: false,
        },
    ];
    let live = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        ReadOnly::NONE,
        options.clone(),
    );
    assert_eq!(live.channel_menu().len(), 3, "三项都摆出来（不可用的置灰，不是藏起来）");
    assert!(live.channel_switchable(), "源库可切 → 这一格能点开");
    assert!(!live.channel_menu()[1].available, "加速档没有后端，必须置灰");
    assert!(
        live.channel_menu()[1].label.contains("尚未接入"),
        "置灰项要把原因写进行尾：{}",
        live.channel_menu()[1].label
    );

    let dead_options: Vec<ChannelOption> = options
        .into_iter()
        .map(|option| ChannelOption {
            available: false,
            ..option
        })
        .collect();
    let dead = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        ReadOnly::NONE,
        dead_options,
    );
    assert!(
        !dead.channel_switchable(),
        "全是灰项时不当下拉（弹一个只有灰条的菜单比不弹更糟）"
    );

    let detached = toolbar_right::build(
        None,
        Some(ExecChannel::Source),
        None,
        ReadOnly::NONE,
        vec![ChannelOption {
            label: "源库".to_string(),
            channel: ExecChannel::Source,
            available: true,
        }],
    );
    assert!(detached.channel().is_none(), "没有执行器就不摆通道格");
    assert!(detached.channel_menu().is_empty(), "没有执行器时菜单也一并丢掉");
}

#[test]
fn connection_slot_opens_only_when_there_is_something_to_switch_to() {
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));
    let candidates = vec![
        ExecCandidate::for_connection("conn-1", "销售库", true),
        ExecCandidate::for_connection("conn-2", "供应库", true),
        ExecCandidate::for_connection("conn-3", "离线库", false),
    ];
    let cluster = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(&candidates, Some("conn-1"));
    assert!(cluster.connection_switchable(), "还有另一条可用连接 → 能点开");
    let model = cluster.executor().expect("候选已推");
    assert_eq!(
        model.bound().map(|row| row.label.as_str()),
        Some("销售库"),
        "按连接 id 认回当前绑定（显示名与 ExecTarget::label() 不一致也认得对）"
    );
    assert_eq!(
        model.rows().iter().filter(|row| row.bound).count(),
        1,
        "一份绑定只标一行"
    );
    assert!(
        !model.rows().iter().find(|row| row.label == "离线库").unwrap().available,
        "未连接的候选置灰"
    );

    let solo = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(&[ExecCandidate::for_connection("conn-1", "销售库", true)], Some("conn-1"));
    assert!(
        !solo.connection_switchable(),
        "只剩当前这一条时不做下拉（点了没有落点）"
    );

    let bare = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        ReadOnly::NONE,
        Vec::new(),
    );
    assert!(bare.executor().is_none(), "宿主没推候选时连接格只显示");
    assert!(!bare.connection_switchable());
}