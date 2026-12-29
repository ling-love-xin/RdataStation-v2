// 责任: 全局库 `editor_contexts` 行 ↔ 新栈 `SavedDoc` 快照的双向映射，加一个薄的读写口。
//
// 边界：
//   - **只搬文档事实**：正文 / 光标 / 选区 / schema / 缩进 / 通道 / 连接绑定 / 模式。
//     **结果集列一律不读不写**（列序、列宽、隐藏、冻结、高度、筛选存档）：结果集模块按
//     用户的现行口径冻结，等融合主分支后再单独调整；这里读进来也不用，写出去会覆盖旧编辑器
//     正在写的真实值——两边都错，所以一个字段都不碰。
//   - **旧库仍被旧编辑器读写**（M6b 之前）：本模块写出的行必须与旧 `to_context` 同形同值，
//     否则同一份文档会在两套编辑器之间来回抖（旧行写 20.0、新行写 0.0 之类）。
//   - **同步 API**：`WorkbenchContextStore` 走 `acquire_sync` 自建短命 runtime，**不能在 tokio
//     上下文里调用**。调用点是 GPUI 主线程（装配与恢复），正是它允许的位置。
//   - 存储里"认不出"的值不假装认得：通道码认不出回源库，模式键认不出回通用（与旧 `from_code`
//     / `EditorMode::from_key` 的零值语义同源）。

use std::path::PathBuf;

use editor_model::channel::ExecChannel;
use editor_model::lang::registry::{PLAIN, SQL};
use editor_model::recovery::{DEFAULT_TAB_SIZE, SavedDoc};
use editor_model::spec::DocSpec;
use engine::persistence::workbench_context_store::{EditorContext, WorkbenchContextStore};

/// 旧桥接层写死的假结果区高度（所有旧行同值，不代表用户拖过）
const LEGACY_FAKE_HEIGHT: f32 = 18.0;
/// 旧语义默认结果区高度（"没拖过"落的默认值，同样不代表用户设过）
const LEGACY_RESULT_PANE_HEIGHT: f32 = 20.0;

// ─── 模式键 ↔ 文档形状 ───────────────────────────────────────────────

/// 旧库模式键 → 文档规格
///
/// 旧三模式（`"text"` / `"sql"` / `"analysis"`，键值来自旧 `EditorMode::as_key`，
/// 见 `crates/editor/src/core/model.rs:55`）：通用 = 单篇纯文本、SQL = 单篇 SQL、
/// 分析 = 单元序列（默认语言 SQL）。认不出的键回通用——旧 `from_key` 的零值语义。
pub fn spec_from_mode(key: &str) -> DocSpec {
    match key {
        "sql" => DocSpec::single(SQL),
        "analysis" => DocSpec::cells(SQL),
        _ => DocSpec::single(PLAIN),
    }
}

/// 文档规格 → 旧库模式键
///
/// 与 [`spec_from_mode`] 在四个可见类别上互逆（单篇纯文本 / 单篇 SQL / 单元序列 / 其它单篇）。
/// **其它语言一律记 `"text"`**：旧库只有三个模式键，没有"Python 模式"这个承载位；语言在
/// 打开时按扩展名重判，正文不受影响，所以这里记通用不算丢信息。
pub fn mode_from_spec(spec: DocSpec) -> &'static str {
    if spec.is_cells() {
        return "analysis";
    }
    match spec.lang() {
        SQL => "sql",
        _ => "text",
    }
}

// ─── 行 ↔ 快照 ──────────────────────────────────────────────────────

/// 库行 → 新栈快照
///
/// `path` 用行 id 还原：旧实现的口径就是"会话标识就是路径键，当作路径用"
/// （`crates/editor/src/ports/editor_session.rs:120`）。Windows 上大小写不敏感，能打开同一文件；
/// 大小写敏感的文件系统上可能认不回（旧实现的已知限制，1b 计划的 `path` 列尚未落地）。
///
/// 缩进两个字段恒 `Some`：旧写者总是落列值，而列默认（2 / false）就是语义默认
/// （旧 `to_session` 的同一口径，`:136`）。
pub fn saved_from_row(row: EditorContext) -> SavedDoc {
    SavedDoc {
        key: row.id.clone(),
        path: Some(PathBuf::from(&row.id)),
        spec: spec_from_mode(&row.mode),
        channel: ExecChannel::from_code(&row.channel),
        connection: (!row.connection_id.is_empty()).then_some(row.connection_id),
        content: row.content,
        cursor: row.cursor_position,
        selection: match (row.selection_start, row.selection_end) {
            (Some(start), Some(end)) => Some((start, end)),
            _ => None,
        },
        schema: (!row.schema.is_empty()).then_some(row.schema),
        tab_size: Some(row.tab_size),
        hard_tabs: Some(row.hard_tabs),
        // 工具栏布局存的是编码串（旧列同形）：空 ≠ 有布局，非空就原样交回，能否解码由使用方定
        toolbar: (!row.toolbar.is_empty()).then(|| row.toolbar.clone()),
    }
}

/// 新栈快照 → 库行
///
/// 结果集六列（`result_*`）填"没存过"的形：空串 + 高度写语义默认 20.0。**不落旧值
/// 的拷贝**——快照里根本没有这些字段，这不是"丢了"，是本模块不参与结果集那一层。
/// 落库侧（`WorkbenchContextStore::save_editor_context`）对这些列改走 upsert：
/// 只在**新建行**时写这些默认值，更新既有行时原样保留，旧写者留下的布局不会被抹掉。
pub fn row_from_saved(doc: &SavedDoc) -> EditorContext {
    EditorContext {
        id: doc.key.clone(),
        connection_id: doc.connection.clone().unwrap_or_default(),
        mode: mode_from_spec(doc.spec).to_string(),
        channel: doc.channel.code().to_string(),
        content: doc.content.clone(),
        cursor_position: doc.cursor,
        selection_start: doc.selection.map(|(start, _)| start),
        selection_end: doc.selection.map(|(_, end)| end),
        // 工具栏布局：编码串原样落（`None` = 没存过 → 空串，恢复侧按默认布局）
        toolbar: doc.toolbar.clone().unwrap_or_default(),
        schema: doc.schema.clone().unwrap_or_default(),
        tab_size: doc.tab_size.unwrap_or(DEFAULT_TAB_SIZE),
        hard_tabs: doc.hard_tabs.unwrap_or(false),
        result_height: LEGACY_RESULT_PANE_HEIGHT,
        result_column_order: String::new(),
        result_column_widths: String::new(),
        result_column_hidden: String::new(),
        result_column_frozen: String::new(),
        result_saved_filter: String::new(),
        updated_at_ms: now_ms(),
    }
}

/// 全局库上的会话读写口（新栈侧唯一一处；旧 `WorkbenchSessionStore` 的直系对应物）
pub struct WorkbenchSessions {
    store: WorkbenchContextStore,
}

impl WorkbenchSessions {
    /// 从全局库管理器取（生产路径；未就绪就是 `None`，由调用方决定是否继续无会话启动）
    pub fn open() -> Option<Self> {
        let manager = engine::migration::get_global_db_manager()?;
        let store = manager.get_workbench_context_store().ok()?;
        Some(Self { store })
    }

    /// 接一份给定的 store（测试与嵌入场景，避开进程级单例）
    pub fn over(store: WorkbenchContextStore) -> Self {
        Self { store }
    }

    /// 读某个作用域的全部会话，按最近更新倒序（库的排序即恢复顺序）
    ///
    /// `project_id` 是作用域（`""` = 未打开项目）：同一个外部文件在两个项目里各存一行，
    /// 这里只取当前作用域，不会把别的项目的标签开进来。
    ///
    /// 只留值得恢复的行：`worth_saving` 为否的行（空文档、光标 0、无 schema、默认缩进）不该
    /// 变成一次多文档恢复。这只影响"恢复哪些"，不影响库里存了什么。
    pub fn load_all(&self, project_id: &str) -> Result<Vec<SavedDoc>, String> {
        let rows = self
            .store
            .load_all_editor_contexts(project_id)
            .map_err(|error| error.to_string())?;
        Ok(rows
            .into_iter()
            .map(saved_from_row)
            .filter(SavedDoc::worth_saving)
            .collect())
    }

    /// 落一条会话（同一 `(作用域, id)` 覆盖）
    pub fn save(&self, project_id: &str, doc: &SavedDoc) -> Result<(), String> {
        if !doc.worth_saving() {
            // 不值得恢复就不写：库里每多一行，下次启动就多一次读盘与一次无意义恢复
            return Ok(());
        }
        self.store
            .save_editor_context(project_id, &row_from_saved(doc))
            .map_err(|error| error.to_string())
    }
}

/// 读项目的稳定身份（`.RSmeta/project.json` 的 `id`）。
///
/// 为什么不让调用方拿路径当身份：项目可搬可改名，路径会断；`ProjectInfo.id` 才是
/// 跨移动不变的那一个。这里只读一个小 JSON，不碰项目库（启动期调用，不能等异步池）。
pub fn project_id_of(root: &std::path::Path) -> Option<String> {
    let path = paths::ProjectPaths::new(root).project_json();
    let text = std::fs::read_to_string(&path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("id")
        .and_then(|id| id.as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_model::ids::LangId;

    fn row(mode: &str) -> EditorContext {
        EditorContext {
            id: "d:/proj/a.sql".into(),
            connection_id: "conn-1".into(),
            mode: mode.into(),
            channel: "accelerated".into(),
            content: "select 1".into(),
            cursor_position: 3,
            selection_start: Some(0),
            selection_end: Some(3),
            toolbar: String::new(),
            schema: "public".into(),
            tab_size: 4,
            hard_tabs: true,
            result_height: LEGACY_FAKE_HEIGHT,
            result_column_order: "a,b".into(),
            result_column_widths: "a=120".into(),
            result_column_hidden: "scroll".into(),
            result_column_frozen: "a".into(),
            result_saved_filter: "{\"keep\":true}".into(),
            updated_at_ms: 1,
        }
    }

    /// 三种旧模式各回自己的形状；认不出的键回通用
    #[test]
    fn every_mode_key_lands_on_its_own_shape() {
        let sql = spec_from_mode("sql");
        assert_eq!(sql.shape(), editor_model::spec::Shape::Single);
        assert_eq!(sql.lang(), SQL);

        let analysis = spec_from_mode("analysis");
        assert_eq!(analysis.shape(), editor_model::spec::Shape::Cells);
        assert_eq!(analysis.lang(), SQL);

        let general = spec_from_mode("text");
        assert_eq!(general.lang(), PLAIN);

        assert_eq!(
            spec_from_mode("whatever").lang(),
            PLAIN,
            "认不出的模式键必须回通用，不能造出一种新形状"
        );
    }

    /// 模式键与形状在可见类别上互逆
    #[test]
    fn mode_keys_round_trip() {
        for key in ["text", "sql", "analysis"] {
            assert_eq!(
                mode_from_spec(spec_from_mode(key)),
                key,
                "键 `{key}` 必须回到自己"
            );
        }
        // 其它单篇语言记通用：旧库没有它们的承载位
        assert_eq!(
            mode_from_spec(DocSpec::single(LangId::new("python"))),
            "text"
        );
    }

    /// 行 → 快照：文档事实一项不少，结果集一项不取
    #[test]
    fn a_row_becomes_a_snapshot_without_the_result_columns() {
        let doc = saved_from_row(row("sql"));
        assert_eq!(doc.key, "d:/proj/a.sql");
        assert_eq!(
            doc.path.as_deref(),
            Some(std::path::Path::new("d:/proj/a.sql"))
        );
        assert_eq!(doc.content, "select 1");
        assert_eq!(doc.cursor, 3);
        assert_eq!(doc.selection, Some((0, 3)));
        assert_eq!(doc.connection.as_deref(), Some("conn-1"));
        assert_eq!(doc.schema.as_deref(), Some("public"));
        assert_eq!(doc.tab_size, Some(4));
        assert_eq!(doc.hard_tabs, Some(true));
        assert_eq!(doc.channel, ExecChannel::Accelerated);
        assert!(
            doc.worth_saving(),
            "有内容 + 有光标（不可省地的位置）的行必须可恢复"
        );
        assert!(doc.key_matches_path(), "行 id 派生出的键必须自洽");
    }

    /// 空串列按"没绑 / 没设过"读回，不制造空字符串绑定
    #[test]
    fn empty_columns_read_back_as_unbound() {
        let mut empty = row("text");
        empty.connection_id = String::new();
        empty.schema = String::new();
        empty.selection_start = None;
        empty.selection_end = None;
        empty.channel = "unknown".into();
        let doc = saved_from_row(empty);
        assert_eq!(doc.connection, None);
        assert_eq!(doc.schema, None);
        assert_eq!(doc.selection, None, "只有一端有值不算选区");
        assert_eq!(doc.channel, ExecChannel::Source, "认不出的通道回源库");
    }

    /// 快照 → 行：结果集六列一律"没存过"，绝不把快照里不存在的值伪造成有值
    #[test]
    fn a_snapshot_never_claims_result_columns() {
        let doc = saved_from_row(row("sql"));
        let out = row_from_saved(&doc);
        assert_eq!(out.result_column_order, "");
        assert_eq!(out.result_column_widths, "");
        assert_eq!(out.result_column_hidden, "");
        assert_eq!(out.result_column_frozen, "");
        assert_eq!(out.result_saved_filter, "");
        assert_eq!(
            out.result_height, LEGACY_RESULT_PANE_HEIGHT,
            "高度落旧库的语义默认（20 = 没拖过），不是 0"
        );
        assert_eq!(
            out.toolbar, "",
            "夹具行没排过布局 → 回写空串（空串 = 恢复时用默认布局，不是「没迁入」）"
        );
    }

    /// 排过的工具栏布局要原样往返：真值走 `EditorContext.toolbar` 这一列（空串才是"没排过"）。
    ///
    /// 反证方向：把 `saved_from_row` 里的 `(!row.toolbar.is_empty()).then(...)` 改成恒 `None`，
    /// 这一条转红——自定义布局就再也离不开本会话。
    #[test]
    fn a_saved_toolbar_layout_survives_the_round_trip() {
        let mut empty = row("sql");
        empty.toolbar = "v3:{a,b}|{c,d}".into();
        let doc = saved_from_row(empty);
        assert_eq!(
            doc.toolbar.as_deref(),
            Some("v3:{a,b}|{c,d}"),
            "排过的布局要原样带走"
        );
        let out = row_from_saved(&doc);
        assert_eq!(out.toolbar, "v3:{a,b}|{c,d}", "回写不许被丢弃或改写");
    }

    /// 正文/光标/选区/模式/通道/连接/缩进 一个都不能在往返里变形
    #[test]
    fn document_facts_survive_the_round_trip() {
        let doc = saved_from_row(row("analysis"));
        let back = saved_from_row(row_from_saved(&doc));
        assert_eq!(back, doc, "往返必须等值（结果集列不参与，故不影响）");
    }
}
