//! 跨模块共享的身份类型（当前只有 `DocumentId`）。
// 责任: 定义并维护跨模块共享的身份类型，零依赖、无 UI、无运行时。
//
// 为什么单独一个 crate：`DocumentId` 需要同时被 workbench_shell / result_panel / editor 使用，
// 而 workbench_shell 依赖 gpui-kit、rds-shared 依赖 duckdb —— 共享身份不能住在它们任何一边，
// 否则编辑器契约层会被迫拉进 UI 或数据库。本 crate 依赖数为 0，是唯一安全的下沉点。

/// 文档 / 笔记的稳定标识
///
/// **一经生成永不变**，也不得用路径或下标替代：v1 用 `filePath` 派生面板 id，另存为后
/// 新旧 key 失配（tab 找不到、结果错位），是"用路径当身份"的经典代价。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocumentId(String);

impl DocumentId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DocumentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_keeps_its_text() {
        let id = DocumentId::new("doc-1");
        assert_eq!(id.as_str(), "doc-1");
        assert_eq!(id.to_string(), "doc-1");
    }

    #[test]
    fn id_is_hashable_and_orderable() {
        use std::collections::HashSet;
        let mut set = HashSet::new();
        assert!(set.insert(DocumentId::new("b")));
        assert!(!set.insert(DocumentId::new("b")));
        assert!(set.insert(DocumentId::new("a")));
        let mut v = vec![DocumentId::new("b"), DocumentId::new("a")];
        v.sort();
        assert_eq!(v[0].as_str(), "a");
    }

    #[test]
    fn equal_text_means_equal_id() {
        assert_eq!(DocumentId::new("x"), DocumentId::new(String::from("x")));
        assert_ne!(DocumentId::new("x"), DocumentId::new("X"));
    }
}
