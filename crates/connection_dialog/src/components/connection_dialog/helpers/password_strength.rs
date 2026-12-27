//! 密码强度提示（认证卡片密码行右侧的三点 + 文字档位）。
//!
//! 口径（本模块唯一实现，改动请同步 `.agents/skills/rds-theme/SKILL.md`）：
//! - **空值不出提示**：没输入 / 无既有密码 → 不占位、不画灰点（避免空状态噪音）。
//! - **判档只看三类字符与长度**，不做字典 / 熵估算：
//!   - 弱：长度 < 8，或缺字母、缺数字、缺符号中任意两项以上（纯字母、纯数字都落「弱」）；
//!   - 强：长度 ≥ 12 且字母 / 数字 / 符号三类齐全；
//!   - 中：其余（长度 ≥ 8 且至少两类字符）。
//! - **取色**：语义色只落在三个圆点（图标级），档位文字用 `foreground`
//!   （语义色文字压 `muted` 底在暗色不足 AA，见 `rds-theme` 对照表）；
//!   未点亮的圆点用 `border`，压 `muted` 底可见。

use super::*;

/// 密码强度档位（1 弱 / 2 中 / 3 强）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasswordStrength {
    Weak,
    Fair,
    Strong,
}

impl PasswordStrength {
    /// 点亮几颗圆点。
    pub(crate) fn level(self) -> usize {
        match self {
            PasswordStrength::Weak => 1,
            PasswordStrength::Fair => 2,
            PasswordStrength::Strong => 3,
        }
    }

    /// 档位文案（i18n key，调用处过 `tr`）。
    pub(crate) fn label(self) -> &'static str {
        match self {
            PasswordStrength::Weak => "弱",
            PasswordStrength::Fair => "中",
            PasswordStrength::Strong => "强",
        }
    }
}

/// 判档；空串（含全空白）返回 `None`（不画提示）。
pub(crate) fn password_strength(value: &str) -> Option<PasswordStrength> {
    if value.trim().is_empty() {
        return None;
    }
    let n = value.chars().count();
    let has_alpha = value.chars().any(|c| c.is_alphabetic());
    let has_digit = value.chars().any(|c| c.is_ascii_digit());
    let has_symbol = value
        .chars()
        .any(|c| !c.is_alphanumeric() && !c.is_whitespace());
    let classes = [has_alpha, has_digit, has_symbol]
        .into_iter()
        .filter(|b| *b)
        .count();
    if n >= 12 && classes == 3 {
        Some(PasswordStrength::Strong)
    } else if n >= 8 && classes >= 2 {
        Some(PasswordStrength::Fair)
    } else {
        Some(PasswordStrength::Weak)
    }
}

/// 密码行右侧的强度提示（三点 + 档位字）；空值返回 `None`，由调用处决定不渲染。
pub(crate) fn password_strength_meter(theme: &Theme, value: &str) -> Option<Div> {
    let strength = password_strength(value)?;
    let dot_color = match strength {
        PasswordStrength::Weak => theme.colors.danger,
        PasswordStrength::Fair => theme.colors.warning,
        PasswordStrength::Strong => theme.colors.success,
    };
    let mut row = div().h_flex().items_center().gap_1().flex_shrink_0();
    for ix in 1..=3 {
        let lit = ix <= strength.level();
        row = row.child(
            div()
                .w(rems(0.375))
                .h(rems(0.375))
                .rounded_full()
                .bg(if lit { dot_color } else { theme.colors.border }),
        );
    }
    Some(
        row.child(
            div()
                .ml_1()
                .text_xs()
                .text_color(theme.colors.foreground)
                .child(tr(strength.label())),
        ),
    )
}

#[cfg(test)]
mod password_strength_tests {
    // 不通配导入：`use super::*` 会把 gpui 的 `test` 宏带进作用域。
    use super::{PasswordStrength, password_strength};

    #[test]
    fn empty_or_blank_is_none() {
        assert!(password_strength("").is_none());
        assert!(password_strength("   ").is_none());
    }

    #[test]
    fn short_or_single_class_is_weak() {
        assert_eq!(password_strength("abc"), Some(PasswordStrength::Weak));
        assert_eq!(password_strength("12345678"), Some(PasswordStrength::Weak));
        assert_eq!(
            password_strength("abcdefghijkl"),
            Some(PasswordStrength::Weak)
        );
        assert_eq!(
            password_strength("!@#$%^&*()"),
            Some(PasswordStrength::Weak)
        );
    }

    #[test]
    fn two_classes_from_eight_chars_is_fair() {
        assert_eq!(password_strength("abcd1234"), Some(PasswordStrength::Fair));
        assert_eq!(password_strength("abcdefg!"), Some(PasswordStrength::Fair));
        assert_eq!(password_strength("1234!@#$"), Some(PasswordStrength::Fair));
    }

    #[test]
    fn three_classes_from_twelve_chars_is_strong() {
        assert_eq!(
            password_strength("abcd1234!@#$"),
            Some(PasswordStrength::Strong)
        );
        // 三类齐全但长度不够 12 → 只到「中」。
        assert_eq!(password_strength("abcd123!"), Some(PasswordStrength::Fair));
    }
}
