use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ScratchpadEntryKind {
    File,
    Folder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScratchpadEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: ScratchpadEntryKind,
    pub size: u64,
    pub modified_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<ScratchpadEntry>>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SearchMatch {
    pub file: String,
    pub line_number: usize,
    pub line_content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before_context: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after_context: Vec<String>,
    /// 行内命中区间（按字节偏移，作用于 `line_content` 的 `[start, end)`）。
    ///
    /// 供前端渲染命中高亮；每行最多保留 16 段，避免超长行渲染开销。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub match_spans: Vec<(usize, usize)>,
}

/// 扁平行（Quick Open 的文件源）：**模块内相对路径**是身份，绝对路径是打开用的落地值。
///
/// 与树形条目（[`ScratchpadEntry`]）分开：文件搜索要的是「一次拿全 + 能排序 / 能截断」的平表，
/// 而树形加载按目录懒展开（深度、展开态都是 UI 状态，搜索用不上）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlatFile {
    /// 相对模块根、`/` 分隔（如 `drafts/notes.sql`）。
    pub relative_path: String,
    /// 所在目录（根下为空串）；行右侧展示用。
    pub folder: String,
    /// 文件名（展示主文本）。
    pub name: String,
    /// 绝对路径（编辑器按它打开）。
    pub path: PathBuf,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    pub total_files_scanned: usize,
    pub total_files_skipped: usize,
    pub skipped_files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalReference {
    pub alias: String,
    pub path: PathBuf,
    pub created_at: DateTime<Utc>,
}

/// 外部引用的可用性（加载时探测路径是否存在，用于置灰/重新定位）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalReferenceStatus {
    pub alias: String,
    pub path: PathBuf,
    pub exists: bool,
    /// 是否为目录（路径不存在时为 `false`）。
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyzableFile {
    pub name: String,
    pub relative_path: String,
    pub file_type: String,
    pub size_bytes: u64,
    pub duckdb_query_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FileMeta {
    /// 最近执行时使用的数据源连接 ID（仅存 ID，凭据在 auth_store）。
    pub last_connection_id: Option<String>,
    pub last_executed_at: Option<DateTime<Utc>>,
    /// 显式绑定的数据源连接 ID（多数据源场景；用于打开文件时预选）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bound_connections: Vec<String>,
}

/// sidecar 里承载 scratchpad 专属字段的 `extra` key。
pub(crate) const EXTRA_BOUND_CONNECTIONS: &str = "scratchpad.bound_connections";
pub(crate) const EXTRA_LAST_EXECUTED_AT: &str = "scratchpad.last_executed_at";

impl FileMeta {
    /// 打开草稿时预选的连接：**显式绑定优先**，其次回退到最近一次执行用过的连接。
    ///
    /// 两者都没有时返回 `None`——宿主按「未选连接」呈现，不替用户猜一个。
    pub fn preferred_connection(&self) -> Option<&str> {
        self.bound_connections
            .first()
            .map(String::as_str)
            .or(self.last_connection_id.as_deref())
    }

    /// 从 sidecar 的 `rds-file-meta::FileMeta` 提取本模块的连接元信息。
    ///
    /// 只读 `last_connection` 与 `extra` 里本模块的两个 key；sidecar 里书签/折叠等
    /// 其他字段与本模块无关，一律忽略（互不干扰）。
    pub(crate) fn from_file_meta(fm: &file_meta::FileMeta) -> Self {
        let bound = fm
            .extra
            .get(EXTRA_BOUND_CONNECTIONS)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let last_executed = fm
            .extra
            .get(EXTRA_LAST_EXECUTED_AT)
            .and_then(|v| v.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));
        Self {
            last_connection_id: fm.last_connection.clone(),
            last_executed_at: last_executed,
            bound_connections: bound,
        }
    }

    /// 把本模块的连接元信息写进 sidecar 的 `rds-file-meta::FileMeta`。
    ///
    /// 只改 `last_connection` 与 `extra` 里本模块的两个 key，**保留** sidecar 里
    /// 已有的其他字段（书签 / 折叠 / 其他模块的扩展属性）——read-modify-write 由
    /// 调用方（`store`）负责先读全量。
    pub(crate) fn apply_to(&self, fm: &mut file_meta::FileMeta) {
        fm.last_connection = self.last_connection_id.clone();
        fm.extra.insert(
            EXTRA_BOUND_CONNECTIONS.to_string(),
            serde_json::json!(self.bound_connections),
        );
        if let Some(ts) = self.last_executed_at {
            fm.extra.insert(
                EXTRA_LAST_EXECUTED_AT.to_string(),
                serde_json::json!(ts.to_rfc3339()),
            );
        } else {
            fm.extra.remove(EXTRA_LAST_EXECUTED_AT);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScratchpadConfig {
    pub external_references: Vec<ExternalReference>,
    #[serde(default)]
    pub file_meta: HashMap<String, FileMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScratchpadResponse {
    pub local_entries: Vec<ScratchpadEntry>,
    pub external_references: Vec<ExternalReference>,
    pub scratchpad_path: PathBuf,
    pub file_meta: HashMap<String, FileMeta>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ScratchpadChangeEntry {
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ScratchpadChangeEvent {
    pub changes: Vec<ScratchpadChangeEntry>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReplaceResult {
    pub replaced: usize,
    pub file_path: String,
}

/// 一次批量替换的完整参数（查询 + 替换文本 + 三个开关 + 范围 glob）。
///
/// 为什么要打包成一个结构体：替换改成「先出预览、再执行」两段之后，参数必须在两次任务
/// 之间**原样保持不变**——确认时若重新读输入框，用户中途改了查询就会出现「预览的是 A、
/// 替换的是 B」。预览载荷把它带回来，确认动作直接用它入队。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceRequest {
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub is_regex: bool,
    pub whole_word: bool,
    /// AB 保留大小写（按命中文本形态自适应）。
    pub preserve_case: bool,
    pub include: Option<String>,
    pub exclude: Option<String>,
}

/// 预览里每个文件最多给几条行级对照（超出只给计数，避免一个文件几千行命中把弹窗撑爆）。
pub const REPLACE_PLAN_HUNKS_PER_FILE: usize = 8;

/// 预览里最多列多少个文件（其余只进计数）。
pub const REPLACE_PLAN_MAX_FILES: usize = 200;

/// 行级对照的一条：某一行替换前 / 替换后。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacePlanHunk {
    /// 替换前的行号（1 起）。纯新增行时为替换后行号。
    pub line: usize,
    pub before: String,
    pub after: String,
}

/// 单个文件的预览（只算不写）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacePlanFile {
    /// 相对模块根的路径（与搜索命中的 `file` 同口径）。
    pub file: String,
    /// 该文件命中处数。
    pub hits: usize,
    /// 行级对照（最多 [`REPLACE_PLAN_HUNKS_PER_FILE`] 条）。
    pub hunks: Vec<ReplacePlanHunk>,
    /// 对照是否被截断（实际行数 > `hunks.len()`）。
    pub truncated: bool,
    /// 计划时刻文件内容指纹：确认执行时比对，不一致就跳过该文件（不覆盖别人的改动）。
    pub fingerprint: u64,
}

/// 批量替换的预览计划（`Job::ReplacePlan` 的产物，零写盘）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplacePlan {
    pub files: Vec<ReplacePlanFile>,
    /// 命中总处数（只统计真正能替换的）。
    pub total_hits: usize,
    /// 参与替换的文件数（可能大于 `files.len()`，见 `truncated`）。
    pub total_files: usize,
    /// 读不了 / 非 UTF-8 被跳过的文件数（不静默：弹窗里要说出来）。
    pub skipped: usize,
    /// 文件清单是否被 [`REPLACE_PLAN_MAX_FILES`] 截断（只影响展示，执行仍覆盖全部）。
    pub truncated: bool,
}

impl ReplacePlan {
    /// 是否有可执行的内容。
    pub fn is_empty(&self) -> bool {
        self.total_hits == 0
    }
}

/// 待确认的替换：预览计划 + 产生它的那份参数（确认时原样入队）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceReview {
    pub request: ReplaceRequest,
    /// `None` = 计划还在算（弹窗先开、显示"正在统计"）。
    pub plan: Option<ReplacePlan>,
}

/// 执行阶段单文件的替换结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReplaceApplyOutcome {
    /// 实际替换处数（被跳过时为 0）。
    pub replaced: usize,
    /// `true` = 计划之后文件被改过，本次**跳过**（不覆盖别人的改动）。
    pub stale: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineKind {
    Unchanged,
    Added,
    Removed,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiffLine {
    pub line_number_left: Option<usize>,
    pub line_number_right: Option<usize>,
    pub kind: DiffLineKind,
    pub content: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiffResult {
    pub lines: Vec<DiffLine>,
    pub left_label: String,
    pub right_label: String,
}

/// 书签属于哪个作用域（决定相对路径从哪儿算、点击时怎么还原绝对路径）。
///
/// 两处载体的分工是既定口径（见 `editor_ports::meta`）：草稿箱文件的书签在集中 sidecar，
/// 项目内其他文件的书签在项目库 `file_bookmarks` 表。管理面要两处都列，
/// 但它们的 `relative_path` 一个从草稿模块起算、一个从项目根起算，必须标出来。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BookmarkScope {
    /// 草稿箱文件：`relative_path` 相对 `.{项目}/scratchpad/`
    #[default]
    Scratchpad,
    /// 项目内普通文件：`relative_path` 相对项目根
    Project,
}

/// 跨文件书签行（书签管理面，2026-11-25 用户拍板放草稿箱）：草稿目录各文件的
/// **文件旁 sidecar**（file-meta 约定）扫描回填；`label` 即便签（编辑器书签按钮
/// 旁输入的说明文字，悬停备注同一数据源）。归档侧只读引用查看，不在此链路。
///
/// 2026-12-05 扩一档：项目内**非草稿箱**文件的书签落在项目库 `file_bookmarks`，
/// 同一分组也要列出来（否则那些书签在 UI 上没有管理入口），靠 `scope` 区分相对路径基准。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScratchpadBookmarkRow {
    /// 相对路径（`/` 分隔）；基准由 `scope` 决定。
    pub relative_path: String,
    /// 展示主文本：草稿箱给文件名，项目文件给项目内相对路径（重名文件要分得清）。
    pub name: String,
    /// 行号（1 基；跳行端口吃 `u32`）。
    pub line: u32,
    /// 便签（书签说明文字；空串 = 无便签）。
    pub label: String,
    /// 相对路径从哪儿算。
    pub scope: BookmarkScope,
}

impl ScratchpadBookmarkRow {
    /// 跳到这一行时交给宿主的「文件」字符串。
    ///
    /// 口径来自跳行端口（`ScratchpadHost::open_search_hit`）：**相对路径**按草稿模块解析、
    /// **绝对路径**原样打开。所以草稿箱行给模块内相对路径（宿主再拼 `scratchpad/`），
    /// 项目行给项目根 + 项目内相对路径的绝对路径——否则项目行会被拼到草稿目录下，
    /// 跳到一个不存在的文件。
    pub fn hit_file(&self, project_root: Option<&std::path::Path>) -> String {
        match self.scope {
            BookmarkScope::Scratchpad => self.relative_path.clone(),
            BookmarkScope::Project => match project_root {
                Some(root) => root.join(&self.relative_path).display().to_string(),
                // 没有项目根（理论上不会：项目行只在项目库存在时才有）→ 退回相对路径，
                // 宁可让宿主报"打不开"也不要凭空拼一个路径
                None => self.relative_path.clone(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_connection_prefers_explicit_binding() {
        let mut meta = FileMeta::default();
        assert_eq!(
            meta.preferred_connection(),
            None,
            "未绑定且未执行过 → 不预选"
        );

        meta.last_connection_id = Some("G_9".to_string());
        assert_eq!(
            meta.preferred_connection(),
            Some("G_9"),
            "没有显式绑定时回退最近执行"
        );

        meta.bound_connections = vec!["P_1".to_string(), "P_2".to_string()];
        assert_eq!(
            meta.preferred_connection(),
            Some("P_1"),
            "显式绑定列表取首个（顺序即优先级）"
        );
    }

    #[test]
    fn file_meta_roundtrip_via_sidecar() {
        let meta = FileMeta {
            last_connection_id: Some("G_9".to_string()),
            bound_connections: vec!["P_1".to_string(), "P_2".to_string()],
            last_executed_at: Some(Utc::now()),
        };

        let mut fm = file_meta::FileMeta::default();
        // 预置一个与 scratchpad 无关的书签，验证 apply_to 保留它
        fm.bookmarks.push(file_meta::Bookmark {
            line: 3,
            label: "旧书签".to_string(),
        });
        meta.apply_to(&mut fm);

        let back = FileMeta::from_file_meta(&fm);
        assert_eq!(back.last_connection_id.as_deref(), Some("G_9"));
        assert_eq!(back.bound_connections, vec!["P_1", "P_2"]);
        assert!(back.last_executed_at.is_some(), "时间戳经 RFC3339 往返保留");
        assert_eq!(fm.bookmarks.len(), 1, "apply_to 不动书签等无关字段");
    }

    #[test]
    fn from_file_meta_missing_keys_means_default() {
        let fm = file_meta::FileMeta::default();
        let meta = FileMeta::from_file_meta(&fm);
        assert_eq!(meta.last_connection_id, None);
        assert!(meta.bound_connections.is_empty());
        assert!(meta.last_executed_at.is_none());
        assert_eq!(meta.preferred_connection(), None);
    }

    /// 书签分组的跳行口径：草稿箱行给模块内相对路径（宿主拼草稿目录），
    /// 项目行给绝对路径（宿主原样打开）。两行都由同一个 `hit_file` 出串。
    #[test]
    fn bookmark_rows_resolve_the_hit_file_by_scope() {
        let root = std::path::Path::new("D:/proj");
        let scratchpad = ScratchpadBookmarkRow {
            relative_path: "a.sql".into(),
            name: "a.sql".into(),
            line: 1,
            label: String::new(),
            scope: BookmarkScope::Scratchpad,
        };
        assert_eq!(scratchpad.hit_file(Some(root)), "a.sql", "草稿箱行保持相对");

        let project = ScratchpadBookmarkRow {
            relative_path: "queries/q.sql".into(),
            name: "queries/q.sql".into(),
            line: 2,
            label: "复核".into(),
            scope: BookmarkScope::Project,
        };
        assert_eq!(
            project.hit_file(Some(root)),
            root.join("queries/q.sql").display().to_string(),
            "项目行还原成绝对路径"
        );
        assert_eq!(
            project.hit_file(None),
            "queries/q.sql",
            "没有项目根时退回相对路径（不凭空拼）"
        );
    }
}
