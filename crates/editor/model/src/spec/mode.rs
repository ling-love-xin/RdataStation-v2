// 责任: 定义运行期模式（通用 / SQL / 分析）——只决定 UI 外壳（工具栏槽、结果区、单元容器），
// 不决定任何能力：能力仍由 `DocSpec` + `SessionBind` 派生（不变量 1）。

// 判据（共识 §5 / §6 刀 4）：模式不是创建期的组合标签，而是**文档此刻以哪种外壳呈现**。
// 因此本枚举只提供三件事——稳定键（与 `Preset::key` 同值，便于排障对齐）、展示名、形态；
// 命令谓词、执行链一律不许读它（读它就是把"切了外壳"误当成"换了能力"）。
//
// 为什么另立枚举而不复用 `Preset`：`Preset` 是创建期数据（默认文件名、初始 `DocSpec`），
// 拿它当运行期模式会诱导大家去读 `preset.spec` 并据此改文档身份。两者只保持单向对应
// （`Preset::mode`），文案一致性由 `tests/spec_mode.rs` 钉住。

use crate::ids::LangId;
use crate::spec::Shape;

/// 运行期模式（顺序即模式选择器顺序）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    /// 通用：单文档，只有文件类能力
    General,
    /// SQL：单文档 + 连接 + 结果
    Sql,
    /// 分析：单元序列（`.rdsnote` 形态）
    Analysis,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::General, Mode::Sql, Mode::Analysis];

    /// 稳定键（与 `Preset::key` 同值；存库 / 日志用它，展示用 [`Mode::label`]）
    pub const fn key(self) -> &'static str {
        match self {
            Mode::General => "text",
            Mode::Sql => "sql",
            Mode::Analysis => "analysis",
        }
    }

    /// 展示名（与 `Preset::label` 同字面串，由测试钉一致性）
    pub const fn label(self) -> &'static str {
        match self {
            Mode::General => "通用",
            Mode::Sql => "SQL",
            Mode::Analysis => "分析",
        }
    }

    /// 该模式要求的文档形态
    ///
    /// 只有分析是单元序列；SQL 仍是单文档（脚本 + 连接 + 结果），与旧库一致。
    /// 切模式时形态跟着变，切语言时不跟着变（两轴互不决定）。
    pub const fn shape(self) -> Shape {
        match self {
            Mode::Analysis => Shape::Cells,
            Mode::General | Mode::Sql => Shape::Single,
        }
    }

    /// 按稳定键反查；认不出来返回 `None`（不在这里兜底成 SQL）
    pub fn of_key(key: &str) -> Option<Mode> {
        Mode::ALL.iter().copied().find(|mode| mode.key() == key)
    }

    /// 打开那一刻的默认模式（**唯一实现**：宿主与 UI 都调这里，不许各写一份）
    ///
    /// 只按**形态 + 语言**判：单元序列 = 分析；单文档且语言是 `sql` = SQL；其余通用。
    ///
    /// 有意只吃"按扩展名 / 预设判出来的规格"，**不读**便携层覆盖：`.sql` 即使上次被切成
    /// python，模式仍是 SQL——模式与语言是两条轴，互不决定（共识 §5）。这也是为什么
    /// 宿主必须在应用语言覆盖**之前**算它（时序在 `open_and_report`）。
    pub fn infer(shape: Shape, lang: LangId) -> Mode {
        match shape {
            Shape::Cells => Mode::Analysis,
            Shape::Single if lang == crate::lang::registry::SQL => Mode::Sql,
            Shape::Single => Mode::General,
        }
    }
}
