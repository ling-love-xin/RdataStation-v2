//! 扩展留痕的**读取端**（`extension_operations`，迁移 031）
//!
//! 写入端早就有了，只是没人读：
//! - 装 / 重装 / 建连 LOAD → [`super::record_best_effort`]（`install` / `load`）
//! - 校验 → `verify.rs`（`verify`，指纹不符记 `fail`）
//! - 认领 / 移出 → `reconcile.rs`（`import` / `remove`）
//!
//! 但界面上一直没有「什么时候、被谁、改成了什么」——`list_operations` 只被测试用过。
//! 本模块把这张表投影成界面直接可渲染的形状，并给「项目策略被改写」补上留痕
//! （`policy_on` / `policy_off`：此前开关动了策略文件，表里一行都没有）。
//!
//! ## 为什么不新建通道
//!
//! `app_logs`（`audit.conn` / `audit.sql`）记的是**运行期事件流**，按 90 天滚动、
//! 会被日志级别与保留策略左右；`extension_operations` 记的是**状态变更终态**，
//! 与 `duckdb_extensions` 同库同迁移、跟着扩展登记走。两种问题两种表，不混。

use std::path::Path;

use crate::persistence::extension_store::{
    ExtensionOperation, ExtensionOperationFilter, list_operations, record_operation, table_exists,
};

/// 一条可展示的留痕（只留界面用得上的字段）
///
/// `before_json` / `after_json` 不在这里：那是给将来「差异视图」的，当前界面上
/// 展示两个 JSON 串只会挤掉真正要看的「动作 + 结果 + 原因」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionActivity {
    /// 落库时间（`CURRENT_TIMESTAMP`，UTC，`YYYY-MM-DD HH:MM:SS`）
    pub at: String,
    /// `install` / `load` / `verify` / `import` / `remove` / `forget` / `missing` / `policy_on` / `policy_off`
    ///
    /// `missing` 只是取值表预留（全仓没有写入点）；`forget` 是「只删登记行、不动磁盘」的注销。
    pub action: String,
    /// `ui` / `runtime` / `migration` / `cli`
    pub actor: String,
    /// `ok` / `fail`
    pub result: String,
    /// 失败原因或动作说明（成功也可能带，如认领的「原先没有登记」）
    pub reason: Option<String>,
}

impl ExtensionActivity {
    pub fn is_failure(&self) -> bool {
        self.result == "fail"
    }
}

/// 读某个扩展最近的留痕（时间倒序，最多 `limit` 条）
///
/// 名字过滤放在 **Rust 侧**做：老登记行写过别名（`mysql`），SQL 里按真名精确等会漏掉
/// 同一扩展的历史；所以先按 `limit * 8` 多取一些，归一后再筛、再截断。
///
/// 同步实现（`acquire_sync` 自建短命 runtime）：调用方在后台 executor 上跑，
/// 与 `inventory()` 同一口径——`render` 里不许碰它。
pub fn recent_activity(extension: &str, limit: usize) -> Result<Vec<ExtensionActivity>, String> {
    // 上限与 `list_operations` 的 clamp 同量级（它 1..2000），这里收在 200：
    // 界面上的「查看全部」就取 200，再多也不该塞进一条详情栏。
    let limit = limit.clamp(1, 200);
    let fetch = (limit * 8).clamp(8, 2000);
    let Some(db) = crate::migration::get_global_db_manager() else {
        return Err("global.db 未初始化（宿主启动流程未完成）".to_string());
    };
    let pool = db.sqlite_pool();
    let conn = pool.acquire_sync().map_err(|error| error.to_string())?;
    let conn_ref = conn.inner().map_err(|error| error.to_string())?;
    if !table_exists(conn_ref).map_err(|error| error.to_string())? {
        return Err("extension_operations 表不存在（迁移 031 未跑）".to_string());
    }

    let rows = list_operations(
        conn_ref,
        &ExtensionOperationFilter {
            limit: Some(fetch),
            ..Default::default()
        },
    )
    .map_err(|error| error.to_string())?;

    let wanted = rds_store::duckdb_names::canonical(extension);
    Ok(rows
        .into_iter()
        .filter(|row| {
            row.operation
                .extension_name
                .as_deref()
                .map(rds_store::duckdb_names::canonical)
                .as_deref()
                == Some(wanted.as_str())
        })
        .take(limit)
        .map(|row| ExtensionActivity {
            at: row.occurred_at,
            action: row.operation.action,
            actor: row.operation.actor,
            result: row.operation.result,
            reason: row.operation.reason,
        })
        .collect())
}

/// 记一条「项目策略被改写」的留痕（`scope = project`，动作 `policy_on` / `policy_off`）
///
/// **best-effort**：策略文件此时已经写成功了，留痕失败只告警，不能把成功说成失败
/// （与 [`super::record_best_effort`] 同一条口径）。静默同样不行——所以失败要 `warn!`。
///
/// `reason` 记的是被改写的策略文件路径：用户回头问「这个开关改的是哪个文件」时，
/// 这一行直接能答。
pub fn record_policy_change(project_root: &Path, extension: &str, allowed: bool) {
    let op = policy_operation(project_root, extension, allowed);
    if let Err(error) = write_operation(&op) {
        tracing::warn!(
            extension = %extension,
            %error,
            "策略改写留痕失败（策略本身已写入）"
        );
    }
}

/// 同步落一行「动作」留痕（**无 tokio 上下文时的降级路径**）
///
/// 为什么需要它：`record_best_effort` 走 `tokio::spawn`，而「能力扩展」窗口的安装 / 重装
/// 跑在 gpui 的 background executor 上（没有 tokio 上下文）——那条 spawn 在那里会直接跳过，
/// 结果就是「用户点了安装，留痕里什么都没有」。
///
/// 这里只写 `extension_operations`（历史），**不写** `duckdb_extensions`（终态 + 慢指纹）：
/// 终态那半张表要读文件算 sha256、还要沿用「长度没变就不重算」的判定，同步复制一份必然漂移。
/// 下一次 LOAD / 校验会把终态补齐；而「用户点过什么」只有这一行能记，不能因为无 tokio 就丢。
pub fn record_action_best_effort(
    actor: &str,
    action: &str,
    extension: &str,
    kernel_version: &str,
    platform: &str,
    reason: Option<&str>,
) {
    let op = match reason {
        Some(reason) => ExtensionOperation::fail(actor, action, reason),
        None => ExtensionOperation::ok(actor, action),
    }
    .extension(extension)
    .build(kernel_version, platform);
    if let Err(error) = write_operation(&op) {
        tracing::warn!(
            %extension,
            %error,
            "扩展动作留痕失败（动作本身已完成）"
        );
    }
}

/// 策略留痕的行形状（纯函数，便于单测断言口径）
fn policy_operation(project_root: &Path, extension: &str, allowed: bool) -> ExtensionOperation {
    let mut op = ExtensionOperation::ok("ui", if allowed { "policy_on" } else { "policy_off" })
        .extension(extension);
    op.scope = "project".to_string();
    op.project_id = Some(project_root.to_string_lossy().to_string());
    op.reason = Some(
        paths::ProjectPaths::new(project_root)
            .engine_extensions_policy()
            .display()
            .to_string(),
    );
    op
}

/// 同步写一条留痕（策略写入路径没有 tokio 上下文，所以走 `acquire_sync`）
fn write_operation(op: &ExtensionOperation) -> Result<(), String> {
    let Some(db) = crate::migration::get_global_db_manager() else {
        return Err("global.db 未初始化（宿主启动流程未完成）".to_string());
    };
    let pool = db.sqlite_pool();
    let conn = pool.acquire_sync().map_err(|error| error.to_string())?;
    let conn_ref = conn.inner().map_err(|error| error.to_string())?;
    if !table_exists(conn_ref).map_err(|error| error.to_string())? {
        return Err("extension_operations 表不存在（迁移 031 未跑）".to_string());
    }
    record_operation(conn_ref, op)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_flag_follows_the_stored_result() {
        let ok = ExtensionActivity {
            at: "2026-12-19 03:04:05".into(),
            action: "install".into(),
            actor: "ui".into(),
            result: "ok".into(),
            reason: None,
        };
        assert!(!ok.is_failure());
        let fail = ExtensionActivity {
            result: "fail".into(),
            reason: Some("读文件失败".into()),
            ..ok
        };
        assert!(fail.is_failure());
    }

    /// 策略留痕的形状：项目作用域 + 动作随 allowed 变 + reason 是策略文件路径
    #[test]
    fn policy_operation_names_the_project_and_the_file() {
        let root = Path::new("D:/work/demo");
        let on = policy_operation(root, "postgres_scanner", true);
        assert_eq!(on.scope, "project");
        assert_eq!(on.actor, "ui");
        assert_eq!(on.action, "policy_on");
        assert_eq!(on.result, "ok");
        assert_eq!(on.extension_name.as_deref(), Some("postgres_scanner"));
        assert!(
            on.reason
                .as_deref()
                .unwrap_or_default()
                .ends_with("engine_extensions.policy"),
            "reason 要指出改的是哪份策略文件"
        );
        assert!(
            on.project_id
                .as_deref()
                .unwrap_or_default()
                .contains("demo"),
            "project_id 要能落到具体项目"
        );

        let off = policy_operation(root, "postgres_scanner", false);
        assert_eq!(off.action, "policy_off", "关掉与打开必须是两条不同的动作");
    }
}
