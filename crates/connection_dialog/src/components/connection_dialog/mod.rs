//! 数据源连接对话框（双壳：新建态页签 / 编辑态左树；管理引用覆盖层）。
//!
//! 基于 gpui-kit 组件（当前 vendor **0.12.x**；API 一律以 `vendor/gpui-base`、
//! `vendor/gpui-component` 本地源码为准，查证路径见 `.agents/skills/gpui-kit-dev/SKILL.md`）：
//! - 模态层：`window.open_dialog`（WorkbenchView 挂载 `Root::render_dialog_layer`）；管理器用嵌套 Dialog；
//! - 驱动/认证引用/网络引用/环境：`Select`（SearchableVec）；表单：`Form + Field + Input`；
//! - Tab 条与开关：`component::tab::TabBar`（`underline()` / `segmented()`）与
//!   `component::switch::Switch`（决策 #84 已完成自绘迁移，不再手写。）
//!
//! 现状范围（2026-12-08 校准，与 `pages::DialogShell` 同口径）：
//! - **新建态**：页签壳（常规 / 网络 / 高级），左栏是类型树 + 暂存列表；
//! - **编辑态**：左树壳，七行——连接设置（+ 网络通道 / 驱动属性 / 会话初始化）/ 常规 / 元数据 /
//!   错误和超时。两套壳共用同一批页面函数（不允许按 `editing` 分叉出两份表单）；
//! - 网络通道页：**只读展示**当前连接路径（直连 / 有序引用链）+ TLS 提示；协议链的增删改排序在
//!   配置中心「网络」域，页内只给「编辑档案」入口（架构 §14 #25 / #42）；
//! - 驱动属性页：key-value 覆盖表，键值随连接保存并注入驱动配置（见 `pages::driver_props_page` 的说明）；
//! - 常规页：环境与策略（含"已覆盖"标记）+ 过滤器 + 能力矩阵（只读）；
//! - 三管理器覆盖层：认证/网络/环境 CRUD（AES 密文落库）+ 引用联动（选中引用→字段只读→落库引用 ID）。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::base::StyledExt;
// 按钮 / 复选框 / 下拉的 `.disabled(bool)` 来自该 trait（Input 是本体方法，不需导入）。
use gpui_kit::base::Disableable as _;
use gpui_kit::base::input::Enter as InputEnter;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
// 名称备注的悬停卡片 / 编辑弹层（分组下拉已改用 `Select`，不再需要分体按钮与菜单组件）。
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::popover::Popover;
// 折叠加揭示动效（`motion_id` → 组件内 spring），分组标题行与内容体走它（决策 #108）。
use gpui_kit::component::collapsible::Collapsible;
// 列表空态（媒体槽 + 标题 + 说明）走组件 `Empty`，替代手搓的灰字提示。
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
// 字段标签走组件 `Label`（字号 / 行高 / 文本色 / 无障碍节点统一，替代手写 div 文本）。
use gpui_kit::component::label::Label;
// 侧栏列表（类型 = 小节 + 行；暂存草稿同款）：组件自带↑↓/Enter/Esc、悬停/选中态与虚拟滚动（决策 #107）。
use gpui_kit::component::list::{List, ListState};
use gpui_kit::component::scroll::ScrollableElement as _;
// 两列行的可拖动分栏：拖拽带 / 指针形状 / 握柄外观全部由组件给（决策 #134）。
use gpui_kit::component::resizable::{h_resizable, resizable_panel, ResizableState};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
// Tab 条 / 分段控件 / 开关：gpui-kit 0.7.1 组件（`Sizable` 提供 `.with_size(Size::…)`）。
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable as _, Size, Theme, WindowExt};
// kit 的窗口测试 API（`find` / `click_at` / `press`）按 `ElementId` 操作真实控件；
// 被查的元素要 `.id(...)` + `.test_support()` 才会登记观测快照（非测试构建零成本）。
// 注：`TestWindowExt` 在 `gpui_kit::test`（同样只在 test-support 下存在）。
use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use connection::model::{ConnectionScope, DataSourceSaveInput, NavigatorSettings};
use engine::persistence::auth_store::AuthConfig;
use engine::persistence::connection_org_store::ConnectionGroup;
use engine::persistence::driver_store::{DataSourceType, Driver};
use engine::persistence::env_store::Environment;
use engine::persistence::network_store::NetworkConfig;
use shared::i18n::{tr, tr_fmt};

use crate::commands::{DraftNext, DraftPrev, SaveConnection, TestConnection};
use crate::host::ConnectionDialogHost;
use crate::services::data_source_service::DataSourceService;
use connection::model::DataSource;

/// 认证类型（**规范键**：与 `url_params::inject_auth_into_url` 及
/// `inject_{ssh,proxy}_auth_from_auth_data` 的分支一一对应；字段声明见
/// `helpers::auth_field_specs`）。
const AUTH_TYPES: [&str; 6] = [
    "password",
    "ldap",
    "pg_class",
    "kerberos",
    "ssh_key",
    "proxy_pwd",
];
/// 网络配置类型（`network_configs.network_type` 的**规范键**，与
/// `parse_network_config_json` 的匹配键一一对应；不能写 UI 中文标签或大写变体）。
const NETWORK_TYPES: [&str; 4] = ["ssh", "proxy", "ssl", "chain"];

/// 元数据表单字段输入的键（认证 / 网络共用同一批输入实体；
/// 与 `helpers::{network_field_specs, auth_field_specs}` 的声明一一对应）。
/// 一次性创建全部输入（渲染期不建实体），按类型只显示子集。
const NET_FIELD_KEYS: [&str; 17] = [
    "host",
    "port",
    "username",
    "password",
    "key_path",
    "remote_host",
    "remote_port",
    "no_proxy",
    "verify",
    "ca",
    "cert",
    "key",
    "passphrase",
    "cert_path",
    "cert_key_path",
    "principal",
    "keytab_path",
];
/// SSL/TLS 模式（domain 枚举：与 `url_params` 的 SSL 参数注入对齐，非业务数据）。
const SSL_MODES: [&str; 5] = ["disable", "prefer", "require", "verify-ca", "verify-full"];
/// 作用域选项（与 `ConnectionScope` 对齐；只有「全局 / 项目」两值，没有第三态）。
const SCOPE_LABELS: [&str; 2] = ["仅全局", "仅项目"];
/// 分组下拉里「不属于任何分组」的选项值（选中即清空勾选态）。
pub const GROUP_NONE_LABEL: &str = "未分组";
/// 作用域分段按钮显示文本（短版，节省 Header 宽度）→ 写库用上的全称标签。
///
/// **显示**可跟着语言走（`tr("全局")` / `tr("项目")`），
/// **第二列**是 `scope_from_label` 认的语义值，与 `SCOPE_LABELS` 同源、不翻译——
/// 一旦把它 i18n 掉，`仅项目` 就解析不出来了（解析依赖字面值）。
fn scope_seg_labels() -> [(&'static str, &'static str); 2] {
    [
        (tr("全局"), SCOPE_LABELS[0]),
        (tr("项目"), SCOPE_LABELS[1]),
    ]
}
/// 能力矩阵为空时的提示（驱动未声明任何能力）。
const CAP_EMPTY_HINT: &str = "该驱动未声明任何能力（drivers.capabilities 为空）";
/// 凭据字段键（**掩码显示**）：与 `helpers::{auth_field_specs, network_field_specs}`
/// 中以这些键声明的行一一对应（连接表单的密码框同款处理）。
///
/// `chain` 类型没有结构化字段（直接填 JSON），不在其列；JSON 里的密码明文由用户自担。
const SECRET_FIELD_KEYS: [&str; 2] = ["password", "passphrase"];

// 页/块级拆分：原 `render.rs` 4300+ 行的巨型闭包按「页 + 块」切成独立文件，
// render.rs 只保留主闭包与 `ConnectionDialogState` 的装配逻辑。
mod draft_list;
mod footer;
// 只读身份条（身份编辑已下沉到 `pages/identity.rs`）。
mod header;
mod helpers;
mod managers;
// 编辑态左树导航（`List` + 委托，刀 1）。
mod nav_tree;
// 页面目录：节点模型 + 外壳判定 + 旧页签索引映射，以及 `pages/` 下的页面本体。
mod pages;
mod panels;
mod project_picker;
// 「保存后要重连吗」的纯判据（刀 9b 后半；闭包里只搬运，判据在这里单测）。
mod reconnect;
mod render;
mod result_row;
mod save_fingerprint;
mod side_panel;
mod staging;
mod state;
mod type_tree;

pub(crate) use footer::*;
pub(crate) use header::*;
pub(crate) use panels::*;
pub(crate) use result_row::*;
pub(crate) use save_fingerprint::*;
pub(crate) use side_panel::*;
pub use draft_list::DraftListDelegate;
pub(crate) use helpers::*;
pub(crate) use managers::*;
pub(crate) use nav_tree::NavTreeDelegate;
pub(crate) use pages::*;
pub(crate) use reconnect::*;
pub use project_picker::{
    PROJECT_NEW_LABEL, PROJECT_NONE_LABEL, PROJECT_OPEN_LABEL, ProjectItem, ProjectItemKind,
};
pub use staging::{ConnectionDraft, DraftNetRef};
pub(crate) use staging::saved_scope_short;
pub use type_tree::TypeTreeDelegate;
pub(crate) use type_tree::{TYPE_CATEGORIES, category_section_key};

/// 结果行级别（决定配色与是否有详情入口）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultLevel {
    /// 中性提示（进行中 / 状态说明）
    Info,
    /// 操作成功
    Success,
    /// 部分成功 / 需要注意（成功但有降级）
    Warning,
    /// 失败
    Error,
}

impl ResultLevel {
    /// 二元结果 → 级别（兼容旧式「成功 / 失败」调用）。
    pub fn from_ok(ok: bool) -> Self {
        if ok { Self::Success } else { Self::Error }
    }

    pub fn is_error(self) -> bool {
        matches!(self, Self::Error)
    }
}

/// 结果行内容：级别 + 摘要 + 可选详情。
///
/// 摘要用于一行展示；详情（如测试连接的完整错误原文）在点击「详情」时展开，可复制。
/// `detail` 为空时展开回退到摘要本身（过长摘要也能完整查看）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultLine {
    pub level: ResultLevel,
    pub summary: String,
    pub detail: Option<String>,
}

impl ResultLine {
    pub fn new(level: ResultLevel, summary: impl Into<String>) -> Self {
        Self {
            level,
            summary: summary.into(),
            detail: None,
        }
    }

    /// 附带详情（完整错误 / 服务端原文）。
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        if !detail.trim().is_empty() && detail != self.summary {
            self.detail = Some(detail);
        }
        self
    }

    /// 展开时显示的文本（无详情时回退到摘要）。
    pub fn detail_text(&self) -> &str {
        self.detail.as_deref().unwrap_or(self.summary.as_str())
    }
}

impl std::fmt::Display for ResultLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.summary)
    }
}

/// 写结果行（成功 / 失败二元；级别由此推导）。
///
/// 统一入口：此前调用点是「写 `result` + 设 `result_ok`」两步，容易漏其中一个。
pub(crate) fn set_result_ok(
    result: &Rc<RefCell<Option<ResultLine>>>,
    ok: bool,
    summary: impl Into<String>,
) {
    *result.borrow_mut() = Some(ResultLine::new(ResultLevel::from_ok(ok), summary));
}

/// 写结果行（显式分级：`Info` 用于「进行中」提示，`Warning` 用于“成功但有降级”）。
pub(crate) fn set_result(
    result: &Rc<RefCell<Option<ResultLine>>>,
    level: ResultLevel,
    summary: impl Into<String>,
) {
    *result.borrow_mut() = Some(ResultLine::new(level, summary));
}

/// 该字段键是否为凭据（掩码输入 + 眼睛按钮；见 [`SECRET_FIELD_KEYS`]）。
pub(crate) fn is_secret_field(key: &str) -> bool {
    SECRET_FIELD_KEYS.contains(&key)
}

/// 管理器列表条目：名称 + 类型 + 被引用计数（原型 §3.6 要求显示引用计数）。
#[derive(Clone, Debug)]
pub struct ManagerItem {
    pub name: String,
    /// 类型键（认证 `auth_type` / 网络 `network_type`；环境域为空）。
    ///
    /// 列表侧的「类型筛选」按它过滤；环境没有类型列，所以留空而不是造一个假类型。
    pub tpe: String,
    /// 引用该配置的连接数（全局库 + 当前打开项目）。
    pub refs: usize,
}

/// 配置域（三个管理器 / 未来配置中心页的页签顺序）。
///
/// 以前这里是裸 `usize`（0 认证 / 1 网络 / 2 环境），分派散落在 `managers.rs` 二十多处；
/// 换成枚举后，「哪一类」只在类型上表达一次，新增第四类时编译器会点名未覆盖的分支。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagerKind {
    /// 认证档案（`auth_configs`）。
    Auth,
    /// 网络档案（`network_configs`）。
    Network,
    /// 环境与策略（`environments` / `environment_policies`）。
    Env,
}

impl ManagerKind {
    /// 页签 / 侧栏显示顺序。
    pub const ALL: [Self; 3] = [Self::Auth, Self::Network, Self::Env];

    /// 序号（仅用于页签下标与缓存键，不再参与业务分派）。
    pub fn index(self) -> usize {
        match self {
            Self::Auth => 0,
            Self::Network => 1,
            Self::Env => 2,
        }
    }

    /// 由序号还原（越界 → `None`）。
    pub fn from_index(ix: usize) -> Option<Self> {
        Self::ALL.get(ix).copied()
    }

    pub fn is_auth(self) -> bool {
        matches!(self, Self::Auth)
    }

    pub fn is_network(self) -> bool {
        matches!(self, Self::Network)
    }

    pub fn is_env(self) -> bool {
        matches!(self, Self::Env)
    }

    /// 是否带「类型」列（认证 / 网络按类型切字段集；环境没有类型）。
    pub fn has_type_column(self) -> bool {
        !self.is_env()
    }
}

/// 管理器工作区（三个管理器共用；列表 + 新建/编辑表单，Entity 状态持久）。
pub struct ManagerWorkspace {
    pub kind: ManagerKind,
    pub items: Vec<ManagerItem>,
    /// 当前项目根（引用计数与删除守卫用；打开管理器时由宿主会话写入）。
    pub project_root: Option<String>,
    pub new_name: Entity<InputState>,
    pub new_type: Entity<SelectState<SearchableVec<SharedString>>>,
    pub new_data: Entity<InputState>,
    /// 网络配置字段输入（键 → 实体；`Network` 域按类型显示子集，`chain` 仍走 `new_data`）。
    pub net_inputs: Rc<RefCell<Vec<(&'static str, Entity<InputState>)>>>,
    /// 已缓存的字段声明所对应的网络类型（与 `net_specs` 配套，避免每帧重算）。
    pub net_specs_for: Rc<RefCell<String>>,
    /// 当前类型的网络配置字段声明（`helpers::network_field_specs` 的缓存）。
    pub(crate) net_specs: Rc<RefCell<Vec<NetFieldSpec>>>,
    /// 编辑中的条目名（Some = 更新既有条目，None = 新建）。
    pub editing: Option<String>,
    /// 列表 ⇄ 表单两态（false = 看列表，true = 表单已开）。
    ///
    /// 对话框里一屏高度有限：列表与表单同屏时，条目一多表单就被推到折叠线以下。
    /// 两态后「编辑 / 新建」先切到表单、`← 返回列表` 切回，与配置中心页原型一致。
    pub form_open: bool,
    /// 列表搜索词（按名称过滤；切域时清空）。只过滤显示，不动 `items`（被引用计数 / 删除仍是全量口径）。
    pub filter_text: Entity<InputState>,
    /// 列表类型筛选（`None` = 全部；只在认证 / 网络域有值）。切域时清空。
    pub type_filter: Option<String>,
    pub msg: Option<String>,
    // ---- 环境策略（`Env` 域展开面板）----
    /// 当前展开策略管理的环境名（None = 收起）。
    pub policy_env: Option<String>,
    pub policy_type: Entity<SelectState<SearchableVec<SharedString>>>,
    pub policy_enabled: Rc<Cell<bool>>,
    /// (策略类型标签, 策略 ID, 是否启用)。
    pub policies: Rc<RefCell<Vec<(String, String, bool)>>>,
    /// 编辑中的策略 ID（None = 新建）。
    pub policy_editing: Option<String>,
}

/// 建一份空的管理器工作区（输入实体一次性建好，渲染期不建实体）。
///
/// 对话框与配置中心页共用同一份构造：页面不是对话框的克隆，两处必须字段一致，
/// 否则同一档案在两个入口里字段集会对不上。
pub(crate) fn manager_workspace(window: &mut Window, cx: &mut App) -> ManagerWorkspace {
    let (new_name, new_data, _, _) = state_inputs(window, cx);
    // 网络配置字段输入（按类型显示子集；键固定，见 `NET_FIELD_KEYS`）：凭据类字段从一开始就是掩码输入。
    let net_inputs: Vec<(&'static str, Entity<InputState>)> = NET_FIELD_KEYS
        .iter()
        .map(|key| {
            let entity = if is_secret_field(key) {
                secret_input(window, cx)
            } else {
                cx.new(|cx| InputState::new(window, cx))
            };
            (*key, entity)
        })
        .collect();
    let new_type = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(
                AUTH_TYPES
                    .iter()
                    .map(|t| SharedString::from(*t))
                    .collect::<Vec<_>>(),
            ),
            None,
            window,
            cx,
        )
    });
    let policy_type = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(Vec::<SharedString>::new()),
            None,
            window,
            cx,
        )
    });
    let filter_text = cx.new(|cx| {
        let mut state = InputState::new(window, cx);
        state.set_placeholder(tr("搜索名称…"), window, cx);
        state
    });
    ManagerWorkspace {
        kind: ManagerKind::Auth,
        items: Vec::new(),
        project_root: None,
        new_name,
        new_type,
        new_data,
        net_inputs: Rc::new(RefCell::new(net_inputs)),
        net_specs_for: Rc::new(RefCell::new(String::new())),
        net_specs: Rc::new(RefCell::new(Vec::new())),
        editing: None,
        form_open: false,
        filter_text,
        type_filter: None,
        msg: None,
        policy_env: None,
        policy_type,
        policy_enabled: Rc::new(Cell::new(true)),
        policies: Rc::new(RefCell::new(Vec::new())),
        policy_editing: None,
    }
}

/// 对话框内在途的操作（按钮 loading + 重复触发保护）。
///
/// 服务层是同步 `block_on` 风格：测试 / 保存被放到后台执行（见 `render.rs` 的
/// `do_test` / `do_save`），期间必须挡住第二次触发，否则会并发建连 / 并发写库。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyOp {
    /// 空闲。
    None,
    /// 测试连接在途。
    Test,
    /// 保存在途。
    Save,
}

/// 两级网络测试的状态（纯 UI，不落库）。
///
/// 节点测试与整链测试共用；key 为 `node_id`（整链为空串）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NetTestState {
    Running,
    Ok(u64),
    Err(String),
}

/// 对话框状态（EditorPanel 持有；open_dialog builder 每次渲染重建 UI，状态持久）。
///
/// 泛型宿主 `H`：对话框不依赖具体面板类型，只要求宿主实现 [`ConnectionDialogHost`]
/// （workbench 侧为 `EditorPanel`）；`Entity<H>` 用于通知宿主重绘，`Rc<dyn ConnectionDialogHost>` 承载宿主能力。
pub struct ConnectionDialogState<H: 'static> {
    // ---- Phase A ----
    pub name: Entity<InputState>,
    pub url: Entity<InputState>,
    pub user: Entity<InputState>,
    pub pass: Entity<InputState>,
    pub driver: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 左侧栏「数据库类型」搜索框（过滤类型 / 驱动名）。
    pub driver_filter: Entity<InputState>,
    /// 数据源类型目录（侧栏分类树；来自 global.db `data_source_types`）。
    pub types: Rc<RefCell<Vec<DataSourceType>>>,
    /// 驱动目录（drivers 表；Header「驱动」= 驱动实现，仅当前类型下选项、显示短名如 sqlx）。
    pub drivers: Rc<RefCell<Vec<Driver>>>,
    /// 当前选中的数据源类型（type_id；侧栏选中态 + 条目类型徽标 + 驱动过滤）。
    pub selected_type: Rc<RefCell<String>>,
    /// 结果行（分级 + 摘要 + 可选详情；`None` = 无提示）。
    pub result: Rc<RefCell<Option<ResultLine>>>,
    /// 结果行详情是否展开（过长摘要 / 有详情时才渲染入口）。
    pub result_expanded: Rc<Cell<bool>>,
    // ---- Phase B ----
    pub remark: Entity<InputState>,
    /// 0 常规 / 1 网络 / 2 能力 / 3 驱动属性 / 4 高级。
    pub active_tab: Rc<Cell<usize>>,
    /// 编辑态左树的当前节点（新建态不使用，页签仍走 `active_tab`）。
    pub active_node: Rc<Cell<EditorNode>>,
    /// 当前选中类型是否属于「文件型库」（每帧由 render 写入；左树行集合与它同源）。
    ///
    /// 放这里而不是塞进委托的构造参数：编辑态改驱动会让行集合（有无「网络通道」）跟着变，
    /// 委托每帧读一次比"类型变了就重建列表"省事，也不丢选中态。
    pub nav_is_file_db: Rc<Cell<bool>>,
    /// 保存前缺口的清单（刀 9a：`render` 每帧按 `pages::missing_list` 刷新）。
    ///
    /// 三处读它：左树给这些节点打 `!`、保存/测试被拦下时跳到第一处缺口、拦截文案。
    /// 存整条 `Missing`（节点 + 文案）而不是只存节点：文案要在拦截那一刻现取，
    /// 分开存两次就会有两份可能不同步的数据。
    pub missing_nodes: Rc<RefCell<Vec<Missing>>>,
    /// 打开对话框时的保存指纹基线（刀 9b；`None` = 还没建立 → 一律视为有改动）。
    ///
    /// 由 `render` 在"驱动已解析 + 驱动属性默认值已同步"之后取一次，`open()` 每次都清空。
    /// 编辑态保存时若当前指纹与它相同 → 不写库、不重连（`updated_at` 不动）。
    /// 为什么不在 `open()` 里取：那一刻 `props` 还没被驱动的默认值填过，取了就必然与
    /// 保存时的输出不一致（假差异），UNCHANGED 也就永远不会成立。
    pub save_baseline: Rc<RefCell<Option<String>>>,
    /// 刀 9b：「保存后要按新配置重连吗」的待确认项（`Some` = 底部显示确认条）。
    ///
    /// 值是 `(连接 id, 连接名)`：id 送宿主去重连，名字只用于文案。只在三条同时成立时置位——
    /// 编辑中的这条连接**真要被写**（指纹判定有改动）、运行时**确实连着它**、且**还没问过**。
    pub reconnect_prompt: Rc<RefCell<Option<(String, String)>>>,
    /// 刀 9b：用户对上面那条询问的作答（`None` = 还没问过；`Some(true)` = 保存后重连）。
    ///
    /// 为什么要独立一份"已作答"：确认条收起来之后与"还没问过"都是空，光看
    /// `reconnect_prompt` 分不清，「保存并退出」重入时会反复追问。作答一次即放行。
    /// 落库失败时由续体重新置回 `None`（下次再问），不留"问过但那次数没保存成功"的错位。
    pub reconnect_decision: Rc<RefCell<Option<bool>>>,
    pub env: Entity<SelectState<SearchableVec<SharedString>>>,
    pub env_list: Rc<RefCell<Vec<Environment>>>,
    /// 认证方法（选项来自当前驱动的 `supported_auth_types`；连接时用于注入凭据）。
    pub auth_method: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 认证方法选项已按哪个驱动值加载（驱动变化时重建；None = 尚未加载）。
    pub auth_method_loaded_for: Rc<RefCell<Option<String>>>,
    pub auth_ref: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 认证引用模态里的类型 chips 当前筛选（跨帧保留；`None` = 全部）。
    ///
    /// 引用选择本身不再有独立实体：字段位直接由 `auth_list`（目录）+ `auth_ref`（名称）推出来，
    /// 选择动作经 `apply_auth_ref_pick` 写回 `auth_ref`。
    pub auth_ref_kind: Rc<RefCell<Option<String>>>,
    pub network_ref: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 网络引用模态的类型 chips 当前筛选（同 `auth_ref_kind`）。
    pub network_ref_kind: Rc<RefCell<Option<String>>>,
    /// 有序网络引用的权威副本（决策 #136）：回读整段存这里，UI 行列表按它排序 / 增删。
    pub(crate) network_refs: Rc<RefCell<Vec<DraftNetRef>>>,
    /// 每个引用行的展开视图（JSON 在状态里解析一次，render 只读）。
    pub(crate) network_rows: Rc<RefCell<Vec<NetRowView>>>,
    /// 多跳链行的展开态（纯 UI，不落库）。
    pub(crate) net_expanded: Rc<RefCell<Vec<String>>>,
    /// 两级测试结果（key = node_id；空串 = 整链）。
    pub(crate) net_tests: Rc<RefCell<std::collections::HashMap<String, NetTestState>>>,
    /// 自建链增删跳写库失败时的错误（chain_id + 文案；成功即清）。
    pub(crate) net_chain_edit_error: Rc<RefCell<Option<(String, String)>>>,
    /// 网络资源候选（自建链「＋ 添加跳」用）：只带展示字段，`config` 恒为空。
    pub(crate) net_resources: Rc<RefCell<Vec<helpers::RefEntry>>>,
    pub auth_list: Rc<RefCell<Vec<AuthConfig>>>,
    pub network_list: Rc<RefCell<Vec<NetworkConfig>>>,
    /// 「被引用 N 处」计数缓存（档案 id → 引用处数）：与目录同一批在 `refresh_meta` 里取齐，
    /// render 只按当前引用的 id 查表，不做 I/O。
    pub auth_ref_counts: Rc<RefCell<std::collections::HashMap<String, usize>>>,
    pub network_ref_counts: Rc<RefCell<std::collections::HashMap<String, usize>>>,
    /// 「保存凭据」开关（P0-4，2026-10-24）：`false` = 密码不落库（仅会话可用）。
    pub save_credentials: Rc<Cell<bool>>,
    /// 「显示系统对象」开关（P1 导航设置，2026-10-25）：`true` = 导航树不隐藏系统 catalog/schema。
    pub show_system_objects: Rc<Cell<bool>>,
    /// 连接设置「连接方式」：主机（字段编辑位）/ URI（URI 是编辑位，反解析回字段）。
    pub conn_mode: Rc<Cell<ConnMode>>,
    /// URI 模式的反解析游标：记录上次已解析的 URI 文本，同一串不重复解析（避免每帧覆盖字段）。
    pub uri_parsed_for: Rc<RefCell<String>>,
    /// PostgreSQL 附加项「显示所有数据库」（落连接 `options.show_all_databases`）。
    pub show_all_databases: Rc<Cell<bool>>,
    /// Oracle 附加项「服务名 / SID」（落连接 `options.oracle_naming`）。
    pub oracle_naming: Rc<Cell<OracleNaming>>,
    /// 「连接安全（SSL/TLS）」卡片总开关（用户 2026-11-30）：默认关 = 卡片收起、SSL 字段禁用、
    /// 不写 `advanced_options.ssl`；开 = 卡片展开可配。属对话框级状态，不单列落库。
    pub ssl_enabled: Rc<Cell<bool>>,
    pub cache_path: Entity<InputState>,
    /// 「会话初始化」页：默认 schema（空 = 服务端 / 库默认，不下发语句）。
    pub session_schema: Entity<InputState>,
    /// 「会话初始化」页：保活空闲秒数（空 = 继承驱动默认；落 `driver_properties.keepalives_idle`）。
    pub session_keepalive: Entity<InputState>,
    /// 「会话初始化」页：查询前 SQL（刀 13；多行。空 = 不注入）。
    ///
    /// 落 `advanced_options.session.pre_query_sql`；消费点在
    /// `engine::services::sql_service::execute` 的非事务分支——**每条用户语句前**跑一次。
    /// 用 `TextareaState` 而不是 `InputState`：前置语句常是多行（多条 `SET` / 带注释），
    /// 单行框会把换行吞掉，用户看到的和执行的就不一样了。
    pub session_pre_query: Entity<TextareaState>,
    /// 「会话初始化」页：Bootstrap SQL（刀 14；多行。空 = 不执行）。
    ///
    /// 落 `advanced_options.session.bootstrap_sql`；消费点分两处（首连 + 每次重连），
    /// 实现在 `engine::services::session_init::apply_bootstrap`——**每次建连成功后**跑一次。
    /// 只放行会话设置类语句（SET / USE / RESET / ALTER SESSION / PRAGMA，拒 `SET GLOBAL` /
    /// `SET PERSIST` / `PRAGMA writable_schema` / `rds_global`）。
    pub session_bootstrap: Entity<TextareaState>,
    /// Bootstrap 单条失败是否只告警继续（落 `session.bootstrap_ignore_errors`，DBeaver 同项）。
    ///
    /// 白名单违规不受它影响：配置错误永远当场失败，放过只会让人以为配好了。
    pub session_bootstrap_ignore_errors: Rc<Cell<bool>>,
    /// 「错误和超时」页：建连超时毫秒（空 = 继承全局；落 `advanced_options.timeouts.connect_ms`）。
    pub error_connect_ms: Entity<InputState>,
    /// 当前选中环境下的启用策略（来自 `environment_policies`，供高级 Tab 覆盖勾选）。
    /// 元素：(策略类型, 中文标签, 配置摘要)。
    pub env_policies: Rc<RefCell<Vec<(String, String, String)>>>,
    /// 已勾选的策略覆盖（存策略类型，与 `advanced_options.policy_overrides` 对应）。
    pub policy_override_keys: Rc<RefCell<Vec<String>>>,
    /// 策略清单已按哪个环境加载（环境切换时重查；None = 尚未加载）。
    pub env_policies_loaded_for: Rc<RefCell<Option<String>>>,
    pub props: Rc<RefCell<Vec<(String, String)>>>,
    /// 驱动属性页的**默认值同步标记**：`(上次同步的驱动 id, 当时写入的默认值)`。
    ///
    /// 属性页的默认值来自**驱动声明**（`drivers.driver_properties`，见
    /// `engine/src/driver/declaration.rs`）：换驱动时按新驱动重填，避免把上一个实现的键留在页面上
    /// （sqlx 静默忽略未知键，`mysql_async` / `tokio-postgres` **直接报错**——留着就是连不上）。
    /// 当前值 ≠ 当时写入的默认值 = 用户手改过 → **不覆盖**（不静默丢用户的输入）。
    /// 同步点在 `render`（与 `auth_method_loaded_for` / `fields_synced_for` 同一约定）。
    pub props_synced: Rc<RefCell<(Option<String>, Vec<(String, String)>)>>,
    pub prop_key: Entity<InputState>,
    pub prop_val: Entity<InputState>,
    pub mgr: Rc<RefCell<ManagerWorkspace>>,
    // ---- Phase C：编辑 / 作用域 / SSL ----
    /// 编辑中的连接 ID（Some = 编辑既有连接，None = 新建）。
    pub editing_id: Rc<RefCell<Option<String>>>,
    /// 作用域（仅全局 / 仅项目）。
    pub scope: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 项目根路径（作用域含项目侧时必需；.RSmeta 项目目录）。
    ///
    /// **数据载体，不渲染输入框**（#18）：项目根由「项目」下拉写入（选中项目 / 「打开现有目录…」
    /// / 「＋ 新增项目」三条路径），保存 / 测试 / 快照同步 / 分组同步均读它。
    /// 不再提供手输路径的入口（历史遗留的「手动输入路径…」选项已在决策 #26/#28 中移除）。
    pub project_path: Entity<InputState>,
    /// 标签输入（逗号分隔；保存时解析为 JSON 数组写入 `tags` 并同步 `connection_tags`）。
    pub tags_input: Entity<InputState>,
    /// 标签芯片编辑「新标签」输入（点加号弹层里；回车提交为标签）。
    pub tag_entry: Entity<InputState>,
    /// 已有标签名（加号弹层的「选择标签」列表；与导航检索同一批，来自 `connection_tags`）。
    pub tag_suggestions: Rc<RefCell<Vec<String>>>,
    /// 项目分组目录（项目级；未打开项目为空）。
    pub groups: Rc<RefCell<Vec<ConnectionGroup>>>,
    /// 分组勾选态（id, name, checked）——多对多，保存时替换成员关系。
    pub group_checks: Rc<RefCell<Vec<(String, String, bool)>>>,
    /// 分组下拉（单分组：与导航栏同一份项目分组；"未分组" = 清空）。
    ///
    /// 与 `group_checks` 的关系：下拉是**唯一编辑位**，勾选态是落库载体——谁改都同步另一侧。
    pub group_sel: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 分组卡「＋ 新建分组」输入行是否展开（纯 UI 态，不落库）。
    pub group_new_open: Rc<Cell<bool>>,
    /// 新建分组名称输入（提交时名称非空才建组）。
    pub group_new_name: Entity<InputState>,
    /// SSL/TLS 模式。
    pub ssl_mode: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 连接设置字段（网络型可编辑；与 Header URI 双向同步，URI 仍是落库权威）。
    pub host_input: Entity<InputState>,
    pub port_input: Entity<InputState>,
    pub db_input: Entity<InputState>,
    /// 字段同步标记：上次完成同步的（驱动 id, URL）。
    /// 两个方向靠它避免循环：URL 变了 → 反向填字段；字段变了 → 用 `rebuild_url_from_fields` 回写 URL。
    pub fields_synced_for: Rc<RefCell<Option<(String, String)>>>,
    /// 地址输入占位按驱动变化（每帧写入）。
    pub url_placeholder_for: Rc<RefCell<String>>,
    /// 驱动派生数据缓存（表单字段 / 能力 / 认证方法）；由 `driver_derived()` 按需刷新，
    /// 避免渲染期每帧解析声明 JSON（§6 决策 #67）。
    pub(crate) driver_derived: Rc<RefCell<DriverDerived>>,
    /// 驱动「来源 + 最近同步」（D8d）：`driver id → DriverSource`，来自 `driver_operations`
    /// 的 `declare_sync` 最新行。与驱动目录一起在 `refresh_meta` 里读一次，render 只读它。
    pub(crate) driver_sources:
        Rc<RefCell<std::collections::HashMap<String, DriverSource>>>,
    /// 编辑回读时**未能当场定位**的驱动值（记录的 `db_type` / `driver_id`）。
    ///
    /// `open` → `load_for_edit` 发生在驱动目录加载（首帧 `refresh_meta`）**之前**，
    /// 那时目录为空、按驱动反查不到类型；若就这么算了，左侧类型树无选中、驱动下拉为空
    /// （USIT 反馈过“编辑 sqlite 连接却看不到类型/徽标”）。这里先记下驱动值，
    /// 目录就绪后由 `replay_pending_driver_locator` 重放一次定位（命中即清空）。
    pub pending_driver_value: Rc<RefCell<Option<String>>>,
    pub ssl_ca: Entity<InputState>,
    pub ssl_cert: Entity<InputState>,
    ssl_key: Entity<InputState>,
    /// 暂存列表（多连接连续编辑；见原型设计 §2.2）：未保存草稿快照 + 已保存条目占位。
    pub drafts: Rc<RefCell<Vec<ConnectionDraft>>>,
    /// 侧栏「暂存列表」（`List` 组件；与类型列表同一套做法）。
    ///
    /// 同 `type_tree`：`open()` 里懒建（需要 `Rc<Self>` 与面板 / 宿主句柄）。
    pub draft_list: Rc<RefCell<Option<Entity<ListState<DraftListDelegate<H>>>>>>,
    /// 当前编辑条目索引（暂存列表光标）。
    pub draft_cursor: Rc<Cell<usize>>,
    /// 元数据（引用列表 / 类型 / 驱动目录）是否已拉取：
    /// dialog builder 每次渲染都会执行，不加标记会反复建 runtime + 查库（hover 即卡顿）。
    /// 每次「打开对话框」入口会重置为 false（见 `EditorPanel::request_*`）。
    pub meta_refreshed: Rc<Cell<bool>>,
    /// 项目选择下拉（项目名 + 路径左右结构；末项为「＋ 新增项目」）。
    pub project_sel: Entity<SelectState<SearchableVec<ProjectItem>>>,
    /// 下拉选项 → 路径映射（项目名, 路径）；「新增项目」项路径为空。
    pub project_options: Rc<RefCell<Vec<(String, String)>>>,
    /// 当前项目会话快照（名称, 路径）；由 `open()` 从 `Shared::project` 写入，供项目下拉使用。
    pub session_project: Rc<RefCell<Option<(String, String)>>>,
    /// 单列大纲分组的折叠态（仅 UI 偏好，不落库）：在列 = 已折叠，缺省 = 展开。
    pub collapsed_sections: Rc<RefCell<Vec<String>>>,
    /// 在途操作（测试 / 保存）：按钮 loading + 重复触发保护（`BusyOp::None` = 空闲）。
    pub busy: Rc<Cell<BusyOp>>,
    /// 是否已因「必填项缺失」被拦下过一次（拦截后才把缺口字段标红；
    /// 打开对话框就标红会显得像报错，老手看到的应该是干净表单）。
    pub blocked_hint: Rc<Cell<bool>>,
    /// 侧栏「数据库类型」列表（`List` 组件；小节 = 分类）。
    ///
    /// `open()` 里懒建（委托要拿对话框自身的 `Rc`，`new()` 里还拿不到）。
    pub type_tree: Rc<RefCell<Option<Entity<ListState<TypeTreeDelegate<H>>>>>>,
    /// 编辑态左树（`List` 组件；行 = `pages::nav_nodes`）。
    ///
    /// 与 `type_tree` 同样在 render 里懒建（委托要拿对话框自身的 `Rc`）。
    /// 新建态不用它，但把它建好放在这里没有代价——切到编辑态就是现成的。
    pub nav_tree: Rc<RefCell<Option<Entity<ListState<NavTreeDelegate<H>>>>>>,
}

/// 创建一个**掩码显示**的单行输入（凭据：密码 / 私钥口令）。
///
/// 掩码只影响渲染：`InputState::value()` 仍是真实文本（否则保存下去的就是一串圆点）。
fn secret_input(window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).masked(true))
}

fn state_inputs(
    window: &mut Window,
    cx: &mut App,
) -> (
    Entity<InputState>,
    Entity<InputState>,
    Entity<InputState>,
    Entity<InputState>,
) {
    (
        cx.new(|cx| InputState::new(window, cx)),
        cx.new(|cx| InputState::new(window, cx)),
        cx.new(|cx| InputState::new(window, cx)),
        cx.new(|cx| InputState::new(window, cx)),
    )
}

#[cfg(test)]
mod manager_kind_tests {
    use super::ManagerKind;

    /// 序号与枚举必须一一对应：配置中心页的侧栏下标、字段声明缓存键都靠它。
    #[test]
    fn index_roundtrip_covers_all_domains() {
        for (ix, kind) in ManagerKind::ALL.iter().enumerate() {
            assert_eq!(kind.index(), ix);
            assert_eq!(ManagerKind::from_index(ix), Some(*kind));
        }
        assert_eq!(ManagerKind::from_index(3), None);
    }

    /// 「带类型列」只对认证 / 网络成立；环境没有类型维度（改造时最容易写漏的一处）。
    #[test]
    fn type_column_only_on_typed_domains() {
        assert!(ManagerKind::Auth.has_type_column());
        assert!(ManagerKind::Network.has_type_column());
        assert!(!ManagerKind::Env.has_type_column());
        // 互斥：任何一类只能命中一个判定。
        for kind in ManagerKind::ALL {
            let hits = [kind.is_auth(), kind.is_network(), kind.is_env()]
                .into_iter()
                .filter(|v| *v)
                .count();
            assert_eq!(hits, 1, "{kind:?} 的域判定必须且只能命中一个");
        }
    }
}
