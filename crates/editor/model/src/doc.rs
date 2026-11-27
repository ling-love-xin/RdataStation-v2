//! 文档元数据。
// 责任: 定义文档元数据 Doc（路径 / 编码 / 换行 / 版本号 / 脏标记）与它们的转移规则。
// 不含文件内容：内容由 UI 侧的内核 `EditorState` 持有，本层只描述"这份文档是什么状态"。

use std::path::PathBuf;

use crate::ids::DocumentId;

/// 磁盘编码（只做标签；真正的字节 ↔ Unicode 转码在 `editor-services::fs::encoding`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Gbk,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Gbk => "GBK",
        }
    }
}

/// 换行风格
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Newline {
    #[default]
    Lf,
    Crlf,
}

impl Newline {
    pub fn label(self) -> &'static str {
        match self {
            Newline::Lf => "LF",
            Newline::Crlf => "CRLF",
        }
    }
}

/// 文档元数据
///
/// `rev` 单调递增（每次内容变更 +1），`saved_rev` 是最近一次成功存盘的 rev；
/// `is_dirty()` 判 `rev != saved_rev`。**故意不做内容相等比较**：撤销回原始文本仍算脏，
/// 这是保守方向 —— 宁可多问一次"是否保存"，也不能静默丢改动。内容哈希要等 services 层有
/// 字节可算时再说。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    id: DocumentId,
    path: Option<PathBuf>,
    encoding: Encoding,
    newline: Newline,
    rev: u64,
    saved_rev: u64,
}

impl Doc {
    pub fn new(id: DocumentId, path: Option<PathBuf>) -> Self {
        Self {
            id,
            path,
            encoding: Encoding::default(),
            newline: Newline::default(),
            rev: 0,
            saved_rev: 0,
        }
    }

    pub fn id(&self) -> &DocumentId {
        &self.id
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    pub fn newline(&self) -> Newline {
        self.newline
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn saved_rev(&self) -> u64 {
        self.saved_rev
    }

    pub fn is_dirty(&self) -> bool {
        self.rev != self.saved_rev
    }

    /// 内容变更：版本号 +1（脏标记由版本号差推导，不单独维护布尔）
    pub fn touch(&mut self) -> u64 {
        self.rev += 1;
        self.rev
    }

    /// 存盘成功：把当前版本记为已保存版本
    pub fn mark_saved(&mut self) {
        self.saved_rev = self.rev;
    }

    /// 另存为：**只换路径，不换身份**
    ///
    /// v1 用路径派生面板 id，另存为后 tab 与结果集全部失配；这里 id 是独立的，路径只是属性。
    pub fn set_path(&mut self, path: Option<PathBuf>) {
        self.path = path;
    }

    pub fn set_encoding(&mut self, encoding: Encoding) {
        self.encoding = encoding;
    }

    pub fn set_newline(&mut self, newline: Newline) {
        self.newline = newline;
    }
}
