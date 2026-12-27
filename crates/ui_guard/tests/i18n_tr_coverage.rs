//! workspace 级 i18n 覆盖守门：`tr("…")` / `tr_fmt("…")` 的字面量必须已在英文词表登记。
//!
//! ## 为什么需要它
//! `tr()` 在英文模式下查 `en.json`，**查不到就原样返回中文**（`crates/shared/src/i18n.rs:110`）。
//! 也就是说「包了 `tr` 但忘了加词条」不会报错、不会 warning，只会在英文界面里静默露出中文 ——
//! 这是本项目唯一一类「完全无声」的 i18n 缺陷。既有守卫只有 crate 级一份
//! （`connection_dialog::pages::tests::pages_have_no_untranslated_tr_literals`），
//! 只哨一个子目录；其余 36 个 crate 无人看管，于是存量攒到了 427 条。
//!
//! ## 口径：冻结基线，只拦新增
//! 与 `workspace_ui_contract.rs`（裸色值 / 裸尺寸）同一范式：
//! - 某文件命中数**超过**基线 → 立即失败（有人在 UI 里包了新 `tr` 却没补词条）；
//! - **低于**基线 → 只提示不失败（顺手补了词条就把基线调下来，别让它飘着）。
//!
//! 这不是「先攒债再还」的借口，而是承认存量 427 条是一次性补不完的翻译工作量
//! （见 `docs/backlog.md` §3.3 第 10 项），把守卫的作用点落在**不再新增**上。
//!
//! ## 扫描口径（与基线同源，改这里必须重算 `BASELINE`）
//! - 范围：`crates/*/src/**/*.rs`，**不过滤** `#[cfg(test)]` 与内联 `mod tests`。
//!   测试里的 `tr(…)` 同样是调用点（`i18n.md` §四「内联 mod tests 也会被脚本命中」），
//!   过滤掉就等于给未来留一个静默漏扫的口子；代价是测试里故意用未登记词的自测
//!   （`crates/shared/src/i18n.rs` 那 5 条）必须留在基线里，见该行注释。
//! - 只认**单行**字面量：`tr("…")` / `tr_fmt("…")`。本仓 `tr` 的字面量不跨行
//!   （跨行写法无法用行扫描判定调用边界），`tr(变量)` / `tr(&s)` 天然不进扫描。
//! - 调用边界：`tr(` 前一个字符是字母 / 数字 / `_` 时不算调用 —— 否则
//!   `push_str("…")` 里的 `str("` 会被当成 `tr("`。
//! - 跳过以 `//` 开头的行（注释里举例写 `tr("…")` 不是在调用）。
//! - 空字面量 `tr("")` 不计（不是文案，是拼接用空串，见
//!   `crates/workbench/src/components/add_source/window.rs` 那处）。
//! - 只查 `en.json`：`translation_zh_en_keys_are_aligned` 已保证 `zh.json` / `en.json`
//!   键集合一致，不必重复校验。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// (相对仓库根的路径, 未登记命中数)
///
/// 数值口径：该文件内 `tr("…")` / `tr_fmt("…")` 字面量中**不在 `en.json` 里的条数**。
/// 重算：`$env:RDS_I18N_BASELINE_DUMP=1; cargo test -p rds-ui-guard --test i18n_tr_coverage -- --nocapture`
/// 会打印可直接粘贴的整表 —— 别拿外部脚本另算一遍，口径只能有一份。
const BASELINE: &[(&str, usize)] = &[
    ("crates/analytics_resource/src/detail_view/actions.rs", 11),
    ("crates/analytics_resource/src/dialogs/origin_chain.rs", 2),
    ("crates/analytics_resource/src/dialogs/stale_base.rs", 4),
    ("crates/analytics_resource/src/dialogs/version/render.rs", 2),
    (
        "crates/analytics_resource/src/resource_host/detail_actions.rs",
        4,
    ),
    (
        "crates/analytics_resource/src/resource_view/list_delegate/menu.rs",
        3,
    ),
    (
        "crates/analytics_resource/src/resource_view/panel_render/chrome.rs",
        4,
    ),
    (
        "crates/connection_dialog/src/components/config_center.rs",
        5,
    ),
    (
        "crates/connection_dialog/src/components/config_center_vault.rs",
        6,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/footer.rs",
        5,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/helpers/net_summary.rs",
        9,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/helpers/ref_picker.rs",
        4,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/managers.rs",
        11,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/mod.rs",
        1,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/render.rs",
        3,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/side_panel.rs",
        7,
    ),
    (
        "crates/connection_dialog/src/components/connection_dialog/state.rs",
        3,
    ),
    (
        "crates/connection_dialog/src/services/connection_service/network.rs",
        2,
    ),
    ("crates/database/src/nav_view/actions.rs", 1),
    ("crates/database/src/nav_view/editors.rs", 4),
    ("crates/insight/src/workspace/probe_dialog.rs", 3),
    ("crates/mock/src/mock_view/detail/column_dialog.rs", 3),
    ("crates/mock/src/mock_view/detail/render.rs", 8),
    ("crates/mock/src/mock_view/panel/dialogs.rs", 14),
    ("crates/mock/src/mock_view/panel/mod.rs", 1),
    ("crates/mock/src/mock_view/panel/sinks.rs", 2),
    ("crates/mock/src/mock_view/panel/view/central.rs", 10),
    ("crates/mock/src/mock_view/panel/view/history.rs", 1),
    ("crates/mock/src/mock_view/panel/view/mod.rs", 9),
    ("crates/mock/src/mock_view/panel/view/scenes.rs", 3),
    ("crates/mock/src/mock_view/panel/view/toolbar.rs", 6),
    ("crates/mock/src/mock_view/panel/view/workset.rs", 3),
    ("crates/result_panel/src/grid/menu.rs", 1),
    ("crates/result_panel/src/panel/dialog.rs", 1),
    ("crates/result_panel/src/panel/render.rs", 4),
    ("crates/scratchpad/src/scratchpad_view/actions.rs", 2),
    (
        "crates/scratchpad/src/scratchpad_view/actions_clipboard.rs",
        1,
    ),
    (
        "crates/scratchpad/src/scratchpad_view/actions_dialogs.rs",
        2,
    ),
    ("crates/scratchpad/src/scratchpad_view/chrome_dialogs.rs", 7),
    ("crates/scratchpad/src/scratchpad_view/chrome_header.rs", 1),
    (
        "crates/scratchpad/src/scratchpad_view/chrome_refs_trash.rs",
        4,
    ),
    ("crates/settings/src/skeleton.rs", 1),
    // 5 = i18n 自测**故意**用未登记词（`tr("未登记词")`、`tr_fmt("未登记的模板 {} 与 {}")`
    // 等），用来验证「未登记 → 回退中文」这条路径。它们永远不该进词表，故留在基线。
    ("crates/shared/src/i18n.rs", 5),
    ("crates/workbench/src/components/add_source/dialog.rs", 103),
    (
        "crates/workbench/src/components/add_source/file_form_window.rs",
        13,
    ),
    (
        "crates/workbench/src/components/add_source/registry_host.rs",
        1,
    ),
    (
        "crates/workbench/src/components/add_source/registry_view.rs",
        20,
    ),
    (
        "crates/workbench/src/components/add_source/source_form_window.rs",
        23,
    ),
    ("crates/workbench/src/components/add_source/window.rs", 22),
    ("crates/workbench/src/components/cred_manager.rs", 11),
    ("crates/workbench/src/components/engine_capabilities.rs", 5),
    ("crates/workbench/src/components/engine_health/view.rs", 1),
    ("crates/workbench/src/components/registry_settings.rs", 1),
    ("crates/workbench/src/panels/audit_view/mod.rs", 8),
    ("crates/workbench/src/panels/data_objects_tab.rs", 20),
    ("crates/workbench/src/panels/editor.rs", 2),
    (
        "crates/workbench/src/panels/plugin_manager/extensions.rs",
        1,
    ),
    ("crates/workbench/src/unlock.rs", 7),
    ("crates/workbench/src/view/actions.rs", 2),
    ("crates/workbench/src/view/dock.rs", 1),
    ("crates/workbench/src/view/status.rs", 2),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/ui_guard 的上两级即仓库根")
        .to_path_buf()
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name == "target" || name == "node_modules" {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// 相对仓库根、正斜杠分隔的路径（与 `BASELINE` 的键同口径）。
fn rel_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// 从一行源码里抠出 `tr("…")` / `tr_fmt("…")` 的字面量（已做最小反转义）。
fn keys_from_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    for call in ["tr(\"", "tr_fmt(\""] {
        let mut from = 0usize;
        while let Some(at) = line[from..].find(call) {
            let abs = from + at;
            let body = abs + call.len();
            let bounded = !matches!(
                line[..abs].chars().next_back(),
                Some(c) if c.is_alphanumeric() || c == '_'
            );
            // 收尾引号：跳过 `\"` / `\\` 这类转义；UTF-8 多字节的后续字节都 >= 0x80，
            // 不会与 `\`(0x5C) / `"`(0x22) 撞上，故按字节推进是安全的。
            let bytes = line.as_bytes();
            let mut end = None;
            let mut i = body;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b'"' => {
                        end = Some(i);
                        break;
                    }
                    _ => i += 1,
                }
            }
            if bounded {
                if let Some(e) = end {
                    out.push(unescape(&line[body..e]));
                }
            }
            from = body;
        }
    }
    out
}

/// 词表键是「源码里那句中文原文」，所以 `\"` / `\\` / `\n` 要还原成原字符。
fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn load_en_keys(root: &Path) -> BTreeMap<String, String> {
    let path = root.join("crates/shared/locales/en.json");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!("读不到英文词表 {}：{e}", path.display());
    });
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("{} 必须是合法 JSON 键值对象：{e}", path.display());
    })
}

#[test]
fn workspace_tr_literals_are_registered() {
    let root = repo_root();
    let en = load_en_keys(&root);

    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);
    files.retain(|p| {
        let rel = rel_path(&root, p);
        // 只扫 src：`tests/` 目录与 `examples/` 是验证代码，不是界面出口。
        rel.contains("/src/") && !rel.contains("/tests/") && !rel.contains("/examples/")
    });
    files.sort();

    let baseline: BTreeMap<&str, usize> = BASELINE.iter().copied().collect();
    let mut total = 0usize;
    let mut unregistered = 0usize;
    let mut per_file: BTreeMap<String, usize> = BTreeMap::new();
    let mut fresh: Vec<String> = Vec::new();

    for path in &files {
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        let rel = rel_path(&root, path);
        let allowed = baseline.get(rel.as_str()).copied().unwrap_or(0);
        let mut miss = 0usize;
        for (ix, line) in content.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for key in keys_from_line(line) {
                if key.is_empty() {
                    continue;
                }
                total += 1;
                if en.contains_key(&key) {
                    continue;
                }
                miss += 1;
                unregistered += 1;
                if miss > allowed {
                    fresh.push(format!("{rel}:{} 「{key}」", ix + 1));
                }
            }
        }
        if miss > 0 {
            per_file.insert(rel, miss);
        }
    }

    // 存量下降只提示：还债是好事，不该让守卫红；但基线要跟着调，否则会慢慢失真。
    let mut stale: Vec<String> = Vec::new();
    for (rel, allowed) in &baseline {
        let now = per_file.get(*rel).copied().unwrap_or(0);
        if now < *allowed {
            stale.push(format!("{rel}: 基线 {allowed} → 现在 {now}"));
        }
    }
    if !stale.is_empty() {
        eprintln!(
            "以下文件的未登记条数已低于 BASELINE，请顺手下调（只提示，不算失败）：\n  {}",
            stale.join("\n  ")
        );
    }

    assert!(
        fresh.is_empty(),
        "有 {} 处 `tr(…)` / `tr_fmt(…)` 的字面量没进词表 —— 英文模式下它们会原样露中文。\n\
         两条出路：① 到 `crates/shared/locales/zh.json` 与 `en.json` 各补一条（键=中文原文）；\n\
         ② 若这句确实不该翻（纯分隔符 / 用户数据），改回不包 `tr`。\n\
         确属存量且不宜现在补，才上调本文件 `BASELINE` 并写明理由。\n\
         当前 {unregistered}/{total} 条未登记。新增违规：\n  {}",
        fresh.len(),
        fresh.join("\n  ")
    );

    // 汇总数字进测试输出，便于核对基线与文档是否同步。
    eprintln!(
        "tr 字面量 {total} 条，未登记 {unregistered} 条，涉 {} 个文件；基线 {} 条",
        per_file.len(),
        BASELINE.iter().map(|(_, n)| n).sum::<usize>()
    );

    // 重算基线时用它，别拿外部脚本另算一遍 —— 口径只能有一份。
    //   `$env:RDS_I18N_BASELINE_DUMP=1; cargo test -p rds-ui-guard --test i18n_tr_coverage -- --nocapture`
    if std::env::var_os("RDS_I18N_BASELINE_DUMP").is_some() {
        eprintln!("---- 按文件未登记计数（可直接粘进 BASELINE）----");
        for (rel, n) in &per_file {
            eprintln!("    (\"{rel}\", {n}),");
        }
    }
}

#[test]
fn keys_from_line_handles_boundaries_and_escapes() {
    // 正常调用
    assert_eq!(keys_from_line(r#"Text::new(tr("数据源"))"#), vec!["数据源"]);
    // 模块路径前缀
    assert_eq!(
        keys_from_line(r#"shared::i18n::tr_fmt("已限定 {} 个库", &[&n])"#),
        vec!["已限定 {} 个库"]
    );
    // `push_str("` 里含 `str("`，不是调用
    assert_eq!(keys_from_line(r#"out.push_str("…")"#), Vec::<String>::new());
    // `tr_dyn` 的第一个字面量参数不是词表键（入参是运行时值），不该命中
    assert_eq!(
        keys_from_line(r#"tr_dyn(&row.label)"#),
        Vec::<String>::new()
    );
    // 转义引号还原成原字符，与词表键同形
    assert_eq!(
        keys_from_line(r#"tr("挂成 catalog，\"别名\".schema 可查")"#),
        vec![r#"挂成 catalog，"别名".schema 可查"#]
    );
    // 单行多次调用
    assert_eq!(
        keys_from_line(r#"vec![tr("甲"), tr("乙")]"#),
        vec!["甲", "乙"]
    );
    // 未闭合（跨行字面量的上半行）不产出半截键
    assert_eq!(keys_from_line(r#"tr("上半行"#), Vec::<String>::new());
}
