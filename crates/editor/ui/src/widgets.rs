// 责任: 跨模块共用的小展示件——省略号（尾部 / 路径中部）、计数文案、带色小标签。都是纯函数或
// 纯数据结构，不碰窗口也不碰主题取色（颜色由调用方按 `Tone` 自行取 token）。
//
// 边界：只处理"文字怎么摆"，不做组件（胶囊形、图标、悬浮层归 M5）。

use crate::chrome::status_bar::Tone;

/// 尾部省略：超 `max_chars` 个字符就截断补 `…`（按字符计，不切汉字）
pub fn ellipsis(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars == 0 {
        return "…".to_string();
    }
    let head: String = text.chars().take(max_chars).collect();
    format!("{head}…")
}

/// 路径中部省略：保留开头（盘符 / 前两级）与末段（文件名），中间换 `…`
///
/// 例：`D:\work\project\src\editor\view\mod.rs`（`max_chars = 30`）→ `D:\work\…\view\mod.rs`
pub fn ellipsis_path(path: &str, max_chars: usize) -> String {
    let count = path.chars().count();
    if count <= max_chars {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split(['\\', '/']).collect();
    if parts.len() <= 2 {
        return ellipsis(path, max_chars);
    }
    let last = parts[parts.len() - 1];
    let last_len = last.chars().count();
    // 末段自己就放不下：只对末段做尾部省略
    if last_len + 2 >= max_chars {
        return ellipsis(last, max_chars.saturating_sub(2));
    }
    let mut head = String::new();
    for part in parts.iter().take(parts.len() - 1) {
        let next = if head.is_empty() {
            part.to_string()
        } else {
            format!("{head}\\{part}")
        };
        // 留出 "…\" + 末段的余量
        if next.chars().count() + 2 + last_len > max_chars {
            break;
        }
        head = next;
    }
    if head.is_empty() {
        return ellipsis(last, max_chars);
    }
    format!("{head}\\…\\{last}")
}

/// 计数文案：`显示 3 / 共 12 项`；总数为 0 时 `暂无`
pub fn count_label(shown: usize, total: usize) -> String {
    if total == 0 {
        "暂无".to_string()
    } else {
        format!("显示 {shown} / 共 {total} 项")
    }
}

/// 带色小标签（纯数据）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub text: String,
    pub tone: Tone,
}

impl Badge {
    pub fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }

    /// 展示文案（空文字返回 `None`，调用方据此不画）
    pub fn label(&self) -> Option<&str> {
        let text = self.text.trim();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}
