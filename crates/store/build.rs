//! 迁移目录是 `include_dir!` 编译期嵌入的：不声明依赖，新增一个 `.sql` 文件不会
//! 触发本 crate 重编，迁移就会静默不生效（表现为“表里没这列”这类运行期报错）。
//!
//! 必须**逐个子目录**声明：`cargo:rerun-if-changed` 盯的是那个路径自身的 mtime，
//! 只写顶层 `migrations` 时，`migrations/project_analysis/` 里新增文件改的是子目录的
//! mtime，本 crate 不会重编（2026-12-22 实测：新增 `003_mock_schema.sql` 后分析库里
//! 没有 `mock` schema，跑的还是旧的那套迁移）。

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=build.rs");

    let root = Path::new("migrations");
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let Ok(files) = std::fs::read_dir(&path) else {
            continue;
        };
        for file in files.flatten() {
            let file = file.path();
            if file.extension().is_some_and(|ext| ext == "sql") {
                println!("cargo:rerun-if-changed={}", file.display());
            }
        }
    }
}
