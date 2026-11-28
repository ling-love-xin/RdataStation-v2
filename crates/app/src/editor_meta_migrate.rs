//! 责任: 把 v1 的每文档会话（全局库 `editor_contexts` 行 + 旧 sidecar 的 `last_connection`）
//! 一次性折算成 v2 的两层文档元数据，写进本机层（并按哨兵规则只补便携层缺项）。
//!
//! ## 边界
//!
//! - **只补缺，不覆盖**：本机层已有内容就整条跳过（新编辑器已经写过的东西比旧行新）；
//!   sidecar 的 `editor.doc` 已有内容时也不动它。
//! - **不动文件本体、不清旧字段**：M6 之前旧编辑器还在读 `editor_contexts` 与 `last_connection`，
//!   迁移是"抄一份到新家"，不是"搬家"。
//! - **旧列的假默认不当真**：v1 的 `tab_size` 列默认 2、`hard_tabs` 默认 false、`result_height`
//!   写死过 18 / 语义默认 20——这些值在旧库里分不出"用户设过"还是"没动过"，一律按没设过处理
//!   （与 `WorkbenchMeta::snapshot` 对旧 `last_connection` 的只读兜底同一口径）。
//! - **搬不动的不假装搬了**：旧行的 `mode`（编辑器模式）不是执行模式（current/all/selection），
//!   `channel`（源库/加速/联邦）与 `toolbar` 布局在新模型里还没有承载位，`content` 是正文
//!   （归文件本体）——这四项不迁移，理由写在 [`project_row`] 里。
//!
//! ## 同步 API 的调用位置（重要）
//!
//! `WorkbenchContextStore` 是同步 API（`acquire_sync` 自建短命 runtime），**不能在 tokio
//! 运行时上下文里调用**（tokio 拒绝嵌套 `block_on`）。生产调用点是 GPUI 主线程
//! （`editor_install::install` 末尾，没有 runtime），正是可用场景。

use std::path::{Path, PathBuf};

use editor_model::contract::svc::MetaPort;
use editor_model::contract::ContractError;
use editor_model::meta::types::{
    CursorSpot, DocMeta, LastUsed, LocalDocState, ResultLayout, Selection,
};

use crate::editor_ports::WorkbenchMeta;

/// 旧库「没拖过」的结果区高度哨兵（与 `editor::ui::RESULT_PANE_HEIGHT` 同值；
/// 新栈不引用旧 crate，所以在这里写一份并说明来源）
const LEGACY_RESULT_PANE_HEIGHT: f32 = 20.0;
/// 旧桥接层当年写死的假高度（所有旧行同值，不代表用户拖过）
const LEGACY_FAKE_HEIGHT: f32 = 18.0;

/// 生产入口：从全局库读全部行并导入（`shared` 用来解析项目根）。
///
/// 返回一句可写日志的摘要；任何单行失败都只记在 `failed` 里，不中断其余行。
pub fn import_from_global(
    shared: &workbench::panels::Shared,
) -> ImportSummary {
    let Some(manager) = engine::migration::get_global_db_manager() else {
        return ImportSummary::note("全局库未就绪，旧会话暂不导入");
    };
    let store = match manager.get_workbench_context_store() {
        Ok(store) => store,
        Err(error) => return ImportSummary::note(format!("拿不到会话表：{error}")),
    };
    let rows = match store.load_all_editor_contexts() {
        Ok(rows) => rows,
        Err(error) => return ImportSummary::note(format!("读旧会话失败：{error}")),
    };
    let meta = WorkbenchMeta::new(shared.clone());
    import_rows(&meta, &rows)
}

/// 纯批量入口（测试直接喂构造好的行，不碰全局单例）。
pub fn import_rows(
    meta: &WorkbenchMeta,
    rows: &[engine::persistence::workbench_context_store::EditorContext],
) -> ImportSummary {
    let mut summary = ImportSummary {
        total: rows.len(),
        ..ImportSummary::default()
    };
    for row in rows {
        match import_row(meta, row) {
            Ok(true) => summary.imported += 1,
            Ok(false) => summary.skipped += 1,
            Err(error) => summary.failed.push((row.id.clone(), error.to_string())),
        }
    }
    summary
}

/// 单行导入；`Ok(false)` = 已有新数据，跳过（幂等）。
pub fn import_row(
    meta: &WorkbenchMeta,
    row: &engine::persistence::workbench_context_store::EditorContext,
) -> Result<bool, ContractError> {
    // 幂等判据是**盘上有没有本机层文件**，不是"快照里有没有内容"：
    // `snapshot()` 会把 sidecar 的旧 `last_connection` 现攒进 `local.last_used`（只读兜底），
    // 拿快照判空会把"还没落盘"误判成"已经导过"，旧连接就永远写不进本机层。
    if meta.local_path(&row.id).exists() {
        return Ok(false);
    }

    let snapshot = meta.snapshot(&row.id)?;
    let (portable_add, local_add) = project_row(row);
    let mut wrote = false;

    // 便携层：只在 sidecar 里还没有编辑器段时补（旧行能给的最多就是缩进）
    if !portable_add.is_empty() && snapshot.portable.is_empty() {
        meta.save_doc(&row.id, &portable_add)?;
        wrote = true;
    }

    // 本机层：以现有快照为底（含 sidecar 旧 `last_connection` 的只读兜底）再补缺
    let mut local = snapshot.local;
    merge_local(&mut local, local_add);
    if !local.is_empty() {
        meta.save_local(&row.id, &local)?;
        wrote = true;
    }

    Ok(wrote)
}

/// 旧行 → 两层增量（纯函数，无 I/O）。
///
/// 不搬的四项：`mode` / `channel` / `toolbar` / `content`——见模块头注释。
pub fn project_row(
    row: &engine::persistence::workbench_context_store::EditorContext,
) -> (DocMeta, LocalDocState) {
    // ---- 便携层：只认"明确不等于旧库默认"的项
    let mut portable = DocMeta::default();
    if row.tab_size != 2 {
        portable.tab_size = Some(row.tab_size);
    }
    if row.hard_tabs {
        portable.hard_tabs = Some(true);
    }

    // ---- 本机层
    let mut local = LocalDocState::default();
    if !row.connection_id.is_empty() {
        local.last_used = Some(LastUsed {
            id: row.connection_id.clone(),
            // 旧库没有连接显示名：面板会退回显示 id（不编一个名字）
            label: String::new(),
            fingerprint: None,
            at_ms: row.updated_at_ms,
        });
    }
    if !row.content.is_empty() {
        local.cursor = Some(position_of(&row.content, row.cursor_position));
    }
    if let (Some(start), Some(end)) = (row.selection_start, row.selection_end) {
        if start != end {
            local.selection = Some(Selection { start, end });
        }
    }
    if !row.schema.is_empty() {
        local.schema = Some(row.schema.clone());
    }
    local.result = project_layout(row);

    (portable, local)
}

fn project_layout(row: &engine::persistence::workbench_context_store::EditorContext) -> ResultLayout {
    let mut layout = ResultLayout::default();
    if !row.result_column_order.is_empty() {
        layout.column_order = row
            .result_column_order
            .split(',')
            .map(str::to_string)
            .collect();
    }
    // 与 v1 读回同一口径：任一项缺 `=` 或宽度解析失败 → 整串忽略
    if !row.result_column_widths.is_empty() {
        let parsed: Option<Vec<(String, f32)>> = row
            .result_column_widths
            .split(',')
            .map(|pair| {
                let (name, width) = pair.split_once('=')?;
                let width = width.parse::<f32>().ok()?;
                Some((name.to_string(), width))
            })
            .collect();
        if let Some(widths) = parsed {
            layout.column_widths = widths;
        }
    }
    if !row.result_column_hidden.is_empty() {
        layout.column_hidden = row
            .result_column_hidden
            .split(',')
            .map(str::to_string)
            .collect();
    }
    if !row.result_column_frozen.is_empty() {
        layout.column_frozen = row
            .result_column_frozen
            .split(',')
            .map(str::to_string)
            .collect();
    }
    // 18.0 = 桥接层当年写死的假值；20.0 = 「没拖过」的语义默认：两个哨兵都不当用户偏好
    if row.result_height != LEGACY_FAKE_HEIGHT && row.result_height != LEGACY_RESULT_PANE_HEIGHT {
        layout.height = Some(row.result_height);
    }
    if !row.result_saved_filter.is_empty() {
        layout.saved_filter = Some(row.result_saved_filter.clone());
    }
    layout
}

/// 字节偏移 → 0 基（行, 字符列）。偏移落在多字节字符中间时向前收到 char 边界。
pub fn position_of(text: &str, byte_offset: usize) -> CursorSpot {
    let mut offset = byte_offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let mut line = 0usize;
    let mut line_start = 0usize;
    for (index, ch) in text.char_indices() {
        if index >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    CursorSpot {
        line,
        column: text[line_start..offset].chars().count(),
    }
}

/// 合并（只补缺，不覆盖已有的新值）。
fn merge_local(target: &mut LocalDocState, add: LocalDocState) {
    if target.last_used.is_none() {
        target.last_used = add.last_used;
    }
    if target.cursor.is_none() {
        target.cursor = add.cursor;
    }
    if target.selection.is_none() {
        target.selection = add.selection;
    }
    if target.view.is_empty() {
        target.view = add.view;
    }
    if target.execution_mode.is_none() {
        target.execution_mode = add.execution_mode;
    }
    if target.last_line.is_none() {
        target.last_line = add.last_line;
    }
    if target.schema.is_none() {
        target.schema = add.schema;
    }
    if target.result.is_empty() {
        target.result = add.result;
    }
}

/// 导入结果（给日志用，不进 UI）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub total: usize,
    pub imported: usize,
    pub skipped: usize,
    /// `(文档键, 原因)`
    pub failed: Vec<(String, String)>,
    /// 整批跳过时的原因（全局库未就绪 / 读数失败）
    pub note: Option<String>,
}

impl ImportSummary {
    fn note(reason: impl Into<String>) -> Self {
        Self {
            note: Some(reason.into()),
            ..Self::default()
        }
    }

    /// 一行日志文案
    pub fn line(&self) -> String {
        if let Some(note) = &self.note {
            return note.clone();
        }
        format!(
            "旧会话导入：{} 行，导入 {}，跳过 {}，失败 {}",
            self.total,
            self.imported,
            self.skipped,
            self.failed.len()
        )
    }
}

/// 迁移要用到的本机层落点（诊断/日志用：说清写到了哪）
pub fn local_target(root: Option<&Path>, path: &str) -> PathBuf {
    let meta = WorkbenchMeta::with_root(root.map(Path::to_path_buf));
    meta.local_path(path)
}
