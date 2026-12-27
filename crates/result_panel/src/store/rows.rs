//! 结果集行数据：**分页、不可变、可共享**的行缓冲（`Rows`）。
//!
//! 为什么不是 `Vec<Vec<String>>`：
//!
//! - 一份结果在"权威存储 → 主网格 → 分组页 → 洞察"之间要用同一批数据，值语义容器只能靠克隆，
//!   每次同步都是整集复制（见 `docs/architecture/editor/result-set-ownership-design.md`）；
//! - 追加是**一页一页**来的（每段 500 行），分页让追加只推入一页指针（页内一个字节不动）；
//! - 快照 = `Rows::clone()`：外层 `Arc<Vec<Arc<[Row]>>>` 一次引用计数 +1，**O(1)**，
//!   追加时 `Arc::make_mut` 只复制外层指针数组（页数级，几 KB）。
//!
//! 单元格是 [`CellValue`]：NULL / 数值 / 文本在类型上分得开，显示与导出各取自己的口径
//! （`as_grid_text` / `as_text`）。文本物化只发生在边界（导出、剪贴板、洞察端口），
//! 用 [`Rows::matrix_text`] / [`Rows::row_text`] 显式取。

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cell::CellValue;

/// 一页多少行。取数分段的默认段大小是 500（DBeaver 默认 200 / 本仓 500），
/// 页与段同粒度：一段恰好一页，索引换算最省。
pub const PAGE_ROWS: usize = 500;

/// 一行数据
pub type Row = Vec<CellValue>;

/// 内容版本：每次构造 / 追加 / 改格都换一个新值。
///
/// 只用来做"这份数据是不是同一份"的快速判据（同步门控），**不是**内容的哈希：
/// 内容相同但各建一次的两份数据 revision 不同——保守方向（多同步一次），不会错。
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// 单格的**结构体**估算字节（`CellValue` 实测 32 B；文本 / 内联二进制的堆内容另计）。
///
/// 这是「上界估算」的底座：`结果集驻留预算` 要的是一个不会低报数倍的数，
/// 不是逐格实测的精确值（精确值要遍历 + `String` 容量统计，代价换不来判断更准）。
pub const CELL_ESTIMATE_BYTES: usize = 32;

/// 一格里**堆上**的字节：文本的 UTF-8 长度 + 内联二进制的内容长度。
///
/// `BlobRef` 超过内联上限时只记长度（内容已在驱动边界释放），堆上是 0——照实算 0，
/// 不拿 `len()` 冒充占用。
fn cell_heap_bytes(cell: &CellValue) -> usize {
    match cell {
        CellValue::Text(text) => text.len(),
        CellValue::Bytes(blob) => blob.inline().map_or(0, <[u8]>::len),
        _ => 0,
    }
}

/// 一行占的估算字节：`格数 × 32 B` + 各格堆字节
fn row_estimate_bytes(row: &[CellValue]) -> usize {
    row.len()
        .saturating_mul(CELL_ESTIMATE_BYTES)
        .saturating_add(row.iter().map(cell_heap_bytes).sum::<usize>())
}

/// 结果行数据（分页、不可变页、可共享）
#[derive(Debug, Clone, Default)]
pub struct Rows {
    /// 外层指针表：`Arc` 让 `clone` 变成一次引用计数；
    /// 追加时 `Arc::make_mut` 复制这张表（长度 = 页数），**页内数据不复制**。
    pages: Arc<Vec<Arc<[Row]>>>,
    /// 每页首行的全局行号（前缀和）：`cell()` 二分成页号 + 页内偏移。
    starts: Arc<Vec<usize>>,
    len: usize,
    revision: u64,
    /// **已抓行的估算字节**（[`row_estimate_bytes`] 之和，见 [`Self::estimated_bytes`]）。
    ///
    /// 为什么缓存而不是每次现算：估算要逐格看文本堆长度，对续取来说每次现算就把
    /// 「推一页」变成 O(全量) 的重复劳动（N 段就是 O(N²)）。变更点只有构造 / 追加 / 改格
    /// 三处，就地增量维护最省；`clone` 是 Copy 值随页指针一起复制，不重算。
    estimate: usize,
}

impl Rows {
    /// 空（`Default` 的修订号是 0：没有内容，也没有"这一份"的身份）
    pub fn empty() -> Self {
        Self::default()
    }

    /// 从整块矩阵建（按 [`PAGE_ROWS`] 切页；矩阵整体搬进页里，不逐格克隆）
    pub fn from_matrix(rows: Vec<Row>) -> Self {
        if rows.is_empty() {
            return Self::empty();
        }
        let len = rows.len();
        let estimate: usize = rows.iter().map(|row| row_estimate_bytes(row)).sum();
        let mut pages: Vec<Arc<[Row]>> = Vec::with_capacity(len.div_ceil(PAGE_ROWS));
        let mut starts: Vec<usize> = Vec::with_capacity(pages.capacity());
        let mut iter = rows.into_iter().peekable();
        let mut at = 0usize;
        while iter.peek().is_some() {
            starts.push(at);
            let page: Vec<Row> = iter.by_ref().take(PAGE_ROWS).collect();
            at += page.len();
            pages.push(Arc::from(page.into_boxed_slice()));
        }
        Self {
            pages: Arc::new(pages),
            starts: Arc::new(starts),
            len,
            revision: next_revision(),
            estimate,
        }
    }

    /// 按给定行序重建一份（`order[i]` = 新第 i 行取旧第几行）。
    ///
    /// 只有真的需要重排（分组页切换排序口径）才走这条：逐行搬 `Row`（格值克隆一次），
    /// 但**不**先把整份物化成字符串矩阵。顺序没变时返回 `self.clone()`（只加一次引用计数）。
    pub fn reorder(&self, order: &[usize]) -> Self {
        if order.len() != self.len {
            // 行数对不上（调用方给的 order 不完整）：保守退回原序，不造半份数据
            return self.clone();
        }
        if order.iter().enumerate().all(|(at, ix)| at == *ix) {
            return self.clone();
        }
        let rows: Vec<Row> = order
            .iter()
            .filter_map(|&ix| self.row(ix).map(|row| row.to_vec()))
            .collect();
        Self::from_matrix(rows)
    }

    /// 从文本矩阵建（测试夹具 / 插件旧口径的入口；每格按 [`CellValue::Text`] 收）
    ///
    /// 注意：文本 `"NULL"` 是**字面字符串**，不是 SQL NULL——真值只看结果条目的 `nulls` 位图，
    /// 这里不猜。
    pub fn from_text(rows: Vec<Vec<String>>) -> Self {
        Self::from_matrix(
            rows.into_iter()
                .map(|row| row.into_iter().map(CellValue::Text).collect())
                .collect(),
        )
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 内容版本（构造 / 追加 / 改格都会换新值）
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// 第 `index` 页的指针（测试用：断言"追加不动旧页、快照与权威同页"）
    pub fn page_ptr(&self, index: usize) -> Option<*const [Row]> {
        self.pages.get(index).map(Arc::as_ptr)
    }

    /// 一行（借用）
    pub fn row(&self, index: usize) -> Option<&[CellValue]> {
        if index >= self.len {
            return None;
        }
        let page = self.page_of(index)?;
        let offset = index - self.starts[page];
        self.pages[page].get(offset).map(|row| row.as_slice())
    }

    /// 一格（借用）
    pub fn cell(&self, row: usize, column: usize) -> Option<&CellValue> {
        self.row(row)?.get(column)
    }

    /// 一格（**拥有值**）：值查看 / 保存值 / 复制这类"只取一格就走"的消费者用它。
    ///
    /// 与 [`Self::cell`] 的区别不是顺手克隆，而是**读口形态**：落表后端按窗口取数时
    /// 只能给拥有值，借用引用没有安全落点。渲染主路径仍走借用（每帧逐格），不要换。
    pub fn cell_value(&self, row: usize, column: usize) -> Option<CellValue> {
        self.cell(row, column).cloned()
    }

    /// 一段连续行（**拥有值**，边界截断；越过末尾返回空）。
    ///
    /// 网格按页缓存 / 落表后端窗口读共用这条取数面：一次搬 `len` 行，调用方不再
    /// 逐行借用整份容器。
    pub fn window(&self, start: usize, len: usize) -> Vec<Row> {
        if len == 0 || start >= self.len {
            return Vec::new();
        }
        let end = start.saturating_add(len).min(self.len);
        (start..end)
            .filter_map(|index| self.row(index).map(<[CellValue]>::to_vec))
            .collect()
    }

    /// 一格的网格文本（NULL 落字面 `NULL`）
    pub fn grid_text_at(&self, row: usize, column: usize) -> Option<String> {
        self.cell(row, column).map(CellValue::as_grid_text)
    }

    /// 一格的复制 / 导出口径文本（NULL 是空串）
    pub fn text_at(&self, row: usize, column: usize) -> Option<String> {
        self.cell(row, column).map(CellValue::as_text)
    }

    /// 一格的网格文本（借用版）：`Text` 直接借出字符串，数值 / NULL / 二进制才现场格式化
    ///
    /// 渲染每帧逐格取文本，走的都是这条——文本格零分配，数值格只分配这一格的短串。
    pub fn grid_text_cow(&self, row: usize, column: usize) -> Option<Cow<'_, str>> {
        self.row(row)
            .and_then(|cells| cell::row_cell_grid_text_cow(cells, column))
    }

    /// 一格的复制 / 导出口径文本（借用版）
    pub fn text_cow(&self, row: usize, column: usize) -> Option<Cow<'_, str>> {
        self.row(row)
            .and_then(|cells| cell::row_cell_text_cow(cells, column))
    }

    /// 一行按复制 / 导出口径物化（**边界**：导出 / 剪贴板 / 洞察端口）
    pub fn row_text(&self, index: usize) -> Option<Vec<String>> {
        self.row(index)
            .map(|row| row.iter().map(CellValue::as_text).collect())
    }

    /// 整份矩阵按复制 / 导出口径物化（**边界**）
    pub fn matrix_text(&self) -> Vec<Vec<String>> {
        self.iter()
            .map(|row| row.iter().map(CellValue::as_text).collect())
            .collect()
    }

    /// 逐格 NULL 真值（从 typed 载体读；**字面字符串 `"NULL"` 不算 NULL**）。
    ///
    /// `CellValue::Null` 本身就是真值来源，比"文本像不像 NULL"可靠；导出 / 分析桥接
    /// 需要逐格真值时用它（空结果返回 [`NullBits::Unknown`]，不声称"全不是 NULL"）。
    pub fn null_bits(&self) -> ::shared::NullBits {
        use ::shared::NullBits;
        if self.is_empty() {
            return NullBits::Unknown;
        }
        let cols = self.row(0).map_or(0, <[CellValue]>::len);
        // 逐页直读，**不**走 `self.iter()`：那条每行都要 `page_of` 二分（页数上万时
        // 一份 100 万行的结果就是 100 万次二分）。这里页游标天然单调，每行 O(1)。
        // 位图一次按精确容量开好（`rows × cols` 个 bool），避免 push 过程中反复扩容。
        let mut bits = Vec::with_capacity(self.len.saturating_mul(cols));
        for page in self.pages.iter() {
            for row in page.iter() {
                for column in 0..cols {
                    bits.push(matches!(row.get(column), Some(CellValue::Null)));
                }
            }
        }
        NullBits::Exact {
            cols,
            bits: Arc::from(bits),
        }
    }

    /// 逐行遍历（借用）
    pub fn iter(&self) -> impl Iterator<Item = &[CellValue]> {
        (0..self.len).filter_map(|index| self.row(index))
    }

    /// 接一段（取下一段 / 追加；**新页**，旧页指针不变）
    ///
    /// 段大小通常就是 [`PAGE_ROWS`]，所以一段一页；段更小时仍各占一页
    /// （页大小不要求相等，索引靠前缀和）。
    pub fn push_matrix(&mut self, rows: Vec<Row>) {
        if rows.is_empty() {
            return;
        }
        let added = rows.len();
        self.estimate = rows.iter().fold(self.estimate, |sum, row| {
            sum.saturating_add(row_estimate_bytes(row))
        });
        let pages = Arc::make_mut(&mut self.pages);
        let starts = Arc::make_mut(&mut self.starts);
        starts.push(self.len);
        pages.push(Arc::from(rows.into_boxed_slice()));
        self.len += added;
        self.revision = next_revision();
    }

    /// 接另一份 `Rows`（**零复制**：页指针直接搬过来，不逐行物化）
    ///
    /// 与 [`Self::push_matrix`] 的差别只在输入已经是分页容器：追加一段时不该先
    /// `Vec<Row>::from`（那会逐行 clone 整段），页本身就可以直接共享。
    pub fn append_rows(&mut self, other: Rows) {
        if other.is_empty() {
            return;
        }
        let pages = Arc::make_mut(&mut self.pages);
        let starts = Arc::make_mut(&mut self.starts);
        for index in 0..other.page_count() {
            starts.push(self.len + other.starts[index]);
            pages.push(other.pages[index].clone());
        }
        self.len += other.len;
        // 估算随页指针一起搬（`other.estimate` 已是那几页的估算和，省一次逐格遍历）
        self.estimate = self.estimate.saturating_add(other.estimate);
        self.revision = next_revision();
    }

    /// 清空（换结果 / 失败结果）
    pub fn clear(&mut self) {
        self.pages = Arc::new(Vec::new());
        self.starts = Arc::new(Vec::new());
        self.len = 0;
        self.estimate = 0;
        self.revision = next_revision();
    }

    /// 改一格（编辑提交后的本地应用）：只复制**那一页**，其余页共享
    ///
    /// 越界返回 `false`（调用方已验证过；宁可不改也不改错格）。
    pub fn set_cell(&mut self, row: usize, column: usize, value: CellValue) -> bool {
        if row >= self.len {
            return false;
        }
        let Some(page_ix) = self.page_of(row) else {
            return false;
        };
        let offset = row - self.starts[page_ix];
        let pages = Arc::make_mut(&mut self.pages);
        let page = Arc::make_mut(&mut pages[page_ix]);
        let Some(cell) = page.get_mut(offset).and_then(|row| row.get_mut(column)) else {
            return false;
        };
        // 估算按**格**增减（格数不变，所以 32 B 底座不动，只算堆字节的差）
        let before = cell_heap_bytes(cell);
        let after = cell_heap_bytes(&value);
        self.estimate = self.estimate.saturating_sub(before).saturating_add(after);
        *cell = value;
        self.revision = next_revision();
        true
    }

    /// **已抓行的估算字节**（`结果集驻留预算` 的判据）。
    ///
    /// 口径：`格数 × 32 B`（[`CELL_ESTIMATE_BYTES`]）+ 文本 / 内联二进制的堆长度。
    /// 不含 `String` 的多余容量、页指针表与 `Arc` 开销——那些是常数级噪声，
    /// 而这里要防的是「文本把内存撑到几倍」的低报，不是精确账面。
    pub fn estimated_bytes(&self) -> usize {
        self.estimate
    }

    fn page_of(&self, index: usize) -> Option<usize> {
        if self.pages.is_empty() || index >= self.len {
            return None;
        }
        // 最后一个 `starts[i] <= index` 的页
        Some(
            self.starts
                .partition_point(|start| *start <= index)
                .saturating_sub(1),
        )
    }
}

impl PartialEq for Rows {
    /// 先比指针（同一份数据 = 相等，O(1)）；不同再逐页比内容（测试 / 断言用）
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.pages, &other.pages) {
            return true;
        }
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl From<Vec<Row>> for Rows {
    fn from(rows: Vec<Row>) -> Self {
        Self::from_matrix(rows)
    }
}

impl From<Vec<Vec<String>>> for Rows {
    fn from(rows: Vec<Vec<String>>) -> Self {
        Self::from_text(rows)
    }
}

impl From<Rows> for Vec<Row> {
    /// 物化成整块矩阵（**边界**：测试 / 旧签名）
    fn from(rows: Rows) -> Self {
        rows.iter().map(<[CellValue]>::to_vec).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cell::BlobRef;

    fn text(value: &str) -> CellValue {
        CellValue::Text(value.to_string())
    }

    /// 分页切分 + 索引换算覆盖边界（首页 / 页界 / 末页 / 越界）
    #[test]
    fn pages_split_at_the_page_size_and_index_across_boundaries() {
        let rows: Vec<Row> = (0..(PAGE_ROWS * 2 + 1))
            .map(|index| vec![text(&index.to_string())])
            .collect();
        let buffer = Rows::from_matrix(rows);

        assert_eq!(buffer.len(), PAGE_ROWS * 2 + 1);
        assert_eq!(buffer.page_count(), 3);
        for index in [0, PAGE_ROWS - 1, PAGE_ROWS, PAGE_ROWS * 2, PAGE_ROWS * 2] {
            assert_eq!(
                buffer.grid_text_at(index, 0).as_deref(),
                Some(index.to_string().as_str()),
                "第 {index} 行取得到自己"
            );
        }
        assert!(buffer.cell(PAGE_ROWS * 2 + 1, 0).is_none(), "越界 = None");
    }

    /// 快照是 O(1)：克隆后仍指向同一批页；追加只推入新页，旧页指针一字不动
    #[test]
    fn snapshot_shares_pages_and_appending_keeps_old_pages() {
        let original = Rows::from_text(vec![vec!["1".to_string()], vec!["2".to_string()]]);
        let snapshot = original.clone();

        assert_eq!(
            original.page_ptr(0),
            snapshot.page_ptr(0),
            "快照与权威同页（克隆没有复制任何一格）"
        );

        let mut grown = original.clone();
        grown.push_matrix(vec![vec![text("3")], vec![text("4")]]);
        assert_eq!(grown.len(), 4);
        assert_eq!(grown.page_count(), 2, "追加 = 新页");
        assert_eq!(
            grown.page_ptr(0),
            snapshot.page_ptr(0),
            "旧页指针不变（共享，不复制）"
        );
        assert_eq!(snapshot.len(), 2, "快照看不到追加之后的行");
    }

    /// 改一格只复制那一页：别的页仍与旧快照共享
    #[test]
    fn editing_one_cell_clones_only_that_page() {
        let rows: Vec<Row> = (0..(PAGE_ROWS * 2))
            .map(|i| vec![text(&i.to_string())])
            .collect();
        let base = Rows::from_matrix(rows);
        let snapshot = base.clone();
        let mut edited = base.clone();

        assert!(edited.set_cell(PAGE_ROWS, 0, text("x")));
        assert_eq!(edited.grid_text_at(PAGE_ROWS, 0).as_deref(), Some("x"));
        assert_eq!(edited.page_ptr(0), snapshot.page_ptr(0), "没动的页仍共享");
        assert_ne!(edited.page_ptr(1), snapshot.page_ptr(1), "被改的页换成新页");
        assert_eq!(
            snapshot.grid_text_at(PAGE_ROWS, 0).as_deref(),
            Some(PAGE_ROWS.to_string().as_str()),
            "快照看不到这次编辑"
        );
    }

    /// `append_rows` 零复制：页指针直接共享，不逐行物化
    #[test]
    fn append_rows_moves_pages_without_copying() {
        let first = Rows::from_matrix(vec![vec![text("1")], vec![text("2")]]);
        let second = Rows::from_matrix(vec![vec![text("3")], vec![text("4")]]);
        let second_page = second.page_ptr(0);
        let mut grown = first.clone();
        grown.append_rows(second);

        assert_eq!(grown.len(), 4);
        assert_eq!(grown.page_count(), 2, "追加一段 = 新页");
        assert_eq!(
            grown.page_ptr(1),
            second_page,
            "新段的页指针原样搬入（没有物化重排）"
        );
        assert_eq!(grown.page_ptr(0), first.page_ptr(0), "旧页仍共享");
    }

    /// NULL / 数值 / 字面 `NULL` 在 typed 容器里分得开，两套文本口径各归各
    #[test]
    fn typed_cells_keep_null_numbers_and_literal_null_apart() {
        let buffer = Rows::from_matrix(vec![vec![
            CellValue::Null,
            CellValue::Int(42),
            CellValue::Float(1.0),
            text("NULL"),
        ]]);

        assert_eq!(buffer.grid_text_at(0, 0).as_deref(), Some("NULL"));
        assert_eq!(
            buffer.text_at(0, 0).as_deref(),
            Some(""),
            "导出口径 NULL = 空字段"
        );
        assert_eq!(buffer.text_at(0, 1).as_deref(), Some("42"));
        assert_eq!(buffer.text_at(0, 2).as_deref(), Some("1.0"));
        assert_eq!(
            buffer.text_at(0, 3).as_deref(),
            Some("NULL"),
            "字面 NULL 原样"
        );

        let matrix = buffer.matrix_text();
        assert_eq!(
            matrix,
            vec![vec![
                "".to_string(),
                "42".to_string(),
                "1.0".to_string(),
                "NULL".to_string()
            ]]
        );
    }

    /// 拥有值读口：只取一格、一段；边界截断，且不改动任何页
    #[test]
    fn owned_reads_clone_the_slice_and_clamp_to_the_end() {
        let buffer = Rows::from_matrix(vec![
            vec![CellValue::Int(1), text("a")],
            vec![CellValue::Null, text("b")],
            vec![CellValue::Int(3), text("c")],
        ]);

        let value = buffer.cell_value(1, 0).expect("第二行第一格");
        assert!(matches!(value, CellValue::Null), "拥有值仍保留 typed NULL");
        assert!(buffer.cell_value(9, 0).is_none(), "越界 = None");

        let window = buffer.window(1, 5);
        assert_eq!(window.len(), 2, "末尾截断");
        assert!(matches!(window[0][0], CellValue::Null));
        assert_eq!(window[1][0], CellValue::Int(3));
        assert!(buffer.window(3, 2).is_empty(), "越过末尾 = 空");
        assert!(buffer.window(0, 0).is_empty(), "len = 0");

        // 拥有值读口是快照，不反向影响基座
        assert_eq!(buffer.page_count(), 1);
    }

    /// 文本矩阵入口（测试夹具用）不把 `NULL` 变成 SQL NULL
    #[test]
    fn text_matrix_keeps_the_literal_null_as_text() {
        let buffer = Rows::from_text(vec![vec!["NULL".to_string(), String::new()]]);
        assert!(matches!(buffer.cell(0, 0), Some(CellValue::Text(text)) if text == "NULL"));
        assert!(matches!(buffer.cell(0, 1), Some(CellValue::Text(text)) if text.is_empty()));
    }

    /// `null_bits` 只认 typed NULL：字面 `"NULL"` 与空串都不是 NULL
    #[test]
    fn null_bits_read_typed_null_only() {
        let buffer = Rows::from_matrix(vec![
            vec![CellValue::Null, text("NULL")],
            vec![text(""), CellValue::Null],
        ]);
        let bits = buffer.null_bits();
        assert!(bits.is_exact());
        assert!(bits.is_null(0, 0, ""));
        assert!(!bits.is_null(0, 1, "NULL"), "字面 NULL 不是 SQL NULL");
        assert!(!bits.is_null(1, 0, ""), "空串不是 SQL NULL");
        assert!(bits.is_null(1, 1, ""));
    }

    /// 【S5】估算口径：`格数 × 32 B` + 文本堆字节；改格 / 追加都**增量**维护，清空归零
    ///
    /// 旧口径只有 `行 × 列 × 32`，一份「500 行 × 20 列、每格 4 KB 文本」的结果会被算成
    /// 320 KiB（实际 40 MiB）——低报两个数量级，预算再小也拦不住。
    #[test]
    fn estimate_counts_cell_struct_and_text_heap() {
        // 2 行 × 2 列：Int + "abc" / Null + ""
        let buffer = Rows::from_matrix(vec![
            vec![CellValue::Int(1), text("abc")],
            vec![CellValue::Null, text("")],
        ]);
        // 4 格 × 32 = 128；文本堆 "abc"(3) + ""(0)
        assert_eq!(buffer.estimated_bytes(), 128 + 3);

        // 改格：文本换成 6 字节 → 堆 +3（格数不变，32 B 底座不动）
        let mut edited = buffer.clone();
        assert!(edited.set_cell(0, 1, text("abcdef")));
        assert_eq!(edited.estimated_bytes(), 128 + 6);

        // 追加：两份相加（旧页不重扫）
        let mut grown = buffer.clone();
        let more = Rows::from_matrix(vec![vec![text("xy"), CellValue::Float(1.5)]]);
        assert_eq!(more.estimated_bytes(), 2 * CELL_ESTIMATE_BYTES + 2);
        grown.append_rows(more);
        assert_eq!(grown.estimated_bytes(), 128 + 3 + 66);

        // 清空归零（换结果 / 失败结果）
        grown.clear();
        assert_eq!(grown.estimated_bytes(), 0);
    }

    /// 【S5】内联二进制按内容计；超内联上限只记长度，堆上是 0（内容已释放）
    #[test]
    fn estimate_counts_inline_blob_bytes_only_when_kept() {
        let inline = Rows::from_matrix(vec![vec![CellValue::Bytes(BlobRef::new(vec![7u8; 10]))]]);
        assert_eq!(inline.estimated_bytes(), CELL_ESTIMATE_BYTES + 10);

        let len_only = Rows::from_matrix(vec![vec![CellValue::Bytes(BlobRef::from_len(
            5 * 1024 * 1024,
        ))]]);
        assert_eq!(
            len_only.estimated_bytes(),
            CELL_ESTIMATE_BYTES,
            "内容已释放就不算占用"
        );
    }
}
