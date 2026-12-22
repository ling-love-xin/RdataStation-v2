//! 工作台 GPUI 组件（Phase A：数据源连接对话框；M1：项目视图宿主桥；
//! M4：数据库导航宿主桥；M7：Mock 面板宿主桥；M2：日志查看对话框）。

/// 加源向导（数据库源 / 文件源，四步；口径 `docs/architecture/layout/add-source-spec.md`）
pub mod add_source;
/// 数据对象「归档到分析库」确认窗口（表名可改；写库在后台，铁律 H 组第 35 条）
pub mod archive_dialog;
pub mod cache_dialog;
/// 「密钥」独立窗口（`analysis_credentials` 的增 / 删 / 概查；数据对象面板工具栏入口）
pub mod cred_manager;
/// 数据对象清单（面板与来源选择器共用的一层取数与身份规则）
pub mod data_objects;
pub mod data_objects_load;
/// 「进入分析引擎」窗口（结果集 / 源表 → 临时表 `rds_tmp` 或持久表 `analytics.main`；
/// 表名 + 注释，一律无前缀）
pub mod engine_table_dialog;
// 连接对话框已下沉 `rds-connection-dialog`（2026-10-15）：此处重导保持
// `crate::components::connection_dialog::*` 路径不变（editor.rs 等引用点零改动）。
pub use connection_dialog::components::connection_dialog;
pub mod dialog_helpers;
/// 「能力扩展」独立窗口（清单 + 详情 + 策略 + 用户连接；DuckDB 引擎扩展的唯一管理面）
pub mod engine_capabilities;
/// 分析引擎健康度面板（底栏「分析引擎」入口 → 底部 Sheet；只读快照 + 资源限制 + 会话处置）
pub mod engine_health;
/// 数据对象文件段的动作宿主（外部文件 → 归档成快照，铁律 D 组）
pub mod file_actions;
/// 数据对象「导出」窗口（目的地 / 格式 / 文件名一次问清；格式不再是工具栏状态）
pub mod export_dialog;
pub mod group_form_dialog;
pub mod group_manager_dialog;
pub mod insight_actions;
pub mod insight_new_dialog;
pub mod log_dialog;
pub mod mock_host;
pub mod nav_host;
/// 数据对象「属性」窗口（身份键 / 通道 / 寿命 / 列结构；右键入口）
pub mod object_props;
pub mod object_mask_dialog;
pub mod project_host;
/// 数据源设置窗口（源 / 文件 / 云 / 秘密 四 tab 的登记行 CRUD）
pub mod registry_settings;
pub mod resource_host;
pub mod result_set_actions;
pub mod saved_view_dialog;
pub mod scratchpad_host;
/// 来源选择器通用内核（洞察 / 联邦 / 结果集二次分析共用；当前洞察首个实装）
pub mod source_picker;
pub mod tag_assign_dialog;
pub mod tag_manager_dialog;
pub mod type_short_map_dialog;
/// 版本信息对话框（真机验证前核对提交 / 工作树，数据见 `crate::version`）
pub mod version_dialog;
pub mod visible_databases_dialog;
