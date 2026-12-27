//! 连接级审计事件（C6b）：建立 / 重连 / 关闭 / 重连耗尽。
//!
//! 与 `audit.sql` **同一通道**（全局库 `app_logs`，`store::logging::LogStore`），
//! target 固定 [`AUDIT_CONN_TARGET`]：审计与运行日志共用留存/清理策略，不另建表。
//!
//! 与 `audit.sql` 的分工：
//! - `audit.sql` 记"语句"（放行 / 拦截，见 `policy_guard::AuditToggles`）；
//! - 本模块记"连接本身"（谁的连接在什么时候建立/重建/断开/重建失败）。
//!
//! 写入口径与 `policy_guard` 一致：fire-and-forget（spawn 一个任务），
//! 无 runtime / 无 log_store 时**静默**——审计库不可用不该让建连失败。
//!
//! 事件里**不出现任何凭据**：只有 `conn_id` / 事件名 / 驱动 id / 重试次数 /
//! 凭据**来源**（`ref` / `inline` / `none`，是分类词不是值）。

use crate::driver::registry::DriverConnectionConfig;
use crate::services::policy_guard::AuditToggles;
use rds_store::logging::record::{LogLevel, LogRecord};

/// 连接级审计的 target。
pub const AUDIT_CONN_TARGET: &str = "audit.conn";

/// 这条连接的口令**从哪来**——只记来源，不记值。
///
/// 为什么要记：插件驱动能不能只拿引用（`kss://auth/...`）而不是明文，
/// 事后只能靠审计回答"这条连接当时送的是明文还是引用"。没有这个字段，
/// 引用制改造上线与否在日志里完全看不出来（`opened` 与 `reopened` 长得一样）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    /// 引用制：配置里带 `auth_ref`，口令由插件用 `host.secret.resolve` 换。
    Reference,
    /// 明文：口令在配置里（password 字段或 URL userinfo）。
    Inline,
    /// 没有口令（无认证 / 证书认证 / 只读文件型数据源）。
    None,
}

impl CredentialSource {
    /// 稳定分类词（进 `fields.cred` 与 describe 末段）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reference => "ref",
            Self::Inline => "inline",
            Self::None => "none",
        }
    }

    /// 从驱动配置判来源。**先看引用再看明文**：引用制配置里可能残留明文
    /// （迁移期双轨），此时真正生效的是引用（见 `factory::strip_inline_credentials`），
    /// 审计必须按生效的那条记，否则会把"已迁移"误报成"还在送明文"。
    pub fn of_config(config: &DriverConnectionConfig) -> Self {
        if config
            .auth_ref
            .as_deref()
            .is_some_and(|r| !r.trim().is_empty())
        {
            return Self::Reference;
        }
        let url_has_secret = config
            .url_override
            .as_deref()
            .is_some_and(connection::url::url_has_plaintext_password);
        if config.password.is_some() || url_has_secret {
            Self::Inline
        } else {
            Self::None
        }
    }
}

/// 连接生命周期事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionAuditEvent {
    /// 首次建立（由上层注册连接时留痕；引擎内部不区分首建与重建）。
    Opened { credential: CredentialSource },
    /// 重连成功（`attempts` = 最终成功的那次尝试序号，从 1 起）。
    Reopened { attempts: u32, driver: String },
    /// 连接被显式关闭。
    Closed,
    /// 重连全部尝试失败（连接此刻不可用）。
    ConnectFailed { attempts: u32, driver: String },
}

impl ConnectionAuditEvent {
    /// 稳定事件名（写进 `fields.event`，也是 describe 的第一段）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Opened { .. } => "opened",
            Self::Reopened { .. } => "reopened",
            Self::Closed => "closed",
            Self::ConnectFailed { .. } => "connect_failed",
        }
    }

    /// 人读描述。**键序稳定**（`event=… attempts=… driver=… cred=…`），便于日志检索。
    pub fn describe(&self) -> String {
        match self {
            Self::Opened { credential } => {
                format!("event=opened cred={}", credential.as_str())
            }
            Self::Closed => format!("event={}", self.name()),
            Self::Reopened { attempts, driver } => {
                format!("event=reopened attempts={attempts} driver={driver}")
            }
            Self::ConnectFailed { attempts, driver } => {
                format!("event=connect_failed attempts={attempts} driver={driver}")
            }
        }
    }

    /// 只有"重连耗尽"是告警级别（连接已不可用）；其余是 Info。
    pub fn is_warning(&self) -> bool {
        matches!(self, Self::ConnectFailed { .. })
    }

    /// 该事件在当前开关下是否要写。
    ///
    /// 归属 `operation_record`（连接事件档），与 `sql_log` 无关——
    /// 关掉 SQL 日志不该让"连接断了"这件事消失。
    pub fn should_write(&self, toggles: AuditToggles) -> bool {
        toggles.writes_event()
    }

    /// fire-and-forget 写入。无 runtime / 无 log_store / 写失败都只静默或 warn。
    pub fn emit(&self, conn_id: &str) {
        let Some(log_store) = rds_store::logging::get_log_store() else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let record = build_conn_audit_record(conn_id, self);
        handle.spawn(async move {
            if let Err(e) = log_store.flush_records(&[record]).await {
                tracing::warn!(error = %e, "连接审计写入失败");
            }
        });
    }
}

/// 构造一条连接审计记录（纯函数，便于单测断言口径）。
pub fn build_conn_audit_record(conn_id: &str, event: &ConnectionAuditEvent) -> LogRecord {
    let level = if event.is_warning() {
        LogLevel::Warn
    } else {
        LogLevel::Info
    };
    let mut fields = serde_json::Map::new();
    fields.insert(
        "conn".into(),
        serde_json::Value::String(conn_id.to_string()),
    );
    fields.insert(
        "event".into(),
        serde_json::Value::String(event.name().to_string()),
    );
    match event {
        ConnectionAuditEvent::Reopened { attempts, driver }
        | ConnectionAuditEvent::ConnectFailed { attempts, driver } => {
            fields.insert("attempts".into(), serde_json::Value::from(*attempts));
            fields.insert("driver".into(), serde_json::Value::String(driver.clone()));
        }
        ConnectionAuditEvent::Opened { credential } => {
            fields.insert(
                "cred".into(),
                serde_json::Value::String(credential.as_str().to_string()),
            );
        }
        ConnectionAuditEvent::Closed => {}
    }
    LogRecord {
        id: 0,
        timestamp: chrono::Utc::now().to_rfc3339(),
        level,
        target: AUDIT_CONN_TARGET.to_string(),
        message: format!("[{}] {}", conn_id, event.describe()),
        fields: Some(serde_json::Value::Object(fields).to_string()),
        file: None,
        line: None,
        session_id: rds_store::logging::session_id(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields_of(conn_id: &str, event: &ConnectionAuditEvent) -> serde_json::Value {
        let rec = build_conn_audit_record(conn_id, event);
        serde_json::from_str(rec.fields.as_deref().unwrap()).unwrap()
    }

    #[test]
    fn event_names_are_stable() {
        assert_eq!(
            ConnectionAuditEvent::Opened {
                credential: CredentialSource::Inline
            }
            .name(),
            "opened"
        );
        assert_eq!(ConnectionAuditEvent::Closed.name(), "closed");
        assert_eq!(
            ConnectionAuditEvent::Reopened {
                attempts: 2,
                driver: "postgres_native".into()
            }
            .name(),
            "reopened"
        );
        assert_eq!(
            ConnectionAuditEvent::ConnectFailed {
                attempts: 4,
                driver: "mysql_native".into()
            }
            .name(),
            "connect_failed"
        );
    }

    #[test]
    fn describe_keeps_key_order() {
        assert_eq!(
            ConnectionAuditEvent::Opened {
                credential: CredentialSource::Reference
            }
            .describe(),
            "event=opened cred=ref"
        );
        assert_eq!(ConnectionAuditEvent::Closed.describe(), "event=closed");
        assert_eq!(
            ConnectionAuditEvent::Reopened {
                attempts: 2,
                driver: "postgres_native".into()
            }
            .describe(),
            "event=reopened attempts=2 driver=postgres_native"
        );
        assert_eq!(
            ConnectionAuditEvent::ConnectFailed {
                attempts: 4,
                driver: "mysql_native".into()
            }
            .describe(),
            "event=connect_failed attempts=4 driver=mysql_native"
        );
    }

    #[test]
    fn only_reconnect_exhaustion_is_a_warning() {
        assert!(
            !ConnectionAuditEvent::Opened {
                credential: CredentialSource::Inline
            }
            .is_warning()
        );
        assert!(!ConnectionAuditEvent::Closed.is_warning());
        assert!(
            !ConnectionAuditEvent::Reopened {
                attempts: 1,
                driver: "d".into()
            }
            .is_warning()
        );
        assert!(
            ConnectionAuditEvent::ConnectFailed {
                attempts: 4,
                driver: "d".into()
            }
            .is_warning()
        );
    }

    #[test]
    fn record_shape_is_audit_conn_with_no_credentials() {
        let rec = build_conn_audit_record(
            "P_conn_abc",
            &ConnectionAuditEvent::Reopened {
                attempts: 2,
                driver: "postgres_native".into(),
            },
        );
        assert_eq!(rec.target, AUDIT_CONN_TARGET);
        assert_eq!(rec.level, LogLevel::Info);
        assert!(rec.message.contains("P_conn_abc"));
        let fields = fields_of(
            "P_conn_abc",
            &ConnectionAuditEvent::Reopened {
                attempts: 2,
                driver: "postgres_native".into(),
            },
        );
        assert_eq!(fields["conn"], "P_conn_abc");
        assert_eq!(fields["event"], "reopened");
        assert_eq!(fields["attempts"], 2);
        assert_eq!(fields["driver"], "postgres_native");
        // 见证：字段集合里没有密码/口令/凭据键。
        let raw = rec.fields.unwrap_or_default();
        for bad in ["password", "passwd", "passphrase", "secret", "credential"] {
            assert!(!raw.contains(bad), "审计记录不应含 {bad}: {raw}");
        }
    }

    #[test]
    fn failed_reconnect_is_warn_and_carries_attempts() {
        let rec = build_conn_audit_record(
            "G_conn_x",
            &ConnectionAuditEvent::ConnectFailed {
                attempts: 4,
                driver: "mysql_native".into(),
            },
        );
        assert_eq!(rec.level, LogLevel::Warn);
        let fields = fields_of(
            "G_conn_x",
            &ConnectionAuditEvent::ConnectFailed {
                attempts: 4,
                driver: "mysql_native".into(),
            },
        );
        assert_eq!(fields["attempts"], 4);
    }

    #[test]
    fn event_door_is_the_operation_record_tier() {
        let on = AuditToggles::legacy(true);
        let only_sql = AuditToggles {
            operation_record: false,
            sql_log: true,
            sensitive_table_alert: false,
        };
        assert!(ConnectionAuditEvent::Closed.should_write(on));
        assert!(
            !ConnectionAuditEvent::Closed.should_write(only_sql),
            "连接事件归 operation_record，不由 sql_log 决定"
        );
    }

    #[test]
    fn opened_carries_credential_source_without_any_value() {
        let rec = build_conn_audit_record(
            "P_opened",
            &ConnectionAuditEvent::Opened {
                credential: CredentialSource::Reference,
            },
        );
        let fields = fields_of(
            "P_opened",
            &ConnectionAuditEvent::Opened {
                credential: CredentialSource::Reference,
            },
        );
        assert_eq!(fields["event"], "opened");
        assert_eq!(fields["cred"], "ref");
        assert!(rec.message.contains("cred=ref"));
        // 只记分类词：字段串里不该出现任何 `kss://` 引用本体或口令形态。
        let raw = rec.fields.unwrap_or_default();
        assert!(!raw.contains("kss://"), "审计只记来源，不记引用本体: {raw}");
        assert!(!raw.contains("password"), "审计不该带口令: {raw}");
    }

    #[test]
    fn credential_source_reference_wins_over_residual_plaintext() {
        let mut config = crate::driver::registry::DriverConnectionConfig::new("postgres_native");
        config.password = Some("still-here".into());
        config.auth_ref = Some("kss://auth/A1/password".into());
        assert_eq!(
            CredentialSource::of_config(&config),
            CredentialSource::Reference,
            "迁移期双轨：生效的是引用，不能报成 inline"
        );

        config.auth_ref = Some("   ".into());
        assert_eq!(
            CredentialSource::of_config(&config),
            CredentialSource::Inline,
            "空白引用不算引用"
        );

        config.password = None;
        config.url_override = Some("postgres://u:s3cret@h:5432/db".into());
        assert_eq!(
            CredentialSource::of_config(&config),
            CredentialSource::Inline
        );

        config.url_override = Some("postgres://h:5432/db".into());
        assert_eq!(
            CredentialSource::of_config(&config),
            CredentialSource::None,
            "无口令 = none（证书认证 / 文件型数据源）"
        );
    }
}
