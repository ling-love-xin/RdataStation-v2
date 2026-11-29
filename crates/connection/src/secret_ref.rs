//! 引用制凭据的词汇：`kss://auth/<auth_config_id>/<field>`。
//!
//! 「引用」是宿主侧对一条认证档案的**指针**，不含任何值：插件拿到它之后用
//! `host.secret.resolve` 换一次性 base64 字节（见 `crates/plugin/src/sidecar/secret_store.rs`
//! 的同一套词汇）。宿主与插件两侧各有一份解析实现，**词汇的一致性由这里定义**：
//! 任何要拼引用的地方都调 [`credential_ref`]，不要手写字符串前缀。
//!
//! 为什么放在 `connection` 而不是 `plugin`：连接层（隧道 `auth_ref`、会话身份
//! `ref:<id>`）已经在用这套引用，它比插件协议更早存在——插件只是它的第二个消费者。

/// 引用前缀（含尾随 `/`）。
pub const REF_PREFIX: &str = "kss://auth/";

/// 认证档案的主凭据字段名（数据库口令）。
///
/// 私钥 passphrase（`passphrase`）与 OAuth `clientSecret` 是别的档案族的字段，
/// 建连凭据这一档只认 `password`。
pub const PASSWORD_FIELD: &str = "password";

/// 一条认证档案 id → 主凭据引用；`None` / 空白 id 返回 `None`（没有档案就没有引用）。
pub fn credential_ref(auth_config_id: &str) -> Option<String> {
    let id = auth_config_id.trim();
    if id.is_empty() {
        return None;
    }
    Some(format!("{REF_PREFIX}{id}/{PASSWORD_FIELD}"))
}

/// 判断一段文本是不是引用（只看词汇形状，不解引用、不查库）。
pub fn is_credential_ref(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with(REF_PREFIX)
        && trimmed[REF_PREFIX.len()..]
            .split('/')
            .filter(|part| !part.is_empty())
            .count()
            == 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_ref_is_built_from_the_profile_id() {
        assert_eq!(
            credential_ref("a1").as_deref(),
            Some("kss://auth/a1/password")
        );
        // 两侧空白不该变成一条指向不存在档案的引用
        assert_eq!(
            credential_ref("  a1 \n").as_deref(),
            Some("kss://auth/a1/password")
        );
    }

    #[test]
    fn blank_ids_have_no_reference() {
        assert_eq!(credential_ref(""), None);
        assert_eq!(credential_ref("   "), None);
    }

    #[test]
    fn the_shape_check_matches_what_we_build() {
        let r = credential_ref("a1").unwrap();
        assert!(is_credential_ref(&r));
        assert!(is_credential_ref("kss://auth/a1/passphrase"));
        // 形状不对：字段缺失 / 多段 / 不是本 scheme / 明文
        assert!(!is_credential_ref("kss://auth/a1"));
        assert!(!is_credential_ref("kss://auth/a1/x/y"));
        assert!(!is_credential_ref("kss://vault/a1/password"));
        assert!(!is_credential_ref("hunter2"));
        assert!(!is_credential_ref(""));
    }
}
