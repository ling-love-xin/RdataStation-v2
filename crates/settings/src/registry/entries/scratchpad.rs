//! 草稿箱设置项登记。
use crate::registry::{SettingEffect, SettingEntry, SettingKind, SettingSpec};

/// 本域全部登记项（`registry::registry()` 惰性合并，顺序 = 登记顺序）。
pub fn entries() -> Vec<SettingSpec> {
    vec![
        SettingSpec {
            key: "scratchpad.toolbar",
            section: "scratchpad",
            section_label: "草稿箱",
            group: "scratchpad",
            group_label: None,
            label: "工具栏按钮（显示/隐藏与位置）",
            hint: "⋯ 更多设置：每个按钮可切换显示/隐藏与左/右位置；空配置 = 全部显示 + 默认位置（左 6 右 2）；改完立即生效并持久化",
            hint_inline: true,
            kind: SettingKind::Composite,
            presets: &[],
            default_json: "{}",
            effect: SettingEffect::Immediate,
            entry: SettingEntry::Module,
            consumer: "crates/scratchpad/src/scratchpad_view/chrome.rs::（⋯ 菜单读写）+ scratchpad_view.rs::ScratchpadView::new（启动读入）",
            composite: true,
            disabled: false,
        },
        SettingSpec {
            key: "scratchpad.toolbar_layout",
            section: "scratchpad",
            section_label: "草稿箱",
            group: "scratchpad",
            group_label: None,
            label: "工具栏布局（新口径编码串）",
            hint: "⋯ 自定义工具栏写入：`rds-toolbar` 的布局编码串（主槽;折叠组头;副槽）；空串 = 未定制，用出厂布局（左 6 右 2）。与旧键 `scratchpad.toolbar` 并存：本键非空时旧键只读忽略",
            hint_inline: true,
            kind: SettingKind::Text,
            presets: &[],
            default_json: "\"\"",
            effect: SettingEffect::Immediate,
            entry: SettingEntry::Module,
            consumer: "crates/scratchpad/src/scratchpad_view/scratchpad_toolbar.rs::（读入 + 旧键迁移）+ chrome.rs::persist_toolbar_cfg（写回）",
            composite: false,
            disabled: false,
        },
    ]
}
