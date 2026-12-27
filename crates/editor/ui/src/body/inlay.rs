// 责任: inlay 虚文本的数据模型与装配——把「行尾提示」（类型标注 / 参数名 / 返回值）装成
// `Decorations` 的 Inlay 层，零宽区间、按位置升序、同位置同文本去重。
//
// 为什么只到"装成装饰"为止: vendor 0.10.0 的编辑内核**没有 inlay 支持**（`gpui-base` 里搜不到
// inlay，只有 `TextDecoration`/`RangeDecoration` 这类给**已有文本**上样式的集合），因此虚文本的
// 绘制要由正文自己叠一层 overlay；这一层怎么做要等 M4-12 的 L3 组有窗口再定。本文件先固定
// 「提示长什么样、放在哪、怎么排序」，绘制接口留 `visible_hints_at` 供 overlay 取数。
//
// 边界: 内容从哪里来（Python 类型推断 / LSP `textDocument/inlayHint`）不在这里——
// 那是 services / panel 的事，本层只吃 `InlayHint`。

use crate::body::decorations::{Decoration, Decorations, Kind, Layer, OutOfOrder};

/// 提示种类（决定 padding 与优先级：同一位置类型标注压过参数名）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum InlayKind {
    /// 参数名（`count(: 0)` 这种）
    Parameter,
    /// 类型标注
    Type,
    /// 返回值
    Return,
    /// 其它（日志级别、单位等宿主自定义）
    Other,
}

impl InlayKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Parameter => "参数名",
            Self::Type => "类型",
            Self::Return => "返回值",
            Self::Other => "提示",
        }
    }

    /// 显示优先级（小者先占位，同位置同优先级才需要去重）
    pub fn rank(self) -> u8 {
        match self {
            Self::Type => 0,
            Self::Return => 1,
            Self::Parameter => 2,
            Self::Other => 3,
        }
    }
}

/// 一条虚文本提示（字节偏移处插入，零宽）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayHint {
    pub offset: usize,
    pub text: String,
    pub kind: InlayKind,
    /// 前后各留半个字距（`Type` 在 `:` 后要留，`Parameter` 在 `(` 后不留）
    pub padding: bool,
}

impl InlayHint {
    pub fn new(offset: usize, text: impl Into<String>, kind: InlayKind) -> Self {
        Self {
            offset,
            text: text.into(),
            kind,
            padding: true,
        }
    }

    pub fn without_padding(mut self) -> Self {
        self.padding = false;
        self
    }

    /// 该提示是否落在 `[start, end)` 可视范围内（零宽提示落在 `end` 处算可见）
    pub fn visible_in(&self, start: usize, end: usize) -> bool {
        self.offset >= start && self.offset <= end
    }
}

/// 整理：去空文本 → 按位置升序 → 同位置按种类优先级 → 同位置同文本只留一条
pub fn normalize(hints: Vec<InlayHint>) -> Vec<InlayHint> {
    let mut hints: Vec<InlayHint> = hints
        .into_iter()
        .filter(|hint| !hint.text.trim().is_empty())
        .collect();
    hints.sort_by(|a, b| {
        a.offset
            .cmp(&b.offset)
            .then_with(|| a.kind.rank().cmp(&b.kind.rank()))
            .then_with(|| a.text.cmp(&b.text))
    });
    hints.dedup_by(|later, earlier| later.offset == earlier.offset && later.text == earlier.text);
    hints
}

/// 把提示装到装饰集合的 Inlay 层（调用前集合里的层序必须还没越过 Inlay，否则返回 `OutOfOrder`）
pub fn apply(decorations: &mut Decorations, hints: &[InlayHint]) -> Result<(), OutOfOrder> {
    for hint in normalize(hints.to_vec()).iter() {
        decorations.push(Decoration {
            layer: Layer::Inlay,
            start: hint.offset,
            end: hint.offset,
            kind: Kind::Inlay {
                text: hint.text.clone(),
            },
        })?;
    }
    Ok(())
}

/// 可视窗口内的提示（overlay 取数口；保持已排序顺序）
pub fn visible_in(hints: &[InlayHint], start: usize, end: usize) -> Vec<&InlayHint> {
    hints
        .iter()
        .filter(|hint| hint.visible_in(start, end))
        .collect()
}
