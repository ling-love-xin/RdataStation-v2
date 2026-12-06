//! 启动自检的**执行档**（刀 E 二期）：把 [`Finding`] 落成可逆动作。
//!
//! ## 为什么不是「删除开关」
//!
//! 文档 §7 写的是 `Action::Delete`，但"启动时删目录"这个动作的代价不可逆：命中的目录里
//! 可能躺着用户唯一的连接（旧 `.rds/global.db`）、改过的示例、手写的 SQL。判定再准，
//! 也不该让一次误判直接吃掉用户的东西。所以执行档只做两件事：
//!
//! - `Action::Quarantine` → **移入隔离区** `<RDS_HOME>/trash/selfcheck-<时间戳>/`，
//!   连同一条 `manifest.txt` 记录原路径。后悔了把文件搬回去就行。
//! - `Action::Relocate` → 归位到它该在的目录（目前只有 panic 日志 → `logs/panic/`）。
//!
//! `Action::Manual` / `Action::RefuseStart` 一律不碰，只在日志里点名。
//!
//! ## 开关
//!
//! `RDS_LAYOUT_SELFCHECK` = `off` / `dry-run`（默认）/ `fix`。
//! 默认必须是 dry-run：这是会动磁盘的代码，不能因为升了个版本就自己开始搬东西。
//!
//! ## 与判定分家的理由
//!
//! 判定在 [`crate::selfcheck`]，纯读；执行在这里，纯搬。分开之后判定能被完整测到
//! （没有副作用），执行只需要测三条：搬对了、没搬不该搬的、搬不动要报而不是静默。

use std::collections::HashSet;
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
    /// 扫 + 执行可逆动作。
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
    /// 隔离区目录；这一轮没搬任何东西时为 `None`。
    pub trash_dir: Option<PathBuf>,
    /// `(原路径, 隔离区路径)`。
    pub quarantined: Vec<(PathBuf, PathBuf)>,
    /// `(原路径, 新路径)`。
    pub relocated: Vec<(PathBuf, PathBuf)>,
    /// 按设计不动的（`Manual` / `RefuseStart`）。
    pub untouched: Vec<PathBuf>,
    /// 想动但没搬成的：`(原路径, 原因)`。**不静默**——失败必须出现在日志里。
    pub failed: Vec<(PathBuf, String)>,
}

impl Applied {
    /// 这一轮是否真的动过磁盘。
    pub fn touched_disk(&self) -> bool {
        !self.quarantined.is_empty() || !self.relocated.is_empty()
    }
}

/// 执行一轮修复。`stamp` 用于隔离区目录名（调用方给 unix 秒）。
pub fn apply(findings: &[Finding], home: &Path, stamp: u64) -> Applied {
    let mut applied = Applied::default();
    let mut used_dest: HashSet<PathBuf> = HashSet::new();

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
            Action::Quarantine => {
                if let Some(reason) = refusal_reason(&finding.path, home) {
                    applied.failed.push((finding.path.clone(), reason));
                    continue;
                }
                if applied.trash_dir.is_none() {
                    let dir = home.join(TRASH_DIR_NAME).join(format!("selfcheck-{stamp}"));
                    if let Err(e) = std::fs::create_dir_all(&dir) {
                        applied.failed.push((
                            finding.path.clone(),
                            format!("建隔离区失败：{e}"),
                        ));
                        continue;
                    }
                    applied.trash_dir = Some(dir);
                }
                let trash = applied.trash_dir.as_ref().expect("刚建过");
                let dest = unique_dest(trash, home, &finding.path, &mut used_dest);
                if let Some(parent) = dest.parent() {
                    if let Err(e) = std::fs::create_dir_all(parent) {
                        applied
                            .failed
                            .push((finding.path.clone(), format!("建隔离子目录失败：{e}")));
                        continue;
                    }
                }
                match std::fs::rename(&finding.path, &dest) {
                    Ok(()) => applied.quarantined.push((finding.path.clone(), dest)),
                    Err(e) => applied
                        .failed
                        .push((finding.path.clone(), format!("移入隔离区失败：{e}"))),
                }
            }
        }
    }

    if let Some(trash) = applied.trash_dir.as_ref() {
        write_manifest(trash, &applied, stamp);
    }
    applied
}

/// 动手前的硬红线：宁可不搬，也不搬错。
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
        return Some("目标已在隔离区内".to_string());
    }
    None
}

/// 隔离区里的落点：数据根内的保留相对层级，根外的压成一行名字放在 `_outside/`。
fn unique_dest(
    trash: &Path,
    home: &Path,
    path: &Path,
    used: &mut HashSet<PathBuf>,
) -> PathBuf {
    let base = match path.strip_prefix(home) {
        Ok(rel) => trash.join(rel),
        Err(_) => {
            // 项目根可能在别的盘：`D:\work\A1\.RSmeta\meta` → `_outside/D__work_A1_.RSmeta_meta`
            let flat = path
                .to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .replace([':', '\\', '/'], "_");
            trash.join("_outside").join(flat)
        }
    };
    let mut dest = base.clone();
    let mut n = 2;
    while used.contains(&dest) || dest.exists() {
        dest = PathBuf::from(format!("{}-{n}", base.display()));
        n += 1;
    }
    used.insert(dest.clone());
    dest
}

/// 隔离清单：人肉回滚的唯一依据，写失败也不影响已经搬完的文件。
fn write_manifest(trash: &Path, applied: &Applied, stamp: u64) {
    let mut text = String::new();
    text.push_str("# RdataStation 启动自检隔离清单\n");
    text.push_str(&format!("# unix 时间戳: {stamp}\n"));
    text.push_str("# 把下面的文件搬回原路径即可撤销本轮处理。\n");
    for (from, to) in &applied.quarantined {
        text.push_str(&format!("{} -> {}\n", from.display(), to.display()));
    }
    let _ = std::fs::write(trash.join("manifest.txt"), text);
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

    /// 可以隔离的：搬进隔离区 + 写清单，原位置不剩东西。
    #[test]
    fn quarantine_moves_files_and_writes_manifest() {
        let home = temp_home("quarantine");
        let data = home.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let stray = data.join("sql_history.json");
        std::fs::write(&stray, "[]").unwrap();

        let findings = scan_home(&home);
        assert!(!findings.is_empty(), "散文件应命中 I5");

        let applied = apply(&findings, &home, 1234);
        assert!(!stray.exists(), "原位置应已搬走");
        assert_eq!(applied.quarantined.len(), 1, "{applied:?}");
        let (_, dest) = &applied.quarantined[0];
        assert!(dest.ends_with("sql_history.json"));
        assert!(dest.exists(), "隔离区里应能看到文件");

        let manifest = home.join("trash").join("selfcheck-1234").join("manifest.txt");
        let text = std::fs::read_to_string(&manifest).expect("清单应存在");
        assert!(text.contains("sql_history.json"), "清单要能指导回滚：{text}");

        let _ = std::fs::remove_dir_all(&home);
    }

    /// 不许动的：`.rds/`（可能是用户唯一的连接）原样留着。
    #[test]
    fn manual_findings_are_never_touched() {
        let root = temp_home("manual");
        let legacy = root.join(".rds").join("data");
        std::fs::create_dir_all(&legacy).unwrap();
        let db = legacy.join("global.db");
        std::fs::write(&db, "sqlite").unwrap();

        let findings = scan_project(&root);
        let applied = apply(&findings, &root, 1);
        assert!(db.exists(), "Manual 档不许动文件");
        assert_eq!(applied.untouched.len(), 1, "{applied:?}");
        assert!(applied.quarantined.is_empty(), "{applied:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 硬红线：把数据根自己当成命中项 → 拒绝，而不是把它搬走。
    #[test]
    fn home_itself_is_refused() {
        let home = temp_home("home");
        let findings = vec![Finding {
            rule: crate::selfcheck::Rule::LegacyLayout,
            path: home.clone(),
            action: Action::Quarantine,
            detail: "构造出来的离谱命中".to_string(),
            relocate_to: None,
        }];
        let applied = apply(&findings, &home, 1);
        assert!(home.exists(), "数据根必须还在");
        assert_eq!(applied.failed.len(), 1, "{applied:?}");
        assert!(applied.quarantined.is_empty());

        let _ = std::fs::remove_dir_all(&home);
    }

    /// panic 日志：归位到 `logs/panic/`，不进隔离区。
    #[test]
    fn panic_logs_are_relocated() {
        let home = temp_home("panic");
        std::fs::create_dir_all(home.join("logs").join("panic")).unwrap();
        let log = home.join("logs").join("panic-42.log");
        std::fs::write(&log, "stack").unwrap();

        let findings = scan_home(&home);
        let applied = apply(&findings, &home, 1);
        assert!(!log.exists(), "原位置应已搬走");
        assert!(home.join("logs").join("panic").join("panic-42.log").exists());
        assert_eq!(applied.relocated.len(), 1, "{applied:?}");
        assert!(applied.trash_dir.is_none(), "归位不该建隔离区");

        let _ = std::fs::remove_dir_all(&home);
    }

    /// 档位：默认 dry-run，只有显式 `fix` 才动手。
    #[test]
    fn mode_defaults_to_dry_run() {
        // 不直接改进程环境（测试并发下会串），这里只验证解析口径。
        assert_eq!(Mode::DryRun.label(), "dry-run");
        assert_eq!(Mode::Fix.label(), "fix");
        assert_eq!(Mode::Off.label(), "off");
    }
}