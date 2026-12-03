//! rds-app — App Shell：组合窗口与 Feature 装配，不承载业务逻辑。
//!
//! 规范说明：本 crate 是 v2 骨架占位，按 GPUI-kit 编码规范组织：
//! 同一业务能力的 model / service / view / command / dialog / workflow 放在一起。
//! 迁移源与逐项映射见 `docs/migration/v1-to-v2-mapping.md`。
#![allow(dead_code)]

pub mod editor_adapter;
pub mod editor_gateway;
pub mod editor_install;
pub mod editor_keys;
pub mod editor_meta_migrate;
pub mod editor_meta_view;
pub mod editor_exec_pump;
pub mod editor_output_view;
pub mod editor_ports;
pub mod editor_result;
pub mod editor_result_actions;
pub mod editor_result_analysis;
pub mod editor_result_edit;
pub mod editor_result_exec;
pub mod editor_result_io;
pub mod editor_result_nav;
pub mod editor_result_store;
pub mod editor_result_view;
pub mod editor_run;
pub mod editor_wiring;
pub mod function_manual;
pub mod history_panel_install;
pub mod sql_lineage_window;
pub mod sql_panel;
pub mod sql_supply;
pub mod sql_translate;
