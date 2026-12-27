// 责任: 函数手册对话框的内容模型——把宿主给的函数条目按查询过滤/排序、维护选中行，
// 并给出"确认后插入什么文本"。不查引擎函数目录（候选来自 services / 宿主），不弹窗。
//
// 边界：排序判据固定为 前缀命中 → 子串命中；同档按名字升序（保证同一查询两次结果一致）。
// 空查询 = 全量（按名字升序），列表上限 `MAX_RESULTS`，超出给"继续输入以缩小范围"。

/// 一条函数条目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// 用法一行（如 `round(x, d)`）
    pub signature: String,
    /// 返回类型 / 一句说明（可为空）
    pub doc: String,
    /// 确认时插入编辑器的文本（宿主给的原文，本层不改写）
    pub insert_text: String,
}

impl Entry {
    pub fn new(
        name: impl Into<String>,
        signature: impl Into<String>,
        doc: impl Into<String>,
        insert_text: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            signature: signature.into(),
            doc: doc.into(),
            insert_text: insert_text.into(),
        }
    }
}

/// 列表上限
pub const MAX_RESULTS: usize = 50;

/// 手册快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manual {
    /// 过滤后的行（顺序已排定）
    items: Vec<Entry>,
    selected: usize,
    truncated: bool,
}

impl Manual {
    pub fn items(&self) -> &[Entry] {
        &self.items
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn current(&self) -> Option<&Entry> {
        self.items.get(self.selected)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 是否因上限被截断（渲染侧提"继续输入以缩小范围"）
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// 上下移动（绕回；空列表不动）
    pub fn step(&mut self, delta: i32) {
        if self.items.is_empty() {
            return;
        }
        let count = self.items.len() as i32;
        self.selected = ((self.selected as i32 + delta).rem_euclid(count)) as usize;
    }

    /// 选中某行（越界夹到 `[0, len-1]`；空列表保持 0）
    pub fn select(&mut self, index: usize) {
        if self.items.is_empty() {
            self.selected = 0;
        } else {
            self.selected = index.min(self.items.len() - 1);
        }
    }

    /// 确认：返回要插入编辑器的文本（空列表 → `None`）
    pub fn confirm(&self) -> Option<&str> {
        self.current().map(|entry| entry.insert_text.as_str())
    }
}

/// 从全量条目 + 查询算出本帧手册
pub fn build(entries: &[Entry], query: &str) -> Manual {
    let query = query.trim().to_ascii_lowercase();
    let mut matched: Vec<(u8, usize, &Entry)> = Vec::new();
    for (order, entry) in entries.iter().enumerate() {
        let name = entry.name.to_ascii_lowercase();
        let rank = if query.is_empty() || name.starts_with(&query) {
            0
        } else if name.contains(&query) {
            1
        } else {
            continue;
        };
        matched.push((rank, order, entry));
    }
    matched.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| {
                a.2.name
                    .to_ascii_lowercase()
                    .cmp(&b.2.name.to_ascii_lowercase())
            })
            .then_with(|| a.1.cmp(&b.1))
    });
    let truncated = matched.len() > MAX_RESULTS;
    let items: Vec<Entry> = matched
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, _, entry)| entry.clone())
        .collect();
    Manual {
        items,
        selected: 0,
        truncated,
    }
}
