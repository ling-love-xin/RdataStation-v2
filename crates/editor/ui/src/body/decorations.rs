// 责任: 装饰层合成——把"着色 / 折叠 / inlay / 诊断 / 脏区"五层装饰按**固定顺序**收拢，
// 顺序由本文件决定，装配（`body/mod.rs`）只按层名追加，不能自己排序。
//
// 为什么顺序要写死而不是按插入时间排：同一位置可能同时有高亮与诊断（红波浪线压在关键字上），
// 先画的层会被后画的层覆盖；顺序随插入时机变化，界面就会时红时黄。设计 §10.3 要求
// 「装饰层顺序固定」，因此这里把顺序做成编译期常量并拒绝乱序追加。

use crate::body::highlight::TokenClass;

/// 装饰层（顺序 = `ORDER`，绘制从下到上）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// 语法着色（文字色，最底层）
    Highlight,
    /// 折叠（把区间换成占位）
    Fold,
    /// inlay 虚文本（行尾提示）
    Inlay,
    /// 诊断（波浪线 / gutter 标记）
    Diagnostics,
    /// 脏区（保存后外部改动提示）
    Dirty,
}

/// 固定顺序（唯一权威；测试断言顺序与 `Layer` 的 `Ord` 一致）
pub const ORDER: [Layer; 5] = [
    Layer::Highlight,
    Layer::Fold,
    Layer::Inlay,
    Layer::Diagnostics,
    Layer::Dirty,
];

impl Layer {
    pub fn order(self) -> usize {
        match self {
            Self::Highlight => 0,
            Self::Fold => 1,
            Self::Inlay => 2,
            Self::Diagnostics => 3,
            Self::Dirty => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Highlight => "着色",
            Self::Fold => "折叠",
            Self::Inlay => "虚文本",
            Self::Diagnostics => "诊断",
            Self::Dirty => "脏区",
        }
    }
}

/// 诊断级别（gutter 标记与波浪线共用）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticLevel {
    Error,
    Warning,
    Info,
    Hint,
}

/// 一条装饰
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// 着色（跨行时由装配按行拆开，见 `split_by_line`）
    Token(TokenClass),
    /// 折叠占位（`text` = 折叠后显示的摘要）
    Fold { text: String },
    /// inlay 虚文本（不参与光标与撤销，M4-3 落位）
    Inlay { text: String },
    /// 诊断
    Diagnostic {
        level: DiagnosticLevel,
        message: String,
    },
    /// 脏区
    Dirty,
}

/// 一条带层的装饰（字节区间，半开）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoration {
    pub layer: Layer,
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

/// 乱序追加
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfOrder {
    pub last: Layer,
    pub pushed: Layer,
}

/// 装饰集合：只许按 `ORDER` 递增追加
#[derive(Debug, Clone, Default)]
pub struct Decorations {
    items: Vec<Decoration>,
    last_order: Option<usize>,
}

impl Decorations {
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一条；层序倒退直接拒绝（不静默改写顺序）
    pub fn push(&mut self, decoration: Decoration) -> Result<(), OutOfOrder> {
        let order = decoration.layer.order();
        if let Some(last) = self.last_order
            && order < last
        {
            let last_layer = ORDER[last];
            return Err(OutOfOrder {
                last: last_layer,
                pushed: decoration.layer,
            });
        }
        self.last_order = Some(order);
        self.items.push(decoration);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 合成结果（顺序 = 追加顺序 = 层序；装配直接消费）
    pub fn compose(&self) -> &[Decoration] {
        &self.items
    }

    /// 某一层的全部装饰
    pub fn of_layer(&self, layer: Layer) -> Vec<&Decoration> {
        self.items
            .iter()
            .filter(|item| item.layer == layer)
            .collect()
    }

    /// 出现在集合里的层（按层序）
    pub fn layers_present(&self) -> Vec<Layer> {
        ORDER
            .iter()
            .copied()
            .filter(|layer| self.items.iter().any(|item| item.layer == *layer))
            .collect()
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.last_order = None;
    }

    /// 校验不变量：层序单调不减 + 同层内区间升序（装配层用它做调试断言）
    pub fn check(&self) -> Result<(), String> {
        let mut prev_order = 0usize;
        let mut prev_start = 0usize;
        let mut first_in_layer = true;
        let mut current_layer: Option<Layer> = None;
        for item in &self.items {
            let order = item.layer.order();
            if order < prev_order {
                return Err(format!(
                    "层序倒退: {} → {}",
                    ORDER[prev_order].label(),
                    item.layer.label()
                ));
            }
            if current_layer != Some(item.layer) {
                current_layer = Some(item.layer);
                first_in_layer = true;
            }
            if !first_in_layer && item.start < prev_start {
                return Err(format!(
                    "同层区间倒序: {} @{} < {}",
                    item.layer.label(),
                    item.start,
                    prev_start
                ));
            }
            if item.start > item.end {
                return Err(format!(
                    "区间反向: {} {}..{}",
                    item.layer.label(),
                    item.start,
                    item.end
                ));
            }
            prev_order = order;
            prev_start = item.start;
            first_in_layer = false;
        }
        Ok(())
    }
}
