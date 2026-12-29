// 责任: 工具栏右对齐簇内容模型的行为合同——三格各自何时出现、文案取自哪个事实、只读提示两种态。
//
// 全部是纯函数断言（`chrome::toolbar_right::build` 不碰窗口、不碰 `Button`），
// 窗口级的"真画出来了没有"由 `tests/panel_toolbar_chrome.rs` 负责。

use editor_model::channel::ExecChannel;
use editor_model::ids::{ConnRef, KernelRef};
use editor_model::readonly::ReadOnly;
use editor_model::session::{ExecTarget, RunSpec};
use rds_editor_ui::chrome::ExecCandidate;
use rds_editor_ui::chrome::toolbar_right::{self, ChannelOption};

#[test]
fn no_binding_keeps_the_channel_and_still_offers_the_connection_slot() {
    // 未绑定：通道是执行意图，仍要常驻并允许切回源库；连接格也**必须还在**——
    // 它是这份文档就地绑定的唯一入口（启动那份空白 SQL、没选连接的新建查询、直接开的 .sql 都属这档）。
    // schema 格同样在，但只能写「选择数据库」：没有连接就没有"哪条库的 schema"
    let options = vec![ChannelOption {
        label: "源库".to_string(),
        channel: ExecChannel::Source,
        available: true,
        reason: None,
    }];
    let cluster = toolbar_right::build(
        None,
        Some(ExecChannel::Source),
        Some("sales"),
        Some("business"),
        ReadOnly::NONE,
        options,
    );
    let channel = cluster.channel().expect("未绑定连接也保留通道格");
    assert_eq!(channel.text(), "源库");
    assert!(
        cluster.channel_switchable(),
        "源库菜单项可用时必须能打开菜单"
    );
    assert!(!cluster.connection_bound(), "未绑定就该说自己未绑定");
    assert_eq!(cluster.connection().text(), "选择连接");
    assert_eq!(
        cluster.connection().tooltip(),
        "未绑定执行器：点这里选一条连接（未连上的会先建连）"
    );
    assert_eq!(cluster.schema().text(), "选择数据库");
    assert!(
        !cluster.schema_switchable(),
        "没有连接时 schema 格不该能点开"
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
    // 未绑定时没有"当前这一条"，所以只要有一条候选就点得开——**离线也算**：
    // 选中即走 `session.bind`，由宿主先建连（"元数据里没有连接信息"时工具栏就是入口）
    let candidates = vec![
        ExecCandidate::for_connection("conn-1", "销售库", true),
        ExecCandidate::for_connection("conn-2", "供应库", false),
    ];
    let live = toolbar_right::build(None, None, None, None, ReadOnly::NONE, Vec::new())
        .with_executor(&candidates, None);
    assert!(live.connection_switchable(), "有候选就得能点开");
    let model = live.executor().expect("候选已推");
    assert!(
        model.bound().is_none(),
        "未绑定时不该有任何一行被标成勾选态"
    );
    assert_eq!(model.rows()[0].label, "销售库", "可用行排在离线行前面");
    assert_eq!(live.connection_note(), None, "有候选就不出补充说明");

    // 全是离线连接：照样能点开（菜单里不置灰，选中即建连）
    let dead = toolbar_right::build(None, None, None, None, ReadOnly::NONE, Vec::new())
        .with_executor(
            &[ExecCandidate::for_connection("conn-2", "供应库", false)],
            None,
        );
    assert!(dead.connection_switchable(), "离线连接也要能选");
    assert_eq!(dead.connection().text(), "选择连接");
}

/// 宿主一条候选都没推：连接格仍可点开，菜单里给一句"去哪建连接"
/// （否则未绑定文档上只剩一颗点不动的灰按钮，用户没处可去）
#[test]
fn an_empty_picker_still_opens_and_tells_where_to_create_a_connection() {
    let empty = toolbar_right::build(None, None, None, None, ReadOnly::NONE, Vec::new())
        .with_executor(&[], None);
    assert!(empty.connection_switchable(), "0 行也要能点开");
    assert_eq!(
        empty.connection_note().as_deref(),
        Some("还没有连接：先在导航里新建一条"),
        "空态要说清去哪建，而不是让用户对着灰格发呆"
    );

    // 只剩当前这一条绑定：没有别的落点，退回纯显示（与断连无关）
    let solo = toolbar_right::build(
        Some(&ExecTarget::Connection(ConnRef::new("conn-1"))),
        Some(ExecChannel::Source),
        None,
        None,
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(
        &[ExecCandidate::for_connection("conn-1", "销售库", true)],
        Some("conn-1"),
    );
    assert!(!solo.connection_switchable(), "只剩当前这一条时不做下拉");
    assert_eq!(solo.connection_note(), None);
}

#[test]
fn a_bound_connection_names_itself_and_the_schema_gets_its_own_cell() {
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));

    let bare = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        None,
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(bare.channel().expect("通道格").text(), "源库");
    assert_eq!(
        bare.channel().expect("通道格").tooltip(),
        "执行通道：源库",
        "提示要说清这格是通道"
    );
    // 连接槽用的是 `ExecTarget::label()` 的原文：不编连接显示名；schema / 库各有自己的格
    assert_eq!(bare.connection().text(), "连接 conn-1");
    assert_eq!(bare.connection().tooltip(), "当前连接：连接 conn-1");
    assert_eq!(bare.schema().text(), "默认库", "两边都没有时写「默认库」");

    let bound = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Federated),
        Some("sales"),
        Some("business_db"),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(
        bound.channel().expect("通道格").text(),
        "联邦",
        "通道跟着事实走"
    );
    assert_eq!(
        bound.connection().text(),
        "连接 conn-1",
        "连接格只写绑的是谁，schema 不再串在后面"
    );
    assert_eq!(bound.schema().text(), "sales@business_db", "schema@库");
    assert_eq!(
        bound.schema().tooltip(),
        "当前 schema：sales（库 business_db）"
    );
}

#[test]
fn the_schema_cell_shows_one_name_when_schema_is_the_database() {
    // MySQL / SQLite 这类 schema == 库的库：两者对上同一个名字时只显示一次，不写 `shop@shop`
    let target = ExecTarget::Connection(ConnRef::new("conn-2"));
    let cluster = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        Some("shop"),
        Some("shop"),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(cluster.schema().text(), "shop");

    // 只有库：连接没选 schema 时显示库名（它就是当前解析范围）
    let db_only = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        Some("shop"),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(db_only.schema().text(), "shop");
}

#[test]
fn a_process_or_kernel_target_uses_its_own_label() {
    let process = ExecTarget::Process(RunSpec::new("python"));
    let cluster = toolbar_right::build(
        Some(&process),
        None,
        None,
        None,
        ReadOnly::NONE.with_user(true),
        Vec::new(),
    );
    assert!(cluster.channel().is_none(), "没给通道就不摆通道格");
    assert_eq!(cluster.connection().text(), "python");
    assert!(cluster.user_lock());
    assert!(cluster.locked(), "用户手动只读也算锁着");
    assert!(
        cluster.lock_clickable(),
        "只有 user 一维时可点（点它自己解开）"
    );
    assert_eq!(cluster.lock_tooltip(), "只读（点击切回编辑）");

    let kernel = ExecTarget::Kernel(KernelRef::new("k-7"));
    let cluster = toolbar_right::build(
        Some(&kernel),
        Some(ExecChannel::Source),
        None,
        None,
        ReadOnly::NONE,
        Vec::new(),
    );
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
        let cluster = toolbar_right::build(None, None, None, None, lock, Vec::new());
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
fn a_blank_schema_is_not_rendered_as_a_binding() {
    // 上游 `with_schema` 已把空白串归一成 `None`；纯函数层也自护，
    // 免得 schema 格里出现空字 / 连接格尾巴
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));
    for blank in [Some(""), Some("   ")] {
        let cluster = toolbar_right::build(
            Some(&target),
            Some(ExecChannel::Source),
            blank,
            None,
            ReadOnly::NONE,
            Vec::new(),
        );
        assert_eq!(cluster.connection().text(), "连接 conn-1");
        assert_eq!(cluster.schema().text(), "默认库", "空白 schema 按没绑");
    }
    // 库名空白同理：不拼出 `sales@`
    let cluster = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        Some("sales"),
        Some("  "),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(cluster.schema().text(), "sales");
}

/// 连接格写**连接名**而不是 `连接 <id>`：id 是执行侧的短标签（`G_conn_sample_duckdb`），
/// 工具栏这一格是用户唯一肉眼认连接的地方。名字只有候选里有（宿主从连接库读来），
/// 所以改写发生在 `with_executor`；候选里认不回这条绑定就退回原文案（不猜名字）。
#[test]
fn a_bound_connection_takes_its_name_from_the_host_candidates() {
    let target = ExecTarget::Connection(ConnRef::new("G_conn_sample_duckdb"));
    let candidates = vec![
        ExecCandidate::for_connection("G_conn_sample_duckdb", "示例 DuckDB（销售库）", true),
        ExecCandidate::for_connection("G_conn_business", "业务库", true),
    ];
    let live = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        Some("main"),
        Some("main"),
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(&candidates, Some("G_conn_sample_duckdb"));
    assert_eq!(
        live.connection().text(),
        "示例 DuckDB（销售库）",
        "摆给用户看的是连接名，不是内部 id"
    );
    assert_eq!(
        live.connection().tooltip(),
        "当前连接：示例 DuckDB（销售库）"
    );

    // 候选里没有这条绑定（宿主还没推 / 连接已被删）：保留 `ExecTarget::label()`，不编名字
    let orphan = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        None,
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(
        &[ExecCandidate::for_connection(
            "G_conn_business",
            "业务库",
            true,
        )],
        Some("G_conn_sample_duckdb"),
    );
    // 候选里没有这条绑定（宿主还没推 / 连接已被删）：保留 `ExecTarget::label()`，不编名字。
    // 「连接 G_conn_sample_duckdb」长 21 字，超了格子上限（20）→ 格内截断带「…」，全文留 tooltip
    assert_eq!(orphan.connection().text(), "连接 G_conn_sample_du…");
    assert_eq!(
        orphan.connection().tooltip(),
        "当前连接：连接 G_conn_sample_duckdb",
        "tooltip 仍是全文"
    );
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
            reason: None,
        },
        ChannelOption {
            label: "本地加速".to_string(),
            channel: ExecChannel::Accelerated,
            available: false,
            reason: Some("先绑定连接".to_string()),
        },
        ChannelOption {
            label: "联邦".to_string(),
            channel: ExecChannel::Federated,
            available: false,
            reason: Some("暂无联邦源".to_string()),
        },
    ];
    let live = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        None,
        ReadOnly::NONE,
        options.clone(),
    );
    assert_eq!(
        live.channel_menu().len(),
        3,
        "三项都摆出来（不可用的置灰，不是藏起来）"
    );
    assert!(live.channel_switchable(), "源库可切 → 这一格能点开");
    assert!(
        !live.channel_menu()[1].available,
        "加速档没有后端，必须置灰"
    );
    assert_eq!(
        live.channel_menu()[1].label,
        "本地加速",
        "菜单文案只有档名：不可用的原因不再缀在行尾（用户裁决）"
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
        None,
        ReadOnly::NONE,
        vec![ChannelOption {
            label: "源库".to_string(),
            channel: ExecChannel::Source,
            available: true,
            reason: None,
        }],
    );
    assert_eq!(
        detached.channel().expect("未绑定执行器仍保留通道格").text(),
        "源库"
    );
    assert_eq!(detached.channel_menu().len(), 1, "通道菜单不依赖执行器存在");
}

#[test]
fn an_unavailable_current_channel_exposes_its_reason_in_the_tooltip() {
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));
    let cluster = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Accelerated),
        None,
        None,
        ReadOnly::NONE,
        vec![
            ChannelOption {
                label: "源库".to_string(),
                channel: ExecChannel::Source,
                available: true,
                reason: None,
            },
            ChannelOption {
                label: "本地加速".to_string(),
                channel: ExecChannel::Accelerated,
                available: false,
                reason: Some("连接未登记分析源".to_string()),
            },
        ],
    );

    let tooltip = cluster.channel_tooltip().expect("通道格有提示");
    assert!(
        tooltip.contains("当前通道暂不可用"),
        "tooltip 应说明当前档不可用：{tooltip}"
    );
    assert!(
        tooltip.contains("连接未登记分析源"),
        "当前档不可用时应把宿主原因传给 tooltip：{tooltip}"
    );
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
        None,
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(&candidates, Some("conn-1"));
    assert!(
        cluster.connection_switchable(),
        "还有另一条可用连接 → 能点开"
    );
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
        !model
            .rows()
            .iter()
            .find(|row| row.label == "离线库")
            .unwrap()
            .available,
        "未连接的候选置灰"
    );

    let solo = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        None,
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(
        &[ExecCandidate::for_connection("conn-1", "销售库", true)],
        Some("conn-1"),
    );
    assert!(
        !solo.connection_switchable(),
        "只剩当前这一条时不做下拉（点了没有落点）"
    );

    let bare = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        None,
        ReadOnly::NONE,
        Vec::new(),
    );
    assert!(bare.executor().is_none(), "宿主没推候选时连接格只显示");
    assert!(!bare.connection_switchable());
}

/// 新格：schema 下拉只在"绑了连接 + 宿主播了候选"时点得开
#[test]
fn the_schema_cell_opens_only_when_the_host_pushed_candidates() {
    let target = ExecTarget::Connection(ConnRef::new("conn-1"));
    let empty = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        Some("sales"),
        Some("business_db"),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert!(
        !empty.schema_switchable(),
        "宿主没推候选（导航还没展开过这条连接）→ 只显示"
    );
    assert!(empty.schema_options().is_empty());

    let pushed = vec!["public".to_string(), "sales".to_string()];
    let live = empty.with_schema_options(&pushed);
    assert!(live.schema_switchable(), "有候选就能点开");
    assert_eq!(live.schema_options(), pushed.as_slice());
}

/// 文件库（DuckDB / SQLite）的 `database` 是磁盘路径，不是库名：
/// 这一格说「数据库/schema」，地址整段不许进格子（用户裁决 2026-12-08）
#[test]
fn a_file_database_never_prints_its_path_in_the_schema_cell() {
    let target = ExecTarget::Connection(ConnRef::new("conn-duck"));
    let path = r"D:\RdataStation\RDS\RdataStation-v2\.rds\data\samples\示例项目\data\sample.duckdb";
    let cluster = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        Some("main"),
        Some(path),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(cluster.schema().text(), "main", "有 schema 就只写 schema");
    assert!(
        !cluster.schema().tooltip().contains(r"示例项目\data"),
        "tooltip 也不许回摆整条地址：{}",
        cluster.schema().tooltip()
    );
    assert!(
        cluster.schema().tooltip().contains("sample.duckdb"),
        "文件名要留下（用户靠它认是哪个库文件）：{}",
        cluster.schema().tooltip()
    );

    // 没有 schema 就写「默认库」，不退回路径
    let bare = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        None,
        Some(path),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(bare.schema().text(), "默认库");
    assert!(bare.schema().tooltip().contains("sample.duckdb"));
}

/// 服务端库（真库名）不受上一条影响：`schema@库` 照旧成立
#[test]
fn a_server_database_still_prints_schema_at_database() {
    let target = ExecTarget::Connection(ConnRef::new("conn-pg"));
    let cluster = toolbar_right::build(
        Some(&target),
        Some(ExecChannel::Source),
        Some("public"),
        Some("business_db"),
        ReadOnly::NONE,
        Vec::new(),
    );
    assert_eq!(cluster.schema().text(), "public@business_db");
}

/// 三格不许占太多：长名字按字符截到 20 字，全文只留在 tooltip；
/// `public@business_db`（18 字）这类正常口径必须原样可读
#[test]
fn long_slot_text_is_capped_and_the_tooltip_keeps_the_full_name() {
    let long = "华东区域销售数据分析生产库夜间批量归档任务";
    assert!(long.chars().count() > 20, "样例本身要超上限");
    let candidates = vec![ExecCandidate::for_connection("conn-1", long, true)];
    let cluster = toolbar_right::build(
        Some(&ExecTarget::Connection(ConnRef::new("conn-1"))),
        Some(ExecChannel::Source),
        Some(long),
        Some(long),
        ReadOnly::NONE,
        Vec::new(),
    )
    .with_executor(&candidates, Some("conn-1"));
    assert_eq!(
        cluster.connection().text().chars().count(),
        20,
        "格内文案到 20 字封顶"
    );
    assert!(cluster.connection().text().ends_with('…'), "截断要有省略号");
    assert_eq!(
        cluster.connection().tooltip(),
        format!("当前连接：{long}"),
        "tooltip 保留全文"
    );
    assert_eq!(
        cluster.schema().text().chars().count(),
        20,
        "同一库名在 schema 格同样封顶"
    );
}
