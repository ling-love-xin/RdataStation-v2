// 责任: 文本编码与换行的唯一判据——BOM/合法性猜编码、按编码编字节、换行检测与规范化；
//       只做纯字节↔文本换算，不碰磁盘（读写盘在 `fs/mod.rs`）。
//
// 编码集合刻意收敛：UTF-8 / UTF-8 BOM / GBK / UTF-16 LE / BE。这覆盖 Windows 上中文 SQL
// 脚本最常见的几类；更宽的猜测要引入 chardetng，等真有需要再加，不在这里"顺手猜"。

/// 可保存的编码
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    /// 带 `EF BB BF`（Windows 记事本「另存为 UTF-8」的产物）
    Utf8Bom,
    /// GBK（GB2312 超集，中文 Windows 老文件常见）
    Gbk,
    Utf16Le,
    Utf16Be,
}

impl TextEncoding {
    /// 菜单里的全名
    pub fn label(&self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 (BOM)",
            Self::Gbk => "GBK",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }

    /// 状态栏短标（一行放不下长名）
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Gbk => "GBK",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }

    /// 设置项落盘文本 → 枚举；未知文本 `None`（调用方按"拒绝不猜"处理）
    pub fn from_setting(text: &str) -> Option<Self> {
        match text {
            "UTF-8" => Some(Self::Utf8),
            "UTF-8-BOM" => Some(Self::Utf8Bom),
            "GBK" => Some(Self::Gbk),
            "UTF-16LE" => Some(Self::Utf16Le),
            "UTF-16BE" => Some(Self::Utf16Be),
            _ => None,
        }
    }

    /// 按本编码把文本编成字节（含 BOM 的编码带上 BOM）
    pub fn encode(&self, text: &str) -> Vec<u8> {
        match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Utf8Bom => {
                let mut bytes = Vec::with_capacity(text.len() + 3);
                bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
                bytes.extend_from_slice(text.as_bytes());
                bytes
            }
            Self::Gbk => encoding_rs::GBK.encode(text).0.into_owned(),
            // UTF-16 一律带 BOM 写：无 BOM 的 UTF-16 LE（ASCII 区）本身是合法 UTF-8（带 NUL），
            // `decode_bytes` 只认 BOM 才判 UTF-16，不带 BOM 会静默误判成 UTF-8 且不可逆。
            // 也不能用 `encoding_rs::UTF_16LE.encode`：WHATWG 里 UTF-16 的输出编码是 UTF-8，
            // 那个 `encode` 实际返回 UTF-8 字节；这里用 `encode_utf16()` 手写。
            Self::Utf16Le => {
                let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
                bytes.extend_from_slice(&[0xFF, 0xFE]);
                for unit in text.encode_utf16() {
                    bytes.extend_from_slice(&unit.to_le_bytes());
                }
                bytes
            }
            Self::Utf16Be => {
                let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
                bytes.extend_from_slice(&[0xFE, 0xFF]);
                for unit in text.encode_utf16() {
                    bytes.extend_from_slice(&unit.to_be_bytes());
                }
                bytes
            }
        }
    }
}

impl Default for TextEncoding {
    fn default() -> Self {
        Self::Utf8
    }
}

/// 换行风格（保存时按它生成行尾）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }

    /// 含 `\r\n` 就是 CRLF（lone `\r` 罕见，不算）
    pub fn detect(text: &str) -> Self {
        if text.contains("\r\n") {
            Self::Crlf
        } else {
            Self::Lf
        }
    }

    /// 设置项落盘文本 → 枚举（`"LF"` / `"CRLF"`，大小写敏感）
    pub fn from_setting(text: &str) -> Option<Self> {
        match text {
            "LF" => Some(Self::Lf),
            "CRLF" => Some(Self::Crlf),
            _ => None,
        }
    }

    /// 规范到目标换行（幂等）：LF 收掉 CRLF 与 lone CR；CRLF 先归一再全换，不产生 `\r\r\n`
    pub fn normalize(&self, text: &str) -> String {
        let without_crlf = text.replace("\r\n", "\n");
        match self {
            Self::Lf => without_crlf.replace('\r', "\n"),
            Self::Crlf => without_crlf.replace('\n', "\r\n"),
        }
    }
}

impl Default for LineEnding {
    fn default() -> Self {
        Self::Lf
    }
}

/// 文档级保存格式（编码 + 换行）：保存按它生成字节；切换即"未保存的改动"
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveFormat {
    pub encoding: TextEncoding,
    pub eol: LineEnding,
}

impl Default for SaveFormat {
    fn default() -> Self {
        Self {
            encoding: TextEncoding::Utf8,
            eol: LineEnding::Lf,
        }
    }
}

impl SaveFormat {
    /// 换编码，换行不动
    pub fn with_encoding(&self, encoding: TextEncoding) -> Self {
        Self {
            encoding,
            eol: self.eol,
        }
    }

    /// 换换行，编码不动
    pub fn with_eol(&self, eol: LineEnding) -> Self {
        Self {
            encoding: self.encoding,
            eol,
        }
    }
}

/// 磁盘字节 → (文本, 判定编码)
///
/// 判定链：① BOM（UTF-8 / UTF-16 LE / UTF-16 BE）直接按 BOM 解码；② 无 BOM 时严格 UTF-8
/// 能解 → UTF-8；③ 否则 GBK 兜底（中文 Windows 老脚本最常见，GBK 解码极少报错）。
/// 对"未知编码"不装懂：GBK 兜底能开大多数中文文件，个别真乱码交给用户手动重设。
pub fn decode_bytes(bytes: &[u8]) -> (String, TextEncoding) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (text, _, _) = encoding_rs::UTF_8.decode(&bytes[3..]);
        return (text.into_owned(), TextEncoding::Utf8Bom);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return (text.into_owned(), TextEncoding::Utf16Le);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return (text.into_owned(), TextEncoding::Utf16Be);
    }
    let (text, _, had_errors) = encoding_rs::UTF_8.decode(bytes);
    if !had_errors {
        return (text.into_owned(), TextEncoding::Utf8);
    }
    let (text, _, _) = encoding_rs::GBK.decode(bytes);
    (text.into_owned(), TextEncoding::Gbk)
}

/// 按目标格式编字节：换行先规范化，再按编码编码（落盘前的最后一步）
pub fn encode(text: &str, format: SaveFormat) -> Vec<u8> {
    let normalized = format.eol.normalize(text);
    format.encoding.encode(&normalized)
}
