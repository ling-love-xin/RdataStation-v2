// 责任: SQL 结果区宿主（M6a-3-4b-1）的行为断言——投影逐字段归属、分栏只在有结果时占位、
//       面板动作按「纯面板态 / 待接线」两类分流。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入（会把 `test` 宏带进来与属性宏自相冲突）；
//! 实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::channel::ExecChannel;
use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::SQL_PROFILE;
use editor_model::result::{CellValue, Column, Envelope, ExecMeta, Outcome, Placement, TableData};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::TestAppContext;
use gpui_kit::AppContext as _;
use rds_app::editor_result_edit::EditInputs;
use rds_app::editor_result_store::EditorResultStore;
use rds_app::editor_result_view::{fetch_note, sync_input, EditorResultHost};
use result_panel::ports::{PageTarget, ResultRequest};
use result_panel::store::{ResultEntry, ResultPlacement, ResultStore};

fn doc() -> DocumentId {
    DocumentId::new("doc-1")
}

/// 测试 App 装配：`gpui_kit::init` 后摆一份默认全局设置。
///
/// #39-a 起内层结果 Dock（`WorkspaceDock::new`）经 `SettingsService::get` 读外观
/// （标签栏变体 / 最大宽度），而 `EditorResultHost::new` 会构造该 Dock；不注册
/// `Settings` 全局状态会在 `cx.global::<Settings>()` 处 panic（与 `editor_gateway.rs`
/// 的测试夹具同口径：测试不读用户磁盘配置，只给默认值）。
fn init_test_app(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
    });
}

fn table_row(name: &str) -> TableData {
    TableData::new(
        vec![Column::new("id", "int8"), Column::new("name", "text")],
        vec![
            vec![CellValue::Int(1), CellValue::Text(name.into())],
            vec![CellValue::Int(2), CellValue::Null],
        ],
        false,
    )
    .expect("行宽一致")
}

fn meta(sql: &str, placement: Placement) -> ExecMeta {
    ExecMeta {
        sql: sql.to_string(),
        connection: Some("本地 DuckDB".to_string()),
        channel: ExecChannel::Source,
        placement,
        affected_rows: None,
        has_more: false,
        audit: None,
        spill: None,
    }
}

fn table_envelope(sql: &str, placement: Placement) -> Envelope {
    Envelope::new("doc-1", "run-1", Some(120), Outcome::Table(table_row("甲")))
        .with_meta(meta(sql, placement))
}

fn failed_envelope() -> Envelope {
    Envelope::new("doc-1", "run-2", Some(9), Outcome::Error("表不存在".into()))
        .with_meta(meta("select * from nope", Placement::Replace))
}

/// 报过「还有下一段」的表格条目（刀 1b 取数按钮的判据）
fn more_envelope() -> Envelope {
    let mut more = meta("select id, name from t", Placement::Replace);
    more.has_more = true;
    Envelope::new("doc-1", "run-1", Some(120), Outcome::Table(table_row("甲"))).with_meta(more)
}

fn landed(envelopes: &[Envelope]) -> EditorResultStore {
    let mut store = EditorResultStore::new();
    for envelope in envelopes {
        store.record(envelope.clone());
    }
    store
}

/// 【D1a-2c2】落表降级要出现在状态行：`ResultEntry.spill_degraded` 必须投影成
/// `ResultStatus.spill_hint`（面板在状态行只读区单独渲染一条，不弹窗、不重复）。
#[test]
fn spill_degradation_shows_up_in_the_status_row() {
    let mut store = EditorResultStore::new();
    let mut entry = ResultEntry::success(
        doc(),
        "select a from t".to_string(),
        3,
        false,
        vec!["a".to_string()],
        vec![vec!["1".to_string()]],
    );
    entry.spill_degraded = Some("大结果未落盘：磁盘空间不足".to_string());
    store
        .store_mut()
        .push(entry, ResultPlacement::Replace, None);

    let input = sync_input(&doc(), store.store(), &EditInputs::default());
    assert_eq!(
        input
            .status
            .as_ref()
            .and_then(|status| status.spill_hint.as_deref()),
        Some("大结果未落盘：磁盘空间不足"),
        "降级原因要随状态行投影出来"
    );
    assert!(
        input
            .status
            .as_ref()
            .and_then(|status| status.truncated_hint.as_deref())
            .is_none(),
        "落表降级不是截断：不要混进「数据不完整」那一栏"
    );
}
/// 无结果时投影必须是"空壳"：不摆工具栏、不摆网格、不给复制，只留空态文案。
#[test]
fn an_empty_store_projects_an_empty_surface() {
    let store = ResultStore::new();
    let input = sync_input(&doc(), &store, &EditInputs::default());

    assert!(input.grid.is_none(), "没有结果就不该有网格");
    assert!(input.toolbar.is_none(), "没有结论就不摆工具栏");
    assert!(input.status.is_none());
    assert!(input.error_card.is_none());
    assert!(!input.can_copy, "空态下复制按钮不该可点");
    assert!(input.sql.is_none());
    assert!(!input.empty.is_empty(), "空态必须给一句文案");
    assert!(!input.has_more);
}

/// 表格条目：标签、工具栏、状态行、网格、导出上下文、SQL 都要落到对应字段。
#[test]
fn a_table_entry_fills_tabs_toolbar_grid_and_export() {
    let store = landed(&[table_envelope("select id, name from t", Placement::Replace)]);
    let input = sync_input(&doc(), store.store(), &EditInputs::default());

    assert_eq!(input.active, 0);

    // 旧内嵌标签条投影（label / failed / channel / sql）已随刀3c 删除，页签改由内层 Dock
    // 承载；权威内核事实直接在 store 条目上钉住，标题纯函数在 app 内联单测覆盖。
    let entry = store.store().active(&doc()).expect("落了一份");
    assert!(!entry.failed(), "成功条目不是失败态");
    assert_eq!(entry.channel, ExecChannel::Source);
    assert_eq!(entry.sql, "select id, name from t");

    assert_eq!(input.toolbar.as_ref().map(|t| t.rows), Some(Some(2)));
    assert_eq!(input.toolbar.as_ref().and_then(|t| t.elapsed_ms), Some(120));
    assert_eq!(
        input.toolbar.as_ref().and_then(|t| t.connection.as_deref()),
        Some("本地 DuckDB")
    );

    assert_eq!(input.status.as_ref().map(|s| s.total_rows), Some(2));
    assert!(input.status.as_ref().unwrap().truncated_hint.is_none());

    let grid = input.grid.as_ref().expect("表格要有网格");
    assert_eq!(grid.columns, vec!["id", "name"]);
    assert_eq!(grid.source.len(), 2);
    assert_eq!(
        grid.source
            .memory_rows()
            .expect("夹具是内存档")
            .grid_text_at(1, 1)
            .as_deref(),
        Some("NULL"),
        "NULL 落字面，不被当成空串"
    );
    assert_eq!(grid.column_types.len(), 2);
    assert!(grid.fact.is_none(), "本切片无事实档，不许伪造空帧");

    assert!(input.can_copy);
    assert!(input.export_ctx.is_some(), "有网格就该能导出");

    assert_eq!(input.sql.as_deref(), Some("select id, name from t"));
    assert!(
        !input.editable,
        "条目没有 `key_columns`（主键探测未接）→ 判据给 NoRowKey，整表只读"
    );
    assert!(!input.insight_available, "洞察端口 3-4b-2 才接");
}

/// 【刀 10】二次分析的回执：落成新的一份、条目带 `analysis` 标记。
///
/// 旧标签条的「分析」徽标已随刀3c 删除（页签由内层 Dock 承载）；权威事实是条目上的
/// `analysis` 标记——分析结果 `channel` 仍是 `Source`（进程内 DuckDB 没有独立通道档），
/// 刷新 / 取段等动作据 `analysis` 拒绝，不能只看通道。
#[test]
fn an_analysis_receipt_lands_a_new_set_badged_analysis() {
    let store = landed(&[table_envelope(
        "SELECT count(*) AS \"行数\" FROM tmp_q_demo",
        Placement::Analysis,
    )]);
    let input = sync_input(&doc(), store.store(), &EditInputs::default());
    assert!(input.grid.is_some(), "分析结果仍投影成网格");

    let entry = store.store().active(&doc()).expect("落了一份");
    assert!(entry.analysis, "条目必须带标记：刷新 / 取段要拒");
    assert_eq!(entry.channel, ExecChannel::Source, "落位不变，通道仍为源库");
}

/// 失败回执（刀 4 新合同）：不进结果槽、不投影网格 / 结果内错误卡，原文追加到按文档日志。
///
/// 旧的 `toolbar.failed` + `error_card` 投影只服务“`ResultStore` 内存在 failed 条目”的链路；
/// 主查询失败现在由 `EditorResultStore::record` 写累积 `OutputLog`，由日志页承载（刀 4b）。
#[test]
fn a_failed_entry_goes_to_output_log_without_a_grid() {
    let store = landed(&[failed_envelope()]);

    let input = sync_input(&doc(), store.store(), &EditInputs::default());
    assert!(input.toolbar.is_none(), "失败不占结果工具栏");
    assert!(input.grid.is_none(), "失败没有网格");
    assert!(
        input.error_card.is_none(),
        "主失败改走日志页，不再投影结果内错误卡"
    );
    assert!(!input.can_copy);
    assert!(input.export_ctx.is_none());
    assert!(input.sql.is_none(), "无活动结果条目，不投影 SQL");

    let log = store.output_log(&doc()).expect("失败要建输出日志");
    let entry = log.iter().last().expect("至少一条错误日志");
    assert_eq!(
        entry.level,
        rds_app::editor_workspace::OutputLevel::Error
    );
    assert!(entry.text.contains("表不存在"), "日志保留错误原文：{}", entry.text);
    assert_eq!(log.last_error_seq(), Some(entry.seq));
}

/// 追加结果集：两份结果、活动索引跟着走，置顶位如实进标签。
#[test]
fn a_second_set_keeps_two_tabs_and_reports_the_active_one() {
    let mut store = landed(&[table_envelope("select 1", Placement::Replace)]);
    store.record(table_envelope("select 2", Placement::NewSet));
    store.store_mut().toggle_pin(&doc(), 0);

    let input = sync_input(&doc(), store.store(), &EditInputs::default());
    let sets = store.store().sets(&doc());
    assert_eq!(sets.len(), 2, "两份结果都在权威存储里");
    assert_eq!(sets[0].sql, "select 1");
    assert_eq!(sets[1].sql, "select 2");
    assert_eq!(input.active, 1, "新开的结果成为活动项");
    assert!(store.store().is_pinned(&doc(), 0), "第一份被钉住");
    assert!(!store.store().is_pinned(&doc(), 1));
    assert_eq!(input.sql.as_deref(), Some("select 2"), "投影跟活动项走");
}

// ---------- 窗口级 ----------

fn panel() -> EditorPanel {
    EditorPanel::new(
        doc(),
        SpecView::new(Shape::Single, editor_model::lang::registry::SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

/// 没有结果时不挂第二个 panel：整块只有编辑区，结果区不占位。
#[gpui_kit::test]
fn the_result_area_takes_no_space_until_there_are_rows(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store_in = Rc::new(RefCell::new(EditorResultStore::new()));
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| {
        assert!(!host.read(cx).has_content(cx), "空存储下结果区不占位");
    });
}

/// 落一条结果 → `refresh` → 结果区出现，同帧画出编辑器与面板两块。
#[gpui_kit::test]
fn the_result_area_appears_once_a_receipt_lands(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    // 回执先落到存储（真实路径里是执行通道写完再通知宿主）。
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| {
        assert!(host.read(cx).has_content(cx), "有条目后结果区要出现");
    });
}

/// 刀3b-2b-2b：NewSet 回执经对账装配第二张 Dock 页；普通 Replace 复用当前页（SetId 不变），
/// 不重复建页。覆盖「首跑 pending → materialize 建唯一页 → NewSet 再建一页 → 分支①命中复用」。
#[gpui_kit::test]
fn a_new_set_materializes_a_second_page_and_replace_reuses_it(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    // 首跑 Replace：宿主初始无页，回执对账登记 pending，refresh 经 materialize 建唯一页。
    store
        .borrow_mut()
        .record(table_envelope("select 1", Placement::Replace));
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| {
        assert_eq!(host.read(cx).result_page_count(), 1, "首跑 materialize 唯一结果页");
    });
    let first_set_id = store
        .borrow()
        .store()
        .active_set_id(&doc())
        .expect("首份结果有 SetId");

    // 显式追加 NewSet：存储新增一份并切活动，宿主对账登记 pending，refresh 装配第二页。
    store
        .borrow_mut()
        .record(table_envelope("select 2", Placement::NewSet));
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let second_set_id = store
        .borrow()
        .store()
        .active_set_id(&doc())
        .expect("第二份结果有 SetId");
    assert_ne!(first_set_id, second_set_id, "NewSet 必须分配新 SetId");
    cx.update(|_window, cx| {
        assert_eq!(
            host.read(cx).result_page_count(),
            2,
            "NewSet 要装配第二张 Dock 页"
        );
    });
    assert_eq!(store.borrow().store().set_count(&doc()), 2);
    assert_eq!(store.borrow().store().active_index(&doc()), Some(1));

    // 再跑普通 Replace（活动仍是第二份）：reset 保留 SetId，对账命中已绑定页，不新建。
    store
        .borrow_mut()
        .record(table_envelope("select 2b", Placement::Replace));
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| {
        assert_eq!(
            host.read(cx).result_page_count(),
            2,
            "Replace 复用当前结果页，不得再建页"
        );
    });
    assert_eq!(
        store.borrow().store().set_count(&doc()),
        2,
        "Replace 不增加结果集"
    );
    assert_eq!(
        store.borrow().store().active_set_id(&doc()),
        Some(second_set_id),
        "Replace 沿用当前 SetId"
    );
}

/// 刀3b-2b-3：关掉最后一个结果页即销毁该份数据并进入 0 页空态（下半区不占位）；
/// 关光后重跑在空 store 上分配新 SetId 全新建页，不做「最后一份保留 / 重挂旧页」。
#[gpui_kit::test]
fn closing_the_only_page_empties_workspace_and_rerun_rebuilds(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    store
        .borrow_mut()
        .record(table_envelope("select 1", Placement::Replace));
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| assert_eq!(host.read(cx).result_page_count(), 1));
    let first_set = store
        .borrow()
        .store()
        .active_set_id(&doc())
        .expect("首份结果有 SetId");

    // 程序化关闭活动页（等价旧 CloseSet 动作 / 菜单关闭）：同步摘除 Dock 页并回收全部状态。
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.close_active_result_page(window, cx));
    });
    // 再画一帧：残留的 on_removed 队列被 render 幂等消费，空态只保留编辑区。
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| {
        assert_eq!(host.read(cx).result_page_count(), 0, "关光后无活页");
        assert!(!host.read(cx).has_content(cx), "0 页空态结果区不占位");
    });
    assert_eq!(store.borrow().store().set_count(&doc()), 0, "关页即删该份数据");
    assert_eq!(store.borrow().store().active_set_id(&doc()), None);

    // 关光后重跑：空槽列表上新建一份并分配新 SetId，经 pending → materialize 重建唯一页。
    store
        .borrow_mut()
        .record(table_envelope("select 2", Placement::Replace));
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let second_set = store
        .borrow()
        .store()
        .active_set_id(&doc())
        .expect("重跑后的新结果有 SetId");
    assert_ne!(first_set, second_set, "关光后重跑必须分配新 SetId，不保留旧份");
    cx.update(|_window, cx| {
        assert_eq!(host.read(cx).result_page_count(), 1, "重跑全新建页");
        assert!(host.read(cx).has_content(cx), "新页有内容，结果区重新占位");
    });
    assert_eq!(store.borrow().store().set_count(&doc()), 1);
}

/// 刀3b-2b-3：真机 Dock ✕ 只把槽位写入共享移除队列，Host 在 refresh/render 开头 flush 回收；
/// 重复 flush（含程序化关闭残留信号）必须幂等，不 panic、不重复删存储。
#[gpui_kit::test]
fn dock_removed_signal_flushes_page_and_is_idempotent(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    store
        .borrow_mut()
        .record(table_envelope("select 1", Placement::Replace));
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| assert_eq!(host.read(cx).result_page_count(), 1));

    // 模拟 ResultPagePanel::on_removed 写入共享队列（真实 ✕ 时 Dock 已自行摘除面板）。
    cx.update(|_window, cx| {
        host.update(cx, |host, _cx| host.mark_active_page_removed_for_test());
    });
    // refresh 开头 flush 完成 Host 侧回收（pages / 槽位 / store）。
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| {
        assert_eq!(host.read(cx).result_page_count(), 0);
        assert!(!host.read(cx).has_content(cx));
    });
    assert_eq!(store.borrow().store().set_count(&doc()), 0);

    // 队列已空 / 残留信号重复消费：再 refresh + draw 不 panic，状态保持空。
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.update(|_window, cx| {
        assert_eq!(host.read(cx).result_page_count(), 0);
        assert!(!host.read(cx).has_content(cx));
    });
}

/// 「取全部」第一跳（刀 1b）：宿主按 `can_fetch_more` 决定弹确认浮层还是回一句
/// 「已经取完了」——两条都不进执行队列（真执行是浮层点「继续」后的 `FetchAll`）。
///
/// 窗口要包 `Root`：确认浮层是窗口级 `Dialog`，没有组件根挂不上
/// （同 `result_panel` 侧 `panel_harness` 的包法）。
#[gpui_kit::test]
fn ask_fetch_all_is_intercepted_by_the_host_not_the_executor(cx: &mut TestAppContext) {
    use gpui_kit::component::Root;

    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let host_slot: Rc<RefCell<Option<gpui_kit::Entity<EditorResultHost>>>> =
        Rc::new(RefCell::new(None));
    let slot_in = host_slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        let host = cx.new(|cx| EditorResultHost::new(editor, store_in, window, cx));
        *slot_in.borrow_mut() = Some(host.clone());
        Root::new(host, window, cx)
    });
    let host = host_slot.borrow().clone().expect("宿主已创建");

    // 这份结果报过「还有下一段」：按「取全部」要弹确认浮层，不直接开跑
    store.borrow_mut().record(more_envelope());
    cx.update(|window, cx| {
        host.update(cx, |host, cx| {
            host.refresh(window, cx);
            host.queue().push(ResultRequest::AskFetchAll);
        });
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "AskFetchAll 在宿主就地拦下，不交回执行层");
        assert!(
            host.read(cx).panel().read(cx).fetch_all_confirm_state(),
            "还有下一段时要弹「获取全部数据」确认浮层"
        );
    });

    // 没有下一段的（has_more=false）→ 不弹浮层，只回一句
    let drained = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in2 = drained.clone();
    let host_slot2: Rc<RefCell<Option<gpui_kit::Entity<EditorResultHost>>>> =
        Rc::new(RefCell::new(None));
    let slot2 = host_slot2.clone();
    let (_root2, cx2) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        let host = cx.new(|cx| EditorResultHost::new(editor, store_in2, window, cx));
        *slot2.borrow_mut() = Some(host.clone());
        Root::new(host, window, cx)
    });
    let host2 = host_slot2.borrow().clone().expect("宿主已创建");
    drained.borrow_mut().record(table_envelope("select 2", Placement::Replace));
    cx2.update(|window, cx| {
        host2.update(cx, |host, cx| {
            host.refresh(window, cx);
            host.queue().push(ResultRequest::AskFetchAll);
        });
        let rest = host2.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "没有下一段时同样不交回执行层");
        assert!(
            !host2.read(cx).panel().read(cx).fetch_all_confirm_state(),
            "没有下一段不弹浮层"
        );
        let notice = host2.read(cx).panel().read(cx).notice();
        assert!(
            notice.is_some_and(|text| text.contains("取完")),
            "要在状态行回一句「已经取完了」，得到 {notice:?}"
        );
    });
}

/// 【刀 10】右键「分析这份结果集…」的出口确实在宿主里：网格钩子装上了，
/// `AnalysisCustom` 进队列后被宿主就地开框（不交回执行层）；没有可分析的行时回一句提示。
#[gpui_kit::test]
fn the_analyze_result_set_hook_is_installed_and_intercepted_by_the_host(
    cx: &mut TestAppContext,
) {
    use gpui_kit::component::Root;

    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let slot: Rc<RefCell<Option<gpui_kit::Entity<EditorResultHost>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        let host = cx.new(|cx| EditorResultHost::new(editor, store_in, window, cx));
        *slot_in.borrow_mut() = Some(host.clone());
        Root::new(host, window, cx)
    });
    let host = slot.borrow().clone().expect("宿主已创建");
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));

    cx.update(|window, cx| {
        // 先 refresh 让已落库结果 materialize 成活动页，`grids()` / `queue()` 才有实体。
        host.update(cx, |host, cx| host.refresh(window, cx));
        let installed = host
            .read(cx)
            .grids()
            .0
            .read(cx)
            .delegate()
            .has_analyze_result_set_hook();
        assert!(
            installed,
            "网格要装「分析此结果集」钩子——没装的话右键菜单项根本不出现"
        );

        host.update(cx, |host, _| host.queue().push(ResultRequest::AnalysisCustom));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "AnalysisCustom 在宿主就地开框，不交回执行层");
        let notice = host.read(cx).panel().read(cx).notice();
        assert!(notice.is_none(), "有可分析的行时不回提示，得到 {notice:?}");
    });

    // 新模型：完全没有结果集时不建页，网格右键分析入口也不存在。Host 级请求在无活动页时
    // 必须被安全忽略（不 panic、不交回执行层），而不是依赖一个隐藏占位页承接。
    let empty = Rc::new(RefCell::new(EditorResultStore::new()));
    let empty_in = empty.clone();
    let slot2: Rc<RefCell<Option<gpui_kit::Entity<EditorResultHost>>>> = Rc::new(RefCell::new(None));
    let slot2_in = slot2.clone();
    let (_root2, cx2) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        let host = cx.new(|cx| EditorResultHost::new(editor, empty_in, window, cx));
        *slot2_in.borrow_mut() = Some(host.clone());
        Root::new(host, window, cx)
    });
    let host2 = slot2.borrow().clone().expect("宿主已创建");
    cx2.update(|window, cx| {
        host2.update(cx, |host, cx| {
            host.request(ResultRequest::AnalysisCustom, cx);
        });
        let rest = host2.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "无活动结果页时请求被忽略，不交回执行层");
    });
}

/// 面板动作分流：面板态 / 偏好类请求由宿主就地兑现，执行类原样交回（参数不得丢）。
#[gpui_kit::test]
fn panel_requests_land_and_execution_ones_are_handed_back(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    // 宿主不再预建占位页：先落一份结果，refresh 建页后才有活动结果面板承接面板类请求。
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| {
            host.refresh(window, cx);
            host.queue().push(ResultRequest::SetSegmentRows(8));
            host.queue().push(ResultRequest::Refresh);
            // 翻页 / 跳行自 M7-3-4b-2b-2 起已由宿主就地落地（见 `editor_result_nav`），
            // 这里换一条仍要交回执行层的带参请求来验「参数不得丢」。
            // 下发筛选自 M7-3-4b-2b-2b-3 起是「本地先定稿 + 仍交回重查」两段（见
            // `editor_result_actions` 的对应分支），所以它既落地又交回。
            host.queue().push(ResultRequest::PushdownFilter {
                value: "7".to_string(),
            });
            host.queue().push(ResultRequest::SetAutoRefresh {
                enabled: true,
                interval_secs: 30,
            });
            host.queue().push(ResultRequest::CopyColumnNames {
                names: vec!["id".to_string()],
            });
        });
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));

        assert_eq!(rest.len(), 2, "只有执行类两条交回");
        assert!(
            matches!(rest[0], ResultRequest::Refresh),
            "交回的必须正是未接线的那条，不能被错配"
        );
        assert!(
            matches!(&rest[1], ResultRequest::PushdownFilter { value } if value == "7"),
            "带参请求交回时参数不得丢"
        );
        assert_eq!(
            host.read(cx).panel().read(cx).filter_text(),
            "7",
            "下发筛选词要先落到面板（本地过滤立即生效，不等一次往返）"
        );
        assert_eq!(
            host.read(cx).panel().read(cx).segment_rows(),
            8,
            "段大小这类面板偏好要当场落到面板"
        );
        assert!(host.read(cx).queue().is_empty(), "队列已被取空");
    });
}

/// 结果集动作落到存储并立刻重投影：切选中 / 钉住 / 关闭都反映到标签条。
#[gpui_kit::test]
fn set_requests_rewrite_the_store_and_reproject(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select 1", Placement::Replace));
    store
        .borrow_mut()
        .record(table_envelope("select 2", Placement::NewSet));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
        host.update(cx, |host, _| {
            host.queue().push(ResultRequest::SelectSet(0));
            host.queue().push(ResultRequest::TogglePin(1));
            host.queue().push(ResultRequest::RenameSet(1, Some("第二份".into())));
        });
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "结果集类动作全部可落地");
    });

    cx.update(|_window, cx| {
        let host = host.read(cx);
        assert_eq!(
            store.borrow().store().active_index(&doc()),
            Some(0),
            "切选中要真的改活动项"
        );
        assert!(store.borrow().store().is_pinned(&doc(), 1), "钉住要落到存储");
        assert!(host.panel().read(cx).has_content(), "重投影之后结果区仍在");
    });

    // 关闭一份：存储少一个槽，标签条跟着少一条。
    cx.update(|window, cx| {
        host.update(cx, |host, _| host.queue().push(ResultRequest::CloseSet(1)));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty());
        assert_eq!(
            store.borrow().store().set_count(&doc()),
            1,
            "关闭后只剩一份"
        );
    });
}

/// 主键探测（M6a-3-6-3）：宿主装上的探针在 `refresh` 时按来源表回填 `key_columns`，
/// 下一次投影就从「无行定位依据」变成「可编辑」；落库本身不探测（键的权威在事件路径）。
#[gpui_kit::test]
fn a_key_probe_backfills_the_row_key_and_unlocks_editing(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        // 假端口：只认表 `t` 的主键 `id`；别的表一律「没有主键」（不猜）
        EditorResultHost::new(editor, store_in, window, cx).with_key_probe(Rc::new(
            |_conn: &str, table: &str| (table == "t").then(|| vec!["id".to_string()]),
        ))
    });

    assert!(
        store
            .borrow()
            .store()
            .active(&doc())
            .expect("落库有条目")
            .key_columns
            .is_none(),
        "落库本身不探测：键的权威在宿主的事件路径"
    );

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });

    assert_eq!(
        store
            .borrow()
            .store()
            .active(&doc())
            .expect("条目还在")
            .key_columns
            .as_deref(),
        Some(&["id".to_string()][..]),
        "探到主键要回填到条目，下一次投影才有行定位依据"
    );

    let input = sync_input(
        &doc(),
        store.borrow().store(),
        &EditInputs::new(ExecChannel::Source),
    );
    assert!(input.editable, "回填之后源库档结果变成可编辑");
}

/// 导出（M7-3-4b-2b-2）：宿主自己落盘——选路径口给到哪就写到哪，写完不回队列；
/// 没装端口时不写文件、不假装成功（只给一句「未接入」）。
#[gpui_kit::test]
fn export_writes_through_the_injected_picker_and_stays_landed(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    // 目标文件放临时目录，用例自己清掉（不写用户目录）
    let target = std::env::temp_dir().join(format!(
        "rds-export-picker-{}-{}.sql",
        std::process::id(),
        "editor_result_view"
    ));
    let target_for_picker = target.clone();
    let picked_stem = Rc::new(RefCell::new(None::<String>));
    let picked_stem_in = picked_stem.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx).with_result_io(
            Some(Rc::new(move |stem: &str, _extension: &str, _window, _cx| {
                *picked_stem_in.borrow_mut() = Some(stem.to_string());
                Some(target_for_picker.clone())
            })),
            None,
        )
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
        host.update(cx, |host, _| {
            host.queue().push(ResultRequest::Export {
                // 这里钉的是「picker 落地 + 队列不交回执行层」这条接线；用**本地编码**的档
                // （INSERT：同步写盘）而不是文件格式——CSV / JSON / Parquet / XLSX 自 K5-②
                // 起全交给 DuckDB `COPY` 在后台写，内容口径由 engine 的
                // `csv_export_keeps_null_blank_string_and_literal_null` 等用例钉。
                format: result_panel::export::ExportFormat::Insert,
                all: false,
            })
        });
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "导出在宿主就地落地，不该再交回执行层");
    });

    let written = std::fs::read_to_string(&target).expect("导出的文件必须真的写出来");
    assert!(
        written.contains("INSERT INTO"),
        "SQL 档要写成 INSERT 语句：{written}"
    );
    assert!(written.contains("甲"), "行值要写进文件：{written}");
    assert_eq!(
        picked_stem.borrow().as_deref(),
        Some("t"),
        "对话框预填名取自源表名（`select … from t`）"
    );
    let _ = std::fs::remove_file(&target);
}

/// 没装选路径口 → 导出如实报「未接入」，既不写文件也不留半截。
///
/// 用 SQL 文本档（`Insert`）而不是 CSV：K5d-2b 起 CSV / Parquet / JSON / XLSX 四档
/// 会先开导出参数窗（`ExportDialogView`，走 `window.open_dialog`，要求窗口根是
/// 组件 `Root`），本用例的窗口根是宿主本身、不开窗；而「没 picker 就如实回绝」
/// 这条接线对两个档是同一段代码（`export_result` → 文本落盘分支）。
#[gpui_kit::test]
fn export_without_a_picker_reports_it_instead_of_writing(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    let notice = cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
        host.update(cx, |host, _| {
            host.queue().push(ResultRequest::Export {
                format: result_panel::export::ExportFormat::Insert,
                all: false,
            })
        });
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "回绝不等于交回：这条在宿主就地结案");
        host.read(cx).panel().read(cx).notice().map(str::to_string)
    });
    assert!(
        notice.as_deref().unwrap_or_default().contains("未接入"),
        "必须如实报未装配：{notice:?}"
    );
}

/// 翻页 / 跳行（M7-3-4b-2b-2）：纯视图导航——落在网格状态上，不回队列、不重查。
#[gpui_kit::test]
fn go_row_and_go_page_land_on_the_grid(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
        // 行号跳转（1 基）：第 2 行 → 网格选中下标 1
        host.update(cx, |host, _| host.queue().push(ResultRequest::GoRow(2)));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "跳行在宿主就地落地，不该交回执行层");
        assert_eq!(
            host.read(cx).grids().0.read(cx).selected_row(),
            Some(1),
            "跳过去还要选中同一行"
        );

        // 越界夹到最后一行（1 基 9999 → 下标 1），不报错
        host.update(cx, |host, _| host.queue().push(ResultRequest::GoRow(9_999)));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty());
        assert_eq!(host.read(cx).grids().0.read(cx).selected_row(), Some(1));

        // 翻页同样在宿主就地结案（目标行算法在 `editor_result_nav` 单测里逐条钉住）
        for target in [
            PageTarget::First,
            PageTarget::Prev,
            PageTarget::Next,
            PageTarget::Last,
        ] {
            host.update(cx, |host, _| host.queue().push(ResultRequest::GoPage(target)));
            let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
            assert!(rest.is_empty(), "{target:?} 不该交回执行层");
        }
    });
}

/// 保存值（M7-3-4b-2b-2）：字节与建议名取自面板，宿主只选路径 + 写盘。
#[gpui_kit::test]
fn save_value_writes_the_selected_cell_through_the_picker(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    let target = std::env::temp_dir().join(format!(
        "rds-value-picker-{}-{}.txt",
        std::process::id(),
        "editor_result_view"
    ));
    let target_for_picker = target.clone();
    let picked = Rc::new(RefCell::new(None::<(String, String)>));
    let picked_in = picked.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx).with_result_io(
            Some(Rc::new(move |stem: &str, extension: &str, _window, _cx| {
                *picked_in.borrow_mut() = Some((stem.to_string(), extension.to_string()));
                Some(target_for_picker.clone())
            })),
            None,
        )
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
        // 选中第 1 行第 2 数据列（`col = 0` 是行号槽，列下标从这里起算：1 = id、2 = name）
        host.update(cx, |host, cx| {
            let panel = host.panel().clone();
            panel.update(cx, |panel, cx| panel.set_selection_pos(Some((0, 2)), window, cx));
        });
        host.update(cx, |host, _| host.queue().push(ResultRequest::SaveValue));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "保存值在宿主就地落地");
    });

    let written = std::fs::read_to_string(&target).expect("值必须真的写到选定的路径");
    assert_eq!(written, "甲", "写的是单元格原文：{written}");
    assert_eq!(
        picked.borrow().clone(),
        Some(("value_r1_c2".to_string(), "txt".to_string())),
        "建议名按面板算的 `value_r行_c列.扩展名` 拆开"
    );
    let _ = std::fs::remove_file(&target);
}

/// 没选中格（或被选中的是 NULL 格）→ 保存值 / 外部打开都如实报「先选中」，不写空文件。
#[gpui_kit::test]
fn value_actions_report_missing_selection(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));

        host.update(cx, |host, _| host.queue().push(ResultRequest::SaveValue));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "回绝不等于交回");
        let notice = host.read(cx).panel().read(cx).notice().map(str::to_string);
        assert!(
            notice.as_deref().unwrap_or_default().contains("先选中"),
            "{notice:?}"
        );

        host.update(cx, |host, _| host.queue().push(ResultRequest::OpenValueExternally));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty());
        let notice = host.read(cx).panel().read(cx).notice().map(str::to_string);
        assert!(
            notice.as_deref().unwrap_or_default().contains("先选中"),
            "{notice:?}"
        );
    });
}

/// 列显隐直达网格 delegate：单列开关与「全部显示」都要改到表格状态，而不是只改面板。
#[gpui_kit::test]
fn column_visibility_reaches_the_grid_delegate(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
        let columns = host.update(cx, |host, cx| {
            host.grids().0.read(cx).delegate().columns().len()
        });
        assert_eq!(columns, 2, "两列结果先落到网格");

        host.update(cx, |host, _| {
            host.queue().push(ResultRequest::ToggleColumnVisibility(1))
        });
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty());
        let hidden = host.update(cx, |host, cx| {
            host.grids().0.read(cx).delegate().is_hidden_column(1)
        });
        assert!(hidden, "隐藏要落到网格 delegate，不只是面板");

        host.update(cx, |host, _| host.queue().push(ResultRequest::ShowAllColumns));
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty());
        let still_hidden = host.update(cx, |host, cx| {
            host.grids().0.read(cx).delegate().is_hidden_column(1)
        });
        assert!(!still_hidden, "全部显示要撤销上面的隐藏");
    });
}

// ---------------- 统计行数（CountRows 回执 → 投影） ----------------

/// 计数回执：**不落槽**，只把数字记到原结果上；投影把「共 N 行」并到工具栏。
#[test]
fn a_count_reply_lands_on_the_same_result_without_a_new_tab() {
    let counted = TableData::new(
        vec![Column::new("count", "int8")],
        vec![vec![CellValue::Int(12_345)]],
        false,
    )
    .expect("行宽一致");
    let count = Envelope::new("doc-1", "run-3", Some(40), Outcome::Table(counted))
        .with_meta(meta("SELECT COUNT(*) FROM (…) rds_count", Placement::Count));
    let store = landed(&[
        table_envelope("select id, name from t", Placement::Replace),
        count,
    ]);
    let input = sync_input(&doc(), store.store(), &EditInputs::default());

    assert_eq!(store.store().sets(&doc()).len(), 1, "计数回执不落新结果集");
    assert_eq!(
        input.toolbar.as_ref().and_then(|t| t.actual_rows),
        Some(12_345),
        "数出来的总数要上工具栏"
    );
    assert_eq!(
        input.toolbar.as_ref().map(|t| t.rows),
        Some(Some(2)),
        "已抓行数不变（总数是另一件事）"
    );
    assert_eq!(
        input.status.as_ref().map(|s| s.total_rows),
        Some(2),
        "状态行仍摆已抓行数，不被总数顶掉"
    );
}

/// 计数失败：原因进状态提示，工具栏不摆总数（不编 0）。
#[test]
fn a_failed_count_reports_the_reason_in_the_notice() {
    let failed = Envelope::new("doc-1", "run-4", Some(7), Outcome::Error("权限不足".into()))
        .with_meta(meta("SELECT COUNT(*) FROM (…) rds_count", Placement::Count));
    let store = landed(&[
        table_envelope("select id, name from t", Placement::Replace),
        failed,
    ]);
    let input = sync_input(&doc(), store.store(), &EditInputs::default());

    assert_eq!(store.store().sets(&doc()).len(), 1, "失败计数回执不落新结果集");
    assert_eq!(
        input.notice.as_deref(),
        Some("统计行数失败：权限不足"),
        "失败原因要让用户看得见"
    );
    assert_eq!(
        input.toolbar.as_ref().and_then(|t| t.actual_rows),
        None,
        "没数出来就不摆总数"
    );
}

/// 分组回执只写面板「分组」页：主结果与结果标签条都不动（`Placement::Grouping` 的宿主侧合同）
#[gpui_kit::test]
fn a_grouping_reply_lands_on_the_group_projection(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    // 主结果先上屏（真实路径里是执行通道写完再通知宿主重投影）
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));
    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
    });

    let grouped = table_envelope(
        "select \"name\", count(*) as count from (select id, name from t) as src group by \"name\"",
        Placement::Grouping,
    );
    cx.update(|_window, cx| {
        host.update(cx, |host, cx| host.apply_group_reply(grouped, cx));
    });

    cx.update(|_window, cx| {
        let grouped_sql = host
            .read(cx)
            .panel()
            .read(cx)
            .group_query()
            .map(str::to_string);
        assert_eq!(
            grouped_sql.as_deref(),
            Some(
                "select \"name\", count(*) as count from (select id, name from t) as src group by \"name\""
            ),
            "分组页要记住这条分组语句（工具条说明位读它）"
        );
        assert_eq!(
            store.borrow().set_count(&doc()),
            1,
            "分组结果不建结果槽，主结果仍是唯一一份"
        );
    });
}

/// 【P1 接线】右键菜单三个宿主钩子确实装上了（此前全仓零注入 → 菜单项永不出现），
/// 并走 `InspectCell` 验证「钩子 → 队列 → 宿主带窗口落地」这条链把值详情页搬到那一格。
#[gpui_kit::test]
fn the_value_filter_and_stats_hooks_are_installed_and_landed(cx: &mut TestAppContext) {
    use gpui_kit::component::Root;
    use result_panel::ports::RightTab;

    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let slot: Rc<RefCell<Option<gpui_kit::Entity<EditorResultHost>>>> =
        Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        let host = cx.new(|cx| EditorResultHost::new(editor, store_in, window, cx));
        *slot_in.borrow_mut() = Some(host.clone());
        Root::new(host, window, cx)
    });
    let host = slot.borrow().clone().expect("宿主已创建");
    store
        .borrow_mut()
        .record(table_envelope("select id, name from t", Placement::Replace));

    cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
        let grid = host.read(cx).grids().0.clone();
        let delegate = grid.read(cx).delegate();
        assert!(delegate.has_preview_value_hook(), "「查看完整值」钩子要装上");
        assert!(delegate.has_filter_value_hook(), "「按值筛选」钩子要装上");
        assert!(delegate.has_column_stats_hook(), "「列统计」钩子要装上");

        // 钩子 → 队列 → 宿主带窗口落地：值详情页换到（视图行 0，组件列 1 = id）
        host.update(cx, |host, _| {
            host.queue().push(ResultRequest::InspectCell { row: 0, col: 1 })
        });
        let rest = host.update(cx, |host, cx| host.drain_actions(window, cx));
        assert!(rest.is_empty(), "InspectCell 在宿主就地落地，不交回执行层");
        let panel = host.read(cx).panel().read(cx);
        assert_eq!(panel.selection_pos(), Some((0, 1)));
        assert_eq!(panel.right_tab(), RightTab::Value, "右栏切到值详情页");
    });

    // 列统计：列菜单载荷真能点（列名 → 面板切页并钉住作用列）
    let payload = cx.update(|_, cx| {
        let grid = host.read(cx).grids().0.clone();
        grid.read(cx).delegate().column_stats_payload(1)
    });
    let (hook, name, text) = payload.expect("列统计钩子装上后菜单载荷要给出");
    cx.update(|_, cx| hook(name, text, cx));
    cx.update(|_, cx| {
        let panel = host.read(cx).panel().read(cx);
        assert_eq!(panel.right_tab(), RightTab::Stats, "列统计入口切到计算页");
        assert_eq!(
            panel.stats_column_override(),
            Some(1),
            "作用列钉在点的那一列"
        );
    });
}

// ---------------------------------------------------------------------------
// 取数注意条（刀 O3）：截断原因 / 跨页一致性必须说得出口
// ---------------------------------------------------------------------------

use editor_model::result::{FetchConsistency, FetchFacts, FetchLimit, FetchStop};

fn note_entry(truncated: bool, has_more: bool, fetch: FetchFacts) -> ResultEntry {
    ResultEntry::success(doc(), "select 1".into(), 12, truncated, vec!["id".into()], vec![])
        .with_has_more(has_more)
        .with_fetch(fetch)
}

/// 客户端停：必须明说"服务端可能已扫全表"，不能让用户以为省了钱。
#[test]
fn client_side_truncation_says_the_server_may_have_scanned_everything() {
    let facts = FetchFacts {
        limit: FetchLimit::ClientSideStop,
        consistency: FetchConsistency::Moving,
        ..Default::default()
    };
    assert_eq!(
        fetch_note(&note_entry(true, false, facts)).as_deref(),
        Some("结果不完整：客户端读到上限就停（服务端可能已扫全表）")
    );
}

/// 【#6】两道预算闸门必须分开说：行数到顶该改筛选条件，内存到顶该落盘 / 换表档。
#[test]
fn fetch_all_budget_reasons_are_told_apart() {
    let rows = FetchFacts {
        limit: FetchLimit::ClientSideStop,
        consistency: FetchConsistency::Moving,
        stop: FetchStop::RowBudget,
    };
    assert_eq!(
        fetch_note(&note_entry(true, false, rows)).as_deref(),
        Some("结果不完整：取全部到行数上限（1,000,000 行）——加筛选条件或减少列")
    );

    let bytes = FetchFacts {
        stop: FetchStop::ByteBudget,
        ..rows
    };
    assert_eq!(
        fetch_note(&note_entry(true, false, bytes)).as_deref(),
        Some("结果不完整：取全部到内存上限（约 256 MiB，估算）——该落盘或改用表档")
    );
}

/// 服务端真上限：同一句"结果不完整"要换成"已达服务端上限"，两种代价不能混说。
#[test]
fn server_side_truncation_is_a_different_sentence() {
    let facts = FetchFacts {
        limit: FetchLimit::ServerSide,
        consistency: FetchConsistency::Stable,
        ..Default::default()
    };
    assert_eq!(
        fetch_note(&note_entry(true, false, facts)).as_deref(),
        Some("结果不完整：已达到服务端上限")
    );
}

/// 还有下一段 + 新语句续取：跨页不是同一快照，这是用户判断"要不要翻页"的依据。
///
/// 文案口径在 K7 改过一次（旧句"跨页可能重复或跳过（续取是新语句）"）：用户要的是
/// **"这两页不是同一时刻看到的"**这件事本身，而不是实现细节。断言跟着口径走。
#[test]
fn moving_pages_warn_about_duplicates_and_skips() {
    let facts = FetchFacts {
        limit: FetchLimit::ServerSide,
        consistency: FetchConsistency::Moving,
        ..Default::default()
    };
    assert_eq!(
        fetch_note(&note_entry(false, true, facts)).as_deref(),
        Some("分页读取：跨页不是同一快照")
    );
}

/// 一次取完且没截断：**没有**注意条（不许为了"有提示"编一句）。
#[test]
fn a_clean_single_page_has_no_note() {
    let facts = FetchFacts {
        limit: FetchLimit::ServerSide,
        consistency: FetchConsistency::Stable,
        ..Default::default()
    };
    assert_eq!(fetch_note(&note_entry(false, false, facts)), None);
}

/// 没走取数通道（`Unknown`）：如实不说，不冒充任何一档。
#[test]
fn unknown_facts_stay_silent() {
    assert_eq!(
        fetch_note(&note_entry(false, true, FetchFacts::default())),
        None
    );
}
