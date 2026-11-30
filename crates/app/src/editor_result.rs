// 责任: 把新栈回执（`editor_model::result::Envelope`）翻成结果区条目（`ResultEntry`）——
//       只做形态与字段搬运，不做 I/O、不碰网格。
//
// 边界：
//   - `CellValue::Null` 落字面 `"NULL"`：结果网格与导出都以这个字面认 NULL（`result_panel`
//     的 `references` / `export` 口径），落空串会让 NULL 与真空串混成一格；
//   - 流 / 富输出 / 提示 / 取消**不落结果条目**：它们走面板的文本卡与提示各自的入口，
//     结果槽只装表格与失败（`None` 交给调用方决定显示哪张卡）；
//   - 耗时取信封的 `elapsed_ms`，缺省按 0：结果区只显示「N ms」，不编"未知"；
//   - 落位按 `Placement` 映射到 `ResultPlacement`；`Grouping` 也在模型侧出现了——分组重查
//     的结论不进结果槽，由执行泵交给面板「分组」页（见 `editor_result_view::apply_group_reply`），
//     本函数对它同样只做形态搬运（`apply_group_reply` 复用它取列 / 行 / 类型）。

use editor_model::result::{CellValue, Envelope, Outcome, Placement};
use result_panel::store::{ResultEntry, ResultPlacement};

/// 回执 → 结果条目；非表格、非失败形态返回 `None`
pub fn entry_of(envelope: &Envelope) -> Option<ResultEntry> {
    let meta = envelope.meta();
    let document = envelope.document().clone();
    let elapsed_ms = envelope.elapsed_ms().unwrap_or(0);
    match envelope.outcome() {
        Outcome::Table(table) => {
            let columns: Vec<String> = table
                .columns()
                .iter()
                .map(|column| column.name().to_string())
                .collect();
            // 驱动没报类型 = 空串：`with_column_types` 会把空串过滤成 `None`（"没报"不是"空类型"）
            let types: Vec<String> = table
                .columns()
                .iter()
                .map(|column| column.type_name().to_string())
                .collect();
            let rows: Vec<Vec<String>> = table
                .rows()
                .iter()
                .map(|row| row.iter().map(cell_text).collect())
                .collect();
            Some(
                ResultEntry::success(
                    document,
                    meta.sql.clone(),
                    elapsed_ms,
                    table.truncated(),
                    columns,
                    rows,
                )
                .with_column_types(&types)
                .with_affected_rows(meta.affected_rows)
                .with_has_more(meta.has_more)
                .with_fetch(table.fetch())
                .with_connection(meta.connection.clone())
                .with_channel(meta.channel),
            )
        }
        Outcome::Error(text) => Some(
            ResultEntry::failure(document, meta.sql.clone(), text.clone(), elapsed_ms)
                .with_connection(meta.connection.clone())
                .with_channel(meta.channel),
        ),
        _ => None,
    }
}

/// 落位映射（模型侧 `Placement` → 结果区 `ResultPlacement`；`NoSet` / `Count` 不进槽）
///
/// `Placement::NoSet`（写回语句的回执）**没有结果区落位**：它连槽都不进，由
/// [`EditorResultStore::record`](crate::editor_result_store::EditorResultStore::record)
/// 在调用本函数之前截走并回投变更集。用 `Option` 而不是塞一个假三档——假档会让
/// 「不落槽」悄悄变成「替换掉当前结果」，一份 `UPDATE …` 把用户正在看的结果抹掉。
pub fn placement_of(placement: Placement) -> Option<ResultPlacement> {
    Some(match placement {
        Placement::Replace => ResultPlacement::Replace,
        Placement::NewSet => ResultPlacement::NewSet,
        Placement::Append => ResultPlacement::Append,
        Placement::NoSet => return None,
        // 计数回执同样不进槽：`EditorResultStore::record` 在调本函数前就把它截走，
        // 只把首格数字记到那份结果上。走到这里说明那条截取被绕过了——返回 `None`
        // （落 `Skipped`，不落槽）比塞个假档安全。
        Placement::Count => return None,
        // 分组回执也不进槽：它落的是面板「分组」页的内嵌网格（`ResultPlacement::Grouping`
        // 在 `ResultStore::push` 里也是直接返回、不建槽）。`record` 会先把它截走交给面板；
        // 走到这里说明截取被绕过了——返回 `Some(Grouping)` 仍不会建槽（push 里挡着），
        // 比 `None` 更贴近真值。
        Placement::Grouping => ResultPlacement::Grouping,
    })
}

/// 单元格显示文本：NULL 走字面 `"NULL"`，其余按模型给的显示口径
fn cell_text(value: &CellValue) -> String {
    match value {
        CellValue::Null => "NULL".to_string(),
        other => other.as_text(),
    }
}
