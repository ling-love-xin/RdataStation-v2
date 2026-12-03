// 责任: 不可见字符的**纯判据**——把「看着像没有、实际有」的码点分成可逐项开关的档
// （特殊空格 / 零宽 / 双向控制 / C0·C1 控制字符），并回答「某一档在文本里占哪些字节」。
// 给视图层喂装饰与状态栏面板用，本层不碰渲染、不碰主题。
//
// 边界: 只回答「属于哪一档」「哪些区间要标」「命中几处」，不回答「怎么标」——填充色 / 图标 /
// 开关都是 UI 的事；也不改文本，标注不参与编辑、不进撤销栈。
//
// 口径来源: 旧栈 `crates/editor/src/hidden.rs`（`f0ace9b9` 2c 补记落地的同一份判据，
// VSCode `unicodeHighlight` 的收敛版）。`\t` `\n` `\r` 与普通空格 **不**算隐藏字符：它们有
// 正常语义，由内核「显示空白字符」那条通道（`•` / `→`）负责可视化，两条通道互不重叠。
// 所以 [`HiddenKind`] 里没有「空格 / 制表符」两档——那两项在面板上是单独一行，落到内核的
// `set_show_whitespaces`（一个布尔管两者，见 `vendor/gpui-base/src/input/base/state.rs:587`）。

use std::ops::Range;

/// 隐藏字符的档（面板一行一档，逐档独立开关）
///
/// 顺序即面板顺序：先「看得见影响排版」的空格类，再零宽 / 双向控制这类「看着完全没有」的，
/// 最后是控制字符。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HiddenKind {
    /// 不换行空格 U+00A0
    NoBreakSpace,
    /// 全角空格 U+3000（中文排版里最常见的「假空格」）
    IdeographicSpace,
    /// 其他 Unicode 空格：U+1680 / U+2000–200A / U+202F / U+205F
    OtherSpace,
    /// 零宽空格 U+200B
    ZeroWidthSpace,
    /// 零宽连接控制：ZWNJ U+200C / ZWJ U+200D / 词连接符 U+2060
    ZeroWidthJoiner,
    /// 字节序标记 U+FEFF（从文件头复制进来时最常见）
    Bom,
    /// 双向控制：U+202A–202E / U+2066–2069（能把 SQL 读成另一个意思）
    Bidi,
    /// C0 控制字符（除 `\t\n\r`）/ DEL / C1 控制字符
    Control,
}

impl HiddenKind {
    /// 档数（`[usize; HiddenKind::COUNT]` 这类定长读口的长度）
    pub const COUNT: usize = 8;

    /// 全部档、面板顺序（开关「全部开启」按这个顺序置位）
    pub const ALL: [HiddenKind; Self::COUNT] = [
        HiddenKind::NoBreakSpace,
        HiddenKind::IdeographicSpace,
        HiddenKind::OtherSpace,
        HiddenKind::ZeroWidthSpace,
        HiddenKind::ZeroWidthJoiner,
        HiddenKind::Bom,
        HiddenKind::Bidi,
        HiddenKind::Control,
    ];

    /// 在 [`HiddenKind::ALL`] 里的下标（位集与计数数组共用）
    pub fn index(self) -> usize {
        match self {
            HiddenKind::NoBreakSpace => 0,
            HiddenKind::IdeographicSpace => 1,
            HiddenKind::OtherSpace => 2,
            HiddenKind::ZeroWidthSpace => 3,
            HiddenKind::ZeroWidthJoiner => 4,
            HiddenKind::Bom => 5,
            HiddenKind::Bidi => 6,
            HiddenKind::Control => 7,
        }
    }

    /// 位集里的一位
    pub fn bit(self) -> u16 {
        1 << self.index()
    }

    /// 面板行名（用户看到的那个「名字」）
    pub fn name(self) -> &'static str {
        match self {
            HiddenKind::NoBreakSpace => "不换行空格",
            HiddenKind::IdeographicSpace => "全角空格",
            HiddenKind::OtherSpace => "其他 Unicode 空格",
            HiddenKind::ZeroWidthSpace => "零宽空格",
            HiddenKind::ZeroWidthJoiner => "零宽连接符",
            HiddenKind::Bom => "字节序标记（BOM）",
            HiddenKind::Bidi => "双向控制符",
            HiddenKind::Control => "控制字符",
        }
    }

    /// 码位说明（面板行名后面的小字，也是「定位」搜索接受的第二种输入）
    pub fn code(self) -> &'static str {
        match self {
            HiddenKind::NoBreakSpace => "U+00A0",
            HiddenKind::IdeographicSpace => "U+3000",
            HiddenKind::OtherSpace => "U+1680 / U+2000–200A 等",
            HiddenKind::ZeroWidthSpace => "U+200B",
            HiddenKind::ZeroWidthJoiner => "U+200C–200D / U+2060",
            HiddenKind::Bom => "U+FEFF",
            HiddenKind::Bidi => "U+202A–202E / U+2066–2069",
            HiddenKind::Control => "C0 / C1 / DEL",
        }
    }

    /// 稳定键（`ElementId` 与测试用；改文案不影响它）
    pub fn id(self) -> &'static str {
        match self {
            HiddenKind::NoBreakSpace => "nbsp",
            HiddenKind::IdeographicSpace => "ideographic-space",
            HiddenKind::OtherSpace => "other-space",
            HiddenKind::ZeroWidthSpace => "zwsp",
            HiddenKind::ZeroWidthJoiner => "zwj",
            HiddenKind::Bom => "bom",
            HiddenKind::Bidi => "bidi",
            HiddenKind::Control => "control",
        }
    }
}

/// 「哪几档要标出来」的位集（视图态，唯一权威在 `EditorBody`）
///
/// 用位集而不是 8 个布尔：面板的开关要能一次读写、比较与「全部开启」一次置位，
/// 存进快照时也只有一个整数（当前不落盘，留这个能力不额外付代价）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HiddenSet(u16);

impl HiddenSet {
    /// 一档都不标（默认：与旧「显示隐藏字符」默认关一致）
    pub const EMPTY: Self = Self(0);

    /// 八档全标
    pub const ALL: Self = Self(0b1111_1111);

    /// 从整数还原（只取低 8 位，防止别处塞进不存在的档）
    pub fn from_bits(bits: u16) -> Self {
        Self(bits & Self::ALL.0)
    }

    /// 落盘 / 与内核交换用的整数
    pub fn bits(self) -> u16 {
        self.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn any(self) -> bool {
        !self.is_empty()
    }

    /// 八档是否全开（状态栏文案用它区分「隐藏」与「隐藏 3/8」）
    pub fn is_all(self) -> bool {
        self.0 == Self::ALL.0
    }

    pub fn contains(self, kind: HiddenKind) -> bool {
        self.0 & kind.bit() != 0
    }

    /// 开了几档
    pub fn count(self) -> usize {
        (0..HiddenKind::COUNT)
            .filter(|index| self.0 & (1 << index) != 0)
            .count()
    }

    pub fn insert(&mut self, kind: HiddenKind) {
        self.0 |= kind.bit();
    }

    pub fn remove(&mut self, kind: HiddenKind) {
        self.0 &= !kind.bit();
    }

    /// 置位 / 清位（面板开关只调这一个入口）
    pub fn set(&mut self, kind: HiddenKind, on: bool) {
        if on {
            self.insert(kind);
        } else {
            self.remove(kind);
        }
    }

    pub fn toggle(&mut self, kind: HiddenKind) {
        self.0 ^= kind.bit();
    }

    pub fn set_all(&mut self) {
        self.0 = Self::ALL.0;
    }

    pub fn clear(&mut self) {
        self.0 = 0;
    }

    /// 按 [`HiddenKind::ALL`] 的顺序迭代已开启的档
    pub fn iter(self) -> impl Iterator<Item = HiddenKind> {
        HiddenKind::ALL
            .into_iter()
            .filter(move |kind| self.contains(*kind))
    }
}

impl From<HiddenKind> for HiddenSet {
    fn from(kind: HiddenKind) -> Self {
        let mut set = HiddenSet::EMPTY;
        set.insert(kind);
        set
    }
}

/// 单个字符属于哪一档（`None` = 正常字符，不需要标）
pub fn kind_of(ch: char) -> Option<HiddenKind> {
    let cp = ch as u32;
    match cp {
        // C0 控制字符（排除 \t(09) \n(0A) \r(0D)：有正常换行/缩进语义）
        0x0000..=0x0008 | 0x000B..=0x000C | 0x000E..=0x001F => Some(HiddenKind::Control),
        // DEL + C1 控制字符
        0x007F..=0x009F => Some(HiddenKind::Control),
        // 不换行空格
        0x00A0 => Some(HiddenKind::NoBreakSpace),
        // 全角空格
        0x3000 => Some(HiddenKind::IdeographicSpace),
        // 古爱尔兰空格 / 各种 Unicode 空格 / 窄不换行空格 / 中窄空格
        0x1680 | 0x2000..=0x200A | 0x202F | 0x205F => Some(HiddenKind::OtherSpace),
        // 零宽空格
        0x200B => Some(HiddenKind::ZeroWidthSpace),
        // ZWNJ / ZWJ / 词连接符
        0x200C..=0x200D | 0x2060 => Some(HiddenKind::ZeroWidthJoiner),
        // 双向控制（RTL 混淆：这堆字符能把 SQL 读成另一个意思）
        0x202A..=0x202E | 0x2066..=0x2069 => Some(HiddenKind::Bidi),
        // BOM / 文内 ZWNJ
        0xFEFF => Some(HiddenKind::Bom),
        _ => None,
    }
}

/// 单个字符是否属于「不可见 / 需标注」集合（八档任一）
pub fn is_hidden(ch: char) -> bool {
    kind_of(ch).is_some()
}

/// 指定档位的字节区间（不重叠、按出现顺序、都在字符边界上）
///
/// `set` 为空时直接返回空表：调用方（正文的标注集合）会先把集合清掉，不必扫全文。
pub fn ranges_of(text: &str, set: HiddenSet) -> Vec<Range<usize>> {
    if set.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut byte = 0usize;
    for ch in text.chars() {
        let start = byte;
        byte += ch.len_utf8();
        if let Some(kind) = kind_of(ch) {
            if set.contains(kind) {
                ranges.push(start..byte);
            }
        }
    }
    ranges
}

/// 全档区间（旧读口：等价于 `ranges_of(text, HiddenSet::ALL)`）
pub fn hidden_ranges(text: &str) -> Vec<Range<usize>> {
    ranges_of(text, HiddenSet::ALL)
}

/// 各档命中数（下标 = [`HiddenKind::index`]；面板每行的「本文 N 处」用它）
///
/// 一次扫描出全部计数：面板一次要 8 个数，逐档各扫一遍就是 8 遍全文。
pub fn counts(text: &str) -> [usize; HiddenKind::COUNT] {
    let mut out = [0usize; HiddenKind::COUNT];
    for ch in text.chars() {
        if let Some(kind) = kind_of(ch) {
            out[kind.index()] += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 探针：某字符在文本里的字节区间（找不到直接 panic，因为用例的文本是自己拼的）
    ///
    /// 不用 `unwrap()` / `expect()`：门禁 ⑤ 对生产文件扫全文件（含 `#[cfg(test)]`），
    /// 测试辅助也不许留这两个方法。
    fn range(text: &str, needle: char) -> Range<usize> {
        match text.find(needle) {
            Some(offset) => {
                let start = text[..offset].len();
                start..start + needle.len_utf8()
            }
            None => panic!("探针字符不在用例文本里"),
        }
    }

    #[test]
    fn zero_width_chars_are_hidden() {
        for ch in ['\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}'] {
            let text = format!("select {ch} 1");
            let ranges = hidden_ranges(&text);
            assert_eq!(ranges, vec![range(&text, ch)], "{ch:?} 应在列表里");
        }
    }

    #[test]
    fn special_spaces_are_hidden() {
        for ch in ['\u{00A0}', '\u{1680}', '\u{2000}', '\u{200A}', '\u{202F}', '\u{205F}', '\u{3000}'] {
            let text = format!("a{ch}b");
            let ranges = hidden_ranges(&text);
            assert_eq!(ranges, vec![range(&text, ch)], "{ch:?} 应在列表里");
        }
    }

    #[test]
    fn control_chars_are_hidden_but_not_tab_newline_cr() {
        for cp in [0x0001u32, 0x000B, 0x001F, 0x007F, 0x0085, 0x009F] {
            let Some(ch) = char::from_u32(cp) else {
                panic!("U+{cp:04X} 不是合法码点");
            };
            let text = format!("a{ch}b");
            let ranges = hidden_ranges(&text);
            assert_eq!(ranges.len(), 1, "U+{cp:04X} 应被标出");
        }
        // 正常的 \t \n \r 不标：它们走内核「显示空白字符」，两条通道互不重叠
        for ch in ['\t', '\n', '\r'] {
            let text = format!("a{ch}b");
            assert!(hidden_ranges(&text).is_empty(), "{ch:?} 有正常语义，不应标");
        }
    }

    #[test]
    fn plain_ascii_and_cjk_have_no_hidden_chars() {
        assert!(hidden_ranges("select * from 用户表 where id = 1;").is_empty());
        assert!(hidden_ranges("").is_empty());
    }

    #[test]
    fn ranges_are_in_byte_offsets_and_cover_each_hit_once() {
        let text = "a\u{200B}b\u{3000}c\u{200B}d";
        let ranges = hidden_ranges(&text);
        assert_eq!(ranges.len(), 3);
        let mut prev_end = 0;
        for r in &ranges {
            assert!(r.start >= prev_end, "区间不重叠");
            assert!(text.is_char_boundary(r.start) && text.is_char_boundary(r.end), "区间在字符边界");
            prev_end = r.end;
        }
        assert_eq!(ranges[0], 1..4); // a + ZWSP(3字节)
        assert_eq!(ranges[1], 5..8); // b + 全角空格(3字节)
        assert_eq!(ranges[2], 9..12); // c + ZWSP(3字节)
    }

    #[test]
    fn hidden_inside_multibyte_text_keeps_absolute_offsets() {
        let text = "中文\u{200B}x";
        let ranges = hidden_ranges(&text);
        assert_eq!(ranges, vec![6..9]); // "中文" 占 6 字节
    }

    #[test]
    fn kind_of_splits_the_eight_rows() {
        assert_eq!(kind_of('\u{00A0}'), Some(HiddenKind::NoBreakSpace));
        assert_eq!(kind_of('\u{3000}'), Some(HiddenKind::IdeographicSpace));
        assert_eq!(kind_of('\u{202F}'), Some(HiddenKind::OtherSpace));
        assert_eq!(kind_of('\u{200B}'), Some(HiddenKind::ZeroWidthSpace));
        assert_eq!(kind_of('\u{200D}'), Some(HiddenKind::ZeroWidthJoiner));
        assert_eq!(kind_of('\u{2060}'), Some(HiddenKind::ZeroWidthJoiner));
        assert_eq!(kind_of('\u{FEFF}'), Some(HiddenKind::Bom));
        assert_eq!(kind_of('\u{202E}'), Some(HiddenKind::Bidi));
        assert_eq!(kind_of('\u{009F}'), Some(HiddenKind::Control));
        // 正常字符与「有语义」的空白都不进任何档
        for ch in ['a', '中', ' ', '\t', '\n', '\r'] {
            assert_eq!(kind_of(ch), None, "{ch:?} 不该进隐藏档");
        }
    }

    #[test]
    fn ranges_of_filters_by_the_enabled_kinds() {
        let text = "a\u{200B}b\u{00A0}c\u{3000}d";
        let only_zwsp = ranges_of(&text, HiddenSet::from(HiddenKind::ZeroWidthSpace));
        assert_eq!(only_zwsp, vec![1..4], "只开零宽空格时，NBSP 与全角空格不标");
        let only_nbsp = ranges_of(&text, HiddenSet::from(HiddenKind::NoBreakSpace));
        assert_eq!(only_nbsp, vec![5..7]);
        // 空集不扫全文，直接空
        assert!(ranges_of(&text, HiddenSet::EMPTY).is_empty());
        // 全开 = 旧 `hidden_ranges`
        assert_eq!(ranges_of(&text, HiddenSet::ALL), hidden_ranges(&text));
    }

    #[test]
    fn counts_are_per_kind_and_sum_to_total_hits() {
        let text = "\u{200B}\u{200B}\u{00A0}\u{3000}\u{0001}";
        let counts = counts(text);
        assert_eq!(counts[HiddenKind::ZeroWidthSpace.index()], 2);
        assert_eq!(counts[HiddenKind::NoBreakSpace.index()], 1);
        assert_eq!(counts[HiddenKind::IdeographicSpace.index()], 1);
        assert_eq!(counts[HiddenKind::Control.index()], 1);
        assert_eq!(counts.iter().sum::<usize>(), hidden_ranges(text).len());
    }

    #[test]
    fn set_bit_ops_stay_inside_the_eight_kinds() {
        let mut set = HiddenSet::EMPTY;
        assert!(!set.any());
        set.set(HiddenKind::Bom, true);
        assert!(set.contains(HiddenKind::Bom));
        assert_eq!(set.count(), 1);
        assert!(!set.is_all());
        set.set_all();
        assert!(set.is_all());
        assert_eq!(set.count(), HiddenKind::COUNT);
        assert_eq!(set.iter().count(), HiddenKind::COUNT);
        // 越界位被截掉：`from_bits` 不制造第九档
        assert_eq!(HiddenSet::from_bits(0xFFFF), HiddenSet::ALL);
        set.set(HiddenKind::Bom, false);
        assert!(!set.contains(HiddenKind::Bom));
        assert_eq!(set.count(), HiddenKind::COUNT - 1);
        set.clear();
        assert!(set.is_empty());
    }
}
