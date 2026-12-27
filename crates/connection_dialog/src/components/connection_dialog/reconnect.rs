//! 「保存后要重连吗」的判据（刀 9b 后半）。
//!
//! 抽成纯函数只有一个目的：这三条判据是**交互正确性**的要害，而它长在 render 的闭包里、
//! 只有真窗口才能跑。放在这里就能用单测钉住"什么时候问、什么时候不问"，闭包只负责搬运。
//!
//! 三条缺一不问，理由：
//! - `will_write = false`：这次根本没写库（UNCHANGED，或只有草稿条目），重连无从谈起；
//! - `answered = Some(_)`：这是"用户已作答后的重入"，再问一遍就成了循环追问；
//! - `is_open = false`：运行时没连这条连接，重连只是白白发起一次建连。

/// 是否需要在「保存并退出」前弹出重连询问。
pub(crate) fn needs_reconnect_prompt(
    will_write: bool,
    answered: Option<bool>,
    is_open: bool,
) -> bool {
    will_write && answered.is_none() && is_open
}

/// 保存成功后是否真的发起重连（作答为「要」且确实写过这条连接）。
pub(crate) fn should_reconnect(answered: Option<bool>, wrote_this_connection: bool) -> bool {
    answered == Some(true) && wrote_this_connection
}

#[cfg(test)]
mod tests {
    use super::{needs_reconnect_prompt, should_reconnect};

    #[test]
    fn asks_only_when_writing_an_open_connection_never_answered() {
        assert!(needs_reconnect_prompt(true, None, true));
    }

    #[test]
    fn silent_when_nothing_is_written() {
        // 未改动（刀 9b 的 UNCHANGED）不该问：不写库，也就没有"新配置"要生效。
        assert!(!needs_reconnect_prompt(false, None, true));
    }

    #[test]
    fn silent_when_connection_is_not_open() {
        assert!(!needs_reconnect_prompt(true, None, false));
    }

    #[test]
    fn silent_after_the_user_answered_either_way() {
        // 作答"要"与"不要"都必须放行，否则「保存并退出」会反复弹同一条询问。
        assert!(!needs_reconnect_prompt(true, Some(true), true));
        assert!(!needs_reconnect_prompt(true, Some(false), true));
    }

    #[test]
    fn reconnect_only_when_asked_for_and_written() {
        assert!(should_reconnect(Some(true), true));
        assert!(
            !should_reconnect(Some(false), true),
            "答了「只保存」就不许重连"
        );
        assert!(
            !should_reconnect(None, true),
            "没问过（宿主没接能力）不许自作主张重连"
        );
        assert!(
            !should_reconnect(Some(true), false),
            "没写这条连接就没有新配置可重连"
        );
    }
}
