//! 工作台外壳（workbench-shell）
//!
//! 定位：承接「面板状态 + 视图共用资产」，让 `workbench` 与**特性 crate**
//! （`database` / `scratchpad` / …）都能依赖它，从而解开视图下沉时的循环依赖。
//!
//! 为什么需要这一层：视图下沉到特性 crate 后，视图要用的面板状态与尺寸常量原本都在
//! `crates/workbench` 里；而 `workbench` 已经依赖那些特性 crate（`database` / `scratchpad`），
//! 于是「特性 crate → workbench」与「workbench → 特性 crate」构成环。把共用资产移到
//! 本 crate 后，依赖变成两侧都指向它，环被打断。
//!
//! 依赖方向：`workbench` → `workbench-shell`；`database` / `scratchpad`（下沉视图后）→ `workbench-shell`。
//! **本 crate 不得依赖任何特性 crate**（否则环会以另一种形状回来）。
//! 设计方案与逐步迁移计划见 `docs/architecture/layout/panels-coupling-plan.md` §8/§9。
//!
//! 现有资产：
//! - [`ui`]：面板 / 控件尺寸常量；
//! - [`tree`]：树 / 列表**行的共用原语**（激活条 / 展开指示 / 缩进 / 行高预算）；
//! - [`model`]：面板枚举、边栏模式、连接条目等**纯数据**；
//! - [`product_tokens`]：产品语义 token（主题取色的产品角色层）；
//! - [`db_icons`]：数据库类型 → 图标（微标）；
//! - [`result_style`]：结果集「类型样式」偏好模型（settings 持久化与 result_panel
//!   渲染消费共用的枚举 / 聚合，打破双向依赖）；
//! - [`panel_toolbar`]：面板顶部那一行的**统一容器**（高度 / 内距 / 分隔线 / 三槽 / 空态）；
//! - [`window_title`]：独立窗口标题栏的**统一形态**（图标 / 标题 / 副标题 + 开窗选项里的任务栏名同源）。

pub mod db_icons;
pub mod dock_chrome;
pub mod model;
pub mod panel_toolbar;
pub mod product_tokens;
pub mod result_style;
pub mod tree;
pub mod ui;
pub mod window_title;
