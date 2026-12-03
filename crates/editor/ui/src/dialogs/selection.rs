// 责任: 「选区详情」的内容模型——起止行列 + 行数 / 字符数（状态栏那一格只给摘要）。
//
// 边界: 只把 `SelectionStat`（内核 `selection_summary` 的折算结果）排版成行，
// 不重算选区：列的口径（选区内最长一行与选区相交的字符数）是 `body` 的职责。
//
// 口径: 行数 = 选区覆盖的行数（含首尾）；字符数 = 选区内的字符数（不含 CRLF 的 `\r`）；
// 最长一行单独给出——它正是状态栏"列"那一格的来源，详情里点名，免得读者去猜。

use crate::chrome::status_bar::SelectionStat;

/// 对话框里的五行（标签 + 值；顺序即展示顺序，测试直接断言）
pub fn rows(stat: &SelectionStat) -> Vec<(&'static str, String)> {
    vec![
        (
            "起",
            format!("Ln {}, Col {}", stat.start.line, stat.start.column),
        ),
        (
            "止",
            format!("Ln {}, Col {}", stat.end.line, stat.end.column),
        ),
        ("行数", format!("{} 行", stat.lines)),
        ("字符数", format!("{} 字符", stat.chars)),
        (
            "最长一行",
            format!("{} 字符", stat.longest_line_chars),
        ),
    ]
}
