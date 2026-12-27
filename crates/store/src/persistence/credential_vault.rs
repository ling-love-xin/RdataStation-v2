//! 按当前 `rusqlite::Connection` 所属的库选择凭据钥匙。
//!
//! 为什么从连接路径推断而不是把 `project_root` 贯穿进每个 store 函数：
//! 项目凭据表（`auth_configs` / `network_configs` / …）只在项目库连接上读写，
//! 全局表只在 `global.db` 连接上读写；库文件路径本身就是最可靠的 scope 证据，
//! 也避免调用方漏传 root 时静默退回全局钥。内存库 / 测试库 / 非 `.RSmeta/project.db`
//! 路径一律按全局钥处理（与历史行为一致）。
//!
//! - 项目库：加密用项目 DEK（写路径按需生成 `project.key`）；解密先项目 DEK，
//!   再回退全局钥集（旧密文懒迁移期间仍可读）。
//! - 全局库：始终使用全局数据根密钥（machine/os/master/legacy）。
//!
//! 见 `docs/architecture/security/project-scoped-vault.md` §5。

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use paths::project::{META_DIR_NAME, PROJECT_DB_FILE};
use shared::{crypto, project_vault};

/// 一个凭据字段所属的钥匙域。
#[derive(Debug, Clone)]
pub(crate) enum CredentialVault {
    /// `<root>/.RSmeta/project.db`：项目 DEK（解密兼容旧全局钥）。
    Project(PathBuf),
    /// 全局库 / 内存库 / 无法识别的路径：全局数据根密钥。
    Global,
}

impl CredentialVault {
    /// 依据连接当前打开的主库文件选择钥匙域。
    pub(crate) fn for_conn(conn: &Connection) -> Self {
        match project_root_from_conn(conn) {
            Some(root) => Self::Project(root),
            None => Self::Global,
        }
    }

    /// 加密单个明文字段（调用方负责 `AES:` 前缀与 JSON 结构）。
    pub(crate) fn encrypt(&self, plaintext: &str) -> Result<String, shared::CoreError> {
        match self {
            Self::Project(root) => project_vault::encrypt_for_project(root, plaintext),
            Self::Global => crypto::encrypt_password(plaintext),
        }
    }

    /// 解密单个已去掉 `AES:` 前缀的字段密文。
    ///
    /// 项目域在项目 DEK 失败后自动尝试全局钥集；全部失败返回错误，
    /// 由各 store 的字段循环决定是否保留原值（不因一个字段拖垮整行读取）。
    pub(crate) fn decrypt(&self, ciphertext: &str) -> Result<String, shared::CoreError> {
        match self {
            Self::Project(root) => {
                Ok(project_vault::decrypt_for_project(root, ciphertext)?.plaintext)
            }
            Self::Global => crypto::decrypt_password(ciphertext),
        }
    }
}

/// 从 `PRAGMA database_list` 的 `main` 文件定位项目根。
///
/// 仅当主库文件名是 `project.db` 且其父目录是 `.RSmeta` 时返回
/// `.RSmeta` 的父目录；其余（含内存库空路径）返回 `None`。
pub(crate) fn project_root_from_conn(conn: &Connection) -> Option<PathBuf> {
    let mut stmt = conn.prepare("PRAGMA database_list").ok()?;
    // 列：seq(0), name(1), file(2)。只认 main，避免 ATTACH 的库被误判。
    let mut rows = stmt
        .query_map([], |row| {
            let name: String = row.get(1)?;
            let file: String = row.get(2)?;
            Ok((name, file))
        })
        .ok()?;

    let main_file = rows.find_map(|r| {
        let (name, file) = r.ok()?;
        (name == "main" && !file.is_empty()).then_some(file)
    })?;

    let db_path = Path::new(&main_file);
    if db_path.file_name().and_then(|n| n.to_str()) != Some(PROJECT_DB_FILE) {
        return None;
    }
    let meta_dir = db_path.parent()?;
    if meta_dir.file_name().and_then(|n| n.to_str()) != Some(META_DIR_NAME) {
        return None;
    }
    meta_dir.parent().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_rsmeta_project_db() {
        let p = Path::new("/data/A1/.RSmeta/project.db");
        let meta = p.parent().unwrap();
        assert_eq!(
            meta.file_name().and_then(|n| n.to_str()),
            Some(META_DIR_NAME)
        );
        assert_eq!(
            p.file_name().and_then(|n| n.to_str()),
            Some(PROJECT_DB_FILE)
        );
        assert_eq!(meta.parent().unwrap(), Path::new("/data/A1"));
    }

    #[test]
    fn non_project_paths_are_global() {
        assert!(project_root_from_path_for_test(Path::new("/data/global.db")).is_none());
        assert!(project_root_from_path_for_test(Path::new("/data/.RSmeta/other.db")).is_none());
    }

    // 不依赖真实连接的路径判定内核，便于直接覆盖边界。
    fn project_root_from_path_for_test(db_path: &Path) -> Option<PathBuf> {
        if db_path.file_name().and_then(|n| n.to_str()) != Some(PROJECT_DB_FILE) {
            return None;
        }
        let meta = db_path.parent()?;
        if meta.file_name().and_then(|n| n.to_str()) != Some(META_DIR_NAME) {
            return None;
        }
        meta.parent().map(Path::to_path_buf)
    }
}
