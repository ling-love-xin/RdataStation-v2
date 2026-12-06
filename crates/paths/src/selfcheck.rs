//! 启动自检（刀 E）：只扫、只判，**不做任何删改**。
//!
//! 规则来源：`docs/architecture/project/project-directory-layout.md` §7（I1–I5）。
//! 本模块只产出 [`Finding`]；真正动手的代码在 [`crate::selfcheck_fix`]，且要显式开
//! `RDS_LAYOUT_SELFCHECK=fix` 才会跑，默认 dry-run。这样「判定」和「执行」分开：
//! 判定可以被测试完整覆盖，执行只允许走隔离区（可逆）。
//!
//! 为什么放在 `rds-paths`：所有判定都只是「拿一个根 + 看目录里有什么」，不需要库、
//! 不需要窗口、不需要 store；放进 `paths` 才能被 app 在**任何库初始化之前**调用。

use std::path::{Path, PathBuf};

use crate::project::{DATA_DIR_NAME, META_DIR_NAME, METADATA_DIR_NAME};

/// 自检规则编号（与设计文档 §7 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// I1 项目根/元数据目录里出现旧布局路径（`.rds/`、`meta/`、`.RSmeta/project_metadata/` …）。
    LegacyLayout,
    /// I2 域隔离被打破：项目缓存里出现全局连接（`G_`），或全局缓存里出现项目连接（`P_`）。
    DomainIsolation,
    /// I4 把数据根误当项目（项目内出现 `config/settings.json` / `data/system/global.db`）。
    RootMisuse,
    /// I5 数据目录里散落文件 / 备份文件 / 该退场的目录。
    StrayData,
}

/// 命中项建议动作。
///
/// `Quarantine` / `Relocate` 是**修复档**（`selfcheck_fix`）唯一会动手的两类；
/// `Manual` 与 `RefuseStart` 永远只报不做——前者可能牵着用户数据，后者是诊断结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 移入隔离区（`<RDS_HOME>/trash/selfcheck-<时间戳>/`），可逆，不是硬删除。
    Quarantine,
    /// 归位到它该在的位置（见 [`Finding::relocate_to`]）。
    Relocate,
    /// 人工处理：可能含用户数据，或需要人判断该不该搬。
    Manual,
    /// 按文档应拒绝启动并给修复命令（I4）。
    RefuseStart,
}

impl Action {
    /// 日志用的中文动作词。
    pub fn label(self) -> &'static str {
        match self {
            Action::Quarantine => "移入隔离区",
            Action::Relocate => "归位",
            Action::Manual => "需人工处理",
            Action::RefuseStart => "将拒绝启动",
        }
    }
}

/// 一条命中项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// 规则编号。
    pub rule: Rule,
    /// 命中的绝对路径。
    pub path: PathBuf,
    /// 建议动作。
    pub action: Action,
    /// 人话说明（进日志，不做 i18n：这是给开发者看的）。
    pub detail: String,
    /// [`Action::Relocate`] 的目标目录；其余动作为 `None`。
    pub relocate_to: Option<PathBuf>,
}

impl Finding {
    /// 单行日志文本。
    pub fn describe(&self) -> String {
        let target = match &self.relocate_to {
            Some(to) => format!(" → {}", to.display()),
            None => String::new(),
        };
        format!(
            "[自检][{:?}] {} {}{}：{}",
            self.rule,
            self.action.label(),
            self.path.display(),
            target,
            self.detail
        )
    }
}

/// 项目根允许出现的顶层条目（其余目录一律不动——用户文件是合法的）。
const PROJECT_ROOT_ALLOWED_DIRS: &[&str] = &[".RSmeta", "resources", "data", "scratchpad"];
/// `.RSmeta` 下已退场的子目录名。
const RETIRED_META_DIRS: &[&str] = &["meta", "queries", "project_metadata"];
/// 旧版迁移标记文件名（刀 0 之后已无代码读写它）。
const LEGACY_MARKER_FILE: &str = ".migrated-from-legacy";
/// 数据根下允许以散文件形式存在的文件（§8.3 的唯一豁免：加密身份）。
const DATA_ROOT_EXEMPT_FILES: &[&str] = &["encryption-salt", "machine-id", "vault-os-key"];

/// 扫一个**项目根**（I1 / I2 的项目侧 / I4）。
pub fn scan_project(root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();

    // I1：项目根的旧布局目录（`.rds/`、`meta/`、`demo-*`）。白名单外的**用户目录不报**。
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if !is_dir {
                continue;
            }
            let legacy = name == ".rds" || name == "meta" || name.starts_with("demo-");
            if legacy && !PROJECT_ROOT_ALLOWED_DIRS.contains(&name.as_str()) {
                // `.rds/` 是旧版**项目内数据根**，里面可能躺着 global.db（唯一连接）、
                // 保存的 SQL、连接配置——删掉就是删用户的东西，永远不自动动。
                // `demo-*` 同理：可能是用户改过的旧示例。
                let (action, detail) = if name == ".rds" {
                    (
                        Action::Manual,
                        "旧版项目内数据根，可能含 global.db / 保存的 SQL；确认无独有内容后再删",
                    )
                } else if name.starts_with("demo-") {
                    (
                        Action::Manual,
                        "旧示例项目目录，可能含用户改过的内容；确认后再删",
                    )
                } else {
                    (
                        Action::Quarantine,
                        "旧布局目录；现行结构只允许 .RSmeta / resources / data / scratchpad",
                    )
                };
                out.push(Finding {
                    rule: Rule::LegacyLayout,
                    path: entry.path(),
                    action,
                    detail: detail.to_string(),
                    relocate_to: None,
                });
            }
        }
    }

    // I1：`.RSmeta` 下已退场的子目录与备份文件。
    let meta = root.join(META_DIR_NAME);
    if let Ok(entries) = std::fs::read_dir(&meta) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir && RETIRED_META_DIRS.contains(&name.as_str()) {
                out.push(Finding {
                    rule: Rule::LegacyLayout,
                    path: entry.path(),
                    action: Action::Quarantine,
                    detail: "`.RSmeta` 下已退场的子目录".to_string(),
                    relocate_to: None,
                });
            }
            if !is_dir && name.contains(".bak-") {
                out.push(Finding {
                    rule: Rule::LegacyLayout,
                    path: entry.path(),
                    action: Action::Quarantine,
                    detail: "备份文件不允许长期驻留，只保留最近一份（就地）".to_string(),
                    relocate_to: None,
                });
            }
        }
    }

    // I2：项目缓存目录里出现全局连接（`G_`）——那是全局域的东西。
    let project_meta_cache = meta.join(METADATA_DIR_NAME);
    for dir in [project_meta_cache.join("conn"), project_meta_cache.clone()] {
        collect_foreign(&dir, "G_", "全局连接（G_）不该落在项目域", &mut out);
    }

    // I4：项目里出现数据根特征文件 = 把 `RDS_HOME` 当成项目打开了。
    let settings = root.join("config").join("settings.json");
    if settings.is_file() {
        out.push(Finding {
            rule: Rule::RootMisuse,
            path: settings,
            action: Action::RefuseStart,
            detail: "项目里出现全局设置文件：多半是把数据根误当项目目录".to_string(),
            relocate_to: None,
        });
    }
    let global_db = root.join("data").join("system").join("global.db");
    if global_db.is_file() {
        out.push(Finding {
            rule: Rule::RootMisuse,
            path: global_db,
            action: Action::RefuseStart,
            detail: "项目里出现全局系统库：多半是把数据根误当项目目录".to_string(),
            relocate_to: None,
        });
    }

    // 注意：**不扫**项目自己的 `data/`。项目 `data/` 就是放用户数据文件的地方
    // （示例项目的 `data/sales.sqlite` 就在这儿），散文件是合法的。I5 只针对数据根。

    out
}

/// 扫**数据根**（I1 的数据根侧 / I2 的全局侧 / I5）。
pub fn scan_home(home: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    let data = home.join(DATA_DIR_NAME);

    // I1：`data/samples/`（刀 D 之后的示例项目在 `data/示例项目`）与 `extensions/`。
    let samples = data.join("samples");
    if samples.is_dir() {
        out.push(Finding {
            rule: Rule::LegacyLayout,
            path: samples,
            action: Action::Quarantine,
            detail: "示例项目已迁到 data/示例项目，samples/ 属旧布局".to_string(),
            relocate_to: None,
        });
    }
    let extensions = home.join("extensions");
    if extensions.is_dir() {
        out.push(Finding {
            rule: Rule::LegacyLayout,
            path: extensions,
            action: Action::Quarantine,
            detail: "DuckDB 扩展目录已退场（不是插件目录）".to_string(),
            relocate_to: None,
        });
    }
    let legacy_meta = data.join(META_DIR_NAME);
    if legacy_meta.is_dir() {
        out.push(Finding {
            rule: Rule::LegacyLayout,
            path: legacy_meta,
            action: Action::Quarantine,
            detail: "数据根下的 .RSmeta 属旧布局，文档元数据已迁到 data/system/doc-meta".to_string(),
            relocate_to: None,
        });
    }

    // I5：`data/` 根下的散文件（豁免加密身份三件）。
    collect_stray_files(&data, DATA_ROOT_EXEMPT_FILES, &mut out);

    // I1：旧版迁移标记。刀 0 已把「迁移」概念整块删除，这个文件只是没人认领的残骸。
    let marker = home.join(LEGACY_MARKER_FILE);
    if marker.is_file() {
        out.push(Finding {
            rule: Rule::LegacyLayout,
            path: marker,
            action: Action::Quarantine,
            detail: "旧版迁移标记；本版不做迁移，标记无意义".to_string(),
            relocate_to: None,
        });
    }

    // I1：`logs/` 根下散落的 `panic-*.log`（刀 F 起统一进 `logs/panic/`）。
    collect_panic_logs_at_root(&home.join("logs"), &home.join("logs").join("panic"), &mut out);

    // I2：全局缓存目录里出现项目连接（`P_`）。
    collect_foreign(
        &data.join("system").join("global_metadata"),
        "P_",
        "项目连接（P_）不该落在全局域",
        &mut out,
    );

    out
}

/// 扫某个目录（不递归）里的散文件，命中即记 I5；`exempt` 里的文件名跳过。
fn collect_stray_files(dir: &Path, exempt: &[&str], out: &mut Vec<Finding>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if !is_file || exempt.contains(&name.as_str()) {
            continue;
        }
        out.push(Finding {
            rule: Rule::StrayData,
            path: entry.path(),
            action: Action::Quarantine,
            detail: "数据目录根下不应有散文件（应进子目录）".to_string(),
            relocate_to: None,
        });
    }
}

/// 找 `logs/` 根下散落的 `panic-*.log`——它们应躺在 `logs/panic/` 里。
fn collect_panic_logs_at_root(logs: &Path, panic_dir: &Path, out: &mut Vec<Finding>) {
    let Ok(entries) = std::fs::read_dir(logs) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if is_file && name.starts_with("panic-") {
            out.push(Finding {
                rule: Rule::LegacyLayout,
                path: entry.path(),
                action: Action::Relocate,
                detail: "panic 日志统一放 logs/panic/".to_string(),
                relocate_to: Some(panic_dir.to_path_buf()),
            });
        }
    }
}

/// 找 `dir` 下以 `prefix` 开头的缓存文件（不递归）——域隔离检查。
///
/// 只报不搬：缓存文件放在错的域，是**同步逻辑写错了**的症状；把它搬到另一个域只是
/// 把症状藏起来（搬过去的这条连接在对面可能另有同名文件，覆盖就是丢缓存）。
/// 正确修法是让同步逻辑别再写错地方，所以这一档落 `Action::Manual`。
fn collect_foreign(dir: &Path, prefix: &str, detail: &str, out: &mut Vec<Finding>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(prefix) {
            out.push(Finding {
                rule: Rule::DomainIsolation,
                path: entry.path(),
                action: Action::Manual,
                detail: detail.to_string(),
                relocate_to: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rds_selfcheck_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    /// 数据根：旧迁移标记与 `logs/` 根下的 panic 日志都要被点名。
    #[test]
    fn legacy_marker_and_panic_logs_are_reported() {
        let home = temp_root("marker");
        std::fs::create_dir_all(home.join("logs/panic")).unwrap();
        std::fs::write(home.join(LEGACY_MARKER_FILE), "{}").unwrap();
        std::fs::write(home.join("logs").join("panic-123.log"), "stack").unwrap();
        // 已经归位的那一份不该再被报。
        std::fs::write(home.join("logs").join("panic").join("panic-456.log"), "stack").unwrap();

        let findings = scan_home(&home);
        assert!(
            findings.iter().any(|f| f.path.ends_with(LEGACY_MARKER_FILE)),
            "旧迁移标记应命中"
        );
        assert!(
            findings.iter().any(|f| f.path.ends_with("panic-123.log")),
            "logs 根下的 panic 日志应命中"
        );
        assert!(
            !findings.iter().any(|f| f.path.ends_with("panic-456.log")),
            "logs/panic/ 下的不应命中"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 干净项目：只有白名单目录 + 用户文件 → 一条都不报。
    #[test]
    fn clean_project_reports_nothing() {
        let root = temp_root("clean");
        for dir in [".RSmeta/metadata/conn", "resources", "data", "scratchpad/mock"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("README.md"), "用户文件").unwrap();
        assert!(scan_project(&root).is_empty(), "干净项目不应有命中项");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 旧布局：`.rds/`、`meta/`、`.RSmeta/project_metadata/` 全部命中 I1，
    /// 但只有后两个可以自动隔离——`.rds/` 里可能躺着用户唯一的连接。
    #[test]
    fn legacy_dirs_are_reported() {
        let root = temp_root("legacy");
        for dir in [".rds/data", "meta/connection_metadata", ".RSmeta/project_metadata"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let findings = scan_project(&root);
        let legacy: Vec<_> = findings
            .iter()
            .filter(|f| f.rule == Rule::LegacyLayout)
            .collect();
        assert_eq!(legacy.len(), 3, "三条旧目录应全部命中：{findings:?}");

        let action_of = |suffix: &str| {
            legacy
                .iter()
                .find(|f| f.path.ends_with(suffix))
                .unwrap_or_else(|| panic!("{suffix} 未命中：{findings:?}"))
                .action
        };
        assert_eq!(
            action_of(".rds"),
            Action::Manual,
            "旧数据根可能含用户数据，不许自动动手"
        );
        assert_eq!(action_of("meta"), Action::Quarantine);
        assert_eq!(action_of("project_metadata"), Action::Quarantine);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 项目 `data/` 里的数据文件是**合法**的（示例项目就有 `data/sales.sqlite`）——
    /// I5 只针对数据根，别把它套到项目上。
    #[test]
    fn project_data_files_are_legal() {
        let root = temp_root("pdata");
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data").join("sales.sqlite"), "db").unwrap();
        assert!(
            scan_project(&root).is_empty(),
            "项目 data/ 下的数据文件不应命中 I5"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 把数据根当项目：`config/settings.json` 命中 I4，且建议拒绝启动。
    #[test]
    fn root_misuse_is_refused() {
        let root = temp_root("misuse");
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config").join("settings.json"), "{}").unwrap();
        let findings = scan_project(&root);
        let misuse: Vec<_> = findings.iter().filter(|f| f.rule == Rule::RootMisuse).collect();
        assert_eq!(misuse.len(), 1);
        assert_eq!(misuse[0].action, Action::RefuseStart);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 数据根：散文件删除（加密身份三件豁免），`samples/` 与 `extensions/` 命中。
    #[test]
    fn data_root_stray_and_retired_dirs() {
        let home = temp_root("home");
        let data = home.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(data.join("samples")).unwrap();
        std::fs::create_dir_all(home.join("extensions")).unwrap();
        std::fs::write(data.join("sql_history.json"), "[]").unwrap();
        std::fs::write(data.join("encryption-salt"), "salt").unwrap();

        let findings = scan_home(&home);
        assert!(
            findings
                .iter()
                .any(|f| f.rule == Rule::StrayData && f.path.ends_with("sql_history.json")),
            "散文件应命中 I5"
        );
        assert!(
            !findings
                .iter()
                .any(|f| f.path.ends_with("encryption-salt")),
            "加密身份文件应豁免"
        );
        assert!(
            findings.iter().any(|f| f.path.ends_with("samples")),
            "samples/ 应命中旧布局"
        );
        assert!(
            findings.iter().any(|f| f.path.ends_with("extensions")),
            "extensions/ 应命中旧布局"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}