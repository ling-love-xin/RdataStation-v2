// 责任: 定义文档形态 Shape 与两轴规格 DocSpec 的构造器与不变量断言。

// 判据（设计 §3.1）：DocSpec 只有 shape + lang 两轴。执行器与呈现**不在文档里** ——
// 写进文档会让「同一 .py 从只读切到进程执行」变成改文档身份，并逼出非法组合（sql + Kernel）。
// 判断"这份文档能用什么能力"一律从 DocSpec 派生，不看模式标签（不变量 1）。
//
// 为什么构造器不返回 Result：cells 对语言没有额外约束（Jupyter 笔记里 python / sql / markdown
// 单元都合法），唯一的错误来源是"语言 id 是否注册过"，而那要到 M1-7 有注册表才能判 ——
// 与其在这里放半吊子校验，不如让未知 id 一路走到注册表并在那里报错一次。

use crate::ids::LangId;

pub mod mode;
pub mod preset;

/// 文档形态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// 单篇文本：通用文件与 SQL 脚本都是它
    Single,
    /// 单元序列：`.rdsnote`（分析笔记）
    Cells,
}

impl Shape {
    pub fn label(self) -> &'static str {
        match self {
            Shape::Single => "单篇",
            Shape::Cells => "单元",
        }
    }
}

/// 文档规格：形态 + 语言
///
/// 字段私有，只能经 `single` / `cells` 构造。`lang` 在 `Single` 里是"这份文档是什么语言"，
/// 在 `Cells` 里是"新建单元的默认语言"（单元自身可用 `CellSpec` 覆盖）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocSpec {
    shape: Shape,
    lang: LangId,
}

impl DocSpec {
    /// 单篇文本（通用文件、SQL 脚本、版本对比的左右两侧都用它）
    pub const fn single(lang: LangId) -> Self {
        Self {
            shape: Shape::Single,
            lang,
        }
    }

    /// 单元序列（`.rdsnote`）
    pub const fn cells(default_lang: LangId) -> Self {
        Self {
            shape: Shape::Cells,
            lang: default_lang,
        }
    }

    pub fn shape(self) -> Shape {
        self.shape
    }

    pub fn lang(self) -> LangId {
        self.lang
    }

    pub fn is_cells(self) -> bool {
        matches!(self.shape, Shape::Cells)
    }

    /// 换语言，形态不变（状态栏切换 SQL 方言 / 文件被识别成另一种语言时用）
    pub fn with_lang(self, lang: LangId) -> Self {
        Self {
            shape: self.shape,
            lang,
        }
    }
}
