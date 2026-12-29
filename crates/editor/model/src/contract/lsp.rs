// 责任: 语言服务契约——能力声明、会话、四类语义请求的 DTO 与 `LspService`（不实现任何 LSP 客户端）。
//
// 口径：
// - **`Off` 是正常状态**：契约在"没有语言服务"时仍然可构造，所有请求返回"无能力"而不是报错；
//   调用方据此置灰按钮（`command::lsp_ready`），不是弹失败。
// - 位置一律 **0 基**（LSP 原生口径）：显示层要 1 基时自己加 1，避免"到底谁在换算"这种双口径 bug。
// - 请求都是**纯数据 + 文档文本**：服务端不需要自己持文档内容（客户端每次把当前缓冲交出去），
//   这样"改了还没保存"的缓冲区也能补全，不必等存盘。

use crate::contract::BoxFuture;
use crate::ids::{DocumentId, LangId};

/// 位置（0 基行列，UTF-16 字符偏移由实现方负责换算）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

impl LspPosition {
    pub const START: Self = Self {
        line: 0,
        character: 0,
    };

    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

/// 服务端声明支持哪些能力（启动握手时拿到；**不是**我们自己猜的）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ServerCaps {
    pub completion: bool,
    pub hover: bool,
    pub signature: bool,
    pub definition: bool,
    pub rename: bool,
}

impl ServerCaps {
    /// 一项都不支持（`Off` / 握手失败时对外表示"没有语义能力"）
    pub const NONE: Self = Self {
        completion: false,
        hover: false,
        signature: false,
        definition: false,
        rename: false,
    };

    pub const fn is_none(self) -> bool {
        !self.completion && !self.hover && !self.signature && !self.definition && !self.rename
    }
}

/// 语言服务状态（状态栏与 `lsp_indicator` 的唯一数据源）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspStatus {
    /// 未启用（配置为 `Off`，或这门语言根本没有服务）
    Off,
    /// 启动中（已拉起进程，等握手）
    Starting,
    /// 就绪 + 它支持什么
    Ready(ServerCaps),
    /// 降级（起不来 / 崩了）：**带原因**，状态栏要说人话
    Degraded(String),
}

impl LspStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Off => "未启用".to_string(),
            Self::Starting => "启动中".to_string(),
            Self::Ready(_) => "就绪".to_string(),
            Self::Degraded(reason) => format!("已降级：{reason}"),
        }
    }

    /// 能回答语义请求（只有 Ready 且握到手的能力才成立）
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(caps) if !caps.is_none())
    }

    pub fn caps(&self) -> ServerCaps {
        match self {
            Self::Ready(caps) => *caps,
            _ => ServerCaps::NONE,
        }
    }
}

/// 一次请求的会话上下文
///
/// `uri` 由调用方给（文档级与 cell 级各有一个稳定的虚拟 uri），`version` 用来让服务端判断
/// "这份文本是不是新的"。服务端不得缓存文本内容。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LspSession {
    document: DocumentId,
    uri: String,
    version: u64,
    lang: LangId,
}

impl LspSession {
    pub fn new(document: DocumentId, uri: impl Into<String>, version: u64, lang: LangId) -> Self {
        Self {
            document,
            uri: uri.into(),
            version,
            lang,
        }
    }

    pub fn document(&self) -> &DocumentId {
        &self.document
    }

    pub fn uri(&self) -> &str {
        &self.uri
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn lang(&self) -> LangId {
        self.lang
    }
}

/// 补全项种类（决定图标与排序权重）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompletionKind {
    Keyword,
    Table,
    Column,
    Function,
    Snippet,
    /// 其它（服务端给了但我们没有更细的语义）
    Other,
}

/// 一条补全候选
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    /// 右侧说明（类型 / 表名 / 函数签名摘要）
    pub detail: String,
    /// 真正插入的文本（与 `label` 不同的情况很多：列名带引号、函数带括号）
    pub insert_text: String,
    pub kind: CompletionKind,
}

impl CompletionItem {
    pub fn new(
        label: impl Into<String>,
        detail: impl Into<String>,
        insert_text: impl Into<String>,
        kind: CompletionKind,
    ) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            insert_text: insert_text.into(),
            kind,
        }
    }

    /// 没有 detail 时弹层不显示空行
    pub fn has_detail(&self) -> bool {
        !self.detail.is_empty()
    }
}

/// 一屏补全结果
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionList {
    pub items: Vec<CompletionItem>,
    /// 服务端表示"还有更多"（我们把输入一起发过去，所以通常为 false）
    pub is_incomplete: bool,
}

impl CompletionList {
    pub const EMPTY: Self = Self {
        items: Vec::new(),
        is_incomplete: false,
    };

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// hover 结果（Markdown，直接交给渲染器；空文本视为没有）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverInfo {
    pub markdown: String,
}

impl HoverInfo {
    pub fn new(markdown: impl Into<String>) -> Self {
        Self {
            markdown: markdown.into(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.markdown.trim().is_empty()
    }
}

/// 一个函数签名
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    /// 参数逐个列出（弹层要高亮当前那个）
    pub params: Vec<String>,
    pub documentation: String,
}

/// 签名帮助：多组候选 + 当前选中组 + 当前参数下标
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SignatureHelp {
    pub signatures: Vec<Signature>,
    pub active_signature: usize,
    pub active_param: usize,
}

impl SignatureHelp {
    pub fn is_empty(&self) -> bool {
        self.signatures.is_empty()
    }

    /// 当前该高亮的签名（下标越界时退回第一条，弹层不至于空着）
    pub fn active(&self) -> Option<&Signature> {
        self.signatures
            .get(self.active_signature)
            .or_else(|| self.signatures.first())
    }
}

/// 定义位置（跳转用；`uri` 可能是别的文件）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionTarget {
    pub uri: String,
    pub position: LspPosition,
}

/// 语言服务（services 实现；`Off` / 未注入时由调用方拿 `None`，不是塞一个空实现）
///
/// 会话方法都带 `text`：客户端每次把**当前缓冲**交出去，服务端不持有文档内容。
pub trait LspService: Send + Sync {
    fn status(&self) -> LspStatus;

    /// 按语言拉起（幂等：已在跑就直接返回能力）
    fn start<'a>(
        &'a self,
        lang: LangId,
    ) -> BoxFuture<'a, Result<ServerCaps, crate::contract::ContractError>>;

    /// 主动关掉（用户关 LSP / 换语言 / 关闭文档时最后一格）。已关时是 no-op。
    fn stop(&self);

    fn completion<'a>(
        &'a self,
        session: &'a LspSession,
        text: &'a str,
        position: LspPosition,
    ) -> BoxFuture<'a, Result<CompletionList, crate::contract::ContractError>>;

    fn hover<'a>(
        &'a self,
        session: &'a LspSession,
        text: &'a str,
        position: LspPosition,
    ) -> BoxFuture<'a, Result<Option<HoverInfo>, crate::contract::ContractError>>;

    fn signature_help<'a>(
        &'a self,
        session: &'a LspSession,
        text: &'a str,
        position: LspPosition,
    ) -> BoxFuture<'a, Result<SignatureHelp, crate::contract::ContractError>>;

    fn definition<'a>(
        &'a self,
        session: &'a LspSession,
        text: &'a str,
        position: LspPosition,
    ) -> BoxFuture<'a, Result<Option<DefinitionTarget>, crate::contract::ContractError>>;
}
