// 责任: 提供 general / sql / analysis 三份预设（纯数据，只在创建期使用一次）。

// 预算 180 行（设计文档 §10.2）。预设只回答"新建这个面板时文档长什么样、叫什么名字"；
// 运行期能力差异一律由 DocSpec + SessionBind 派生，不许从这里读"模式开关"（不变量 1）。
// 持久化键沿用历史值（通用模式是 "text"）：改名会让老会话读不回来。

use crate::ids::LangId;
use crate::lang::registry as lang_ids;
use crate::spec::mode::Mode;
use crate::spec::{DocSpec, Shape};

/// 一套预设
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    /// 持久化键（存库 / 存配置；不随展示文案变化）
    pub key: &'static str,
    /// 界面展示名
    pub label: &'static str,
    /// 标签页用的短标签
    pub short_label: &'static str,
    /// 新建文档的规格
    pub spec: DocSpec,
    /// 未命名文档另存为的默认文件名
    pub default_file_name: &'static str,
}

impl Preset {
    pub fn shape(self) -> Shape {
        self.spec.shape()
    }

    pub fn lang(self) -> LangId {
        self.spec.lang()
    }

    /// 这份预设对应的运行期模式（单向对应：模式反过来不能推出"该用哪个预设"）
    ///
    /// 按 `key` 判而不按 `spec` 判：切过语言的文档（`.sql` 被切成 python）仍是 SQL 模式，
    /// 模式与语言互不决定——用 `spec.lang()` 反推会把 SQL 模式读成通用。
    pub fn mode(self) -> Mode {
        match self.key {
            "analysis" => Mode::Analysis,
            "sql" => Mode::Sql,
            _ => Mode::General,
        }
    }
}

// 语言 id 统一从注册表取（唯一拼写点在 `lang::registry`，这里不再抄一遍）
/// 通用：带高亮的记事本。语言在打开时由扩展名 / 内容判定，这里只给新建时的默认值。
pub const GENERAL: Preset = Preset {
    key: "text",
    label: "通用",
    short_label: "通用",
    spec: DocSpec::single(lang_ids::PLAIN),
    default_file_name: "未命名.txt",
};

/// SQL：脚本 + 连接 + 结果。语言是 sql，方言在 `LangProfile` 里（不在这里）。
pub const SQL: Preset = Preset {
    key: "sql",
    label: "SQL",
    short_label: "SQL",
    spec: DocSpec::single(lang_ids::SQL),
    default_file_name: "未命名.sql",
};

/// 分析：单元序列 + 会话 + 输出（`.rdsnote`）。默认单元语言 markdown。
pub const ANALYSIS: Preset = Preset {
    key: "analysis",
    label: "分析",
    short_label: "NOTE",
    spec: DocSpec::cells(lang_ids::MARKDOWN),
    default_file_name: "未命名.rdsnote",
};

/// 菜单顺序（= 模式指示器顺序）
pub const ALL: [Preset; 3] = [GENERAL, SQL, ANALYSIS];

/// 按持久化键查预设；认不出来返回 `None`
///
/// 不在这里静默充当 SQL：现状 `EditorMode::from_key` 的 `_ => Sql` 会把一个拼错的键
/// 悄悄变成 SQL 面板，调用方再也没机会发现。回退策略属于 `app` 的适配层。
pub fn by_key(key: &str) -> Option<Preset> {
    ALL.iter().copied().find(|p| p.key == key)
}
