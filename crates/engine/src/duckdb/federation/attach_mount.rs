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

/// 按**连接 id** 挂一条登记行（加速档等"从连接找源"的入口共用）。
///
/// 与 [`mount_row`] 只差找行与两件随行动作：
/// - 连接 id → `analysis_attach_sources.conn_id`；**缺行就是登记没跟上**（加速档有值 ⇒ 必须有
///   这一行），明确报错，不在这里临时造一行（造行是 `registration::ensure_conn_registered` 的事）；
/// - 行没启用时顺手启用（调用方已经从这条连接要求执行），成败写回 `analysis_mount_state`。
///
/// 参数只来自登记行 + 凭据：连接记录里的 host / 口令**不参与**，否则同一别名会有两套参数。
pub fn mount_connection(owner: &str, label: &str, conn_id: &str) -> Result<String, String> {
    use crate::persistence::{attach_sources, credentials, mount_state};

    let root = crate::persistence::analysis_sources::current_project_root()
        .ok_or_else(|| "加速档要读项目登记表：先打开项目再跑".to_string())?;
    let db = crate::persistence::analysis_sources::open_in_project(&root)
        .map_err(|error| format!("项目登记库打不开：{error}"))?;
    let row = attach_sources::find_by_conn(&db, conn_id)
        .map_err(|error| format!("读源登记失败：{error}"))?
        .ok_or_else(|| {
            format!(
                "连接 {conn_id} 标了加速档，但源登记表里没有它这一行：\
                 到数据对象面板的「源」补一行（别名默认用连接 id）"
            )
        })?;
    if !row.enabled {
        attach_sources::set_enabled(&db, &row.id, true)
            .map_err(|error| format!("启用源登记失败：{error}"))?;
    }

    // `cred_id` 空 = 连接串自带全部参数；有值就必须能在凭据表里解出来
    let cred = match row
        .cred_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        None => None,
        Some(cred_id) => {
            let found = credentials::find(&db, cred_id)
                .map_err(|error| format!("读凭据失败：{error}"))?
                .ok_or_else(|| {
                    format!(
                        "源 {} 指向的凭据 {cred_id} 已经不在凭据表里：到设置 → 秘密里修一下",
                        row.alias
                    )
                })?;
            let keys = credentials::decode_keys_for_conn(&found.keys_enc, &db)
                .map_err(|error| format!("凭据解不开：{error}"))?;
            Some((found, keys))
        }
    };
    let pair = cred.as_ref().map(|(row, keys)| (row, keys));

    match mount_row(owner, label, &row, pair) {
        Ok(alias) => {
            // 挂上了就记下来：面板图标三态（亮 / 暗 / 红）靠这一格立刻反映
            let print = super::replay::fingerprint(&row, pair.map(|(cred, _)| cred));
            let _ = mount_state::mark_mounted(
                &db,
                mount_state::OwnerKind::Attach,
                &row.id,
                &print,
            );
            Ok(alias)
        }
        Err(reason) => {
            let _ = mount_state::mark_failed(
                &db,
                mount_state::OwnerKind::Attach,
                &row.id,
                &reason,
            );
            Err(reason)
        }
    }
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
