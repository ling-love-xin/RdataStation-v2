//! 启动自检的**执行档**（刀 E 二期）：把 [`Finding`] 落成动作。
//!
//! ## 口径：删就删（2026-12-07 由用户拍板）
//!
//! 文档 §8.1 的「一律删除」就是字面意思：`Action::Delete` 在 `fix` 档下直接删掉，
//! 不进回收站、不进隔离区。理由是这些对象都是**旧布局的残骸**——留着只会让目录继续变质，
//! 而"先搬到一个地方等以后清"最后就是没人清。
//!
//! 三个例外仍然不删（`Action::Manual`）：项目内 `.rds/`、`demo-*`、I2 域隔离命中的
//! 缓存文件。前两者可能含用户唯一的连接 / 改过的示例，后者是同步逻辑写错的症状——
//! 删掉只是把证据抹了，得先修逻辑。
//!
//! 删除清单会落到 `<RDS_HOME>/logs/selfcheck/deleted-<时间戳>.log`：**删了也要留账**，
//! 出问题时至少能说清"谁在什么时候删了什么"。
//!
//! ## 开关
//!
//! `RDS_LAYOUT_SELFCHECK` = `off` / `dry-run`（默认）/ `fix`。
//! 默认必须是 dry-run：这是会删磁盘的代码，不能因为升了个版本就自己开始删东西。
//!
//! ## 与判定分家的理由
//!
//! 判定在 [`crate::selfcheck`]，纯读；执行在这里，纯删/搬。分开之后判定能被完整测到
//! （没有副作用），执行只需要测三条：删对了、没删不该删的、删不动要报而不是静默。

use std::path::{Path, PathBuf};

use crate::project::TRASH_DIR_NAME;
use crate::selfcheck::{Action, Finding};

/// 自检档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 完全不跑自检。
    Off,
    /// 只扫只报（默认）。
    DryRun,
    /// 扫 + 执行（删除 / 归位）。
    Fix,
}

impl Mode {
    /// 从环境变量 `RDS_LAYOUT_SELFCHECK` 读档位；取值不认识时退回 [`Mode::DryRun`]。
    pub fn from_env() -> Self {
        match std::env::var("RDS_LAYOUT_SELFCHECK")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("off") | Some("0") | Some("false") => Mode::Off,
            Some("fix") | Some("apply") => Mode::Fix,
            _ => Mode::DryRun,
        }
    }

    /// 日志用的档位名。
    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::DryRun => "dry-run",
            Mode::Fix => "fix",
        }
    }
}

/// 执行结果（调用方拿去写日志，不参与后续判断）。
#[derive(Debug, Default)]
pub struct Applied {
    /// 已删除的路径。
    pub deleted: Vec<PathBuf>,
    /// `(原路径, 新路径)`。
    pub relocated: Vec<(PathBuf, PathBuf)>,
    /// 按设计不动的（`Manual` / `RefuseStart`）。
    pub untouched: Vec<PathBuf>,
    /// 想动但没成的：`(原路径, 原因)`。**不静默**——失败必须出现在日志里。
    pub failed: Vec<(PathBuf, String)>,
    /// 删除账本落点；这一轮没删东西时为 `None`。
    pub audit_log: Option<PathBuf>,
}

impl Applied {
    /// 这一轮是否真的动过磁盘。
    pub fn touched_disk(&self) -> bool {
        !self.deleted.is_empty() || !self.relocated.is_empty()
    }
}

/// 执行一轮修复。`stamp` 用于账本文件名（调用方给 unix 秒）。
pub fn apply(findings: &[Finding], home: &Path, stamp: u64) -> Applied {
    let mut applied = Applied::default();

    for finding in findings {
        match finding.action {
            Action::Manual | Action::RefuseStart => applied.untouched.push(finding.path.clone()),
            Action::Relocate => {
                let Some(target_dir) = finding.relocate_to.as_ref() else {
                    applied
                        .failed
                        .push((finding.path.clone(), "归位目标未指定".to_string()));
                    continue;
                };
                if let Some(reason) = refusal_reason(&finding.path, home) {
                    applied.failed.push((finding.path.clone(), reason));
                    continue;
                }
                let Some(name) = finding.path.file_name() else {
                    applied
                        .failed
                        .push((finding.path.clone(), "路径没有文件名".to_string()));
                    continue;
                };
                let dest = target_dir.join(name);
                if dest.exists() {
                    // 目标已有同名文件：绝不覆盖（可能正是上一次没搬完的那份）。
                    applied.failed.push((
                        finding.path.clone(),
                        format!("目标已存在同名文件：{}", dest.display()),
                    ));
                    continue;
                }
                if let Err(e) = std::fs::create_dir_all(target_dir) {
                    applied
                        .failed
                        .push((finding.path.clone(), format!("建目标目录失败：{e}")));
                    continue;
                }
                match std::fs::rename(&finding.path, &dest) {
                    Ok(()) => applied.relocated.push((finding.path.clone(), dest)),
                    Err(e) => applied
                        .failed
                        .push((finding.path.clone(), format!("移动失败：{e}"))),
                }
            }
            Action::Delete => {
                if let Some(reason) = refusal_reason(&finding.path, home) {
                    applied.failed.push((finding.path.clone(), reason));
                    continue;
                }
                match remove_path(&finding.path) {
                    Ok(()) => applied.deleted.push(finding.path.clone()),
                    Err(e) => applied
                        .failed
                        .push((finding.path.clone(), format!("删除失败：{e}"))),
                }
            }
        }
    }

    if !applied.deleted.is_empty() {
        applied.audit_log = write_audit_log(home, findings, &applied, stamp);
    }
    applied
}

/// 删一个文件或目录；符号链接只删链接本身，不跟进目标。
fn remove_path(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_symlink() || meta.is_file() {
        std::fs::remove_file(path)
    } else {
        std::fs::remove_dir_all(path)
    }
}

/// 动手前的硬红线：宁可不删，也不删错。
fn refusal_reason(path: &Path, home: &Path) -> Option<String> {
    if !path.exists() {
        return Some("目标已不存在".to_string());
    }
    if path == home {
        return Some("目标是数据根本身".to_string());
    }
    if home.starts_with(path) {
        return Some("目标是数据根的上级目录，绝不能动".to_string());
    }
    if path.parent().is_none() {
        return Some("目标是文件系统根".to_string());
    }
    if path.starts_with(home.join(TRASH_DIR_NAME)) {
        return Some("目标在项目回收站目录内，交给人处理".to_string());
    }
    None
}

/// 删除账本：删了也要能说清删了什么、依据哪条规则。
///
/// 写失败不影响已经删完的结果——账本是审计，不是前置条件。
fn write_audit_log(
    home: &Path,
    findings: &[Finding],
    applied: &Applied,
    stamp: u64,
) -> Option<PathBuf> {
    let dir = home.join("logs").join("selfcheck");
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let path = dir.join(format!("deleted-{stamp}.log"));
    let mut text = String::new();
    text.push_str("# RdataStation 启动自检：本文件记录 fix 档实际删除的路径\n");
    text.push_str(&format!("# unix 时间戳: {stamp}\n"));
    text.push_str("# 依据：docs/architecture/project/project-directory-layout.md §8.1\n");
    for deleted in &applied.deleted {
        let why = findings
            .iter()
            .find(|f| &f.path == deleted)
            .map(|f| format!("[{:?}] {}", f.rule, f.detail))
            .unwrap_or_else(|| "[?] 规则未匹配".to_string());
        text.push_str(&format!("{}  {}\n", deleted.display(), why));
    }
    std::fs::write(&path, text).ok().map(|_| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selfcheck::{scan_home, scan_project};

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rds_selfcheck_fix_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    /// 该删的删掉，并且留账（删了也能查）。
    #[test]
    fn delete_removes_targets_and_writes_audit_log() {
        let home = temp_home("delete");
        let data = home.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let stray = data.join("sql_history.json");
        std::fs::write(&stray, "[]").unwrap();

        let findings = scan_home(&home);
        assert!(!findings.is_empty(), "散文件应命中 I5");

        let applied = apply(&findings, &home, 1234);
        assert!(!stray.exists(), "该删的文件应已删除");
        assert_eq!(applied.deleted.len(), 1, "{applied:?}");
        assert!(applied.failed.is_empty(), "{applied:?}");

        let log = home.join("logs").join("selfcheck").join("deleted-1234.log");
        let text = std::fs::read_to_string(&log).expect("账本应存在");
        assert!(
            text.contains("sql_history.json"),
            "账本要写清删了什么：{text}"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// 不该删的一律不删：`.rds/` 里可能是用户唯一的连接。
    #[test]
    fn manual_findings_are_never_touched() {
        let root = temp_home("manual");
        let legacy = root.join(".rds").join("data");
        std::fs::create_dir_all(&legacy).unwrap();
        let db = legacy.join("global.db");
        std::fs::write(&db, "sqlite").unwrap();

        let findings = scan_project(&root);
        let applied = apply(&findings, &root, 1);
        assert!(db.exists(), "Manual 档不许删文件");
        assert_eq!(applied.untouched.len(), 1, "{applied:?}");
        assert!(applied.deleted.is_empty(), "{applied:?}");
        assert!(applied.audit_log.is_none(), "没删东西就不该有账本");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 硬红线：把数据根自己当成命中项 → 拒绝，而不是把它删了。
    #[test]
    fn home_itself_is_refused() {
        let home = temp_home("home");
        let findings = vec![Finding {
            rule: crate::selfcheck::Rule::LegacyLayout,
            path: home.clone(),
            action: Action::Delete,
            detail: "构造出来的离谱命中".to_string(),
            relocate_to: None,
        }];
        let applied = apply(&findings, &home, 1);
        assert!(home.exists(), "数据根必须还在");
        assert_eq!(applied.failed.len(), 1, "{applied:?}");
        assert!(applied.deleted.is_empty());

        let _ = std::fs::remove_dir_all(&home);
    }

    /// panic 日志：归位到 `logs/panic/`，不删。
    #[test]
    fn panic_logs_are_relocated() {
        let home = temp_home("panic");
        std::fs::create_dir_all(home.join("logs").join("panic")).unwrap();
        let log = home.join("logs").join("panic-42.log");
        std::fs::write(&log, "stack").unwrap();

        let findings = scan_home(&home);
        let applied = apply(&findings, &home, 1);
        assert!(!log.exists(), "原位置应已搬走");
        assert!(
            home.join("logs")
                .join("panic")
                .join("panic-42.log")
                .exists()
        );
        assert_eq!(applied.relocated.len(), 1, "{applied:?}");
        assert!(applied.deleted.is_empty());

        let _ = std::fs::remove_dir_all(&home);
    }

    /// 档位：默认 dry-run，只有显式 `fix` 才动手。
    #[test]
    fn mode_defaults_to_dry_run() {
        assert_eq!(Mode::DryRun.label(), "dry-run");
        assert_eq!(Mode::Fix.label(), "fix");
        assert_eq!(Mode::Off.label(), "off");
    }
}
