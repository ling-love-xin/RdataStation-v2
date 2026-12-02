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
///
/// **消费式**：信封整体 move 进条目——列名 / 列类型 / `Text` 行值 / SQL / 连接全 move，
/// 不再逐格 clone（这是「一份成本」的 S0a-2 刀，消除 `db-core-design.md` 台账 #2
/// 所记的第二处 borrow + clone 峰值双份）。调用方要复用信封须自行 clone。
pub fn entry_of(envelope: Envelope) -> Option<ResultEntry> {
    let (document, elapsed_ms, outcome, meta) = envelope.into_parts();
    // 本地二次分析的回执：落位是「新开一份」，条目还要带 `analysis` 标记（刷新 / 取段要拒）
    let analysis = meta.placement == Placement::Analysis;
    match outcome {
        Outcome::Table(table) => {
            let (owned_columns, rows, truncated, fetch) = table.into_parts();
            // 列与类型成对拆走（消费式：名字与类型各 move 一串，不再逐列 clone）
            let mut columns = Vec::with_capacity(owned_columns.len());
            let mut types = Vec::with_capacity(owned_columns.len());
            for column in owned_columns {
                let (name, type_name) = column.into_name_type();
                columns.push(name);
                types.push(type_name);
            }
            // 行值消费式：`Text` 的堆缓冲直接 move，零 clone、零 memcpy
            let rows: Vec<Vec<String>> = rows
                .into_iter()
                .map(|row| row.into_iter().map(cell_text).collect())
                .collect();
            Some(
                ResultEntry::success(
                    document,
                    meta.sql,
                    elapsed_ms.unwrap_or(0),
                    truncated,
                    columns,
                    rows,
                )
                .with_column_types(&types)
                .with_affected_rows(meta.affected_rows)
                .with_has_more(meta.has_more)
                .with_fetch(fetch)
                .with_connection(meta.connection)
                .with_channel(meta.channel)
                .with_analysis(analysis),
            )
        }
        Outcome::Error(text) => Some(
            ResultEntry::failure(document, meta.sql, text, elapsed_ms.unwrap_or(0))
                .with_connection(meta.connection)
                .with_channel(meta.channel)
                .with_analysis(analysis),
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
        // 本地二次分析：落位就是「新开一份」，分析属性由 `entry_of` 另外标（见该函数）
        Placement::Analysis => ResultPlacement::NewSet,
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

/// 单元格显示文本（消费式）：NULL 走字面 `"NULL"`，`Text` 直接 move 堆缓冲，其余按显示口径格式化
fn cell_text(value: CellValue) -> String {
    match value {
        CellValue::Text(text) => text,
        CellValue::Null => "NULL".to_string(),
        other => other.as_text(),
    }
}
