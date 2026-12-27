//! 责任: 把编辑器侧两层文档元数据（便携 sidecar / 本机集中缓存 / 文件内声明）摊成属性面板
//! 能直接画的"组 + 行"；只读不写（写入归 `editor_ports::meta`，本模块绝不改盘）。
//!
//! 为什么这一层在 `rds-app`：属性面板在 `scratchpad`（它不依赖任何编辑器 crate），
//! 而载体位置（项目根 / 应用数据根 / sidecar 命名）只有装配层知道。本模块产出
//! `workbench::editor_seam::MetaInspector` 的实现，由 `editor_install` 装进 `Shared`；
//! 检查器**不捕获 `Shared`**（改传项目根，避免"Shared → 槽 → 检查器 → Shared"的 Rc 环）。
//!
//! 展示口径：组标题带来源标签（`（随文件）` / `（本机）` / `（现算）`），组内每行一个事实；
//! 空组不产出（属性面板空着的组没有信息量）。

use std::io::Read;
use std::path::Path;
use std::rc::Rc;

use shared::doc_meta_view::{MetaGroup, MetaOrigin};

use crate::editor_ports::WorkbenchMeta;
use editor_model::contract::svc::{DocSnapshot, MetaPort};
use editor_model::meta::declaration::{self, Declarations};

/// 文件内声明只扫文件头，读 4 KiB 就够（解析器上限 20 行）。
const HEAD_BYTES: usize = 4096;

/// 接缝实现（`editor_install` 装配期安装）。
///
/// 第二参数是项目根（`None` = 当前没打开项目 → 本机层落应用数据根），由
/// `Shared::doc_meta_groups` 现取现传，检查器自身不持有 `Shared`。
pub fn inspector() -> workbench::editor_seam::MetaInspector {
    Rc::new(|path: &Path, root: Option<&Path>| {
        let meta = WorkbenchMeta::with_root(root.map(Path::to_path_buf));
        groups(path, &meta)
    })
}

/// 路径 + 端口 → 分组（测试直接调这一层，不再走 `Shared`）。
pub fn groups(path: &Path, meta: &WorkbenchMeta) -> Vec<MetaGroup> {
    let key = path.to_string_lossy().to_string();
    let snapshot = match meta.snapshot(&key) {
        Ok(snapshot) => snapshot,
        // 读失败（权限 / 损坏的 JSON）：不让属性面板整个报错，只标一条"读不出"。
        Err(error) => {
            let mut group = MetaGroup::new("元数据（现算）");
            group.push("读取失败", error.to_string(), MetaOrigin::Derived);
            return vec![group];
        }
    };
    let declarations = head_declarations(path);
    build_groups(&key, &snapshot, &declarations, meta)
}

fn build_groups(
    key: &str,
    snapshot: &DocSnapshot,
    declarations: &Declarations,
    meta: &WorkbenchMeta,
) -> Vec<MetaGroup> {
    let mut groups = Vec::new();
    groups.extend(document_group(snapshot));
    groups.extend(binding_group(snapshot));
    groups.extend(declaration_group(declarations));
    groups.extend(memory_group(snapshot));
    groups.extend(origin_group(key, snapshot, meta));
    groups
}

fn document_group(snapshot: &DocSnapshot) -> Option<MetaGroup> {
    let meta = &snapshot.portable;
    let mut group = MetaGroup::new("文档（随文件）");
    group.push(
        "语言",
        meta.language.clone().unwrap_or_default(),
        MetaOrigin::Portable,
    );
    group.push(
        "编码",
        meta.encoding.clone().unwrap_or_default(),
        MetaOrigin::Portable,
    );
    group.push(
        "换行",
        meta.newline.clone().unwrap_or_default(),
        MetaOrigin::Portable,
    );
    if let Some(size) = meta.tab_size {
        let value = if meta.hard_tabs.unwrap_or(false) {
            format!("制表符（宽 {size}）")
        } else {
            format!("{size} 空格")
        };
        group.push("缩进", value, MetaOrigin::Portable);
    }
    if !meta.bookmarks.is_empty() {
        group.push(
            "书签",
            format!("{} 处", meta.bookmarks.len()),
            MetaOrigin::Portable,
        );
        for (index, bookmark) in meta.bookmarks.iter().enumerate() {
            let label = if bookmark.label.trim().is_empty() {
                format!("书签 {}", index + 1)
            } else {
                bookmark.label.clone()
            };
            let anchored = if bookmark.anchor.is_empty() {
                ""
            } else {
                "（有锚点）"
            };
            group.push(
                label,
                format!("第 {} 行{anchored}", bookmark.line),
                MetaOrigin::Portable,
            );
        }
    }
    (!group.is_empty()).then_some(group)
}

fn binding_group(snapshot: &DocSnapshot) -> Option<MetaGroup> {
    let binding = snapshot.portable.binding.as_ref()?;
    let mut group = MetaGroup::new("绑定（随文件）");
    if let Some(declared) = &binding.declared {
        group.push("声明连接", fingerprint_text(declared), MetaOrigin::Portable);
    }
    if let Some(pinned) = &binding.pinned {
        let value = match &pinned.fingerprint {
            Some(fingerprint) => format!("{} · {}", pinned.id, fingerprint_text(fingerprint)),
            None => pinned.id.clone(),
        };
        group.push("钉住", value, MetaOrigin::Portable);
    }
    (!group.is_empty()).then_some(group)
}

fn declaration_group(declarations: &Declarations) -> Option<MetaGroup> {
    let mut group = MetaGroup::new("文件内声明（随文件）");
    group.push(
        "连接",
        declarations.connection.clone().unwrap_or_default(),
        MetaOrigin::Portable,
    );
    group.push(
        "环境",
        declarations.env.clone().unwrap_or_default(),
        MetaOrigin::Portable,
    );
    (!group.is_empty()).then_some(group)
}

fn memory_group(snapshot: &DocSnapshot) -> Option<MetaGroup> {
    let local = &snapshot.local;
    let mut group = MetaGroup::new("记忆（本机）");
    if let Some(last_used) = &local.last_used {
        // `at_ms == 0` = 旧 sidecar 兜底出来的记忆（端口没有写入时间，不能编一个）
        let name = if last_used.label.is_empty() {
            last_used.id.clone()
        } else {
            last_used.label.clone()
        };
        let value = if last_used.at_ms == 0 {
            name
        } else {
            let when = chrono::DateTime::<chrono::Local>::from(
                std::time::UNIX_EPOCH + std::time::Duration::from_millis(last_used.at_ms),
            )
            .format("%Y-%m-%d %H:%M")
            .to_string();
            format!("{name} 于 {when}")
        };
        group.push("上次连接", value, MetaOrigin::Local);
    }
    if let Some(cursor) = local.cursor {
        group.push(
            "光标",
            format!("第 {} 行 第 {} 列", cursor.line + 1, cursor.column + 1),
            MetaOrigin::Local,
        );
    }
    if let Some(selection) = local.selection {
        group.push(
            "选区",
            format!("{} – {}", selection.start, selection.end),
            MetaOrigin::Local,
        );
    }
    if !local.view.folds.is_empty() {
        group.push(
            "折叠",
            format!("{} 段", local.view.folds.len()),
            MetaOrigin::Local,
        );
    }
    if let Some(font_size) = local.view.font_size {
        group.push("字号", format!("{font_size}"), MetaOrigin::Local);
    }
    group.push(
        "执行模式",
        local.execution_mode.clone().unwrap_or_default(),
        MetaOrigin::Local,
    );
    if let Some(line) = local.last_line {
        group.push(
            "上次执行行",
            format!("第 {} 行", line + 1),
            MetaOrigin::Local,
        );
    }
    group.push(
        "schema",
        local.schema.clone().unwrap_or_default(),
        MetaOrigin::Local,
    );
    if !local.result.is_empty() {
        let layout = &local.result;
        let mut parts = Vec::new();
        if !layout.column_order.is_empty() {
            parts.push(format!("列序 {} 列", layout.column_order.len()));
        }
        if !layout.column_hidden.is_empty() {
            parts.push(format!("隐藏 {} 列", layout.column_hidden.len()));
        }
        if !layout.column_frozen.is_empty() {
            parts.push(format!("冻结 {} 列", layout.column_frozen.len()));
        }
        if let Some(height) = layout.height {
            parts.push(format!("高度 {height:.0}"));
        }
        if layout.saved_filter.is_some() {
            parts.push("有筛选存档".to_string());
        }
        group.push("结果布局", parts.join(" · "), MetaOrigin::Local);
    }
    (!group.is_empty()).then_some(group)
}

fn origin_group(key: &str, snapshot: &DocSnapshot, meta: &WorkbenchMeta) -> Option<MetaGroup> {
    let mut group = MetaGroup::new("来源（现算）");
    // 与端口同一条路径规则（草稿箱文件在集中元数据目录）：不再自己拼 `file-meta` 的
    // 同目录路径，否则面板会说「尚未生成」而书签其实在另一份 sidecar 里。
    let portable = meta.portable_path(key);
    let local = meta.local_path(key);
    group.push(
        "便携 sidecar",
        format!("{}{}", portable.display(), exists_mark(&portable)),
        MetaOrigin::Derived,
    );
    group.push(
        "本机缓存",
        format!("{}{}", local.display(), exists_mark(&local)),
        MetaOrigin::Derived,
    );
    group.push(
        "版本",
        format!("schema_version {}", snapshot.portable.schema_version),
        MetaOrigin::Derived,
    );
    (!group.is_empty()).then_some(group)
}

fn fingerprint_text(fingerprint: &editor_model::meta::types::ConnFingerprint) -> String {
    let database = fingerprint.database.clone().unwrap_or_default();
    if database.is_empty() {
        format!("{}（{}）", fingerprint.label, fingerprint.dialect)
    } else {
        format!(
            "{}（{}/{}）",
            fingerprint.label, fingerprint.dialect, database
        )
    }
}

fn exists_mark(path: &Path) -> &'static str {
    if path.exists() {
        "（存在）"
    } else {
        "（尚未生成）"
    }
}

/// 文件头声明（只读前 4 KiB；不是 UTF-8 的文件按 lossy 解，解析器只认注释行文本）。
fn head_declarations(path: &Path) -> Declarations {
    let empty = Declarations {
        connection: None,
        env: None,
    };
    let Ok(file) = std::fs::File::open(path) else {
        return empty;
    };
    let mut head = Vec::with_capacity(HEAD_BYTES);
    if file.take(HEAD_BYTES as u64).read_to_end(&mut head).is_err() {
        return empty;
    }
    let text = String::from_utf8_lossy(&head);
    declaration::parse(&text)
}
