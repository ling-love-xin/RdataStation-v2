use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::TryRng;
use rand::rngs::SysRng;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::error::{CommonError, CoreError};

/// 旧版固定盐值（用于向后兼容解密）
const LEGACY_FIXED_SALT: &[u8] = b"RdataStation_Connection_Vault_2026";

/// 安装级随机盐值的落点：`<RDS_HOME>/data/encryption-salt`。
///
/// ⚠ 迁移敏感：这个文件是密钥派生的输入之一，换了数据根又不连 `data/` 一起搬，
/// 存量密文（连接密码）会全部解不开。旧布局（`%LOCALAPPDATA%\RdataStation`）
/// 的盐**没有**自动迁移链，缺了就是缺了。
///
/// 因此这里把读写拆成两条路：[`read_salt`] 只读（解密用），[`ensure_salt`] 允许创建
/// （只给加密用）。混在一起的旧实现会让一次解密尝试顺手生成新盐并落盘，把
/// "盐暂时缺失（还能从备份捞回来）"直接变成"永久解不开"。
fn salt_path() -> PathBuf {
    paths::data_dir().join("encryption-salt")
}

/// 进程内盐缓存：避免并行测试/并发调用下多个实例各自生成盐值
/// 互相覆盖加密文件，导致一方加密后另一方解不开
static SALT_CACHE: OnceLock<Vec<u8>> = OnceLock::new();

/// 读安装盐（**只读**，不创建）。缺失或长度不足一律 `None`。
pub fn read_salt() -> Option<Vec<u8>> {
    let data = fs::read(salt_path()).ok()?;
    (data.len() >= 32).then_some(data)
}

/// 取安装盐，缺失时生成并落盘。**只有加密路径可以调用。**
fn ensure_salt() -> Vec<u8> {
    SALT_CACHE
        .get_or_init(|| {
            if let Some(data) = read_salt() {
                return data;
            }

            // 生成 32 字节随机盐值
            // rand 0.10：OsRng 已移除，SysRng 直连 getrandom；失败处理与原实现一致（终止）
            let mut salt = vec![0u8; 32];
            SysRng
                .try_fill_bytes(&mut salt)
                .expect("无法从系统获取随机数（生成加密盐值失败）");

            let sp = salt_path();
            if let Some(parent) = sp.parent() {
                let _ = fs::create_dir_all(parent);
            }
            match fs::write(&sp, &salt) {
                Ok(()) => eprintln!("[crypto] 新建安装盐值 {}", sp.display()),
                Err(e) => eprintln!("[crypto] 安装盐值落盘失败 {}：{e}", sp.display()),
            }
            salt
        })
        .clone()
}

/// 机器绑定档密钥（默认档；也可能作为历史密文的兼容钥）。
///
/// ⚠ 对外不要直接用它加密——加密走 `vault_source::active_key()`，
/// 否则用户选了「系统凭据 / 主密码」档也会被这里悄悄改回机器档。
/// 这是**加密**入口，盐/机器标识缺失时会补建（见 [`ensure_salt`]）。
pub(crate) fn machine_key() -> [u8; 32] {
    derive_machine_key(&ensure_salt(), &ensure_machine_id())
}

/// 只读版机器档密钥：盐缺失时返回 `None`，**不补建任何文件**（解密专用）。
pub(crate) fn machine_key_if_available() -> Option<[u8; 32]> {
    let salt = read_salt()?;
    Some(derive_machine_key(&salt, &machine_id_value()))
}

/// 主密钥派生：使用随机安装盐值 + 机器ID
fn derive_machine_key(salt: &[u8], machine_id: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update(machine_id.as_bytes());
    let result = hasher.finalize();

    let mut key = [0u8; 32];
    key.copy_from_slice(&result);
    key
}

/// 旧版密钥派生（固定盐值 + 机器ID），用于向后兼容解密
fn derive_legacy_key() -> [u8; 32] {
    legacy_key_for_machine_id(&machine_id_value())
}

/// 用指定安装盐与机器标识派生机器档钥（旧数据根导入用，不读当前 `RDS_HOME`）。
pub fn machine_key_from_parts(salt: &[u8], machine_id: &str) -> [u8; 32] {
    derive_machine_key(salt, machine_id)
}

/// 旧固定盐档钥：只需机器标识（旧数据根导入 / 历史密文兼容）。
pub fn legacy_key_for_machine_id(machine_id: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(LEGACY_FIXED_SALT);
    hasher.update(machine_id.as_bytes());
    let result = hasher.finalize();

    let mut key = [0u8; 32];
    key.copy_from_slice(&result);
    key
}

/// `machine-id` 文件缺失时的兜底标识（与历史解密口径一致：主机名:用户:家目录）。
pub fn fallback_machine_id() -> String {
    build_fallback_id()
}

/// 机器标识落点：`<RDS_HOME>/data/machine-id`（与盐值同迁移敏感，见 [`salt_path`]）。
fn machine_id_path() -> PathBuf {
    paths::data_dir().join("machine-id")
}

/// 读机器标识；文件缺失时**算出来但不落盘**（解密路径不许写盘）。
fn machine_id_value() -> String {
    if let Ok(id) = fs::read_to_string(machine_id_path()) {
        let trimmed = id.trim().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    build_fallback_id()
}

/// 取机器标识并确保落盘（加密路径用：`data/` 要能整体搬走）。
fn ensure_machine_id() -> String {
    let value = machine_id_value();
    let path = machine_id_path();
    if fs::read_to_string(&path).is_err() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = fs::write(&path, &value) {
            eprintln!("[crypto] 机器标识落盘失败 {}：{e}", path.display());
        }
    }
    value
}

fn build_fallback_id() -> String {
    let hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown-host".to_string());

    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown-user".to_string());

    let home = dirs::home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown-home".to_string());

    format!("{}:{}:{}", hostname, user, home)
}

pub fn encrypt_password(password: &str) -> Result<String, CoreError> {
    // 密钥来源三档：加密永远用**当前档位**的密钥（主密码档未解锁 → 明确报错，
    // 不允许悄悄回落到机器档——那等于用户以为加了口令、实际没有）。
    let key = crate::vault_source::active_key()?;
    encrypt_password_with_key(&key, password)
}

/// 用**显式密钥**加密（切档重加密时用：不能依赖进程内的当前档位）。
pub fn encrypt_password_with_key(key: &[u8; 32], password: &str) -> Result<String, CoreError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| CoreError::common(CommonError::Internal(format!("AES init error: {}", e))))?;

    let mut nonce_bytes = [0u8; 12];
    // rand 0.10：OsRng 已移除，改用 SysRng（getrandom 直连）
    SysRng
        .try_fill_bytes(&mut nonce_bytes)
        .map_err(|e| CoreError::common(CommonError::Internal(format!("Nonce 生成失败: {}", e))))?;
    // aes-gcm 0.11 起 Array::from_slice 已废弃，改用 TryFrom（长度固定 12 字节）
    let nonce = Nonce::try_from(&nonce_bytes[..]).map_err(|e| {
        CoreError::common(CommonError::Internal(format!("Nonce init error: {}", e)))
    })?;

    let ciphertext = cipher.encrypt(&nonce, password.as_bytes()).map_err(|e| {
        CoreError::common(CommonError::Internal(format!("Encryption error: {}", e)))
    })?;

    let mut combined = Vec::with_capacity(12 + ciphertext.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ciphertext);

    Ok(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        &combined,
    ))
}

/// 全局数据根的全部候选解密钥：当前密钥档（machine/os/master）+ 旧固定盐兼容钥。
///
/// 只读：`vault_source::candidates()` 不会补建盐或机器档。项目域解密在项目 DEK
/// 之后追加这组钥匙，用于懒迁移旧全局密文；全局域解密（`decrypt_password`）也用它。
pub fn global_decryption_keys() -> Vec<[u8; 32]> {
    let mut keys = crate::vault_source::candidates();
    keys.push(derive_legacy_key());
    keys
}

pub fn decrypt_password(encrypted: &str) -> Result<String, CoreError> {
    // 多钥尝试：当前档位 + 机器档（历史密文）+ 兼容档。切换密钥来源时若有密文未被
    // 重加密（迁移中断、手工拷库），至少还能解开，而不是让用户看到一堆「解密失败」。
    let keys = global_decryption_keys();
    match decrypt_password_with_keys(&keys, encrypted) {
        Ok(plain) => Ok(plain),
        // 全败且盐缺失：这不是"密码错了"，是"钥匙没了"。给出可执行的解释，
        // 而不是把 `Internal error: Decryption failed...` 直接抛到界面上。
        Err(_) if read_salt().is_none() => Err(salt_missing_error()),
        Err(e) => Err(e),
    }
}

/// 盐缺失时的诊断错误（用户能照着做，而不是只看到 Internal error）。
fn salt_missing_error() -> CoreError {
    CoreError::common(CommonError::Internal(format!(
        "无法解密连接密码：当前数据根缺少可用的 {}（缺失或已损坏）。\
         这类密文只能用**加密它的那个数据根**解开——换机或拷项目时，要连原安装的 data 目录一起搬。\
         处置：重新输入该连接的密码并保存。",
        salt_path().display()
    )))
}

/// 用**显式钥集**解密（切档重加密时用：旧钥集合由调用方固定下来再逐条改写）。
pub fn decrypt_password_with_keys(
    keys: &[[u8; 32]],
    encrypted: &str,
) -> Result<String, CoreError> {
    let combined = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encrypted)
        .map_err(|e| {
            CoreError::common(CommonError::Internal(format!("Base64 decode error: {}", e)))
        })?;

    if combined.len() < 12 {
        return Err(CoreError::common(CommonError::Internal(
            "Invalid encrypted data: too short".to_string(),
        )));
    }

    let (nonce_bytes, ciphertext) = combined.split_at(12);
    let nonce = Nonce::try_from(nonce_bytes).map_err(|e| {
        CoreError::common(CommonError::Internal(format!("Nonce init error: {}", e)))
    })?;

    // 多钥尝试：顺序无关正确性，命中即返回。
    for key in keys {
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| {
            CoreError::common(CommonError::Internal(format!("AES init error: {}", e)))
        })?;
        if let Ok(plaintext) = cipher.decrypt(&nonce, ciphertext) {
            return String::from_utf8(plaintext).map_err(|e| {
                CoreError::common(CommonError::Internal(format!("UTF-8 decode error: {}", e)))
            });
        }
    }

    Err(CoreError::common(CommonError::Internal(
        "Decryption failed with all available keys (machine/os/master/legacy)".to_string(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_decrypt_roundtrip() -> Result<(), CoreError> {
        let original = "MySecretPassword123!";
        let encrypted = encrypt_password(original)?;
        let decrypted = decrypt_password(&encrypted)?;
        assert_eq!(original, decrypted);
        Ok(())
    }

    #[test]
    fn test_encrypt_empty_password() {
        let original = "";
        let encrypted = encrypt_password(original).expect("encrypt failed");
        let decrypted = decrypt_password(&encrypted).expect("decrypt failed");
        assert_eq!(original, decrypted);
    }

    #[test]
    fn test_encrypt_unicode_password() -> Result<(), CoreError> {
        let original = "密码测试🔐";
        let encrypted = encrypt_password(original)?;
        let decrypted = decrypt_password(&encrypted)?;
        assert_eq!(original, decrypted);
        Ok(())
    }

    /// 缺盐时报的是"钥匙没了"，而不是把 `Internal error` 原文丢给界面。
    #[test]
    fn missing_salt_error_is_actionable() {
        let msg = salt_missing_error().to_string();
        assert!(msg.contains("encryption-salt"), "应点名缺哪个文件：{msg}");
        assert!(msg.contains("重新输入"), "应给出处置动作：{msg}");
    }
}
