//! 项目级凭据钥匙（A 方案：每项目一把自包含随机 DEK，不做主密码封装）。
//!
//! 设计与威胁模型见 `docs/architecture/security/project-scoped-vault.md`：
//!
//! - 钥匙文件：`<项目根>/.RSmeta/secrets/project.key`（32 字节裸随机），路径唯一来源
//!   是 [`paths::ProjectPaths::project_key`]。
//! - 解密只读：[`read_project_key`] 缺失返回 `None` 且**绝不补建**；文件损坏返回 `Err`，
//!   [`ensure_project_key`] 也**绝不覆盖**损坏文件（覆盖会把尚可从备份恢复的钥匙顶替掉）。
//! - 项目域钥集分层：先试项目 DEK，再试 [`crypto::global_decryption_keys`]
//!   （machine/os/master/legacy）。旧全局钥解开时 [`ProjectPlaintext::used_project_key`]
//!   为 `false`，由各 store 懒重加密为项目钥；本模块不依赖 rusqlite、不直接改业务表。
//! - 全局连接（`global.db`）不属于本模块，仍走 [`crypto::decrypt_password`]。

use std::fs;
use std::path::{Path, PathBuf};

use paths::ProjectPaths;

use crate::crypto;
use crate::{CommonError, CoreError};

/// 项目 DEK 长度（AES-256）。
pub const PROJECT_KEY_LEN: usize = 32;

/// 项目钥匙文件路径（唯一来源是 `ProjectPaths::project_key`）。
fn key_path(root: &Path) -> PathBuf {
    ProjectPaths::new(root).project_key()
}

fn internal(message: String) -> CoreError {
    CoreError::common(CommonError::Internal(message))
}

/// 只读项目钥匙。
///
/// - 文件不存在 → `Ok(None)`，不生成、不落盘；
/// - 存在且恰为 [`PROJECT_KEY_LEN`] 字节 → `Ok(Some(key))`；
/// - 读取失败 / 长度非法 → `Err`（调用方不得把它当成「无钥匙」而覆盖重建）。
pub fn read_project_key(root: &Path) -> Result<Option<[u8; PROJECT_KEY_LEN]>, CoreError> {
    let path = key_path(root);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(internal(format!(
                "读取项目钥匙失败（{}）：{e}",
                path.display()
            )));
        }
    };

    if bytes.len() != PROJECT_KEY_LEN {
        return Err(internal(format!(
            "项目钥匙文件已损坏：{} 长度为 {} 字节，期望 {PROJECT_KEY_LEN} 字节；\
             为避免覆盖可能从备份恢复的旧钥匙，不会自动重建。请恢复原 project.key，\
             或在确认旧密文无法迁移后重新输入各连接密码。",
            path.display(),
            bytes.len()
        )));
    }

    let mut key = [0u8; PROJECT_KEY_LEN];
    key.copy_from_slice(&bytes);
    Ok(Some(key))
}

/// 取项目钥匙；仅在加密 / 迁移写回路径上，文件缺失时生成并原子落盘。
///
/// 已损坏（长度非法 / IO 错误）时直接返回错误，不覆盖。并发首建通过临时文件 +
/// rename 收敛：若 rename 时目标已被另一执行流创建，则读回已有合法钥匙。
pub fn ensure_project_key(root: &Path) -> Result<[u8; PROJECT_KEY_LEN], CoreError> {
    if let Some(existing) = read_project_key(root)? {
        return Ok(existing);
    }

    let path = key_path(root);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| internal(format!("创建项目密钥目录失败（{}）：{e}", dir.display())))?;
    }

    let key = random_key()?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project.key");
    let tmp = path.with_file_name(format!("{file_name}.tmp-{}", std::process::id()));

    if let Err(e) = fs::write(&tmp, key) {
        let _ = fs::remove_file(&tmp);
        return Err(internal(format!(
            "写入项目钥匙临时文件失败（{}）：{e}",
            tmp.display()
        )));
    }

    if let Err(e) = fs::rename(&tmp, &path) {
        // 竞争首建：目标可能已被另一执行流写入。读回合法钥匙即可，并清理自己的临时文件。
        let _ = fs::remove_file(&tmp);
        if let Ok(Some(existing)) = read_project_key(root) {
            return Ok(existing);
        }
        return Err(internal(format!(
            "提交项目钥匙文件失败（{} -> {}）：{e}",
            tmp.display(),
            path.display()
        )));
    }

    Ok(key)
}

fn random_key() -> Result<[u8; PROJECT_KEY_LEN], CoreError> {
    use rand::TryRng;

    let mut key = [0u8; PROJECT_KEY_LEN];
    rand::rngs::SysRng
        .try_fill_bytes(&mut key)
        .map_err(|e| internal(format!("生成项目随机钥匙失败：{e}")))?;
    Ok(key)
}

/// 项目域解密结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPlaintext {
    /// 解密得到的明文（空密文返回空串）。
    pub plaintext: String,
    /// `true` = 由项目 DEK 解开；`false` = 由旧全局钥解开，调用方应懒重加密为项目钥。
    pub used_project_key: bool,
}

/// 用项目 DEK 加密明文（保存连接 / 懒迁移写回）。
///
/// 项目钥匙不存在时会生成；这是写路径，允许 [`ensure_project_key`]。
pub fn encrypt_for_project(root: &Path, plaintext: &str) -> Result<String, CoreError> {
    let key = ensure_project_key(root)?;
    crypto::encrypt_password_with_key(&key, plaintext)
}

/// 项目域解密：先试项目 DEK，再试全局兼容钥集（machine/os/master/legacy）。
///
/// 只读：不生成项目钥匙、不写库。项目钥匙读取损坏时不阻断旧全局钥尝试；
/// 全部钥匙失败时给出项目域的可操作提示，而不是全局盐路径那套解释。
pub fn decrypt_for_project(root: &Path, encrypted: &str) -> Result<ProjectPlaintext, CoreError> {
    let encrypted = encrypted.trim();
    if encrypted.is_empty() {
        // 空密码无需迁移，标记为项目层以免调用方做无意义的重加密写回。
        return Ok(ProjectPlaintext {
            plaintext: String::new(),
            used_project_key: true,
        });
    }

    let project_read = read_project_key(root);
    let project_key = project_read.as_ref().ok().and_then(|k| *k);
    let legacy_keys = crypto::global_decryption_keys();

    match decrypt_with_layers(project_key, &legacy_keys, encrypted) {
        Ok(out) => Ok(out),
        Err(original) => {
            let key_hint = match &project_read {
                Ok(Some(_)) => "项目钥匙与旧全局钥匙均无法解密该条目".to_string(),
                Ok(None) => {
                    "项目钥匙不存在（该项目可能尚未迁移），且旧全局钥匙均无法解密".to_string()
                }
                Err(e) => format!("项目钥匙无法读取（{e}），旧全局钥匙也无法解密该条目"),
            };
            Err(internal(format!(
                "{key_hint}；可重新输入密码，或通过「从旧数据根导入钥匙」指定旧 RDS_HOME/data。\
                 原始错误：{original}"
            )))
        }
    }
}

/// 项目域只读解密钥集：项目 DEK（若存在且合法）在前，随后是全局兼容钥集。
///
/// 不生成钥匙、不写库。项目钥匙损坏时跳过项目层（与 [`decrypt_for_project`] 的容错
/// 一致）；需要把「钥匙损坏」单独报给预检时，调用方应先自行 [`read_project_key`]。
/// 审计 / 批量迁移可在此基础上再追加「从旧数据根导入」的显式钥。
pub fn decryption_keys(root: &Path) -> Vec<[u8; 32]> {
    let mut keys = Vec::new();
    if let Ok(Some(key)) = read_project_key(root) {
        keys.push(key);
    }
    keys.extend(crypto::global_decryption_keys());
    keys
}

/// 纯分层解密：项目钥命中优先，否则尝试旧钥集。
///
/// 抽成不碰文件系统的函数，便于用注入钥匙做确定性单测。
pub(crate) fn decrypt_with_layers(
    project_key: Option<[u8; PROJECT_KEY_LEN]>,
    legacy_keys: &[[u8; 32]],
    encrypted: &str,
) -> Result<ProjectPlaintext, CoreError> {
    let encrypted = encrypted.trim();
    if encrypted.is_empty() {
        return Ok(ProjectPlaintext {
            plaintext: String::new(),
            used_project_key: true,
        });
    }

    // let-chain 形式（edition 2024）：`pk` 在第二条件里被借用，不能写成
    // `if let (Some(pk), Ok(p)) = (project_key, decrypt(&[pk], …))` 的两元元组。
    if let Some(pk) = project_key
        && let Ok(plaintext) = crypto::decrypt_password_with_keys(&[pk], encrypted)
    {
        return Ok(ProjectPlaintext {
            plaintext,
            used_project_key: true,
        });
    }

    match crypto::decrypt_password_with_keys(legacy_keys, encrypted) {
        Ok(plaintext) => Ok(ProjectPlaintext {
            plaintext,
            used_project_key: false,
        }),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个用例独立的临时项目根；测试结束直接删除（编译产物类临时目录，不进回收站）。
    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "rds-project-vault-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn missing_key_is_none_and_not_created() {
        let root = temp_root("missing");
        assert!(
            read_project_key(&root)
                .expect("读取缺失文件应返回 None")
                .is_none()
        );
        assert!(
            !ProjectPaths::new(&root).project_key().exists(),
            "只读解密路径不得补建钥匙文件"
        );
    }

    #[test]
    fn ensure_creates_stable_32_byte_key() {
        let root = temp_root("ensure");

        let first = ensure_project_key(&root).expect("首次生成");
        assert_eq!(first.len(), PROJECT_KEY_LEN);

        let second = ensure_project_key(&root).expect("二次读取");
        assert_eq!(first, second, "已存在的合法钥匙必须稳定返回");

        let on_disk = fs::read(ProjectPaths::new(&root).project_key()).expect("落盘文件");
        assert_eq!(on_disk.len(), PROJECT_KEY_LEN);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_key_is_error_and_never_overwritten() {
        let root = temp_root("corrupt");
        let path = ProjectPaths::new(&root).project_key();
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, [1u8; 10]).expect("写入损坏钥匙");

        assert!(
            read_project_key(&root).is_err(),
            "长度非法必须报错而非当缺失"
        );
        assert!(ensure_project_key(&root).is_err(), "损坏时不得自动重建");
        assert_eq!(
            fs::read(&path).expect("文件仍在").len(),
            10,
            "损坏钥匙文件不得被覆盖"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_encrypt_decrypt_roundtrip_reports_project_layer() {
        let root = temp_root("roundtrip");

        let encrypted = encrypt_for_project(&root, "s3cr3t").expect("加密");
        assert_ne!(encrypted, "s3cr3t");

        let out = decrypt_for_project(&root, &encrypted).expect("解密");
        assert_eq!(out.plaintext, "s3cr3t");
        assert!(out.used_project_key, "项目钥加密的条目应标记为项目层");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_ciphertext_reports_needs_reencrypt() {
        let project_key = Some([7u8; 32]);
        let legacy = [9u8; 32];
        let encrypted = crypto::encrypt_password_with_key(&legacy, "old-pw").expect("旧钥加密");

        // 项目钥不匹配，旧钥命中：used_project_key=false，调用方据此懒重加密。
        let out = decrypt_with_layers(project_key, &[legacy], &encrypted).expect("旧钥解密");
        assert_eq!(out.plaintext, "old-pw");
        assert!(!out.used_project_key);

        // 尚无项目钥（未迁移）时同样能走旧钥。
        let out = decrypt_with_layers(None, &[legacy], &encrypted).expect("无项目钥");
        assert_eq!(out.plaintext, "old-pw");
        assert!(!out.used_project_key);

        // 所有钥匙都不匹配：报错而不是返回空串。
        assert!(decrypt_with_layers(Some([7u8; 32]), &[[1u8; 32]], &encrypted).is_err());
    }

    #[test]
    fn empty_ciphertext_needs_no_reencrypt() {
        let out = decrypt_with_layers(Some([1u8; 32]), &[], "").expect("空密文");
        assert_eq!(out.plaintext, "");
        assert!(out.used_project_key, "空密码不应触发懒重加密");
    }
}
