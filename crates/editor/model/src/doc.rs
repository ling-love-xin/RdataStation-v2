//! 文档元数据。
// 责任: 定义文档元数据 Doc（路径 / 编码 / 换行 / 版本号 / 脏标记）与它们的转移规则。
// 不含文件内容：内容由 UI 侧的内核 `EditorState` 持有，本层只描述"这份文档是什么状态"。

use std::path::PathBuf;

use crate::ids::DocumentId;

/// 磁盘编码（只做标签；真正的字节 ↔ Unicode 转码在 `editor-services::fs::encoding`）
///
/// 核心档对齐 VSCode 的常用集：UTF-8 / UTF-8 BOM / GBK / UTF-16 LE / UTF-16 BE
/// （[`Encoding::ALL`] 是状态栏选择器的候选顺序，也是唯一顺序来源，界面不要另排一套）。
///
/// [`Encoding::Other`] 是**检测结果**的落点，不进菜单：打开「无 BOM 且不是 UTF-8」的文件时
/// 由 `chardetng` 判定真实编码（Shift-JIS / Big5 / EUC-KR / windows-1252 …），
/// 状态栏照实显示、保存照实回写，而不是一律当 GBK 解出乱码再按 GBK 存坏。
/// 里面存的是 encoding_rs 的**规范名**（`Encoding::name()`，如 `Shift_JIS`），
/// 转码层用 `encoding_rs::Encoding::for_label` 反查；不在这里引 encoding_rs，
/// 契约层只带标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Gbk,
    Utf16Le,
    Utf16Be,
    /// 检测出来的非核心档（存 encoding_rs 规范名）
    Other(&'static str),
}

impl Default for Encoding {
    fn default() -> Self {
        Self::Utf8
    }
}

impl Encoding {
    /// 编码选择器的候选顺序（VSCode 常见集；`Other` 由检测产生，不进菜单）
    pub const ALL: [Encoding; 5] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Gbk,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Gbk => "GBK",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Other(name) => name,
        }
    }
}

/// 换行风格
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Newline {
    #[default]
    Lf,
    Crlf,
}

impl Newline {
    /// 候选顺序（状态栏行尾选择器与 Reopen / Save 两组动作共用）
    pub const ALL: [Newline; 2] = [Newline::Lf, Newline::Crlf];

    pub fn label(self) -> &'static str {
        match self {
            Newline::Lf => "LF",
            Newline::Crlf => "CRLF",
        }
    }
}

/// 磁盘文本格式 = 编码 + 换行
///
/// 这是"这份文件在磁盘上长什么样"的唯一组合值：读盘时由 `FilePort` 识别、打开时写进
/// [`Doc`]，保存时按它回写。`Default`（UTF-8 / LF）只用于**未知**场合（未命名草稿、
/// 超大文件没读内容），不许拿它冒充"已识别的格式"。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FileFormat {
    pub encoding: Encoding,
    pub newline: Newline,
}

impl FileFormat {
    pub const fn new(encoding: Encoding, newline: Newline) -> Self {
        Self { encoding, newline }
    }

    pub const fn with_encoding(self, encoding: Encoding) -> Self {
        Self {
            encoding,
            ..self
        }
    }

    pub const fn with_newline(self, newline: Newline) -> Self {
        Self { newline, ..self }
    }

    /// 状态栏/提示里的人读文案（`UTF-8 · CRLF`）
    pub fn label(self) -> String {
        format!("{} · {}", self.encoding.label(), self.newline.label())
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
    /// 磁盘上的字节数（打开时 `FilePort::size` 的值；存盘后刷新）。
    /// `None` = 还没有路径 / 没取过（未命名草稿），**不许**拿内存文本长度冒充。
    disk_bytes: Option<u64>,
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
            disk_bytes: None,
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

    /// 磁盘格式（编码 + 换行）；读盘识别结果在打开时写进来
    pub fn format(&self) -> FileFormat {
        FileFormat {
            encoding: self.encoding,
            newline: self.newline,
        }
    }

    /// 磁盘字节数（`None` = 未命名草稿或没取过）
    pub fn disk_bytes(&self) -> Option<u64> {
        self.disk_bytes
    }

    /// 刷新磁盘字节数（打开 / 存盘 / 重载之后由宿主回写）
    pub fn set_disk_bytes(&mut self, bytes: Option<u64>) {
        self.disk_bytes = bytes;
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

    /// 整体替换磁盘格式（打开/重开/另存为时一次写全，避免 encoding 与 newline 半更新）
    pub fn set_format(&mut self, format: FileFormat) {
        self.encoding = format.encoding;
        self.newline = format.newline;
    }
}
