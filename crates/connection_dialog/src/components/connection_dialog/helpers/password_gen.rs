//! 随机口令生成：认证档案「密码」行右侧的「生成」按钮。
//!
//! 只产出候选值写进输入框，**不碰持久化**——保存仍走
//! `upsert_manager_item` → `auth_store::encrypt_auth_data`（AES 落库）。
//!
//! 字符集刻意剔除易混淆字形（`0`/`O`、`1`/`l`/`I`），并保证大写、小写、数字、
//! 符号四类各至少一位：与 `password_strength` 的「强」判档（≥12 位、三类齐全）
//! 天然对齐，生成结果不会被判成弱口令。

use rand::RngExt;
use rand::seq::SliceRandom;

/// 默认长度（20 位：够长，又便于分段比对）。
pub(crate) const DEFAULT_LEN: usize = 20;
/// 下限 8 位：再短就是 `password_strength` 判定的「弱」。
const MIN_LEN: usize = 8;

const LOWER: &[u8] = b"abcdefghijkmnpqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
const DIGITS: &[u8] = b"23456789";
const SYMBOLS: &[u8] = b"!@#$%^&*-_=+";

/// 生成长度 `len` 的口令（不足 8 位按 8 位）。
pub(crate) fn generate_password(len: usize) -> String {
    let len = len.max(MIN_LEN);
    let mut rng = rand::rng();

    let mut all: Vec<u8> = Vec::new();
    for set in [LOWER, UPPER, DIGITS, SYMBOLS] {
        all.extend_from_slice(set);
    }

    let mut out: Vec<u8> = Vec::with_capacity(len);
    // 四类先各占一位，保证不会生成「纯字母」「纯数字」这类弱口令。
    for set in [LOWER, UPPER, DIGITS, SYMBOLS] {
        out.push(set[rng.random_range(0..set.len())]);
    }
    while out.len() < len {
        out.push(all[rng.random_range(0..all.len())]);
    }
    // 打散固定位置（否则前四位永远是「小写、大写、数字、符号」）。
    out.shuffle(&mut rng);

    String::from_utf8(out).expect("字符集全为 ASCII")
}

#[cfg(test)]
mod password_gen_tests {
    // 不通配导入：`use super::*` 会把 gpui 的 `test` 宏带进作用域。
    use super::{DEFAULT_LEN, DIGITS, LOWER, SYMBOLS, UPPER, generate_password};

    #[test]
    fn default_length_and_charset() {
        let pwd = generate_password(DEFAULT_LEN);
        assert_eq!(pwd.chars().count(), DEFAULT_LEN);
        let all = format!(
            "{}{}{}{}",
            String::from_utf8_lossy(LOWER),
            String::from_utf8_lossy(UPPER),
            String::from_utf8_lossy(DIGITS),
            String::from_utf8_lossy(SYMBOLS)
        );
        assert!(
            pwd.chars().all(|c| all.contains(c)),
            "出现字符集外的字符：{pwd}"
        );
    }

    #[test]
    fn every_class_appears_at_least_once() {
        for _ in 0..32 {
            let pwd = generate_password(DEFAULT_LEN);
            assert!(pwd.chars().any(|c| c.is_ascii_lowercase()), "{pwd}");
            assert!(pwd.chars().any(|c| c.is_ascii_uppercase()), "{pwd}");
            assert!(pwd.chars().any(|c| c.is_ascii_digit()), "{pwd}");
            assert!(
                pwd.chars().any(|c| !c.is_alphanumeric() && c.is_ascii()),
                "{pwd}"
            );
        }
    }

    #[test]
    fn short_requests_are_lifted_to_the_floor() {
        assert_eq!(generate_password(1).chars().count(), 8);
        assert_eq!(generate_password(0).chars().count(), 8);
    }

    #[test]
    fn two_calls_do_not_collide() {
        // 20 位、四类字符：碰撞概率可忽略；这条钉住「不要返回常量」。
        assert_ne!(
            generate_password(DEFAULT_LEN),
            generate_password(DEFAULT_LEN)
        );
    }
}
