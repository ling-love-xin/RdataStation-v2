// 责任: 冻结面的编译级与取值级锁——公开 API 一旦改名/改签名/改常量，这里先红。
//
// 这是 M1 的"契约冻结"落地点（计划 §2 契约冻结点）：M2–M4 只允许**新增**，
// 不允许给已冻结的类型改名、把 `const fn` 变成返回 `Result`、或悄悄改命令 id
// （命令 id 是快捷键配置、日志与测试共用的外部键）。

use rds_editor_model::cell::{CellFile, NOTEBOOK_VERSION, NoteSessionFile};
use rds_editor_model::command::{CommandSpec, Place, by_id};
use rds_editor_model::contract::ContractError;
use rds_editor_model::contract::exec::ExecBackend;
use rds_editor_model::contract::lsp::{LspService, LspStatus};
use rds_editor_model::contract::svc::{HistoryEntry, HistoryPort, ProjectPort};
use rds_editor_model::diff::{DiffInput, DiffLineKind};
use rds_editor_model::doc::{Doc, Encoding, Newline};
use rds_editor_model::history::{HistoryItem, HistoryQuery, bump, revision};
use rds_editor_model::ids::{CommandId, ConnRef, DocumentId};
use rds_editor_model::lang::LspPolicy;
use rds_editor_model::lang::quick_open::{Candidate, Query, rank_candidates};
use rds_editor_model::limits::{FileTier, HUGE_FILE_BYTES, LARGE_FILE_BYTES};
use rds_editor_model::readonly::{LockCause, ReadOnly};
use rds_editor_model::result::{CellValue, Column, Outcome, ResultKind, TableData};
use rds_editor_model::session::{BackendKind, ExecTarget, Presentation, RunSpec, SessionBind};
use rds_editor_model::spec::Shape;
use rds_editor_model::spec::preset::{ALL, ANALYSIS, GENERAL, SQL, by_key};
use rds_editor_model::store::DocumentStore;
use rds_editor_model::text::{LineCol, LineIndex, columnar_ranges};

#[test]
fn three_presets_and_their_keys_are_frozen() {
    let keys: Vec<&str> = ALL.iter().map(|preset| preset.key).collect();
    assert_eq!(
        keys,
        vec!["text", "sql", "analysis"],
        "持久化键改名会让老会话读不回来"
    );

    assert_eq!(GENERAL.shape(), Shape::Single);
    assert_eq!(SQL.shape(), Shape::Single);
    assert_eq!(ANALYSIS.shape(), Shape::Cells);
    assert_eq!(ANALYSIS.short_label, "NOTE");
    assert_eq!(ANALYSIS.default_file_name, "未命名.rdsnote");
    assert!(by_key("nope").is_none(), "未知键不兜底");
}

#[test]
fn command_ids_are_external_keys_and_are_frozen() {
    let ids: [&str; 18] = [
        "editor.save",
        "editor.save-as",
        "editor.open",
        "editor.close",
        "editor.toggle-comment",
        "editor.format",
        "editor.execute",
        "editor.execute-all",
        "editor.run-script",
        "editor.complete",
        "editor.signature-help",
        "editor.function-manual",
        "editor.toggle-bookmark",
        "editor.next-bookmark",
        "editor.prev-bookmark",
        "editor.bookmark-note",
        "editor.export-result",
        "editor.toggle-lsp",
    ];

    let mut sorted: Vec<&str> = ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len(), "命令 id 不得重复");

    for id in ids {
        let spec: &'static CommandSpec =
            by_id(CommandId::new(id)).unwrap_or_else(|| panic!("缺命令 {id}"));
        assert_eq!(spec.id.as_str(), id, "注册表里的字面串必须与冻结清单一致");
        assert!(
            spec.in_place(Place::Toolbar)
                || spec.in_place(Place::Menu)
                || spec.in_place(Place::Palette),
            "{id} 必须至少出现在一个位置"
        );
    }
}

#[test]
fn session_bind_matrix_is_frozen() {
    // 文档执行能力 × 呈现位：构造期就拒绝非法组合，不靠运行期 if
    assert!(SessionBind::default().backend() == BackendKind::None);

    let conn = ExecTarget::Connection(ConnRef::new("pg"));
    assert_eq!(conn.backend(), BackendKind::Connection);
    let bound = SessionBind::default()
        .with_exec(conn.clone())
        .expect("连接后端可绑");
    assert_eq!(
        bound.presentation(),
        Presentation::Dock,
        "连接后端默认落到结果区"
    );
    assert!(
        SessionBind::new(Some(conn), Presentation::Inline).is_err(),
        "连接后端不接受内联呈现（结果集要表格，不是行内块）"
    );

    let process = ExecTarget::Process(RunSpec::new("python").with_args(["-u", "{file}"]));
    assert_eq!(process.backend(), BackendKind::Process);
    assert!(SessionBind::default().with_exec(process).is_ok());
}

#[test]
fn notebook_file_version_and_shape_are_frozen() {
    assert_eq!(NOTEBOOK_VERSION, 2);
    assert_eq!(
        NoteSessionFile::default().id,
        "default",
        "缺省 session id 是 default，不是空串"
    );

    let cell = CellFile {
        id: "c1".into(),
        language: "python".into(),
        execution_source: None,
        body: "print(1)".into(),
    };
    assert!(
        cell.execution_source.is_none(),
        "v1 文件补的字段必须是 None 而不是默认连接"
    );
}

#[test]
fn contract_traits_stay_object_safe() {
    fn assert_dyn<A: ?Sized>() {}
    // 只要这三个 trait 还能当 dyn 使用，BoxFuture 与默认方法就没被改动
    assert_dyn::<dyn ExecBackend>();
    assert_dyn::<dyn LspService>();
    assert_dyn::<dyn ProjectPort>();
    assert_eq!(LspStatus::Off.label(), "未启用");
}

#[test]
fn text_geometry_stays_pure() {
    let index = LineIndex::new("a\nbb\nccc");
    assert_eq!(index.line_count(), 3);
    assert_eq!(index.offset_to_line_col("a\nbb\nccc", 4).line, 1);

    let text = "abcd\nabcd\nabcd";
    let index = LineIndex::new(text);
    let pieces = columnar_ranges(&index, text, LineCol::new(0, 1), LineCol::new(2, 3));
    assert_eq!(pieces.len(), 3, "三行等长，块选区每行一段");
    assert!(pieces.iter().all(|piece| piece.end() - piece.start() == 2));
}

#[test]
fn doc_dirtiness_comes_from_revisions_not_flags() {
    let mut doc = Doc::new(DocumentId::new("t"), None);
    assert!(!doc.is_dirty());
    doc.touch();
    assert!(doc.is_dirty(), "改正文即脏，无需手工标志位");
    doc.mark_saved();
    assert!(!doc.is_dirty());

    assert_eq!(Encoding::Utf8.label(), "UTF-8");
    assert_eq!(Newline::Crlf.label(), "CRLF");
}

#[test]
fn store_holds_identity_and_activation() {
    let mut store = DocumentStore::new();
    let id = store.new_untitled();
    assert_eq!(store.active_id(), Some(&id));
    assert!(store.close(&id).is_ok());
    assert!(store.active_id().is_none(), "关掉最后一个文档后没有激活位");
}

#[test]
fn result_shapes_and_labels_are_frozen() {
    let table = TableData::new(
        vec![Column::new("id", "int8")],
        vec![vec![CellValue::Int(1)]],
        false,
    )
    .expect("行宽一致");
    assert_eq!(table.rows().len(), 1);
    let outcome = Outcome::Table(table);
    assert_eq!(outcome.kind(), ResultKind::Table);
    assert_eq!(outcome.kind().label(), "表格");
    assert!(!outcome.kind().is_failure());
    assert_eq!(CellValue::Null.as_text(), "");
}

#[test]
fn diff_contract_takes_five_fields_and_marks_changes() {
    let diff = DiffInput::new("v1", "旧", "新", "a\nb", "a\nc");
    let lines = diff.lines();
    let added = lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Added)
        .count();
    assert_eq!(added, 1);
    assert_eq!(
        lines.iter().filter(|line| line.is_change()).count(),
        2,
        "一行删一行增"
    );
}

#[test]
fn file_tier_thresholds_are_frozen() {
    assert_eq!(LARGE_FILE_BYTES, 50 * 1024 * 1024);
    assert_eq!(FileTier::for_size(0), FileTier::Normal);
    assert_eq!(
        FileTier::for_size(LARGE_FILE_BYTES),
        FileTier::Large,
        "边界含下界"
    );
    assert!(
        !FileTier::for_size(LARGE_FILE_BYTES).needs_notice(),
        "大文件只降能力，不弹提示；提示卡只留给超大文件"
    );
    assert!(
        !FileTier::for_size(LARGE_FILE_BYTES).read_only(),
        "大文件仍可写"
    );

    let huge = FileTier::for_size(HUGE_FILE_BYTES);
    assert_eq!(huge, FileTier::Huge, "边界含下界");
    assert!(
        huge.read_only() && huge.needs_notice(),
        "超大文件只读 + 必须说明原因"
    );
}

#[test]
fn quick_open_surface_stays_usable_from_ui() {
    let candidates = vec![
        Candidate::new("doc:1", "订单.sql", "文档", "文件"),
        Candidate::new("editor.save", "保存", "命令", "命令"),
    ];
    let results = rank_candidates(&candidates, &Query::parse("订单"), 0);
    assert_eq!(results.len(), 1);
    assert_eq!(results.hits()[0].key(), "doc:1");
}

#[test]
fn lsp_off_is_a_real_policy_not_a_missing_value() {
    assert!(!LspPolicy::Off.is_on());
    assert!(!LspPolicy::Off.autostarts(), "关掉的策略不会自己拉进程");
    assert!(LspPolicy::Off.launch().is_none());
    assert!(!LspPolicy::Off.has_service(), "Off 才是「没有语言服务」");
}

#[test]
fn lsp_builtin_is_a_service_without_a_process() {
    // 用户口径「LSP = 内置引擎」：有服务（不是 Off），但不拉进程（不是 On）
    assert!(LspPolicy::Builtin.has_service() && LspPolicy::Builtin.is_builtin());
    assert!(!LspPolicy::Builtin.is_on());
    assert!(!LspPolicy::Builtin.autostarts());
    assert!(LspPolicy::Builtin.launch().is_none());
}

#[test]
fn readonly_surface_is_frozen() {
    // 四维是宿主 ↔ 面板的交接物：折成一维就分不清"哪条锁着"，项目解锁后也无法如实还原
    let locked = ReadOnly::from_tier(FileTier::Huge).with_project(true);
    assert!(!locked.can_edit());
    assert!(locked.locked());
    assert_eq!(locked.first(), Some(LockCause::Project), "项目锁先说");
    assert_eq!(locked.status_text(), Some("只读 · 项目只读模式"));

    assert!(ReadOnly::NONE.can_edit(), "四维全放行才可编辑");
    assert_eq!(ReadOnly::NONE.status_text(), None, "可编辑时不摆徽标");
}

#[test]
fn history_surface_is_frozen() {
    // 列表项是面板与宿主的唯一交接物：字段改名会让宿主映射与面板文案同时失配
    let item = HistoryItem {
        id: "rec-1".to_string(),
        sql: "select 1".to_string(),
        preview: "select 1".to_string(),
        time_text: "刚刚".to_string(),
        duration_text: "12 ms".to_string(),
        rows_text: Some("返回 1 行".to_string()),
        source_text: Some("SQLITE".to_string()),
        driver_text: None,
        sources_text: None,
        lineage_text: None,
        db_type: Some("sqlite".to_string()),
        driver_id: None,
        error: None,
        conn_id: None,
        is_favorite: false,
    };
    assert_eq!(item.meta(), "刚刚 · 12 ms · 返回 1 行 · SQLITE");
    assert!(!item.failed());

    // 关键词 trim 后为空按"没填"处理（不是"搜空白串"）
    assert!(
        HistoryQuery::default()
            .with_keyword("   ")
            .keyword
            .is_none()
    );
    assert_eq!(
        HistoryQuery::default()
            .with_keyword(" 订单 ")
            .keyword
            .as_deref(),
        Some("订单")
    );

    // 两套读法在同一个 trait 上：窄接口服务执行路径、宽接口服务面板
    fn recent(port: &dyn HistoryPort) -> Vec<HistoryEntry> {
        port.recent(5)
    }
    fn page(port: &dyn HistoryPort) -> Result<Vec<HistoryItem>, ContractError> {
        port.page(&HistoryQuery::default(), 200, 0)
    }
    fn mutate(port: &dyn HistoryPort) -> Result<(), ContractError> {
        port.remove("rec-1")?;
        port.clear()
    }
    let _ = (recent, page, mutate);

    // 写入方 bump 之后读方必须看到新版本（面板据此决定要不要重读）
    let before = revision();
    bump();
    assert!(revision() > before, "版本号必须单调递增");
}
