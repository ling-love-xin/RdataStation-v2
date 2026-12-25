//! 进项目时的登记重放：把 `enabled` 的登记行在该会话里挂一遍、把现状写回。
//!
//! 口径（`add-source-registry.md` §6）：
//! - 只挑 `enabled`；停用的行**不挂**，但也**不删**；
//! - 逐行独立成败——一行坏了不影响别的行（失败原因写进 `analysis_mount_state.last_error`）；
//! - 凭据解不开（换机器 / 换数据目录的密钥）也算这一行失败，不静默跳过；
//! - 会话 owner 固定 `data_objects`（面板与登记表看同一个 catalog）。

use std::path::Path;

use rds_store::persistence::attach_sources::AttachSourceRow;
use rds_store::persistence::credentials::{self, CredentialRow, SecretKeys};
use rds_store::persistence::mount_state::{self, OwnerKind};

use super::attach_mount::{self, DATA_OBJECTS_OWNER};
use super::replay::fingerprint;

const LABEL: &str = "加源登记";

/// 重放结果（给调用方打日志 / 给面板提示，不挡进项目）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReplayReport {
    /// 挂上的别名。
    pub mounted: Vec<String>,
    /// 失败：别名 + 原因（原因里带执行的 SQL）。
    pub failed: Vec<(String, String)>,
    /// 停用而跳过的条数。
    pub skipped: usize,
}

impl ReplayReport {
    pub fn is_clean(&self) -> bool {
        self.failed.is_empty()
    }
}

/// 在一个项目根上重放全部登记行。
pub fn replay_project(root: &Path) -> Result<ReplayReport, String> {
    let conn = crate::persistence::analysis_sources::open_in_project(root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    let rows = rds_store::persistence::attach_sources::list(&conn)
        .map_err(|error| format!("读登记失败：{error}"))?;
    let creds = credentials::list(&conn).map_err(|error| format!("读凭据失败：{error}"))?;
    replay_rows(&conn, &rows, &creds)
}

/// 重放一批行（`root` 那个库的连接由调用方给，便于单测）。
pub fn replay_rows(
    conn: &rusqlite::Connection,
    rows: &[AttachSourceRow],
    creds: &[CredentialRow],
) -> Result<ReplayReport, String> {
    let mut report = ReplayReport::default();
    for row in rows {
        if !row.enabled {
            report.skipped += 1;
            continue;
        }
        let pair = match row.cred_id.as_deref() {
            None => None,
            Some(id) => {
                let Some(cred) = creds.iter().find(|cred| cred.id == id) else {
                    let reason = format!("这一行挂的凭据 {id} 已经不在了");
                    let _ = mark_failed(conn, row, &reason);
                    report.failed.push((row.alias.clone(), reason));
                    continue;
                };
                match credentials::decode_keys_for_conn(&cred.keys_enc, conn) {
                    Ok(keys) => Some((cred, keys)),
                    Err(_) => {
                        let reason = "凭据解不开（换了机器或数据目录密钥），需要重填".to_string();
                        let _ = mark_failed(conn, row, &reason);
                        report.failed.push((row.alias.clone(), reason));
                        continue;
                    }
                }
            }
        };
        match attach_mount::mount_row(
            DATA_OBJECTS_OWNER,
            LABEL,
            row,
            pair.as_ref().map(|(cred, keys)| (*cred, keys)),
        ) {
            Ok(alias) => {
                let print = fingerprint(row, pair.as_ref().map(|(cred, _)| *cred));
                let _ = mount_state::mark_mounted(conn, OwnerKind::Attach, &row.id, &print);
                report.mounted.push(alias);
            }
            Err(reason) => {
                let _ = mark_failed(conn, row, &reason);
                report.failed.push((row.alias.clone(), reason));
            }
        }
    }
    Ok(report)
}

fn mark_failed(
    conn: &rusqlite::Connection,
    row: &AttachSourceRow,
    reason: &str,
) -> Result<(), shared::error::CoreError> {
    mount_state::mark_failed(conn, OwnerKind::Attach, &row.id, reason)
}

/// 取某条凭据解开的身份键（给 UI 复用：挂之前先拿口令）。
///
/// 必须传凭据所在的项目库连接：项目 DEK 优先、旧全局钥回退。
pub fn keys_of(
    conn: &rusqlite::Connection,
    cred: &CredentialRow,
) -> Result<SecretKeys, String> {
    credentials::decode_keys_for_conn(&cred.keys_enc, conn)
        .map_err(|_| "凭据解不开（换过机器 / 换过数据目录的密钥），需要重填".to_string())
}
