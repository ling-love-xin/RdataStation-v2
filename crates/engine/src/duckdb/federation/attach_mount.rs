//! 按登记行挂载：临时 secret + `ATTACH`，一条路走完（S4/S5 的真实接线点）。
//!
//! 与旧「连接 → 加速/联邦」那条路的分工：
//! - 旧路从**连接记录**拿 host / 口令，自己拼 ATTACH（`accel::ensure_on_instance_as`）；
//! - 这条路从**登记行 + 凭据**拿（`attach_before` 原文 + `secret` 里的身份键），
//!   凭据只以**临时** secret 出现在会话里，`DETACH` 之后跟着 `DROP`。
//!
//! 会话 owner 由调用方给（数据面板 = `data_objects`）：登记表的源要和面板看到的是同一个
//! catalog，不能各自挂一份。

use rds_store::persistence::attach_sources::AttachSourceRow;
use rds_store::persistence::credentials::{CredentialRow, SecretKeys};

use super::attachment::{self, AttachSpec};
use crate::duckdb::secret_runtime::SecretRuntime;

/// 数据面板那条会话的 owner：登记表挂的 catalog 必须和面板看到的是同一份。
pub const DATA_OBJECTS_OWNER: &str = "data_objects";

/// 在 `owner` 会话里挂上一条登记行，返回实际挂上的别名。
///
/// - `cred`：数据库凭据（`None` = 不用 secret，直接用原文 / 内置默认）；
/// - 先 `DETACH` 再 `ATTACH`：同一别名重挂是常态（改了参数点「挂载」）；
/// - 失败把**生成的那句 SQL** 一起带回来——用户要能看见"到底是哪句没成"。
pub fn mount_row(
    owner: &str,
    label: &str,
    row: &AttachSourceRow,
    cred: Option<(&CredentialRow, &SecretKeys)>,
) -> Result<String, String> {
    let instance = crate::duckdb::instance::instance()?;
    let session = instance.ensure_session(owner, label)?;
    let spec_input = cred.map(|(cred, keys)| {
        (
            cred.secret_name(),
            keys.fields.get("password").cloned().filter(|p| !p.is_empty()),
        )
    });
    let spec = AttachSpec::from_row(row, spec_input)?;
    let alias = spec.alias.clone();
    session.with_connection(|conn| {
        // 会话一建出来就先上护栏：这条连接不允许落持久 secret
        let _ = SecretRuntime::harden(conn);
        if let Some((cred, keys)) = cred {
            SecretRuntime::shared()
                .acquire(conn, cred, keys)
                .map_err(|error| format!("建临时 secret 失败：{error:?}"))?;
        }
        // 没挂过时 `DETACH` 会报 does not exist——那不是错误
        let _ = conn.execute_batch(&attachment::detach_sql(&alias));
        let sql = attachment::build(&spec)?;
        conn.execute_batch(&sql)
            .map_err(|error| format!("ATTACH 失败：{error}｜执行的 SQL：{sql}"))?;
        Ok(())
    })?;
    Ok(alias)
}

/// 卸下一条（`DETACH` + 归还 secret）。没挂过不算错误。
pub fn unmount_row(owner: &str, alias: &str, cred: Option<&CredentialRow>) -> Result<(), String> {
    let instance = crate::duckdb::instance::instance()?;
    let Some(session) = instance.session_for_owner(owner) else {
        return Ok(()); // 会话还没建过 = 本来就没挂
    };
    session.with_connection(|conn| {
        let text = conn
            .execute_batch(&attachment::detach_sql(alias))
            .err()
            .map(|error| error.to_string());
        if let Some(text) = text
            && !text.contains("does not exist")
        {
            return Err(format!("卸下 {alias} 失败：{text}"));
        }
        if let Some(cred) = cred {
            let _ = SecretRuntime::shared().release(conn, &cred.id);
        }
        Ok(())
    })
}
