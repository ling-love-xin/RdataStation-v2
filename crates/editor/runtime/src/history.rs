// 责任: 历史记录的"内容判据"——把一段代码压成一条可读标题、按内容去重、按上限截断。
//
// 边界：**不落盘、不读库、不碰 UI**。持久化由宿主实现 `HistoryPort`；这里只决定"记什么、
// 记不记、最多留几条"，因此可以不起任何存储就测。
//
// 去重口径：同一条代码只留最新那条（时间戳更新、位置提到最前）。按代码文本比对而不是按
// 标题：标题只是首行的截断，`select 1` 与 `select 1;` 的首行一样，但它们是两条历史。

use editor_model::contract::svc::HistoryEntry;

/// 默认上限（历史面板一屏能扫完的量；再多要靠搜索，不靠滚动）
pub const DEFAULT_LIMIT: usize = 50;

/// 标题上限（按字符，不是字节：汉字不会被截成半个）
pub const TITLE_CHARS: usize = 60;

/// 一段代码 → 标题：取首个非空行、去行首缩进、超长按字符截断加省略号
pub fn title_of(code: &str) -> String {
    let line = code
        .lines()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= TITLE_CHARS {
        return line.to_string();
    }
    let cut: String = chars[..TITLE_CHARS].iter().collect();
    format!("{cut}…")
}

/// 造一条历史（空代码返回 `None`：没有可记的内容，别留一条空白记录）
pub fn entry_of(code: &str, at_ms: i64) -> Option<HistoryEntry> {
    if code.trim().is_empty() {
        return None;
    }
    Some(HistoryEntry {
        title: title_of(code),
        code: code.to_string(),
        at_ms,
    })
}

/// 把一条塞进现有列表：同代码先移除，再插到最前，最后按上限截断
pub fn push(
    mut entries: Vec<HistoryEntry>,
    entry: HistoryEntry,
    limit: usize,
) -> Vec<HistoryEntry> {
    entries.retain(|existing| existing.code != entry.code);
    entries.insert(0, entry);
    entries.truncate(limit.max(1));
    entries
}

/// 一次对话式写入：空代码不记（返回原列表），并给出是否真的写入了
pub fn record(
    mut entries: Vec<HistoryEntry>,
    code: &str,
    at_ms: i64,
    limit: usize,
) -> (Vec<HistoryEntry>, bool) {
    match entry_of(code, at_ms) {
        Some(entry) => (push(entries, entry, limit), true),
        None => {
            entries.truncate(limit.max(1));
            (entries, false)
        }
    }
}
