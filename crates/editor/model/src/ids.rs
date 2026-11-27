//! 编辑器的强类型标识。
// 责任: 定义编辑器自有的强类型标识（面板 / 连接 / 内核 / 语言 / 命令）并统一导出共享的文档标识。
//
// `DocumentId` **不在这里定义**：它的唯一定义点是零依赖的 `rds-ids`（workbench_shell 与
// result_panel 也在用）。这里只把它引出来，供编辑器内部统一命名，避免出现第二份文档身份。
// 外部连接与内核的标识来自别的子系统（`engine::ConnId = String`），本层只做"包装 + 转换"，
// 不重新发明一套 id 体系。

pub use ids::DocumentId;

use std::fmt;

/// 编辑器面板标识（一个面板 = 一个文档 + 一份会话绑定）
///
/// 与 `DocumentId` 分开：同一份文档可以同时出现在两个面板（并排查看），面板关掉不等于文档关闭。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PanelId(u64);

impl PanelId {
    pub fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for PanelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "panel#{}", self.0)
    }
}

/// 连接引用（对应 `engine::ConnId` 的字符串，不复制其语义）
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnRef(String);

impl ConnRef {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 内核引用（一个运行中的 Jupyter 会话；重启后引用会变，见 runtime 的 kernel backend）
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KernelRef(String);

impl KernelRef {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 语言标识
///
/// 只接受**已注册的静态 id**（`plain` / `sql` / `python` / `markdown` / …，注册表见
/// `lang::registry`）。从文件内容读到的任意语言名要走注册表查找，查不到就是明确的错误，
/// 不允许拿字符串当兜底 —— 否则每种语言的能力判定都会退化成字符串比较。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LangId(&'static str);

impl LangId {
    pub const fn new(id: &'static str) -> Self {
        Self(id)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for LangId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// 命令标识（同一份 `CommandSpec` 表被工具栏、右键菜单、命令面板共用）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommandId(&'static str);

impl CommandId {
    pub const fn new(id: &'static str) -> Self {
        Self(id)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for CommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
