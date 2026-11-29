//! （由 view/tests.rs 拆分，2026-10-29）
//! 注意：不用 `use super::*` 通配（gpui `test` 宏递归），依赖显式列举。

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::table::TableEvent;
use gpui_kit::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

use crate::channel::ExecChannel;
use crate::completion::{Candidate, CandidateKind, Catalog};
use crate::connection::SchemaInfo;
use crate::execution::{self, CommitReport, QueryData, QueryRunner};
use crate::export::RowKey;
use crate::model::{DocumentId, EditorMode};
use crate::service::OpenRequest;
use crate::shared::EditorShared;
use crate::view::host::EditorHostPanel;

use super::{
    bind_editor_keys, open_panel, run_statement, shared_with_document, wait_for_all_pending,
    wait_for_result,
};

use super::channels::{FakeCompletion, FakeProject};
use super::dialogs::{dialog_button_rendered, dialog_harness};

// ═══════════════════════════════════════════════════════════════════════

/// 假执行器（B15）：普通执行回一份**带两行**的结果（分析要桥接它），
/// `analyze` 记下收到的请求并回一条按桥接行数算的聚合结果
struct AnalysisRunner {
    seen: std::sync::Arc<std::sync::Mutex<Vec<crate::analysis::AnalysisRequest>>>,
}

impl QueryRunner for AnalysisRunner {
    fn run(
        &self,
                _document: &str,
        _connection: Option<&str>,
        _schema: Option<&str>,
        _channel: ExecChannel,
        _sql: &str,
        _options: execution::RunOptions,
    ) -> Result<QueryData, String> {
        Ok(QueryData {
            audit: None,
            columns: vec!["id".to_string(), "tag".to_string()],
            rows: vec![
                vec!["1".to_string(), "a".to_string()],
                vec!["2".to_string(), "b".to_string()],
            ],
            column_types: Vec::new(),
            elapsed_ms: 4,
            truncated: false,
            affected_rows: None,
            has_more: false,
            notice: None,
            fact: None,
            source_fact_table: None,
            source_fact_release: false,
            source_fact_set: 0,
        })
    }

    fn analyze(
        &self,
        request: &crate::analysis::AnalysisRequest,
        _document: &str,
    ) -> Result<QueryData, String> {
        self.seen.lock().expect("锁").push(request.clone());
        Ok(QueryData {
            audit: None,
            columns: vec!["行数".to_string()],
            rows: vec![vec![request.bridged_rows().to_string()]],
            column_types: Vec::new(),
            elapsed_ms: 2,
            truncated: false,
            affected_rows: None,
            has_more: false,
            // 与宿主同一口径：说明由执行器带回来
            notice: Some(request.notice()),
            fact: None,
            source_fact_table: None,
            source_fact_release: false,
            source_fact_set: 0,
        })
    }
}

/// 【B15】分析：SQL 与**已抓到的行**原样到执行器，结果落新结果集并带分析标记
#[gpui_kit::test]
fn analysis_sends_the_sql_and_the_grabbed_rows(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let shared = EditorShared::new();
    shared.attach_runner(std::sync::Arc::new(AnalysisRunner { seen: seen.clone() }));
    let id = shared
        .open(OpenRequest::untitled(
            "select id, tag from t",
            EditorMode::Sql,
        ))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);

    run_statement(
        cx,
        &panel,
        "select id, tag from t",
        execution::ResultPlacement::Replace,
    );
    assert_eq!(shared.results().set_count(&id), 1, "先有一份结果才能分析");

    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.run_analysis("SELECT count(*) AS \"行数\" FROM {table}".to_string(), cx)
        })
    });
    wait_for_all_pending(cx, &panel);

    let seen = seen.lock().expect("锁").clone();
    assert_eq!(seen.len(), 1, "预置项直接跑，不再问一遍");
    assert!(
        seen[0].sql.contains("{table}"),
        "占位符留给执行器替换：{}",
        seen[0].sql
    );
    assert_eq!(
        seen[0].columns,
        vec!["id".to_string(), "tag".to_string()],
        "列名照搬结果集"
    );
    assert_eq!(
        seen[0].rows,
        vec![
            vec!["1".to_string(), "a".to_string()],
            vec!["2".to_string(), "b".to_string()],
        ],
        "桥接的是已抓到的行"
    );
    assert_eq!(seen[0].dropped_rows, 0);

    assert_eq!(
        shared.results().set_count(&id),
        2,
        "分析落新结果集（原结果一行不动）"
    );
    // 落位口径与 B2/B10 一致：新一份**追加在后面**，不抢用户正在看的那份（不就地替换）
    let store = shared.results();
    let sets = store.sets(&id);
    let entry = sets.last().expect("分析结果应当在末尾");
    assert!(entry.analysis, "分析结果要带标记（界面据此不摆“刷新”）");
    assert_eq!(
        entry.title.as_deref(),
        Some(crate::analysis::ANALYSIS_TITLE),
        "标签上直接写“分析”"
    );
    assert_eq!(entry.columns, vec!["行数".to_string()]);
    assert_eq!(
        entry.lineage.as_deref(),
        Some("本地分析"),
        "血缘要说清这份不是原查询（工具栏的来源段）"
    );
    assert_eq!(
        store.active_index(&id),
        Some(1),
        "分析结果最新被选中（2026-10-27：每次执行切到最新）"
    );
    let message = cx
        .update(|_window, cx| panel.read(cx).message.clone())
        .expect("说明要留一句“基于多少行”");
    assert!(message.contains("基于已抓取的 2 行"), "{message}");
}

/// 【B15】空 SQL 不提交：本地就说清，不去打扰执行器
#[gpui_kit::test]
fn an_empty_analysis_sql_is_refused_locally(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let shared = EditorShared::new();
    shared.attach_runner(std::sync::Arc::new(AnalysisRunner { seen: seen.clone() }));
    let id = shared
        .open(OpenRequest::untitled(
            "select id, tag from t",
            EditorMode::Sql,
        ))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_statement(
        cx,
        &panel,
        "select id, tag from t",
        execution::ResultPlacement::Replace,
    );

    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.run_analysis("   \n".to_string(), cx))
    });
    wait_for_all_pending(cx, &panel);

    assert!(seen.lock().expect("锁").is_empty(), "没写东西就不该提交");
    assert_eq!(shared.results().set_count(&id), 1, "不产生结果集");
    let message = cx
        .update(|_window, cx| panel.read(cx).message.clone())
        .expect("要留一句可读的原因");
    assert!(message.contains("为空"), "{message}");
}

/// 【B15 切片二】自定义分析 SQL：对话框真打开、输入框与运行按钮真在
///
/// 点击按架构 §12 #29 的口径不赌（headless 下对话框的坐标与命中测试对不上），
/// 落地入口（带上 SQL 调 [`EditorHostPanel::run_analysis`]）由上一条用例盖住。
#[gpui_kit::test]
fn the_custom_analysis_dialog_opens_with_a_sql_box(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shared = EditorShared::new();
    shared.attach_runner(std::sync::Arc::new(AnalysisRunner {
        seen: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
    }));
    let id = shared
        .open(OpenRequest::untitled(
            "select id, tag from t",
            EditorMode::Sql,
        ))
        .id()
        .clone();
    let (harness, cx) = dialog_harness(cx, &shared, &id, "editor-analysis");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let panel = cx.update(|_window, cx| harness.read(cx).panels[0].clone());
    run_statement(
        cx,
        &panel,
        "select id, tag from t",
        execution::ResultPlacement::Replace,
    );

    cx.update(|window, cx| panel.update(cx, |panel, cx| panel.request_custom_analysis(window, cx)));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "自定义分析要先问一条 SQL"
    );
    assert!(
        cx.debug_bounds("editor-analysis-sql").is_some(),
        "输入框要真渲染（不是只有状态）"
    );
    assert!(
        dialog_button_rendered(cx, "editor-dialog-editor-analysis-run"),
        "运行按钮要真在"
    );

    // 没有结果集时不该弹框（没有行可桥接）：换成一份干净文档验证
    let empty_id = shared
        .open(OpenRequest::untitled("select 1", EditorMode::Sql))
        .id()
        .clone();
    let empty_panel = cx.update(|window, cx| {
        cx.new(|cx| EditorHostPanel::new(shared.clone(), empty_id, window, cx))
    });
    cx.update(|window, cx| {
        empty_panel.update(cx, |panel, cx| panel.request_custom_analysis(window, cx))
    });
    let message = cx
        .update(|_window, cx| empty_panel.read(cx).message.clone())
        .expect("要留一句可读的原因");
    assert!(message.contains("没有可分析的结果"), "{message}");
}

// ---------- 【T2a-4】单元格编辑：双击进入 / Enter 提交 / Esc 取消 / 失焦提交 ----------

/// orders 表假执行器：返回 `id, name` 两列两行（编辑判据要的是“结果里有主键列”）
struct OrdersRunner;

impl QueryRunner for OrdersRunner {
    fn run(
        &self,
                _document: &str,
        _connection: Option<&str>,
        _schema: Option<&str>,
        _channel: ExecChannel,
        _sql: &str,
        _options: execution::RunOptions,
    ) -> Result<QueryData, String> {
        Ok(QueryData {
            audit: None,
            columns: vec!["id".to_string(), "name".to_string()],
            rows: vec![
                vec!["1".to_string(), "alice".to_string()],
                vec!["2".to_string(), "bob".to_string()],
            ],
            column_types: Vec::new(),
            elapsed_ms: 5,
            truncated: false,
            affected_rows: None,
            has_more: false,
            notice: None,
            fact: None,
            source_fact_table: None,
            source_fact_release: false,
            source_fact_set: 0,
        })
    }
}

/// 【T2a-4】编辑就绪的共享状态：orders 结果（探测端口给主键）+ 绑定连接
///
/// 探测链路真实走通：执行回执入库前 `probe_primary_key` 从补全端口取主键列，
/// 判据（`cell_editable`）据此放行——不手动塞字段，测的就是生产路径。
fn edit_ready_shared(content: &str) -> (EditorShared, DocumentId) {
    let shared = EditorShared::new();
    shared.attach_runner(std::sync::Arc::new(OrdersRunner));
    shared.attach_completion(Rc::new(FakeCompletion {
        catalog: Catalog {
            objects: vec![Candidate::new("public.orders", CandidateKind::Table)],
            columns: vec![],
            truncated: false,
        },
        templates: vec![] as Vec<crate::completion::TemplateSnippet>,
    }));
    let id = shared
        .open(OpenRequest::untitled(content, EditorMode::Sql))
        .id()
        .clone();
    shared.update(|service| service.set_connection(&id, Some("P_orders".to_string())));
    (shared, id)
}

/// 把焦点交给正在编辑的编辑框（渲染出编辑框后调用）
///
/// 时机说明：进入编辑时 `render_edit_cell` 已把焦点指给编辑框，但**焦点事件要到
/// 下一帧才派发**（gpui 的 focus 更新在 draw 时落地），直接打字会丢在窗口级。
/// 这里再显式聚焦一次并补一帧，让打字稳定落在编辑框里。
fn focus_edit_input(cx: &mut VisualTestContext, panel: &Entity<EditorHostPanel>) {
    let handle = cx.update(|_window, cx| {
        panel
            .read(cx)
            .grid_for_test()
            .read(cx)
            .delegate()
            .edit_input()
            .expect("宿主已注入编辑框")
            .read(cx)
            .focus_handle(cx)
    });
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// 双击进入编辑 → 打字同步 → Enter 提交落变更集（链路：原生事件 + 内核事件 + 钩子）
#[gpui_kit::test]
fn cell_edit_enters_on_double_click_and_commits_on_enter(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);

    // 执行 → 结果带主键（探测链路真实走通）
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, &panel);
    assert!(
        shared
            .results()
            .active(&id)
            .is_some_and(|entry| entry.row_key().is_some()),
        "orders 结果应探测到主键 id"
    );

    // 双击 (0, 2)：组件列 0 是行号槽，列 2 = 数据列 1（name）→ 进入编辑
    cx.update(|_window, cx| {
        panel.read(cx).grid_for_test().update(cx, |_state, cx| {
            cx.emit(TableEvent::DoubleClickedCell(0, 2));
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx)); // 渲染编辑框（初值同步）
    assert!(
        cx.update(|_window, cx| {
            panel
                .read(cx)
                .grid_for_test()
                .read(cx)
                .delegate()
                .editing()
                .is_some()
        }),
        "双击后应进入编辑"
    );
    focus_edit_input(cx, &panel);

    // 打字：值变化同步到编辑态（`InputEvent::Change` → `sync_edit_value`）
    cx.simulate_keystrokes("2");
    let input_value = cx.update(|_window, cx| {
        panel
            .read(cx)
            .grid_for_test()
            .read(cx)
            .delegate()
            .edit_input()
            .map(|input| input.read(cx).value().to_string())
    });
    let value = cx.update(|_window, cx| {
        panel
            .read(cx)
            .grid_for_test()
            .read(cx)
            .delegate()
            .editing()
            .map(|edit| edit.value.clone())
    });
    assert_eq!(
        value.as_deref(),
        Some("alice2"),
        "输入应同步到编辑态（编辑框实体值={input_value:?}）"
    );

    // Enter → 提交 → 变更集（`PressEnter` → `commit_edit` → 钩子 → 权威存储）
    cx.simulate_keystrokes("enter");
    let change = shared
        .results()
        .change_set(&id, 0)
        .and_then(|changes| changes.pending().into_iter().next().cloned());
    assert_eq!(
        change.map(|c| (c.row, c.column, c.original, c.edited)),
        Some((0, 1, "alice".to_string(), "alice2".to_string())),
        "提交后权威变更集应有一条 (0,1) alice→alice2"
    );
}

/// Esc 取消：进了编辑、改了字，按 Esc 丢弃，变更集不动
#[gpui_kit::test]
fn cell_edit_esc_cancels_without_touching_changes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);

    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, &panel);

    // 进编辑（列 2 = name）→ 聚焦编辑框 → 打字 → Esc
    cx.update(|_window, cx| {
        panel.read(cx).grid_for_test().update(cx, |_state, cx| {
            cx.emit(TableEvent::DoubleClickedCell(1, 2));
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    focus_edit_input(cx, &panel);
    cx.simulate_keystrokes("x");
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 编辑态清空、变更集为空（Esc 取消 = 丢弃输入值）
    assert!(
        !cx.update(|_window, cx| {
            panel
                .read(cx)
                .grid_for_test()
                .read(cx)
                .delegate()
                .editing()
                .is_some()
        }),
        "Esc 后应退出编辑"
    );
    assert_eq!(
        shared
            .results()
            .change_set(&id, 0)
            .map(|changes| changes.pending_count()),
        Some(0),
        "Esc 取消不该落任何变更"
    );
}

// 失焦提交：`PressEnter | Blur` 在订阅里共用**同一提交分支**（commit_edit + 脏格投影），
// 其逻辑已被 `cell_edit_enters_on_double_click_and_commits_on_enter` 完整覆盖
// （同一分支、同一代码路径）。
//
// 为什么不写窗口级失焦用例：headless 里 `window.focus(&other_handle)` 只改窗口焦点
// 跟踪（`is_focused` 立即翻转），但**不派发元素级焦点事件**——`on_blur` 回调不触发、
// `InputEvent::Blur` 不 emit（实测补多帧 draw 仍无回调）。这是测试环境限制；真实窗口
// 焦点切换会派发（Input 内核的上下文菜单关闭等同样依赖它）。

// ---------- 【T2a-6】批量提交：四道防线拦截 / 回执组装成功与冲突 / 失败留痕 ----------

/// orders + 可控提交回执的假执行器：`run` 与 [`OrdersRunner`] 同数据；`commit_changes`
/// 返回测试预设的回执（成功带逐条影响行数 / 失败带原因）
struct CommitOrdersRunner {
    commit_result: std::sync::Mutex<Result<CommitReport, String>>,
}

impl QueryRunner for CommitOrdersRunner {
    fn run(
        &self,
                _document: &str,
        _connection: Option<&str>,
        _schema: Option<&str>,
        _channel: ExecChannel,
        _sql: &str,
        _options: execution::RunOptions,
    ) -> Result<QueryData, String> {
        Ok(QueryData {
            audit: None,
            columns: vec!["id".to_string(), "name".to_string()],
            rows: vec![
                vec!["1".to_string(), "alice".to_string()],
                vec!["2".to_string(), "bob".to_string()],
            ],
            column_types: Vec::new(),
            elapsed_ms: 5,
            truncated: false,
            affected_rows: None,
            has_more: false,
            notice: None,
            fact: None,
            source_fact_table: None,
            source_fact_release: false,
            source_fact_set: 0,
        })
    }

    fn commit_changes(
        &self,
        _connection: Option<&str>,
        _schema: Option<&str>,
        _channel: ExecChannel,
        _table: &str,
        _key: &RowKey,
        _updates: &str,
    ) -> Result<CommitReport, String> {
        self.commit_result.lock().unwrap().clone()
    }
}

/// 提交就绪：orders 结果 + 可控提交回执的执行器 + 绑定连接（编辑判据 / 探测链路同
/// [`edit_ready_shared`]；提交回执由测试预设）
fn commit_ready_shared(
    content: &str,
    commit_result: Result<CommitReport, String>,
) -> (EditorShared, DocumentId) {
    let shared = EditorShared::new();
    shared.attach_runner(std::sync::Arc::new(CommitOrdersRunner {
        commit_result: std::sync::Mutex::new(commit_result),
    }));
    shared.attach_completion(Rc::new(FakeCompletion {
        catalog: Catalog {
            objects: vec![Candidate::new("public.orders", CandidateKind::Table)],
            columns: vec![],
            truncated: false,
        },
        templates: vec![] as Vec<crate::completion::TemplateSnippet>,
    }));
    let id = shared
        .open(OpenRequest::untitled(content, EditorMode::Sql))
        .id()
        .clone();
    shared.update(|service| service.set_connection(&id, Some("P_orders".to_string())));
    (shared, id)
}

/// 直塞一格变更到权威变更集（测提交防线与回执组装，不重复走双击链路）
fn seed_cell_change(
    shared: &EditorShared,
    id: &DocumentId,
    row: usize,
    column: usize,
    original: &str,
    edited: &str,
) {
    shared.update_results(|store| {
        if let Some(index) = store.active_index(id) {
            store.mutate_change_set(id, index, |changes| {
                changes.upsert(crate::changes::CellChange::pending(
                    row, column, original, edited,
                ));
            });
        }
    });
}

/// 等提交回执被泵消化（真实提交线程 → 回执队列 → 泵 `drain_commit_notes`；带超时）
fn wait_commit_done(cx: &mut VisualTestContext, panel: &Entity<EditorHostPanel>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let done = cx.update(|_window, cx| {
            panel.update(cx, |panel, cx| {
                panel.drain_exec_results(cx);
                panel.commit_in_flight_for_test().is_none()
            })
        });
        if done {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "提交回执迟迟没回来");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// 执行出 orders 结果并等回填（T2a-6 用例共用开头）
fn run_orders_result(cx: &mut VisualTestContext, panel: &Entity<EditorHostPanel>) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, panel);
}

/// 提交成功：影响行数全 1 → 变更集全部移出待提交、无冲突；状态栏如实报数
#[gpui_kit::test]
fn commit_receipt_marks_committed_on_success(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared(
        "select * from orders",
        Ok(CommitReport {
            committed: 2,
            skipped: 0,
            per_statement: vec![1, 1],
            conflicts: vec![],
        }),
    );
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    // 两格待提交（行 0 列 1、行 1 列 1 = name 列）
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    seed_cell_change(&shared, &id, 1, 1, "bob", "bob2");

    // 提交请求被接受 → 记为在途（索引与语句→行/列映射都在，回执组装的原料）
    let ok = cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.submit_pending_changes(cx).is_ok())
    });
    assert!(ok, "有变更 + 源库通道 + 可编辑，提交应被接受");
    assert_eq!(
        cx.update(|_window, cx| panel.read(cx).commit_in_flight_for_test())
            .map(|(set, per_line, skipped)| (set, per_line, skipped)),
        Some((0, vec![(0, vec![1]), (1, vec![1])], 0)),
        "在途状态应带结果集下标与语句→行/列映射"
    );

    wait_commit_done(cx, &panel);

    // 全成功：两格都不再待提交、没有冲突；状态栏如实报数
    let store = shared.results();
    let set = store.change_set(&id, 0).expect("变更集在");
    assert_eq!(set.pending_count(), 0, "成功的变更应全部移出待提交");
    assert!(!set.has_conflicts(), "全成功不该有冲突");
    let message = cx
        .update(|_window, cx| panel.read(cx).message.clone())
        .expect("状态栏有消息");
    assert_eq!(message, "已提交 2 条变更", "{message}");
}

/// 冲突：影响行数 [1, 0] → 第一行标已提交、第二行标冲突；状态栏报"已提交 1 条变更（1 条冲突）"
#[gpui_kit::test]
fn commit_receipt_marks_conflicts_and_reports(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared(
        "select * from orders",
        Ok(CommitReport {
            committed: 1,
            skipped: 0,
            per_statement: vec![1, 0],
            conflicts: vec![],
        }),
    );
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    seed_cell_change(&shared, &id, 1, 1, "bob", "bob2");

    assert!(
        cx.update(|_window, cx| {
            panel.update(cx, |panel, cx| panel.submit_pending_changes(cx).is_ok())
        }),
        "提交应被接受"
    );
    wait_commit_done(cx, &panel);

    // 行 0 已提交（移出待提交）、行 1 冲突（留在冲突区给用户看，不是待提交也不是已提交）
    let store = shared.results();
    let set = store.change_set(&id, 0).expect("变更集在");
    assert_eq!(set.pending_count(), 0, "冲突与已提交都不算待提交");
    assert!(set.has_conflicts(), "有冲突要明示");
    assert_eq!(set.conflicts(), vec![(1, 1)], "冲突格应标在数据行 1 列 1");
    let message = cx
        .update(|_window, cx| panel.read(cx).message.clone())
        .expect("状态栏有消息");
    assert!(message.contains("已提交 1 条变更"), "{message}");
    assert!(message.contains("1 条冲突"), "{message}");
}

/// 提交失败：执行器报错 → 在途清空、变更集原样保留（用户可再提交），状态栏报失败原因
#[gpui_kit::test]
fn commit_failure_leaves_changes_intact(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared("select * from orders", Err("连接已断开".to_string()));
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");

    assert!(
        cx.update(|_window, cx| {
            panel.update(cx, |panel, cx| panel.submit_pending_changes(cx).is_ok())
        }),
        "请求本身要成功（失败在执行器那一步，不是提交被拦）"
    );
    wait_commit_done(cx, &panel);

    let store = shared.results();
    let set = store.change_set(&id, 0).expect("变更集在");
    assert_eq!(set.pending_count(), 1, "失败后变更保持待提交，用户可重试");
    assert!(!set.has_conflicts(), "失败不该被当成冲突");
    let message = cx
        .update(|_window, cx| panel.read(cx).message.clone())
        .expect("状态栏有消息");
    assert!(message.contains("批量提交失败：连接已断开"), "{message}");
}

/// 提交前防线：连接只读 / 项目只读 / 通道只读挂载 → 提交被拦（变更不离开）
#[gpui_kit::test]
fn submit_pending_changes_respects_three_guards(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared("select * from orders", Ok(CommitReport::default()));
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");

    // ① 连接只读（文档的连接只读维）
    shared.update(|service| {
        service.set_read_only(
            &id,
            crate::model::ReadOnly {
                editor: false,
                connection: true,
            },
        )
    });
    let reason = cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_pending_changes(cx).unwrap_err()
        })
    });
    assert!(reason.contains("连接为只读"), "{reason}");

    // ② 项目只读（项目锁那半）
    shared.update(|service| service.set_read_only(&id, crate::model::ReadOnly::none()));
    shared.attach_project(Rc::new(FakeProject { read_only: true }));
    let reason = cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_pending_changes(cx).unwrap_err()
        })
    });
    assert!(reason.contains("项目为只读"), "{reason}");
    shared.attach_project(Rc::new(FakeProject { read_only: false }));

    // ③ 通道只读挂载（加速档对源库是只读挂载，写回一律拒）
    shared.update(|service| service.set_channel(&id, ExecChannel::Accelerated));
    let reason = cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_pending_changes(cx).unwrap_err()
        })
    });
    assert!(reason.contains("源库通道"), "{reason}");

    // 变更全程没离开（防线拦截后仍待提交）
    let store = shared.results();
    let set = store.change_set(&id, 0).expect("变更集在");
    assert_eq!(set.pending_count(), 1, "被拦的提交不能把变更弄丢");
}

/// 无行标识：跑一份探测不到主键的结果（unknown_t 不在补全端口的主键表里）→ 整份只读
#[gpui_kit::test]
fn submit_pending_changes_refuses_without_row_key(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared("select * from unknown_t", Ok(CommitReport::default()));
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);
    assert!(
        shared
            .results()
            .active(&id)
            .map_or(true, |entry| entry.row_key().is_none()),
        "unknown_t 结果应探测不到主键"
    );

    // 直塞一格变更（绕过编辑判据，只测提交防线）→ 提交被拦
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    let reason = cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_pending_changes(cx).unwrap_err()
        })
    });
    assert!(reason.contains("没探测到主键"), "{reason}");
}

/// 没有待提交变更：提交入口直接说清楚（按钮不该亮）
#[gpui_kit::test]
fn submit_pending_changes_refuses_without_changes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared("select * from orders", Ok(CommitReport::default()));
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    let reason = cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_pending_changes(cx).unwrap_err()
        })
    });
    assert!(reason.contains("没有待提交的变更"), "{reason}");
}

/// T2a-7①：变更集计数口径（提交/回滚的**按钮组**已按 Q13 从工具栏裁掉，
/// 2026-11-24 T1；数据侧「改 N 格 = 待提交 N 处」这条仍然成立）。
///
/// 历史：这条用例原来靠 `editor-result-commit-group` 的出现证明「有变更就有入口」。
/// 入口撤了之后，UI 断言改成「不要再长回来」，计数改从权威变更集直接取。
#[gpui_kit::test]
fn pending_cell_changes_are_counted_without_a_commit_group(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared("select * from orders", Ok(CommitReport::default()));
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    // 未改格：没有待提交
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("editor-result-commit-group").is_none(),
        "提交/回滚组已随 Q13 裁掉，任何时候都不该出现"
    );

    // 改两格 → 权威变更集记两条
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    seed_cell_change(&shared, &id, 1, 1, "bob", "bob2");
    // 测试直塞变更不走编辑提交路径，投影需手动刷新（生产路径由提交回调自动 sync）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.sync_result_view(cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("editor-result-commit-group").is_none(),
        "改格也不会让工具栏长回提交组（入口在状态栏那套占位里，尚未接线）"
    );
    let count = shared
        .results()
        .change_set(&id, 0)
        .expect("变更集在")
        .pending_count();
    assert_eq!(count, 2, "计数来源应为权威变更集的待提交条数");
}

/// T2a-7②：提交请求被接受（在途）后，提交中再提交被拦（按钮置灰的行为侧）；
/// 回执全部成功回来后变更清空、按钮组消失（对齐 DBeaver：提交完就没有可提交的）
#[gpui_kit::test]
fn commit_controls_submit_then_vanish_on_receipt(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared(
        "select * from orders",
        Ok(CommitReport {
            committed: 1,
            skipped: 0,
            per_statement: vec![1],
            conflicts: vec![],
        }),
    );
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");

    // 提交请求被接受 → 在途；提交中再提交被拦（置灰对应的行为：不重复提交）
    assert!(
        cx.update(|_window, cx| {
            panel.update(cx, |panel, cx| panel.submit_pending_changes(cx).is_ok())
        }),
        "有变更时应接受提交"
    );
    let reason = cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_pending_changes(cx).unwrap_err()
        })
    });
    assert!(reason.contains("已有提交在进行中"), "{reason}");

    // 回执回来：提交成功 → 没有待提交 → 按钮组消失
    wait_commit_done(cx, &panel);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("editor-result-commit-group").is_none(),
        "提交全部成功后按钮组应消失"
    );
}

/// T2a-7③：撤销（回滚侧）→ 待提交变更全部丢弃、按钮组消失；冲突项保留（是证据，不抹掉）
#[gpui_kit::test]
fn discard_controls_clear_pending_and_keep_conflicts(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared("select * from orders", Ok(CommitReport::default()));
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);
    // 预置：1 条待提交 + 1 条冲突（冲突模拟提交回执留下的证据）
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    shared.update_results(|store| {
        store.mutate_change_set(&id, 0, |changes| {
            changes.upsert(crate::changes::CellChange::pending(1, 1, "bob", "bob2"));
            changes.mark_conflict(1, 1);
        });
    });
    assert_eq!(
        shared
            .results()
            .change_set(&id, 0)
            .map(|c| c.pending_count()),
        Some(1),
        "预置：待提交 1 条 + 冲突 1 条"
    );

    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.discard_pending_changes(cx));
    });
    let store = shared.results();
    let set = store.change_set(&id, 0).expect("变更集在");
    assert_eq!(set.pending_count(), 0, "撤销应清空待提交");
    assert_eq!(set.conflicts(), vec![(1, 1)], "冲突是证据，回滚不该抹掉");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("editor-result-commit-group").is_none(),
        "撤销后没有待提交变更，按钮组应消失"
    );
}

// ---------------------------------------------------------------------------
// T2c-1 连接 ▸ 库 ▸ Schema 面包屑（状态栏最左；可切换，参考 DBeaver）
// ---------------------------------------------------------------------------

/// T2c-1 假 schema 端口：内存列表，渲染路径可调（不做 I/O）
pub(crate) struct FakeSchemas(pub(crate) Vec<SchemaInfo>);

impl crate::connection::SchemasPort for FakeSchemas {
    fn schemas(&self, _conn_id: &str) -> Vec<SchemaInfo> {
        self.0.clone()
    }
}

pub(crate) fn schema_doc(shared: &EditorShared, id: &DocumentId) -> Option<String> {
    shared.document_schema(id)
}

/// T2c-1①：面包屑在「SQL 模式 + 绑定连接 + 有 schema 列表」时渲染；
/// 切 schema = 文档绑定真变；「使用连接默认」= 解绑（None）
#[gpui_kit::test]
fn breadcrumb_renders_and_switches_schema_binding(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let shared = EditorShared::new();
    shared.attach_schemas(Rc::new(FakeSchemas(vec![
        SchemaInfo {
            catalog: Some("rdb".to_string()),
            schema: "public".to_string(),
        },
        SchemaInfo {
            catalog: Some("rdb".to_string()),
            schema: "analytics".to_string(),
        },
    ])));
    let id = shared
        .open(OpenRequest::untitled("select 1", EditorMode::Sql))
        .id()
        .clone();
    shared.update(|service| service.set_connection(&id, Some("P_orders".to_string())));

    let (panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 【#47】面包屑已上抛全局状态栏（「连接 ▸ Schema」文本段）：编辑器面板内部不再渲染它
    assert!(
        cx.debug_bounds("editor-breadcrumb").is_none(),
        "面包屑上抛后，编辑器面板内部不应再渲染它"
    );
    // 未选 schema：文档绑定保持 None（不拿列表第一个假装是当前）；全局状态栏数据源同口径
    assert_eq!(schema_doc(&shared, &id), None);
    assert_eq!(
        cx.update(|_window, cx| panel.read(cx).status_snapshot(cx))
            .unwrap()
            .schema,
        None,
        "未选 schema 时全局状态栏快照 schema 应为 None"
    );

    // 菜单项点击与直接调 set_schema 是同一函数（headless 弹菜单不可靠，走提交函数纪律）：
    // 切到 analytics → 文档绑定真变 + 快照可见
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_schema(Some("analytics".to_string()), cx);
        });
    });
    assert_eq!(
        schema_doc(&shared, &id).as_deref(),
        Some("analytics"),
        "切 schema 必须落进文档绑定（不是纯 UI 装饰）"
    );
    assert_eq!(
        cx.update(|_window, cx| panel.read(cx).status_snapshot(cx))
            .unwrap()
            .schema
            .as_deref(),
        Some("analytics"),
        "全局状态栏快照要随绑定变化"
    );
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 「使用连接默认」= 解绑：绑定回 None
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_schema(None, cx);
        });
    });
    assert_eq!(
        schema_doc(&shared, &id),
        None,
        "「使用连接默认」应解绑文档级 schema"
    );
}

/// T2c-1②：没有 schema 列表（端口未接 / 连接无缓存）→ 面包屑不渲染
/// （退化为文本连接段——`labels` 的 connection 段兜底，不造一个假控件）
#[gpui_kit::test]
fn breadcrumb_absent_without_schema_port(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = shared_with_document(r"D:\sql\report.sql", "select 1");
    shared.update(|service| service.set_connection(&id, Some("P_orders".to_string())));
    let (_panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.debug_bounds("editor-breadcrumb").is_none(),
        "没有 schema 列表就不该有面包屑控件（文本连接段兜底）"
    );
}

/// T2c-1③：文本模式不显示面包屑（无 execute 能力 → 无连接概念）
#[gpui_kit::test]
fn breadcrumb_absent_in_text_mode(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let shared = EditorShared::new();
    shared.attach_schemas(Rc::new(FakeSchemas(vec![SchemaInfo {
        catalog: Some("rdb".to_string()),
        schema: "public".to_string(),
    }])));
    let id = shared
        .open(OpenRequest::untitled("随便记点什么", EditorMode::General))
        .id()
        .clone();
    shared.update(|service| service.set_connection(&id, Some("P_orders".to_string())));
    let (_panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.debug_bounds("editor-breadcrumb").is_none(),
        "文本模式是纯记事本：没有执行就没有面包屑"
    );
}

/// T2c-4：缩进重设真改文档状态 + 内核调用不 panic（重设菜单走「渲染断言 + 直调函数」纪律）
#[gpui_kit::test]
fn indent_reset_changes_document_and_renders(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = shared_with_document(r"D:\sql\indent.sql", "select 1");
    let (panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 默认（#48 设置默认：空格 × 4，非制表符；测试环境无 Settings global 走出厂默认 4）
    assert_eq!(shared.document_tab_size(&id), 4, "默认缩进宽度");
    assert!(!shared.document_hard_tabs(&id), "默认不用制表符");

    // 重设空格宽度为 4：文档状态真变 + 渲染正常（内核 set_tab_size 调用不 panic）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.set_tab_size(4, cx));
    });
    assert_eq!(shared.document_tab_size(&id), 4, "重设要落到文档上");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 切制表符：状态真变 + 宽度保留 + 渲染正常
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.set_hard_tabs(true, cx));
    });
    assert!(shared.document_hard_tabs(&id), "制表符开关要落到文档上");
    assert_eq!(shared.document_tab_size(&id), 4, "切制表符保留空格宽度");
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// 【第 57 批】状态栏「修改」钮的整链：面板 `begin_edit_cell` 读取选中格后
/// emit `TableEvent::DoubleClickedCell`，editor 宿主的订阅（`host/construct.rs:325`）
/// 应当像双击那样真的进入行内编辑。
///
/// 与 `cell_edit_enters_on_double_click_and_commits_on_enter` 的差别：那条直接用
/// `cx.emit` 打事件（只验订阅），这条从**面板的入口方法**走（验「修改」钮的落点）。
#[gpui_kit::test]
fn begin_edit_cell_request_enters_inline_editing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, &panel);

    // 选中 (0, 2)：组件列 2 = 第 1 个数据列（列 0 是行号槽）
    cx.update(|_window, cx| {
        panel.read(cx).grid_for_test().update(cx, |state, cx| {
            state.set_selected_cell(0, 2, cx);
        });
    });
    let results = cx.update(|_window, app| panel.read(app).result_panel_for_test());
    cx.update(|_window, cx| results.update(cx, |p, cx| p.begin_edit_cell(cx)));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.update(|_window, cx| {
            panel
                .read(cx)
                .grid_for_test()
                .read(cx)
                .delegate()
                .editing()
                .is_some()
        }),
        "「修改」钮应进入行内编辑（与双击同一链路）"
    );
}

/// 【第 61 批】右键「修改单元格」的整链：宿主分派 `BeginEditCellAt { row, col }`
/// → `panel.begin_edit_cell_at` → emit `DoubleClickedCell(row, col)` → 行内编辑。
///
/// 与上一批的差别：**不设选中格**——右键落点自带坐标、不读选区，这正是本批把两条
/// 入口分开的原因（`begin_edit_cell` 读选中格，`begin_edit_cell_at` 用给定格）。
#[gpui_kit::test]
fn begin_edit_cell_at_request_enters_inline_editing_without_a_selection(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, &panel);

    // 刻意不点格 / 不清选区：请求自带 (row, col)，组件列 2 = 第 1 个数据列
    cx.update(|window, cx| {
        panel.update(cx, |host, cx| {
            host.dispatch_result_request(
                result_panel::ports::ResultRequest::BeginEditCellAt { row: 0, col: 2 },
                window,
                cx,
            );
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.update(|_window, cx| {
            panel
                .read(cx)
                .grid_for_test()
                .read(cx)
                .delegate()
                .editing()
                .is_some()
        }),
        "右键落点请求应进入行内编辑（不依赖选中格）"
    );
}

/// 【第 67 批】右键「重置单元格」的整链（第二支）：`ResetCell` 请求 → 宿主从变更集
/// 移掉这一格 → 网格镜像的脏点跟着消失。
///
/// 对齐 DBeaver `ResultSetModel.resetCellValue:577-589`：`isChanged(attr)` 时按
/// `getChange` 的原始值回写。本仓的显示值本来就从 `entry.rows` 取，变更集里没这条
/// 之后自动回落，所以「检查变更集为空 + 网格脏点消失」就是这条链的验收口径。
#[gpui_kit::test]
fn reset_cell_request_reverts_a_cell_change(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    // 预置：第 0 行第 1 个数据列改过（变更集一条待提交）
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    cx.update(|_window, cx| panel.update(cx, |host, cx| host.sync_result_view(cx)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    // 【T1 2026-11-24】原来这里靠 `editor-result-commit-group` 出现来证明脏格进了镜像；
    // 提交组已按 Q13 裁掉，改从权威变更集确认预置生效（同一份数据，UI 不再承载证据）。
    assert_eq!(
        shared.results().change_set(&id, 0).map(|c| c.pending_count()),
        Some(1),
        "预置脏格：变更集里应有一条待提交"
    );

    // 右键「重置单元格」：组件列 2 → 内部折成数据列 1
    cx.update(|window, cx| {
        panel.update(cx, |host, cx| {
            host.dispatch_result_request(
                result_panel::ports::ResultRequest::ResetCell { row: 0, col: 2 },
                window,
                cx,
            );
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        shared
            .results()
            .change_set(&id, 0)
            .map_or(true, |changes| changes.peek(0, 1).is_none()),
        "重置后变更集里这一格要消失（显示回落数据原值）"
    );
    assert_eq!(
        shared.results().change_set(&id, 0).map(|c| c.pending_count()),
        Some(0),
        "没有别的待提交格，计数归零"
    );
    assert!(
        cx.debug_bounds("editor-result-commit-group").is_none(),
        "重置后没有待提交变更，按钮组应消失（网格镜像的脏点也跟着消失）"
    );
}

/// 【N2】右键「置为 NULL」的整链：`SetCellNull` 请求 → 宿主落一条**置空意图**的待提交
/// 变更（`edited_null = true`）→ 变更集里这一格可查、计数为 1。
///
/// 与「重置单元格」相反方向：那个删条目、这个建条目；与手敲编辑的区别在 `edited_null`
/// ——同样的 `edited == "NULL"`，一个写裸 `NULL`、一个写字面 `'NULL'`。
#[gpui_kit::test]
fn set_cell_null_request_marks_the_cell_as_null_intent(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    // 前提：这一格是正文（`alice`，非空），置空是一次有效编辑
    assert_eq!(
        shared.results().change_set(&id, 0).map(|c| c.pending_count()),
        Some(0),
        "起手没有脏格"
    );

    cx.update(|window, cx| {
        panel.update(cx, |host, cx| {
            host.dispatch_result_request(
                result_panel::ports::ResultRequest::SetCellNull { row: 0, col: 2 },
                window,
                cx,
            );
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    {
        let results = shared.results();
        let changes = results.change_set(&id, 0).expect("这一份结果应有变更集");
        let change = changes.peek(0, 1).expect("置空要落一条待提交变更");
        assert!(change.edited_null, "置空意图落在字段上（提交即 `name = NULL`）");
        assert_eq!(change.original, "alice", "原值留给撤销 / 冲突提示");
        assert_eq!(changes.pending_count(), 1, "待提交计数 1");
    }

    // 幂等：同一格再置一次不新增计数（upsert 只留最新一条）
    cx.update(|window, cx| {
        panel.update(cx, |host, cx| {
            host.dispatch_result_request(
                result_panel::ports::ResultRequest::SetCellNull { row: 0, col: 2 },
                window,
                cx,
            );
        });
    });
    assert_eq!(
        shared.results().change_set(&id, 0).map(|c| c.pending_count()),
        Some(1),
        "重复置空不叠加"
    );
}

/// 【第 67 批】右键「重置单元格」的整链（第一支）：行已被标记删除 → 重置 = **撤销删除**，
/// 这一格不动。
///
/// 对齐 DBeaver `ResultSetModel.resetCellValue:572-575`（`STATE_REMOVED` →
/// `setState(STATE_NORMAL)` 后 `return`）。顺序有意：行恢复优先，格后处理。
#[gpui_kit::test]
fn reset_cell_request_restores_a_marked_row(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    // 预置：第 0 行标了删除 + 这一格也改过（两支同时成立，看第一支优先）
    shared.update_results(|store| {
        store.mutate_local_rows(&id, 0, |set| set.mark_deleted(0));
    });
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    cx.update(|_window, cx| panel.update(cx, |host, cx| host.sync_result_view(cx)));
    assert!(
        cx.update(|_window, cx| {
            panel
                .read(cx)
                .grid_for_test()
                .read(cx)
                .delegate()
                .is_deleted_row(0)
        }),
        "预置已删行：网格镜像里第 0 行是删除态"
    );

    cx.update(|window, cx| {
        panel.update(cx, |host, cx| {
            host.dispatch_result_request(
                result_panel::ports::ResultRequest::ResetCell { row: 0, col: 2 },
                window,
                cx,
            );
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        !shared
            .results()
            .local_rows(&id, 0)
            .is_some_and(|set| set.is_deleted(0)),
        "重置撤销了删除标记（行回正常态）"
    );
    assert!(
        cx.update(|_window, cx| {
            !panel
                .read(cx)
                .grid_for_test()
                .read(cx)
                .delegate()
                .is_deleted_row(0)
        }),
        "网格镜像的删除态同步清掉"
    );
    assert!(
        shared
            .results()
            .change_set(&id, 0)
            .is_some_and(|changes| changes.peek(0, 1).is_some()),
        "第一支 return：这一格的变更不动（行恢复优先）"
    );
}

/// 【第 59 批】结果网格 `ENTER` = 行内编辑（DBeaver `CMD_ROW_EDIT_INLINE`，
/// `plugin.xml:1072`；键位 context = `RESULT_GRID_CONTEXT`）。
///
/// 与上一批（`begin_edit_cell_request_enters_inline_editing`）的差别：那条直接调面板方法，
/// 这条从**真按键**走完整条 dispatch（keybinding → editor 的 `on_action` → 面板 emit → 宿主）。
#[gpui_kit::test]
fn enter_key_on_the_grid_enters_cell_editing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, &panel);

    // 选中 (0, 2)：组件列 2 = 第 1 个数据列
    cx.update(|_window, cx| {
        panel.read(cx).grid_for_test().update(cx, |state, cx| {
            state.set_selected_cell(0, 2, cx);
        });
    });
    // 焦点交给网格（`DataTable` 自己 `track_focus`，用的就是 `TableState` 的 handle），
    // 按键才会落在 `RESULT_GRID_CONTEXT` 的 dispatch path 上
    let grid_focus = cx.update(|_window, app| {
        use gpui_kit::Focusable as _;
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.update(|_window, cx| {
            panel
                .read(cx)
                .grid_for_test()
                .read(cx)
                .delegate()
                .editing()
                .is_some()
        }),
        "网格里按 ENTER 应进入行内编辑（与双击 / 状态栏「修改」同一条链）"
    );
}

/// 【第 68 批】结果网格 `Ctrl+S` = 提交待提交变更（DBeaver `CMD_APPLY_CHANGES`，
/// `plugin.xml:1082`；键位 context = `RESULT_GRID_CONTEXT`）。
///
/// 三件事一起守：① 网格里的 `Ctrl+S` **不再**走 `editor` context 的「保存文档」；
/// ② 提交走的是与工具栏钮同一段（`commit_pending_from_ui` → 四道复核 → 在途）；
/// ③ 没有待提交时按键不静默吞掉——顶部提示说清原因。
#[gpui_kit::test]
fn ctrl_s_on_the_grid_commits_pending_changes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = commit_ready_shared(
        "select * from orders",
        Ok(CommitReport {
            committed: 2,
            skipped: 0,
            per_statement: vec![1, 1],
            conflicts: vec![],
        }),
    );
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    // 焦点交给网格（`DataTable` 自己 `track_focus`）——按键才落在 `RESULT_GRID_CONTEXT`
    let grid_focus = cx.update(|_window, app| {
        use gpui_kit::Focusable as _;
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));

    // 先把「没有待提交」这一段走掉：按键仍在、但不是静默无反应
    cx.simulate_keystrokes("ctrl-s");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.update(|_window, cx| panel.read(cx).commit_in_flight_for_test().is_none()),
        "没有待提交变更时不发起提交"
    );
    assert!(
        cx.update(|_window, cx| panel
            .read(cx)
            .message
            .as_deref()
            .is_some_and(|m| m.contains("没有待提交"))),
        "被拦时要留下可读原因（状态栏提示，不是静默无反应）"
    );

    // 预置两条待提交（与第 66 批提交用例同一造法：行 0 列 1、行 1 列 1 = name 列）
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    seed_cell_change(&shared, &id, 1, 1, "bob", "bob2");
    cx.update(|_window, cx| panel.update(cx, |host, cx| host.sync_result_view(cx)));

    cx.simulate_keystrokes("ctrl-s");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.update(|_window, cx| panel.read(cx).commit_in_flight_for_test().is_some()),
        "网格里按 Ctrl+S 应发起提交（与工具栏「提交 N 处」同一段）"
    );

    // 回执回来：待提交清空（提交成功）
    wait_commit_done(cx, &panel);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        shared
            .results()
            .change_set(&id, 0)
            .map(|changes| changes.pending_count()),
        Some(0),
        "提交成功后没有待提交变更"
    );
    assert!(
        cx.debug_bounds("editor-result-commit-group").is_none(),
        "按钮组随之消失"
    );
}

/// 【第 69 批】行级键位：`ALT+INSERT` 新增 / `CTRL+ALT+INSERT` 复制 / `ALT+DELETE` 删除
/// （DBeaver `plugin.xml:1073/1075/1079`，context 都是 `...resultset.focused`）。
///
/// 三条都与状态栏三钮同源（`insert_local_row` / `duplicate_local_row` /
/// `delete_local_row`）：键盘只是多一个入口，断言落在共享状态上；已删行再按删除
/// 要有可读原因（键位没有灰态）。
#[gpui_kit::test]
fn row_keys_insert_duplicate_and_delete_the_selected_row(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);
    // 面板子实体（行级选中态与可用态都在它身上：`set_selected_row` / `row_target_state`）
    let result_panel = cx.update(|_window, cx| panel.read(cx).result_panel.clone());

    // 焦点交给网格（`DataTable` 自己 `track_focus`），按键才落在 `RESULT_GRID_CONTEXT`
    let grid_focus = cx.update(|_window, app| {
        use gpui_kit::Focusable as _;
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));

    // 整行选中第 1 行（1 基 → 视图行 0）：行级动作要 currentRow
    //（`status.selected_row` 是唯一口径，与状态栏三钮同源）
    cx.update(|_window, cx| {
        result_panel.update(cx, |panel, cx| panel.set_selected_row(Some(1), cx))
    });
    assert_eq!(
        cx.update(|_window, cx| result_panel.read(cx).row_target_state(cx).row),
        Some(0),
        "行级键位的目标行要能从状态行折出来（1 基 → 0 基）"
    );

    let local_count = |_: &mut VisualTestContext| {
        shared
            .results()
            .local_rows(&id, 0)
            .map(|set| set.local_count())
            .unwrap_or(0)
    };
    let deleted_count = |_: &mut VisualTestContext| {
        shared
            .results()
            .local_rows(&id, 0)
            .map(|set| set.deleted_count())
            .unwrap_or(0)
    };

    // ALT+INSERT：追加一条本地空行
    cx.simulate_keystrokes("alt-insert");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(local_count(cx), 1, "ALT+INSERT 应新增一条本地行");
    // 既有口径：行级动作走 `sync_result_view`，它把 `status.selected_row` 重置为 None
    //（选中态由 `SelectRow` 事件增量补）。所以后面的键前要重新选行——真实用户也
    // 是这样：插入后组件重建数据，状态行不再记「已选第 N 行」。
    assert_eq!(
        cx.update(|_window, cx| result_panel.read(cx).row_target_state(cx).row),
        None,
        "sync 会清掉当前行（既有口径，见 §9.52.5）"
    );

    // CTRL+ALT+INSERT：复制选中行 → 又一条本地行
    cx.update(|_window, cx| {
        result_panel.update(cx, |panel, cx| panel.set_selected_row(Some(1), cx))
    });
    cx.simulate_keystrokes("ctrl-alt-insert");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(local_count(cx), 2, "CTRL+ALT+INSERT 应复制出一条本地行");

    // ALT+DELETE：底层行打删除标记
    cx.update(|_window, cx| {
        result_panel.update(cx, |panel, cx| panel.set_selected_row(Some(1), cx))
    });
    cx.simulate_keystrokes("alt-delete");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(deleted_count(cx), 1, "ALT+DELETE 应标记删除选中行");

    // 已删行再按删除：不重复入栈，且留可读原因
    cx.update(|_window, cx| {
        result_panel.update(cx, |panel, cx| panel.set_selected_row(Some(1), cx))
    });
    cx.simulate_keystrokes("alt-delete");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(deleted_count(cx), 1, "已删行再删是空操作，不重复入栈");
    assert!(
        cx.update(|_window, cx| panel
            .read(cx)
            .message
            .as_deref()
            .is_some_and(|m| m.contains("已标记删除"))),
        "已删行上按删除要留状态栏原因（键位没有灰态）"
    );
}

/// 【第 69 批】`CTRL+D` / `CTRL+ALT+D` 邻行复制（DBeaver `plugin.xml:1077/1078`）。
///
/// 两支：越界留提示（不静默吞键）；越界之外把相邻行的值逐格写进当前行
/// （底层行走变更集 → 待提交计数增加，可撤销可提交）。
#[gpui_kit::test]
fn row_keys_copy_values_from_adjacent_rows(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);
    let result_panel = cx.update(|_window, cx| panel.read(cx).result_panel.clone());

    let grid_focus = cx.update(|_window, app| {
        use gpui_kit::Focusable as _;
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));

    // 首行（视图行 0）按 CTRL+D：上面没有行 → 提示，且不动数据
    cx.update(|_window, cx| {
        result_panel.update(cx, |panel, cx| panel.set_selected_row(Some(1), cx))
    });
    cx.simulate_keystrokes("ctrl-d");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.update(|_window, cx| panel
            .read(cx)
            .message
            .as_deref()
            .is_some_and(|m| m.contains("上面没有可复制的行"))),
        "首行按 CTRL+D 要留可读原因"
    );
    assert_eq!(
        shared
            .results()
            .change_set(&id, 0)
            .map(|changes| changes.pending_count()),
        Some(0),
        "越界不该写任何格"
    );

    // 第 2 行（视图行 1）按 CTRL+D：把第 1 行的值填进来 → 变更集出现待提交
    cx.update(|_window, cx| {
        result_panel.update(cx, |panel, cx| panel.set_selected_row(Some(2), cx))
    });
    cx.simulate_keystrokes("ctrl-d");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        shared
            .results()
            .change_set(&id, 0)
            .is_some_and(|changes| changes.pending_count() > 0),
        "CTRL+D 应把上一行的值写进当前行（走变更集）"
    );
}

/// 【第 70 批】`CTRL+G` = 行号跳转（DBeaver `CMD_GO_TO_ROW` → `GotoLineDialog`，
/// `plugin.xml:1091`，context = `...resultset.focused`）。
///
/// 本仓不弹对话框：键位把状态栏那口常驻行号框准备好（清空 value、placeholder 写当前
/// 行号）并把焦点交进去；用户敲数字即跳（`InputEvent::Change` → `GoRow`）；
/// `ENTER` 把焦点交回网格。
///
/// 断言分两段，各自钉住一环：
/// 1. 敲 `2` 之后当前行变 2 —— 说明焦点真的进了输入框（否则 `2` 落在网格上，
///    `DataTable` 不认数字键，`GoRow` 根本入不了队）；
/// 2. `ENTER` 之后 `ALT+INSERT` 能新增本地行 —— 说明焦点回到了网格、`RESULT_GRID_CONTEXT`
///    重新在焦点路径上（否则键位全哑）。
#[gpui_kit::test]
fn the_goto_row_key_prepares_the_row_input_and_enter_returns_to_the_grid(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);
    let result_panel = cx.update(|_window, cx| panel.read(cx).result_panel.clone());

    // 焦点交给网格（行号跳转的键位挂在 `RESULT_GRID_CONTEXT` 上）
    let grid_focus = cx.update(|_window, app| {
        use gpui_kit::Focusable as _;
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));

    // 先停在第 1 行（1 基）
    cx.update(|_window, cx| {
        result_panel.update(cx, |panel, cx| panel.set_selected_row(Some(1), cx))
    });
    cx.simulate_keystrokes("ctrl-g");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 焦点已在行号框：敲 `2` 立刻跳到第 2 行
    cx.simulate_keystrokes("2");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        cx.update(|_window, cx| result_panel
            .read(cx)
            .status()
            .and_then(|status| status.selected_row)),
        Some(2),
        "CTRL+G 之后敲行号要真的跳过去（证明焦点进了输入框）"
    );

    // ENTER：焦点交回网格 → 网格键位恢复
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_keystrokes("alt-insert");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        shared
            .results()
            .local_rows(&id, 0)
            .map(|set| set.local_count())
            .unwrap_or(0),
        1,
        "ENTER 之后焦点回到网格：ALT+INSERT 应生效（否则焦点还留在状态栏输入框）"
    );
}

/// 【第 59 批】`Ctrl+反引号` = 切换表示（DBeaver `CMD_SWITCH_PRESENTATION`，
/// `plugin.xml:1059`；本仓两档：网格 ⇄ 文本）。
#[gpui_kit::test]
fn ctrl_backtick_on_the_grid_cycles_presentation(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, &panel);

    let results = cx.update(|_window, app| panel.read(app).result_panel_for_test());
    let before = cx.update(|_window, app| results.read(app).presentation());

    let grid_focus = cx.update(|_window, app| {
        use gpui_kit::Focusable as _;
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));
    cx.simulate_keystrokes("ctrl-`");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let after = cx.update(|_window, app| results.read(app).presentation());
    assert_ne!(before, after, "`Ctrl+反引号` 应切到下一个呈现");
    assert_eq!(after, before.next(), "循环语义：当前档的 `next()`");
}

/// 【第 60 批】文本态下 `Ctrl+反引号` 能切回网格（面板层键位上下文）。
///
/// 这是第 59 批登记的盲区：文本态下网格整块不渲染，`RESULT_GRID_CONTEXT` 不在焦点
/// 路径上（焦点退化到窗口根），`Ctrl+反引号` 什么也不做。本批的修法 = 面板根挂
/// `RESULT_PANEL_CONTEXT` + 切呈现后由宿主把焦点移交过去（`presentation_focus_target`）。
#[gpui_kit::test]
fn ctrl_backtick_returns_from_the_text_presentation(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);

    let (shared, id) = edit_ready_shared("select * from orders");
    let (panel, cx) = open_panel(cx, &shared, &id);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let handle = cx.update(|_window, cx| panel.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("ctrl-enter");
    wait_for_result(cx, &panel);

    let results = cx.update(|_window, app| panel.read(app).result_panel_for_test());

    // 第一次：网格 → 文本（焦点在网格上，由宿主切完后移交到面板根）
    let grid_focus = cx.update(|_window, app| {
        use gpui_kit::Focusable as _;
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));
    cx.simulate_keystrokes("ctrl-`");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        cx.update(|_window, app| results.read(app).presentation()),
        result_panel::ports::Presentation::Text,
        "第一次 `Ctrl+反引号` 应切到文本态"
    );

    // 第二次：网格已不在树里，焦点在面板根 —— 面板层上下文必须接住
    cx.simulate_keystrokes("ctrl-`");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        cx.update(|_window, app| results.read(app).presentation()),
        result_panel::ports::Presentation::Grid,
        "文本态下 `Ctrl+反引号` 应切回网格（面板层键位上下文）"
    );
}

/// 【第 74 批】`CTRL+R` = 撤销全部未提交变更
/// （DBeaver `CMD_REJECT_CHANGES` → `rejectChanges()`，`plugin.xml:1083`；
/// `ResultSetHandlerMain:313-314`）。
///
/// 钉三件事：
/// 1. 没有待提交时按键**不静默**：DBeaver 那边 `!isDirty()` 直接 return
///    （`ResultSetViewer:4787-4789`），本仓键位层口径是「不可用留提示」（第 69 批）；
/// 2. 有待提交时真的清空，并说「已撤销」；
/// 3. 冲突项保留（是证据）——键位与工具栏「回滚」钮同走 `discard_pending_changes`，
///    键位不另写一套判定。
#[gpui_kit::test]
fn the_reject_key_discards_pending_but_keeps_conflicts(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    bind_editor_keys(cx);
    let (shared, id) = commit_ready_shared("select * from orders", Ok(CommitReport::default()));
    let (panel, cx) = open_panel(cx, &shared, &id);
    run_orders_result(cx, &panel);

    // 焦点交给网格：`ctrl-r` 只挂在 `RESULT_GRID_CONTEXT` 上
    let grid_focus = cx.update(|_window, app| {
        panel.read(app).grid_for_test().read(app).focus_handle(app)
    });
    cx.update(|window, cx| window.focus(&grid_focus, cx));

    // ① 什么都没改时按键：只留一句提示，状态不动
    assert_eq!(
        shared
            .results()
            .change_set(&id, 0)
            .map(|changes| changes.pending_count()),
        Some(0),
        "前置：没有待提交"
    );
    cx.simulate_keystrokes("ctrl-r");
    cx.run_until_parked();
    let message = cx
        .update(|_window, cx| panel.read(cx).message.clone())
        .unwrap_or_default();
    assert!(
        message.contains("没有可撤销的变更"),
        "键位不可用要留提示（第 69 批口径），实际是：{message}"
    );

    // ② 预置 1 条待提交 + 1 条冲突（冲突模拟提交回执留下的证据）
    seed_cell_change(&shared, &id, 0, 1, "alice", "alice2");
    shared.update_results(|store| {
        store.mutate_change_set(&id, 0, |changes| {
            changes.upsert(crate::changes::CellChange::pending(1, 1, "bob", "bob2"));
            changes.mark_conflict(1, 1);
        });
    });
    assert_eq!(
        shared
            .results()
            .change_set(&id, 0)
            .map(|changes| changes.pending_count()),
        Some(1),
        "预置：待提交 1 条 + 冲突 1 条"
    );

    cx.simulate_keystrokes("ctrl-r");
    cx.run_until_parked();

    let store = shared.results();
    let set = store.change_set(&id, 0).expect("变更集在");
    assert_eq!(set.pending_count(), 0, "键位要真的清空待提交");
    assert_eq!(set.conflicts(), vec![(1, 1)], "冲突是证据，回滚不抹掉");
    let message = cx
        .update(|_window, cx| panel.read(cx).message.clone())
        .unwrap_or_default();
    assert!(
        message.contains("已撤销未提交的变更"),
        "清完要说一句，实际是：{message}"
    );
}

// ---------- 【R3】内核输入行：回车提交 ----------

/// 回车必须真的走到提交路径：订阅若没接上、或被 drop（句柄没随面板存活），
/// 等待态不会被取走，这条必红。
///
/// 内核故意给一个不存在的 id：回送必然失败，失败原因落到消息栏——这就是
/// 「回车 → `submit_notebook_input` → `shared.kernel_input`」整条链通了的证据。
#[gpui_kit::test]
fn notebook_input_enter_submits_to_kernel_port(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shared = EditorShared::new();
    let id = shared
        .open(OpenRequest::untitled("", EditorMode::Analysis))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);

    // 预设一条等待态（等价于 pump 刚收到 `InputRequest`）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, _cx| {
            panel.nb_pending = Some(crate::view::host::NotebookInputRequest {
                cell_id: "c1".to_string(),
                kernel_id: "no-such-kernel".to_string(),
                prompt: "name? ".to_string(),
                password: false,
            });
        });
    });

    // 在面板 update 之外 emit：订阅回调要借面板本身，面板正被 update 时 emit 会重入
    let input = cx.update(|_window, cx| panel.read(cx).nb_input.clone());
    cx.update(|_window, cx| {
        input.update(cx, |_state, cx| {
            cx.emit(gpui_kit::component::input::InputEvent::PressEnter {
                secondary: false,
                shift: false,
            });
        });
    });
    cx.run_until_parked();

    let (message, pending) = cx.update(|_window, cx| {
        let panel = panel.read(cx);
        (panel.message.clone(), panel.nb_pending.is_some())
    });
    let message = message.expect("回送失败要留一句原因（说明回车真的走到了提交路径）");
    assert!(message.contains("未启动"), "实际是：{message}");
    assert!(!pending, "一条 input_request 只回一次：等待态要被取走");
}

/// 【R3】等待态与遮挡态成对：密码请求 → 输入框遮挡；换普通请求 → 还原；回送后 → 还原
///
/// 区分性：若登记等待态时忘了同步遮挡（或只在设「遮挡」时不还原），第二条断言
/// （普通请求不遮挡）与第三条（回送后不遮挡）必红——那正是「上一条 `getpass()` 之后
/// 的下一条 `input()` 继续遮挡」这个错误的形状。
#[gpui_kit::test]
fn notebook_input_masks_password_requests_only(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shared = EditorShared::new();
    let id = shared
        .open(OpenRequest::untitled("", EditorMode::Analysis))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);

    let request = |prompt: &str, password: bool| crate::view::host::NotebookInputRequest {
        cell_id: "c1".to_string(),
        kernel_id: "no-such-kernel".to_string(),
        prompt: prompt.to_string(),
        password,
    };
    let masked = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_window, cx| {
            panel
                .read(cx)
                .nb_input
                .read(cx)
                .presentation()
                .is_masked()
        })
    };

    // ① 密码请求 → 遮挡（`getpass()` 的回显不能明文）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(Some(request("Password: ", true)), cx);
        });
    });
    cx.run_until_parked();
    assert!(masked(cx), "密码请求要遮挡回显");

    // ② 换成普通 `input()` → 还原（否则下一条请求会继续遮挡）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(Some(request("name? ", false)), cx);
        });
    });
    cx.run_until_parked();
    assert!(!masked(cx), "普通请求不得遮挡");

    // ③ 再设密码请求，回送一次（内核不存在 → 失败路径）→ 遮挡要还原
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(Some(request("Password: ", true)), cx);
        });
    });
    cx.run_until_parked();
    assert!(masked(cx), "回到密码请求要重新遮挡");
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_notebook_input("secret".to_string(), cx);
        });
    });
    cx.run_until_parked();
    assert!(!masked(cx), "回送后（输入行撤掉）不得继续遮挡");
}

/// 【R3】上一条请求的值不能漏进下一条输入行
///
/// 要防的具体事故：`getpass()` → 用户敲进密码 → 回送失败（内核已停）→ 等待态取走、
/// 遮挡还原，但值留在 `InputBaseState` 里；下一条普通 `input()` 一登记，同一个输入框
/// 就把那个密码**明文**显示出来。
///
/// 区分性：修之前第二条与第四条断言必红（值还在）；只修「回送失败也清空」而漏了
/// 「新请求登记时清空」，第三条仍红（绕过回送直接注入的值会漏过去）。
#[gpui_kit::test]
fn notebook_input_never_carries_a_value_into_the_next_request(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shared = EditorShared::new();
    let id = shared
        .open(OpenRequest::untitled("", EditorMode::Analysis))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);

    let request = |password: bool| crate::view::host::NotebookInputRequest {
        cell_id: "c1".to_string(),
        kernel_id: "no-such-kernel".to_string(),
        prompt: if password { "Password: " } else { "name? " }.to_string(),
        password,
    };
    let value = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_window, cx| panel.read(cx).nb_input.read(cx).value().to_string())
    };
    let masked = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_window, cx| {
            panel
                .read(cx)
                .nb_input
                .read(cx)
                .presentation()
                .is_masked()
        })
    };

    // 密码请求 → 敲进一个密码 → 回送（内核不存在，走失败路径）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(Some(request(true)), cx);
        });
    });
    cx.run_until_parked();
    assert!(masked(cx), "密码请求要遮挡");
    cx.update(|window, cx| {
        let input = panel.read(cx).nb_input.clone();
        input.update(cx, |state, cx| state.set_value("secret".to_string(), window, cx));
    });
    assert_eq!(value(cx), "secret");
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_notebook_input("secret".to_string(), cx);
        });
    });
    cx.run_until_parked();
    assert!(value(cx).is_empty(), "回送后（含失败路径）不得把值留在状态里");
    assert!(!masked(cx), "回送后遮挡要还原");

    // 绕过回送直接把值灌进输入框，再登记一条普通请求：新请求必须从空开始
    cx.update(|window, cx| {
        let input = panel.read(cx).nb_input.clone();
        input.update(cx, |state, cx| state.set_value("leftover".to_string(), window, cx));
    });
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(Some(request(false)), cx);
        });
    });
    cx.run_until_parked();
    assert!(
        value(cx).is_empty(),
        "新请求要清掉上一条的值，否则密码会明文漏到下一条提示里"
    );
    assert!(!masked(cx), "普通请求不遮挡");

    // 撤销等待态（中断 / 收口）也要当场清值，不留到下一请求才清
    cx.update(|window, cx| {
        let input = panel.read(cx).nb_input.clone();
        input.update(cx, |state, cx| state.set_value("half-typed".to_string(), window, cx));
    });
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.notebook_cancel_run(cx));
    });
    cx.run_until_parked();
    assert!(value(cx).is_empty(), "撤销等待态后不得把半截输入留在状态里");
    assert!(
        cx.update(|_window, cx| panel.read(cx).nb_pending.is_none()),
        "中断后等待态要撤掉"
    );
}

/// 【R3】输入行的渲染：等待态在 → 行真的画出来；换到别的单元 / 撤掉 → 不画
///
/// 此前只钉了状态（`nb_pending`、`masked`、值），「行到底有没有被画出来」没有证据：
/// `analysis.rs` 里那处 `when_some(pending_input.filter(|p| p.cell_id == cell.id))` 若被
/// 删掉或条件写反，状态用例全绿，用户却什么都看不到、`input()` 永远停在「运行中…」。
///
/// 两个 GPUI 0.9 起的测试前提（都不是本用例的断言对象，但不做就直接查不到）：
/// - 手动 `draw` 只重放保留帧，必须 `window.refresh()` 置脏才会重建面板；
/// - `debug_bounds` 按 `debug_selector` 找元素（`div` 只给 `.id()` 查不到，故
///   `input_row` 补了同名锚点）。
#[gpui_kit::test]
fn notebook_input_row_is_drawn_only_while_waiting(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shared = EditorShared::new();
    let id = shared
        .open(OpenRequest::untitled("", EditorMode::Analysis))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);

    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.notebook_add_cell(&id, crate::cell::CellLanguage::Python, window, cx);
        });
    });
    let cell_id = shared.notebook_cells(&id)[0].id.clone();
    let draw = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.sync_cell_editors(window, cx));
            window.refresh();
            window.draw(cx).clear(cx);
        })
    };
    draw(cx);

    let row = |cx: &mut gpui_kit::VisualTestContext| cx.debug_bounds("editor-nb-input-row");
    assert!(
        row(cx).is_none(),
        "没有等待态时不该画输入行（画了会一直挂在已完成的卡片上）"
    );

    // 等待态挂到当前单元 → 行出现，且有实际尺寸
    let request = |cell_id: &str| crate::view::host::NotebookInputRequest {
        cell_id: cell_id.to_string(),
        kernel_id: "python3".to_string(),
        prompt: "name? ".to_string(),
        password: false,
    };
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(Some(request(&cell_id)), cx);
        });
    });
    draw(cx);
    let bounds = row(cx).expect("等待态在时输入行必须画出来");
    assert!(
        bounds.size.width.as_f32() > 0.0 && bounds.size.height.as_f32() > 0.0,
        "输入行要有实际尺寸：{bounds:?}"
    );

    // 请求指向别的单元 → 不画（行只跟在正在等的那个单元上）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(Some(request("another-cell")), cx);
        });
    });
    draw(cx);
    assert!(
        row(cx).is_none(),
        "等待态不在这个单元上时不该画行（否则会在错误的卡片上显示提示串）"
    );

    // 撤掉等待态 → 行消失
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| panel.set_notebook_pending(None, cx));
    });
    draw(cx);
    assert!(row(cx).is_none(), "收口 / 中断后输入行要撤掉");
}

/// 【R3】焦点交接：等待态出现 → 焦点进输入框；撤掉 → 焦点交回面板
///
/// 后半句比前半句更要紧：行撤掉后输入框不再绘制，焦点若还留在它身上，用户敲的字会全被
/// 一个看不见的控件吞掉——表现就是「分析模式突然不能打字了」，而且只在运行时出现。
#[gpui_kit::test]
fn notebook_input_takes_focus_and_gives_it_back(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shared = EditorShared::new();
    let id = shared
        .open(OpenRequest::untitled("", EditorMode::Analysis))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);

    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.notebook_add_cell(&id, crate::cell::CellLanguage::Python, window, cx);
        });
    });
    let cell_id = shared.notebook_cells(&id)[0].id.clone();

    let input_focus = cx.update(|_window, cx| panel.read(cx).nb_input.read(cx).focus_handle(cx).clone());
    let panel_focus = cx.update(|_window, cx| panel.read(cx).focus_handle.clone());
    let focused = |cx: &mut gpui_kit::VisualTestContext| cx.update(|window, cx| window.focused(cx));

    // 等待态出现 → 焦点应该在输入框（用户可以直接打字，不用先点一下）
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(
                Some(crate::view::host::NotebookInputRequest {
                    cell_id: cell_id.clone(),
                    kernel_id: "no-such-kernel".to_string(),
                    prompt: "name? ".to_string(),
                    password: false,
                }),
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert_eq!(
        focused(cx).as_ref(),
        Some(&input_focus),
        "等待态出现后焦点要进输入框"
    );

    // 回送（内核不存在 → 失败路径）后行撤掉 → 焦点不能留在看不见的输入框上
    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.submit_notebook_input("doubao".to_string(), cx);
        });
    });
    cx.run_until_parked();
    assert_ne!(
        focused(cx).as_ref(),
        Some(&input_focus),
        "行撤掉后焦点不得留在隐藏的输入框上（按键会被吞掉）"
    );
    assert_eq!(
        focused(cx).as_ref(),
        Some(&panel_focus),
        "焦点应交回面板（此后键盘事件有归属）"
    );
}

/// 【R3】删掉正在等输入的单元：等待态必须撤掉，执行也必须中断
///
/// 行是挂在单元卡片上的（`when_some(pending.filter(|p| p.cell_id == cell.id))`）。单元一删，
/// 行跟着消失，但内核仍然阻塞在那一问上——用户再也没有入口回送，这个内核从此永久卡在
/// 「运行中…」。另外撤等待态还会把焦点从隐藏的输入框上收回来（见轮次 15）。
#[gpui_kit::test]
fn notebook_deleting_a_waiting_cell_drops_the_request(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shared = EditorShared::new();
    let id = shared
        .open(OpenRequest::untitled("", EditorMode::Analysis))
        .id()
        .clone();
    let (panel, cx) = open_panel(cx, &shared, &id);

    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.notebook_add_cell(&id, crate::cell::CellLanguage::Python, window, cx);
        });
    });
    let cell_id = shared.notebook_cells(&id)[0].id.clone();

    cx.update(|_window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_notebook_pending(
                Some(crate::view::host::NotebookInputRequest {
                    cell_id: cell_id.clone(),
                    kernel_id: "no-such-kernel".to_string(),
                    prompt: "name? ".to_string(),
                    password: false,
                }),
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(panel.read_with(cx, |panel, _| panel.nb_pending.is_some()), "前提：已在等输入");

    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.notebook_delete_cell(&id, &cell_id, window, cx);
        });
    });
    cx.run_until_parked();

    assert!(
        panel.read_with(cx, |panel, _| panel.nb_pending.is_none()),
        "单元都没了，等待态不能继续挂着（否则内核永久阻塞在那一问上）"
    );
    let row = |cx: &mut gpui_kit::VisualTestContext| cx.debug_bounds("editor-nb-input-row");
    assert!(row(cx).is_none(), "单元删了，输入行也必须是 None");
}
