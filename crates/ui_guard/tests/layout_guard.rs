//! 目录布局字面量守门（设计文档 §7 的 I3）。
//!
//! ## 守什么
//!
//! 「路径只有单一出口」这条不变量：项目/数据根的目录结构只能由 `rds-paths` 的常量
//! 和规则表决定。业务代码里要是重新手拼一个**已退场**的目录名，磁盘上就会再长出一套
//! 旧布局——没有编译错误、没有测试会红，只有用户的目录慢慢变质。
//!
//! 只认「拼接路径」的写法（`join("…")`）：这是真正落到磁盘的动作。同名字符串当别的东西
//! 用时（`MigrationType::ConnectionMetadata` 映射的是嵌入的**迁移包**目录名，不是运行期路径）
//! 不算违规——第一版守门就是这么误报的，所以口径收窄到这里。
//!
//! | 字面量 | 为什么会退场 |
//! |---|---|
//! | `join("project_metadata")` | 项目缓存改到 `.RSmeta/metadata/conn`（刀 A）；旧代码每开一次项目就建一个空目录 |
//! | `join("connection_metadata")` | 旧的项目级连接元数据目录（刀 A 之前） |
//! | `join(".migrated-from-legacy")` | 迁移标记；本版不做迁移，概念已在刀 0 删除 |
//! | `join("samples")` | 示例项目已迁到 `data/示例项目`（刀 D） |
//!
//! ## 怎么判
//!
//! - 只扫 `crates/**/src/**/*.rs`，不扫 `tests/` 目录与 `tests.rs`
//! - 文件里 `#[cfg(test)]` 之后的内容一律跳过：本仓测试都写在文件尾部内联模块里，
//!   而测试里拼旧目录名是**合法**的（写负数断言必须拼出那个名字）
//! - `crates/paths/src/selfcheck.rs` 整体豁免：它就是规则表，那几个名字是规则的**定义处**
//!
//! ## 为什么不做成 CI 的 grep
//!
//! `ui_guard` job 已经在跑 `cargo test -p rds-ui-guard`，不编 DuckDB、不装 Linux 依赖、
//! 几秒结束。用 Rust 写进这里，比在 `ci.yml` 里塞 `rg | grep -v` 更不容易被改坏，
//! 本地 `cargo test -p rds-ui-guard` 也能直接跑到。

use std::fs;
use std::path::{Path, PathBuf};

/// 已退场的目录名，按「拼接路径」的写法匹配。
const RETIRED: &[(&str, &str)] = &[
    (
        "join(\"project_metadata\")",
        "项目元数据缓存已改到 `.RSmeta/metadata/conn`（刀 A）",
    ),
    (
        "join(\"connection_metadata\")",
        "旧的项目级连接元数据目录，早已退场",
    ),
    (
        "join(\".migrated-from-legacy\")",
        "本版不做迁移，迁移标记概念已删除（刀 0）",
    ),
    (
        "join(\"samples\")",
        "示例项目已迁到 `data/示例项目`（刀 D）",
    ),
];

/// 规则定义处本身豁免（只此一个文件：它要**看见**这些名字才能报出来）。
const ALLOWED_FILES: &[&str] = &["crates/paths/src/selfcheck.rs"];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/ui_guard 的上两级即仓库根")
        .to_path_buf()
}

/// 递归收集 `crates/**/src/**/*.rs`（跳过 `tests/` 目录与 `tests.rs`）。
fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "tests") {
                continue;
            }
            collect_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let in_src = path.components().any(|c| c.as_os_str() == "src");
            let is_test_file = path.file_name().is_some_and(|n| n == "tests.rs");
            if in_src && !is_test_file {
                out.push(path);
            }
        }
    }
}

/// 返回文件里第一个 `#[cfg(test)]` 所在行号（0 基）；没有则 `usize::MAX`。
///
/// 本仓约定是「业务代码在前、内联测试模块在文件尾」，一旦出现 `#[cfg(test)]`，
/// 其后内容按测试对待。是启发式，但与仓库现状一致，且比「整文件豁免」更严。
fn test_module_start(lines: &[&str]) -> usize {
    lines
        .iter()
        .position(|line| line.trim_start().starts_with("#[cfg(test)]"))
        .unwrap_or(usize::MAX)
}

#[test]
fn retired_layout_names_must_not_be_spelled_outside_the_rule_table() {
    let root = repo_root();
    let mut files = Vec::new();
    collect_sources(&root.join("crates"), &mut files);

    assert!(
        files.len() > 100,
        "只扫到 {} 个源文件，扫描根可能不对：{}",
        files.len(),
        root.display()
    );

    let mut violations = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if ALLOWED_FILES.contains(&rel.as_str()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let test_start = test_module_start(&lines);
        for (ix, line) in lines.iter().enumerate() {
            if ix >= test_start {
                break;
            }
            for (literal, why) in RETIRED {
                if line.contains(literal) {
                    violations.push(format!("{rel}:{}  {}  ← {}", ix + 1, line.trim(), why));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "发现已退场的目录名在业务代码里被重新拼出来（{} 处）。目录结构只能由 \
         `crates/paths` 的常量与规则表决定：\n\n{}\n\n\
         修法：用 `paths::project::*` 常量，或把判定写进 `crates/paths/src/selfcheck.rs` 的规则表。",
        violations.len(),
        violations.join("\n")
    );
}

/// 豁免名单变动需要理由：这里锁住"只放行规则表"这件事不被顺手放宽。
#[test]
fn only_the_rule_table_is_exempt() {
    assert_eq!(
        ALLOWED_FILES,
        &["crates/paths/src/selfcheck.rs"],
        "豁免名单变动需要同步更新本测试的理由说明"
    );
}

/// 负数自检：确保规则确实能命中目标写法，避免守门"永远绿"的空转。
#[test]
fn guard_pattern_matches_the_shape_it_targets() {
    for sample in [
        r#"let dir = root.join("project_metadata");"#,
        r#"let dir = data.join("samples");"#,
        r#"let marker = home.join(".migrated-from-legacy");"#,
    ] {
        let hit = RETIRED.iter().any(|(literal, _)| sample.contains(literal));
        assert!(hit, "守门模式没能命中目标写法：{sample}");
    }

    // 迁移包目录名不是运行期路径，不该被拦（第一版误报的正是它）。
    let migration_bundle = r#"MigrationType::ConnectionMetadata => "connection_metadata","#;
    assert!(
        !RETIRED
            .iter()
            .any(|(literal, _)| migration_bundle.contains(literal)),
        "迁移包目录名不该被当成路径命中"
    );
}
