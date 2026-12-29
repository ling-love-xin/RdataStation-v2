//! 从旧数据根（旧 `RDS_HOME/data`）导入**迁移解密钥**（设计稿 §7）。
//!
//! 边界（刻意不做的事）：
//! - 只把旧钥作为迁移/预检的**解密尝试钥**返回，不覆盖目标项目的 `project.key`，
//!   也不把旧 `encryption-salt` / `machine-id` 拷进项目目录；
//! - 不持久化旧主密码：`master_password` 只在本次调用内用于 Argon2 派生，函数返回即丢弃；
//! - 旧根来自别的机器 / Windows 账户时，OS(DPAPI) 档无法解开，只记一条 note，不致命；
//!   machine / legacy 档只依赖 `salt` + `machine-id` 文件，同机拷目录或备份恢复即可用。
//!
//! 返回的钥集可直接与 `project_vault::decryption_keys(root)` 拼接后交给
//! `crypto::decrypt_password_with_keys` 做审计或逐行迁移。

use std::path::{Path, PathBuf};

use crate::crypto;
use crate::error::{CommonError, CoreError};
use crate::vault_source;

/// 一个旧数据根解析出的迁移钥集与跳过原因。
#[derive(Debug, Clone)]
pub struct ImportedRootKeys {
    /// 实际识别为 `data/` 的目录（入参可能是 `RDS_HOME`，自动下钻 `data/`）。
    pub data_dir: PathBuf,
    /// 去重后的可用解密钥（machine / legacy / os / master，按发现顺序）。
    pub keys: Vec<[u8; 32]>,
    /// 非致命的跳过 / 缺失说明（不含任何口令或明文），供 UI 汇总。
    pub notes: Vec<String>,
}

fn internal(message: String) -> CoreError {
    CoreError::common(CommonError::Internal(message))
}

fn looks_like_data_dir(dir: &Path) -> bool {
    dir.is_dir()
        && [
            "encryption-salt",
            "machine-id",
            "vault-os-key",
            "vault-master-key",
        ]
        .iter()
        .any(|name| dir.join(name).is_file())
}

/// 把用户选择的目录归一为真正含密钥文件的 `data/` 目录。
///
/// 兼容两种选择：直接选 `.../RDS_HOME/data`，或选 `.../RDS_HOME`（自动下钻 `data/`）。
pub fn resolve_data_dir(input: &Path) -> Result<PathBuf, CoreError> {
    if looks_like_data_dir(input) {
        return Ok(input.to_path_buf());
    }
    let nested = input.join("data");
    if looks_like_data_dir(&nested) {
        return Ok(nested);
    }
    Err(internal(format!(
        "所选目录不是有效的旧数据根：{} 及其 data/ 子目录都没有 encryption-salt / \
         machine-id / vault 密钥文件。请选择旧版本的 data 目录（或其上级 RDS_HOME）。",
        input.display()
    )))
}

fn push_unique(keys: &mut Vec<[u8; 32]>, key: [u8; 32]) {
    if !keys.contains(&key) {
        keys.push(key);
    }
}

/// 从旧数据根导入全部可派生的解密钥。
///
/// - `input` 可以是 `data/` 本身或其上级 `RDS_HOME`（见 [`resolve_data_dir`]）；
/// - `master_password` 仅在旧根含主密码档时使用；没传则跳过该档并在 `notes` 说明；
/// - 单个档位缺失 / 不可解不影响其他档位，只有目录完全无法识别才返回 `Err`。
pub fn import_keys(
    input: &Path,
    master_password: Option<&str>,
) -> Result<ImportedRootKeys, CoreError> {
    let data_dir = resolve_data_dir(input)?;
    let mut keys: Vec<[u8; 32]> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    // 机器标识：优先旧目录里的 machine-id；缺失时退回本机兜底标识
    // （很老的版本可能没落该文件，当时解密用的就是主机名:用户:家目录）。
    let machine_id = std::fs::read_to_string(data_dir.join("machine-id"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let machine_id = match machine_id {
        Some(id) => id,
        None => {
            notes.push(
                "旧数据根缺少 machine-id，已按当前机器的兜底标识尝试旧固定盐档；\
                 若仍解不开，说明旧库是在另一台机器/另一个用户下生成的。"
                    .to_string(),
            );
            crypto::fallback_machine_id()
        }
    };

    // machine 档：需要安装盐。
    match std::fs::read(data_dir.join("encryption-salt")) {
        Ok(salt) if salt.len() >= 32 => {
            push_unique(
                &mut keys,
                crypto::machine_key_from_parts(&salt, &machine_id),
            );
        }
        Ok(salt) => {
            notes.push(format!(
                "encryption-salt 长度异常（{} 字节，期望至少 32），跳过机器绑定档。",
                salt.len()
            ));
        }
        Err(_) => {
            notes.push(
                "旧数据根缺少 encryption-salt，跳过机器绑定档（旧固定盐档仍会尝试）。".to_string(),
            );
        }
    }

    // 旧固定盐兼容档：只依赖机器标识。
    push_unique(&mut keys, crypto::legacy_key_for_machine_id(&machine_id));

    // OS(DPAPI) 档：同机同账户才能由系统解密。
    let os_file = data_dir.join("vault-os-key");
    if os_file.is_file() {
        match vault_source::os_key_from_file(&os_file) {
            Ok(Some(key)) => push_unique(&mut keys, key),
            Ok(None) => {}
            Err(e) => notes.push(format!(
                "系统凭据档（vault-os-key）未能导入：{e}。通常因为旧数据根来自另一台机器或另一个 Windows 用户。"
            )),
        }
    }

    // 主密码档：需要用户在内存中提供旧主密码。
    let master_file = data_dir.join("vault-master-key");
    if master_file.is_file() {
        match master_password {
            Some(password) if !password.is_empty() => {
                match vault_source::master_dek_from_file(&master_file, password) {
                    Ok(key) => push_unique(&mut keys, key),
                    Err(e) => notes.push(format!("主密码档未解出：{e}。")),
                }
            }
            _ => notes.push(
                "旧数据根含主密码档（vault-master-key），但本次未提供旧主密码，已跳过该档。"
                    .to_string(),
            ),
        }
    }

    if keys.is_empty() {
        notes.push(
            "未能从旧数据根派生出任何可用钥匙：请确认选择的是加密这些凭据时所用的 data 目录。"
                .to_string(),
        );
    }

    Ok(ImportedRootKeys {
        data_dir,
        keys,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "rds-import-root-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("mkdir");
        p
    }

    fn write_file(dir: &Path, name: &str, bytes: &[u8]) {
        std::fs::write(dir.join(name), bytes).expect("write");
    }

    #[test]
    fn imports_machine_and_legacy_keys_from_data_dir() {
        let root = temp_dir("direct");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let salt = [5u8; 32];
        write_file(&data, "encryption-salt", &salt);
        write_file(&data, "machine-id", b"mid-import-1");

        let imported = import_keys(&data, None).expect("直接选 data 目录");
        assert_eq!(imported.data_dir, data);

        let machine_ct = crypto::encrypt_password_with_key(
            &crypto::machine_key_from_parts(&salt, "mid-import-1"),
            "machine-pw",
        )
        .unwrap();
        assert_eq!(
            crypto::decrypt_password_with_keys(&imported.keys, &machine_ct).unwrap(),
            "machine-pw"
        );

        let legacy_ct = crypto::encrypt_password_with_key(
            &crypto::legacy_key_for_machine_id("mid-import-1"),
            "legacy-pw",
        )
        .unwrap();
        assert_eq!(
            crypto::decrypt_password_with_keys(&imported.keys, &legacy_ct).unwrap(),
            "legacy-pw"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn accepts_rds_home_and_drills_into_data() {
        let root = temp_dir("home");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        write_file(&data, "machine-id", b"mid-home");

        let imported = import_keys(&root, None).expect("选 RDS_HOME 也应识别");
        assert_eq!(imported.data_dir, data);
        assert!(
            imported
                .keys
                .contains(&crypto::legacy_key_for_machine_id("mid-home"))
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_salt_still_derives_legacy_with_note() {
        let root = temp_dir("nosalt");
        write_file(&root, "machine-id", b"mid-only");

        let imported = import_keys(&root, None).expect("仅有 machine-id 也算 data 根");
        assert!(
            imported
                .keys
                .contains(&crypto::legacy_key_for_machine_id("mid-only"))
        );
        assert!(
            imported.notes.iter().any(|n| n.contains("encryption-salt")),
            "应提示跳过机器档：{:?}",
            imported.notes
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unrelated_directory_is_error_not_empty_silence() {
        let root = temp_dir("empty");
        let err = import_keys(&root, None).expect_err("无任何密钥文件必须报错");
        assert!(err.to_string().contains("不是有效的旧数据根"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
