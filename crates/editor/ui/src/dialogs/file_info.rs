// 责任: 「文件信息」详情的内容模型——磁盘大小 / 内存字节数 / 总行数三行事实。
//
// 边界: 只做取值与排版；三个数分别来自宿主（`Doc.disk_bytes`）、内核（`text_len`）与
// 内核行数（`total_lines`），本层不推算、不缓存。
//
// 口径: 外层状态栏只摆"磁盘大小"一格（用户裁决：点开才看全部）；磁盘大小按与状态栏
// 同一个 `human_size` 排版，再补原始字节数，免得"1.2 KB"这类近似值被当成精确值。

use crate::chrome::status_bar::human_size;

/// 一份文档的三项事实（`disk_bytes = None` = 未命名草稿 / 从未落盘）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub disk_bytes: Option<u64>,
    /// 内存正文的字节数（`InputBaseState::value().len()`）
    pub memory_bytes: usize,
    /// 内核行数（`lines_len`，末行无换行也算一行）
    pub total_lines: u64,
}

impl Info {
    /// 对话框里的三行（标签 + 值；顺序即展示顺序，测试直接断言）
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "磁盘大小",
                match self.disk_bytes {
                    Some(bytes) => format!("{}（{} 字节）", human_size(bytes), bytes),
                    None => "尚未落盘（未命名草稿）".to_string(),
                },
            ),
            ("内存字节数", format!("{} 字节", self.memory_bytes)),
            ("总行数", format!("{} 行", self.total_lines)),
        ]
    }
}
