//! rds-app — App Shell：组合窗口与 Feature 装配，不承载业务逻辑。
//!
//! 规范说明：本 crate 是 v2 骨架占位，按 GPUI-kit 编码规范组织：
//! 同一业务能力的 model / service / view / command / dialog / workflow 放在一起。
//! 迁移源与逐项映射见 `docs/migration/v1-to-v2-mapping.md`。
#![allow(dead_code)]

pub mod editor_adapter;
pub mod editor_cell_outputs;
pub mod editor_cells_output_panel;
pub mod editor_exec_pump;
pub mod editor_gateway;
pub mod editor_install;
pub mod editor_keys;
pub mod editor_meta_view;
pub mod editor_output_log_panel;
pub mod editor_ports;
pub mod editor_result;
pub mod editor_result_actions;
pub mod editor_result_analysis;
pub mod editor_result_edit;
pub mod editor_result_exec;
pub mod editor_result_io;
pub mod editor_result_nav;
pub mod editor_result_page;
pub mod editor_result_store;
pub mod editor_result_view;
pub mod editor_run;
pub mod editor_wiring;
pub mod editor_workspace;
pub mod explain_ports;
pub mod export_dialog_view;
pub mod function_manual;
pub mod history_panel_install;
pub mod sql_completion;
pub mod sql_explain_window;
pub mod sql_jump;
pub mod sql_lineage_window;
pub mod sql_panel;
pub mod sql_semantic;
pub mod sql_supply;
pub mod sql_translate;

/// 新窗口的界面字号与材质：所有「独立窗口」共用这一处口径。
///
/// 设置服务还没装（headless 测试 / 极早期启动）时**不改 rem、不套材质**：
/// 读全局会 panic，窗口不该因为设置尚未就绪就开不出来（集成测试正是这种时序）。
pub(crate) fn apply_window_settings(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    if !cx.has_global::<settings::model::Settings>() {
        return;
    }
    window.set_rem_size(gpui_kit::px(settings::SettingsService::font_size(cx)));
    settings::SettingsService::apply_window_material(window, cx);
}
