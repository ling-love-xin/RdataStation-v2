//! 编辑器文档的系统文件对话框（打开 / 另存为）——工作台侧自有实现。
//!
//! 为什么在工作台而不是编辑器 crate：`rfd` 是宿主依赖（`rfd.workspace = true`），
//! 编辑器 crate 不持窗口与"该存哪"的领域知识。旧实现挂在 `editor::ports::editor_files`
//! （经 `Shared` 注入到面板）；刀 B-1b 后文档路径改由工作台发起，对话框必须回到这一侧，
//! 否则 B-2 删旧 crate 时这两条入口会一起断。
//!
//! 与旧实现逐条对齐（2026-10-29 取证）：
//! - 过滤器分三档：SQL 脚本 / 分析笔记 / 文本与数据；
//! - **不替用户补扩展名**（补错了会改掉文件的类型判定）；
//! - 未命名文档的默认目录由调用方给（RDS 口径 = 当前项目草稿箱根），`None` 交系统默认；
//! - 有路径的文档仍回自己所在目录，文件名取原文件名。

use std::path::{Path, PathBuf};

/// 文件对话框的可选类型（与旧 `editor_files::FILTERS` 同值）
const FILTERS: &[(&str, &[&str])] = &[
    (
        "SQL 脚本",
        &["sql", "mysql", "pgsql", "psql", "ddl", "tsql"],
    ),
    ("分析笔记", &["rdsnote", "sqlnote"]),
    ("文本与数据", &["txt", "md", "json", "csv", "log"]),
];

/// 弹「打开文件」；用户取消返回 `None`
pub fn pick_open_path() -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title("打开文件");
    for (name, extensions) in FILTERS {
        dialog = dialog.add_filter(*name, extensions);
    }
    dialog.pick_file()
}

/// 弹「打开文件」（**多选**）；用户取消返回 `None`
///
/// 多选是 DBeaver 的既有行为：一次挑几个脚本，选中项各自开一个页签
/// （DBeaver 侧由 `NavigatorHandlerObjectOpen` 循环 `openNavigatorNode` 实现）。
/// 只接受单个文件的调用方（资产库导入）继续用 [`pick_open_path`]，两者共用过滤器表。
pub fn pick_open_paths() -> Option<Vec<PathBuf>> {
    let mut dialog = rfd::FileDialog::new().set_title("打开文件");
    for (name, extensions) in FILTERS {
        dialog = dialog.add_filter(*name, extensions);
    }
    dialog.pick_files()
}

/// 弹「另存为」；用户取消返回 `None`
///
/// `current` = 文档已有路径（给默认目录与文件名）；未命名文档传 `None` 时用
/// `default_name` + `default_dir()` 给的目录（宿主领域知识；`None` 时交给系统默认）。
pub fn pick_save_path(
    current: Option<&Path>,
    default_name: &str,
    default_dir: &dyn Fn() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title("另存为");
    match current {
        Some(path) => {
            if let Some(dir) = path.parent() {
                dialog = dialog.set_directory(dir);
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(default_name);
            dialog = dialog.set_file_name(name);
        }
        None => {
            if let Some(dir) = default_dir() {
                dialog = dialog.set_directory(dir);
            }
            dialog = dialog.set_file_name(default_name);
        }
    }
    for (name, extensions) in FILTERS {
        dialog = dialog.add_filter(*name, extensions);
    }
    dialog.save_file()
}

#[cfg(test)]
mod tests {
    // 只断言过滤器表（真弹窗要人点，headless 不测）
    use super::FILTERS;

    #[test]
    fn filters_cover_the_three_document_kinds() {
        let names: Vec<&str> = FILTERS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, vec!["SQL 脚本", "分析笔记", "文本与数据"]);
        assert!(FILTERS[0].1.contains(&"sql"));
        assert!(FILTERS[1].1.contains(&"rdsnote"));
        assert!(FILTERS[2].1.contains(&"md"));
    }
}
