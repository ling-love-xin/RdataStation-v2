//! 草稿箱设置项的写入处理（`apply_slot`，由 `SettingsService::apply_by_key` 分发）与读写访问器。
use gpui_kit::App;

use crate::model::Settings;
use crate::persistence::persist;
use crate::registry::{SettingValue, Slot};
use crate::SettingsService;

/// 本域 slot 的标量写入处理；返回 `false` 表示拒绝（值形态不符 / 复合值 / 无法解析）。
pub(crate) fn apply_slot(
    slot: Slot,
    value: SettingValue,
    _window: Option<&mut gpui_kit::Window>,
    cx: &mut App,
) -> bool {
    match (slot, value) {
        // 新口径：编码串整串收下（语法归 `rds-toolbar`，本 crate 只存，不解释；
        // 与 `editor.toolbar_default` 同口径——解不开时由消费方按"回出厂"处理）。
        (Slot::ScratchpadToolbarLayout, SettingValue::Text(code)) => {
            cx.global_mut::<Settings>().scratchpad.toolbar_layout = code;
            persist(&cx.global::<Settings>().clone());
            true
        }
        // 旧口径是复合值（BTreeMap），没有页面写入路径；保持拒绝，避免半套写入。
        (Slot::ScratchpadToolbar, _) => false,
        _ => false,
    }
}

/// 工具栏布局编码串（空串 = 用户没定制过 → 调用方渲染出厂布局）。
///
/// 只给"新键里到底写了什么"这一个事实：旧键有没有值另由 [`Self::legacy_scratchpad_toolbar`]
/// 回答，本函数不替调用方决定"该不该迁移"（迁移是草稿箱视图的事，settings 不认布局语义）。
impl SettingsService {
    pub fn scratchpad_toolbar_layout(cx: &App) -> Option<String> {
        let code = cx.global::<Settings>().scratchpad.toolbar_layout.trim();
        (!code.is_empty()).then(|| code.to_string())
    }

    /// 写入工具栏布局编码串（`None` = 清空，回出厂布局）。
    pub fn set_scratchpad_toolbar_layout(code: Option<String>, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.scratchpad.toolbar_layout = code.unwrap_or_default();
        }
        persist(&cx.global::<Settings>().clone());
    }

    /// 旧口径的工具栏配置（`search`/`new_file`/… → `{visible, side, order}`）。
    ///
    /// **只读不写**：新键非空时调用方必须忽略它；新键为空且本表非空时，调用方一次性迁移进
    /// 内存布局（结果不落盘，等用户下次改动才写新键）——所以旧表在磁盘上原样留着，
    /// 回退到旧版本时配置还在。
    pub fn legacy_scratchpad_toolbar(
        cx: &App,
    ) -> std::collections::BTreeMap<String, crate::model::ToolbarButtonCfg> {
        cx.global::<Settings>().scratchpad.toolbar.clone()
    }
}
