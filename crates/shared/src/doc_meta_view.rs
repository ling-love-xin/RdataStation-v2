//! 文档级元数据在属性面板上的展示形状（纯数据，零 I/O、不依赖编辑器 crate）。
//!
//! 为什么放 `shared`：属性面板在 `scratchpad` 渲染、数据由 `rds-app` 的元数据端口读，
//! 两边都不能互相依赖；这里只放"一行一组"的形状，谁都能用。

/// 一行的来源（面板上用来解释"这条为什么在这里"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaOrigin {
    /// 便携层：随文件走（sidecar / 文件内声明）
    Portable,
    /// 本机层：换台机器就重来
    Local,
    /// 现算：解析结果、路径等，不落盘
    Derived,
}

impl MetaOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Portable => "随文件",
            Self::Local => "本机",
            Self::Derived => "现算",
        }
    }
}

/// 属性面板里的一行（标签 + 值）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaRow {
    pub label: String,
    pub value: String,
    pub origin: MetaOrigin,
}

/// 属性面板里的一组（组标题 + 若干行）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaGroup {
    pub title: String,
    pub rows: Vec<MetaRow>,
}

impl MetaGroup {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            rows: Vec::new(),
        }
    }

    /// 追加一行；`value` 为空串视为"没有值"，不画（与属性面板既有纪律一致）
    pub fn push(&mut self, label: impl Into<String>, value: impl Into<String>, origin: MetaOrigin) {
        let value = value.into();
        if value.trim().is_empty() {
            return;
        }
        self.rows.push(MetaRow {
            label: label.into(),
            value,
            origin,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_values_are_not_rows() {
        let mut group = MetaGroup::new("文档");
        group.push("语言", "sql", MetaOrigin::Portable);
        group.push("编码", "   ", MetaOrigin::Portable);
        assert_eq!(group.rows.len(), 1);
        assert_eq!(group.rows[0].label, "语言");
        assert_eq!(MetaOrigin::Local.label(), "本机");
    }
}
