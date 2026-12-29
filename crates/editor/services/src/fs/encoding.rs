// 责任: 文本编码与换行的**唯一判据**——BOM / 合法性 / `chardetng` 猜编码、按编码编字节、
//       换行检测与规范化；只做纯字节↔文本换算，不碰磁盘（读写盘在 `fs/mod.rs`）。
//
// 为什么只有这一份: 2026-12-26 之前宿主 `app/editor_ports/files.rs` 自己又写了一套
// （`detect_and_decode` / `encode_for_disk`），与本文件判定口径重复，且它的 UTF-16 保存路径
// 用 `encoding_rs::UTF_16LE.encode()` —— WHATWG 里 UTF-16 的**输出编码是 UTF-8**，
// 那条路径实际写的是 UTF-8 字节却把文档标成 UTF-16（存一次就把用户文件的编码改掉）。
// 现在宿主只调本文件，转码语义只有一处。
//
// 编码集合（`Encoding` 在契约层 `editor-model`）: 核心五档 UTF-8 / UTF-8 BOM / GBK /
// UTF-16 LE / UTF-16 BE 是用户可选的；其余档（Shift-JIS / Big5 / EUC-KR / windows-1252 …）
// 只由检测产生，用 `Encoding::Other` 承载，状态栏照实显示、保存照实回写。

// 编码 / 换行的类型只在契约层定义一处（`editor-model`）：这里 re-export，
// 让"只做换算"的调用方可以直接从本模块取类型，不必再绕回 `fs`。
pub use editor_model::doc::{Encoding, FileFormat, Newline};

/// 编码不可表示（保存前拦住，不静默替换成 `?`——静默损坏比保存失败更糟）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmappable {
    /// 人读编码名（`GBK` / `Shift_JIS` …）
    pub label: &'static str,
}

impl std::fmt::Display for Unmappable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}：正文含该编码无法表示的字符，未保存", self.label)
    }
}

impl std::error::Error for Unmappable {}

/// 检测只看前 64 KiB：真实文件里编码特征集中在开头，整文件扫描只是白花时间
const DETECT_LIMIT: usize = 64 * 1024;

/// 磁盘字节 → (文本, 判定编码)
///
/// 判定链：① BOM（UTF-8 / UTF-16 LE / UTF-16 BE）直接按 BOM 解码；② 无 BOM 时严格 UTF-8
/// 能解 → UTF-8；③ 否则交给 `chardetng`，按下面三道约束收敛（见 `guess_encoding`），
/// 都不成立时按 GBK 兜底——中文 Windows 老脚本最常见，这条也让"猜不准"的短文本保持旧行为、
/// 不倒退成另一种乱码。
///
/// 对"未知编码"不装懂：兜底能开大多数中文文件，个别真乱码交给用户手动重设（`decode_as`）。
pub fn decode_bytes(bytes: &[u8]) -> (String, Encoding) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (text, _, _) = encoding_rs::UTF_8.decode(&bytes[3..]);
        return (text.into_owned(), Encoding::Utf8Bom);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return (text.into_owned(), Encoding::Utf16Le);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return (text.into_owned(), Encoding::Utf16Be);
    }
    let (text, _, had_errors) = encoding_rs::UTF_8.decode(bytes);
    if !had_errors {
        return (text.into_owned(), Encoding::Utf8);
    }
    let guessed = guess_encoding(bytes);
    let (text, _, _) = guessed.decode(bytes);
    (text.into_owned(), encoding_of_rs(guessed))
}

/// `chardetng` 猜一档，再用两条先验收敛；都不成立时按 GBK（见 `decode_bytes` 的判定链）
///
/// 为什么要先验：`chardetng` 只看字节统计，短样本上会给出**自信但错误**的结论。实测反例——
/// `select '中文' from 表;` 的 GBK 字节被判成 `certain = true` 的 ISO-8859-5（西里尔），
/// 解出来是 `select 'ЦРОД' from ±н;`。而中文脚本里"能整段当 GBK 解"远比"当西里尔单字节解"常见。
///
/// 收敛规则（顺序即优先级）：
/// 1. 不"明显胜出"→ GBK 兜底（短文本不改判，行为不倒退）。
/// 2. 判出的是**多字节 CJK**（GBK / gb18030 / Big5 / Shift_JIS / EUC-JP / EUC-KR）→ 采纳：
///    这几种之间是同一个字节类里的统计判别，`chardetng` 靠得住。
/// 3. 判出的是**单字节**编码（ISO-8859-x / windows-125x / KOI8 …）→ 只有在字节流**无法**按
///    GBK 完整解码时才采纳。反例说明这条为何成立：法语 `Voilà… accents : é, à, ç` 的
///    windows-1252 字节里 `é` 后紧跟 ASCII 逗号，GBK 尾部字节非法 → 采纳西文判定；
///    而 GBK 中文双字节在整个 GBK 字节域内合法 → 压过西里尔误判。
fn guess_encoding(bytes: &[u8]) -> &'static encoding_rs::Encoding {
    let head = &bytes[..bytes.len().min(DETECT_LIMIT)];
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(head, true);
    // `allow_utf8 = false`：走到这里严格 UTF-8 已经失败，再让它猜 UTF-8 只会解出乱码
    let (guessed, certain) = detector.guess_assess(None, false);
    if !certain || guessed.name() == encoding_rs::UTF_8.name() {
        return encoding_rs::GBK;
    }
    if is_multibyte_cjk(guessed) {
        return guessed;
    }
    // `decode` 的第三返回值是"是否遇到非法序列"——借它判断 GBK 合法性，不另写扫描器
    let (_, _, gbk_broken) = encoding_rs::GBK.decode(head);
    if gbk_broken {
        guessed
    } else {
        encoding_rs::GBK
    }
}

/// 多字节 CJK 编码（按 `encoding_rs` 的 `'static` 单例身份比较，不依赖名字字符串）
fn is_multibyte_cjk(encoding: &'static encoding_rs::Encoding) -> bool {
    [
        encoding_rs::GBK,
        encoding_rs::GB18030,
        encoding_rs::BIG5,
        encoding_rs::SHIFT_JIS,
        encoding_rs::EUC_JP,
        encoding_rs::EUC_KR,
    ]
    .into_iter()
    .any(|known| std::ptr::eq(known, encoding))
}

/// 按指定编码强制解码（`Reopen with Encoding`：解出乱码也是用户的明确选择）
pub fn decode_as(bytes: &[u8], encoding: Encoding) -> String {
    let body = strip_bom(bytes);
    encoding_of(encoding).decode(body).0.into_owned()
}

/// 按目标格式编字节：换行先规范化，再按编码编码（落盘前的最后一步）
pub fn encode(text: &str, format: FileFormat) -> Result<Vec<u8>, Unmappable> {
    let normalized = normalize_newlines(text, format.newline);
    match format.encoding {
        Encoding::Utf8 => Ok(normalized.into_bytes()),
        Encoding::Utf8Bom => {
            let mut bytes = Vec::with_capacity(normalized.len() + 3);
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            bytes.extend_from_slice(normalized.as_bytes());
            Ok(bytes)
        }
        // UTF-16 一律带 BOM 写、且**手写**：`encoding_rs::UTF_16LE.encode()` 按 WHATWG 返回的
        // 是 UTF-8 编码器（UTF-16 的输出编码是 UTF-8），用它会把文件写成"标称 UTF-16 的 UTF-8"。
        // 无 BOM 的 UTF-16 LE（ASCII 区）本身是合法 UTF-8，`decode_bytes` 只认 BOM 才判 UTF-16，
        // 不带 BOM 会静默误判且不可逆，所以必须带 BOM。
        Encoding::Utf16Le => Ok(utf16_bytes(&normalized, true)),
        Encoding::Utf16Be => Ok(utf16_bytes(&normalized, false)),
        other => {
            let encoding = encoding_of(other);
            let (bytes, _, had_unmappable) = encoding.encode(&normalized);
            if had_unmappable {
                Err(Unmappable {
                    label: other.label(),
                })
            } else {
                Ok(bytes.into_owned())
            }
        }
    }
}

/// 换行检测：全文**第一个**换行符决定风格（VSCode 同口径）；没有换行按 LF
pub fn detect_newline(text: &str) -> Newline {
    let bytes = text.as_bytes();
    match bytes.iter().position(|byte| *byte == b'\n') {
        Some(index) if index > 0 && bytes[index - 1] == b'\r' => Newline::Crlf,
        _ => Newline::Lf,
    }
}

/// 换行归一：先统一成 LF（顺带吃掉孤立的 CR），再按目标风格铺开
pub fn normalize_newlines(text: &str, newline: Newline) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    match newline {
        Newline::Lf => unified,
        Newline::Crlf => unified.replace('\n', "\r\n"),
    }
}

/// 契约层编码 → encoding_rs 编码器；`Other` 按规范名反查，查不到退 GBK（不 panic）
fn encoding_of(encoding: Encoding) -> &'static encoding_rs::Encoding {
    match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => encoding_rs::UTF_8,
        Encoding::Gbk => encoding_rs::GBK,
        Encoding::Utf16Le => encoding_rs::UTF_16LE,
        Encoding::Utf16Be => encoding_rs::UTF_16BE,
        Encoding::Other(name) => {
            encoding_rs::Encoding::for_label(name.as_bytes()).unwrap_or(encoding_rs::GBK)
        }
    }
}

/// encoding_rs 编码器 → 契约层编码（核心档归到具体变体，其余进 `Other`）
fn encoding_of_rs(encoding: &'static encoding_rs::Encoding) -> Encoding {
    match encoding.name() {
        "UTF-8" => Encoding::Utf8,
        "GBK" => Encoding::Gbk,
        "UTF-16LE" => Encoding::Utf16Le,
        "UTF-16BE" => Encoding::Utf16Be,
        // `Encoding::name()` 返回 `&'static str`，直接借来当标签，不需要本地静态表
        _ => Encoding::Other(encoding.name()),
    }
}

/// 剥离已知 BOM（强制解码前先去掉，否则首字符会带 U+FEFF 残留）
fn strip_bom(bytes: &[u8]) -> &[u8] {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        &bytes[2..]
    } else {
        bytes
    }
}

/// UTF-16 手写编码（带 BOM）
fn utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
    bytes.extend_from_slice(if little_endian {
        &[0xFF, 0xFE]
    } else {
        &[0xFE, 0xFF]
    });
    for unit in text.encode_utf16() {
        if little_endian {
            bytes.extend_from_slice(&unit.to_le_bytes());
        } else {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
    }
    bytes
}
