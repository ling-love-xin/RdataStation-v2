//! rds-settings — 骨架构造：把 `registry` 翻译成 gpui-kit `setting` 组件的
//! `Settings`（节 → 页，行 → 分组项），并挂载动作行 / 布局预览。
//!
//! 这是**构造期纯函数**（无 I/O、不改状态）：值读写经 `fields` 生成的闭包
//! 在 render / 事件期接到 global，本节只负责把登记表排进骨架。
//! 侧栏导航 / 搜索过滤 / 页面级 reset-all 由 gpui-kit `setting` 组件自带。

use shared::i18n::tr;
use std::rc::Rc;

use gpui_kit::App;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::setting::{SelectIndex, SettingGroup, SettingPage, Settings};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::{IntoElement as _, ParentElement as _, Styled as _, div, px};

use crate::fields;
use crate::registry::{self};
use crate::settings_page::SettingsHost;

/// 构造设置页骨架。
///
/// `notify`：任一设置项写入后要通知页面实体重读的闭包（在 `SettingsPage::new`
/// 里构造并传入）。
/// `initial_section`：打开时定位到的节 id（`None` = 首页）；未知 id 落回首页。
/// `section_seq`：运行期切节计数（`SettingsPage::select_section` 递增）。骨架的
/// keyed-state id 由它拼出——组件的选中页只在 state 新建时读默认值，换 id 才能
/// 让「窗口已开着再跳某一节」真正落过去（见 `settings_id`）。
pub fn build(
    host: &SettingsHost,
    notify: &Rc<dyn Fn(&mut App)>,
    initial_section: Option<&str>,
    section_seq: usize,
) -> Settings {
    let mut settings = Settings::new(settings_id(section_seq))
        // 分组卡片化：每个分组一个描边卡片（border + 圆角 + 内边距），
        // 与"无卡片平铺"相比分组边界更清楚，长节不显杂乱。
        .with_group_variant(GroupBoxVariant::Outline)
        // 侧栏导航显式 200px：窗口化后与两栏骨架观感一致；
        // 拖宽范围 160–360px 由组件默认（h_resizable，用户可自行调）。
        .sidebar_width(px(200.))
        .default_selected_index(SelectIndex {
            page_ix: page_index_for(initial_section),
            group_ix: None,
        });

    // 页序 = 导航分组顺序（`nav_groups::ordered_sections()`），不是登记顺序：
    // 侧栏按「连续同组」聚合成组节点，登记顺序会让同一组被别的组隔断（见
    // `registry/nav_groups.rs` 的连续性约束）。登记表本身与持久化 key 不动。
    for (ix, (section, section_label)) in registry::nav_groups::ordered_sections()
        .into_iter()
        .enumerate()
    {
        // 行按子分组归入带标题的分组卡片（对齐 gpui-kit demo 的两级导航）；
        // 单分组节（`group_label == None`，如布局 / 资产库）渲染为无名分组，
        // 对齐 demo 的 General 页。
        let page_groups = registry::page_groups(section);
        let mut groups: Vec<SettingGroup> = Vec::new();
        // 「项目」节：顶部先放宿主注入的项目列表，再放「当前项目设置」块
        // （概览 / 重命名 / 默认连接 / 存储 / 版本 / 危险区都在这里，不再有主窗口
        // 的项目设置浮层）。登记表不动（本节的「列表排序」行原样保留在最下方）。
        if section == "projects"
            && let Some(panel) = &host.projects_panel
        {
            groups.push(
                SettingGroup::new()
                    .title(tr("项目列表"))
                    .description(
                        "选择、切换、新建与管理项目；点「打开」直接切到该项目（离开前会先拦截未保存草稿）",
                    )
                    .item(fields::panel_item(panel.clone())),
            );
        }
        if section == "projects"
            && let Some(panel) = &host.project_settings_panel
        {
            groups.push(
                SettingGroup::new()
                    .title("当前项目设置")
                    .description(
                        "作用于当前打开的项目：重命名 / 描述 / 默认连接 / 存储结构 / 依赖 / 版本快照 / 归档与删除",
                    )
                    .item(fields::panel_item(panel.clone())),
            );
        }
        for (gid, glabel) in &page_groups {
            // 结果集面板：把「对齐」「着色」「背景色」「字体样式」四个登记组合并
            // 成一个「类型样式」矩阵（20 个碎行 → 1 个表格元素，行 = 数据族，
            // 列 = 对齐 / 着色 / 背景 / 字体）。
            // 登记表不动（20 个 SettingSpec 原样保留），这里是纯渲染层合并；
            // 「着色」「背景色」「字体样式」组随之跳过——矩阵已覆盖全部 15 项。
            if section == "result_panel" && *gid == "align" {
                let mut group = SettingGroup::new()
                    .title(tr("类型样式"))
                    .description("按数据族（数字 / 文本 / 时间 / 布尔 / BLOB）统一配置结果集网格的对齐、着色、背景与字体");
                group = group.item(fields::type_style_matrix(host, notify));
                groups.push(group);
                continue;
            }
            if section == "result_panel" && (*gid == "color" || *gid == "bg" || *gid == "font") {
                continue;
            }
            let mut group = SettingGroup::new();
            if let Some(label) = glabel {
                group = group.title(*label);
            }
            // 长节分组给一句说明（分组自解释，减少"杂乱"感）。
            if section == "result_panel" && *gid == "data" {
                group = group
                    .description("列头与单元格的值呈现：注释 / 类型徽标 / 数字格式 / NULL / 布尔");
            }
            // 布局分节：顶部先放左右侧边栏占比预览示意图。
            if section == "layout" && *gid == page_groups[0].0 {
                group = group.item(fields::layout_preview());
            }
            // SQL 格式化节：参数行之前放实时预览卡（改任何旋钮立即看到效果；
            // 格式化计算由装配层注入，见 fields::sql_format_preview）。
            if section == "sql_format" && *gid == page_groups[0].0 {
                group = group.item(fields::sql_format_preview());
            }
            for spec in registry::page_rows().filter(|s| s.section == section && s.group == *gid) {
                group = group.item(fields::value_item(spec, host, notify));
            }
            groups.push(group);
        }
        // 动作行（不是设置项，见 `fields::action_row`）：按节挂宿主提供的副作用，
        // 归入独立的「操作」分组（与设置项分开，不参与 reset-all）。
        let actions = action_rows(section, host);
        if !actions.is_empty() {
            groups.push(SettingGroup::new().title(tr("操作")).items(actions));
        }
        let mut page = SettingPage::new(section_label).groups(groups);
        // 侧栏归属组（`tr` 在渲染出口做，表里存原文——见 gpui-kit-dev 的
        // 「翻译三条铁律」第 1 条）。
        if let Some(group) = registry::nav_groups::group_of(section) {
            page = page.nav_group(tr(group));
        }
        // 页面级一句总览（登记表 label 归纳；分组 description 是组内细节）。
        if let Some(desc) = page_description(section) {
            page = page.description(desc);
        }
        // 首页头部右侧：打开配置文件入口（Q3）——鼓励直接手改 JSON 的场景；
        // 副作用经宿主桥 `on_open_settings_json`（settings 层不依赖文件系统）。
        if ix == 0 {
            let on_open = host.on_open_settings_json.clone();
            page = page.title_suffix(move |_window, _app| {
                Button::new("settings-open-json")
                    .ghost()
                    .small()
                    .icon(IconName::FileText)
                    .label(tr("配置文件"))
                    .tooltip("打开 settings.json（默认 JSON 编辑器）")
                    .on_click({
                        let on_open = on_open.clone();
                        move |_, window, app| on_open(window, app)
                    })
            });
        }
        settings = settings.page(page);
    }

    // 资源域三叶（原配置中心的认证 / 网络 / 环境）。三个页**恒在**：
    // 宿主没注入面板时组内给一句占位，而不是让侧栏出现一个点开空白的页
    // （页号也因此稳定，`page_index_for` 不依赖宿主状态）。
    //
    // 为什么不是四叶：`scope-and-reuse-rules.md` §9 U2 定不做「密钥来源」第四类资源。
    //
    // 顺序上排在最后——`ordered_sections()` 只有登记表的 14 节，这里追加的页
    // 天然落在「系统」组之后，形成第 6 个组「资源」。
    for &(section, label) in registry::nav_groups::RESOURCE_SECTIONS {
        let panel = match section {
            "auth" => host.auth_panel.clone(),
            "network" => host.network_panel.clone(),
            "env" => host.env_panel.clone(),
            _ => None,
        };
        let item = match panel {
            Some(panel) => fields::panel_item_with_notify(panel, notify.clone()),
            None => {
                let placeholder: crate::settings_page::PanelRender =
                    Rc::new(|_window, cx| {
                        div()
                            .w_full()
                            .p_4()
                            .text_sm()
                            .text_color(cx.theme().colors.muted_foreground)
                            .child(tr("资源面板尚未装配（首次渲染后可用）"))
                            .into_any_element()
                    });
                fields::panel_item(placeholder)
            }
        };
        let mut page = SettingPage::new(tr(label))
            .nav_group(tr(registry::nav_groups::RESOURCE_GROUP))
            .group(SettingGroup::new().item(item));
        if let Some(desc) = page_description(section) {
            page = page.description(desc);
        }
        settings = settings.page(page);
    }
    settings
}

/// 骨架的 keyed-state id：随切节计数变化（`0` = 首开）。
///
/// gpui-kit `Setting` 把选中页 / 搜索框存进 `window.use_keyed_state(id)`，
/// `default_selected_index` 只在 state 新建时读——id 不变就永远停在首次的页。
/// 运行期切节靠换 id 生效（`SettingsPage::select_section` 递增计数）。
pub(crate) fn settings_id(section_seq: usize) -> String {
    format!("rds-settings-{section_seq}")
}

/// 节 id → 骨架里的页序号（`None` / 未知 id → 0 = 首页）。
///
/// 侧栏导航由 gpui-kit `setting` 组件按 `SelectIndex { page_ix }` 选址，页面顺序与
/// `nav_groups::ordered_sections()` **一致**（不是登记顺序）；「从结果集齿轮进来
/// 直接落在结果集页」就靠它（对齐 DBeaver `ConfigAction` →
/// `PrefPageResultSetMain.PAGE_ID`）。
pub(crate) fn page_index_for(section: Option<&str>) -> usize {
    let Some(id) = section else { return 0 };
    let ordered = registry::nav_groups::ordered_sections();
    if let Some(ix) = ordered.iter().position(|(key, _)| *key == id) {
        return ix;
    }
    // 资源域四叶没有 SettingSpec（不进 `sections()`），页号接在登记节之后；
    // 四个页恒在（见 `build` 末尾），所以「14 + 资源索引」是稳定映射。
    registry::nav_groups::RESOURCE_SECTIONS
        .iter()
        .position(|(key, _)| *key == id)
        .map(|ix| ordered.len() + ix)
        .unwrap_or(0)
}

/// 页面级一句总览（从登记表行 label 归纳；缺省 None 不显示）。
fn page_description(section: &str) -> Option<&'static str> {
    match section {
        "appearance" => Some("主题模式、界面字号、界面语言与标签栏外观"),
        "connection" => Some("新建连接的默认行为（超时与传输安全）"),
        "editor" => Some("编辑行为与代码折叠（缩进 / 换行 / 格式化）"),
        "insight" => Some("分析引擎内存 / 语句超时 / 临时溢写上限与统计确认"),
        "layout" => Some("主窗口布局锁定与侧边栏宽度"),
        "logging" => Some("日志级别与动作入口"),
        "navigator" => Some("对象树显示（标签 / 徽标 / 筛选）与自动连接"),
        "notifications" => Some("自动消失、同类合并与弹出 / 系统通知开关"),
        "projects" => Some("项目列表（选择 / 切换 / 新建 / 管理）、当前项目设置与列表排序"),
        "resources" => Some(
            "归档（资产库）：表型资产的版本保留、资产列表排序、分组折叠与归档时预选分组",
        ),
        "result_panel" => Some("结果集网格的值呈现（对齐 / 着色 / 数据与显示）"),
        "scratchpad" => Some("便签工具栏与分区高度"),
        "sql_format" => Some(
            "SQL 格式化输出风格（Ctrl+Shift+F 与保存时格式化共用）；排版只调空白、不按方言（方言只用于转译与语义分析）",
        ),
        "startup" => Some("启动时显示的模块"),
        "auth" => Some("认证档案（global.db 表）：新建 / 编辑 / 删除，含被连接引用的计数"),
        "network" => Some("网络链路：SSH 隧道 / 代理 / SSL / 代理链，按类型填不同字段"),
        "env" => Some(
            "连接环境（dev / staging 等分组）与其安全策略：写操作确认、schema 白 / 黑名单",
        ),
        _ => None,
    }
}

/// 动作行（非设置项，见 `fields::action_row`）：按节从宿主桥取回调。
fn action_rows(
    section: &'static str,
    host: &SettingsHost,
) -> Vec<gpui_kit::component::setting::SettingItem> {
    let mut items = Vec::new();
    match section {
        "navigator" => {
            items.push(fields::action_row(
                "settings-open-cache",
                "缓存",
                "动作行（不是设置项）：打开缓存对话框，清理元数据缓存",
                "缓存管理…",
                host.on_open_cache.clone(),
            ));
            items.push(fields::action_row(
                "settings-open-type-short-map",
                "类型简称映射",
                "维护「数据库类型 → 简称」映射表（连接名称 `[简称]` 与徽标缩写共用；默认同徽标缩写，未登记类型回退类型名前 2 字母）",
                "维护映射表…",
                host.on_open_type_short_map.clone(),
            ));
        }
        "logging" => {
            items.push(fields::action_row(
                "settings-open-log-view",
                "查看日志",
                "动作行（不是设置项）：打开日志查看对话框（最近 500 条，可按级别与关键字筛）",
                "查看日志…",
                host.on_open_log_view.clone(),
            ));
            items.push(fields::action_row(
                "settings-open-log-dir",
                "日志目录",
                "动作行（不是设置项）：在系统文件管理器里打开日志所在目录",
                "打开日志目录",
                host.on_open_log_dir.clone(),
            ));
        }
        _ => {}
    }
    items
}

#[cfg(test)]
mod tests {
    use super::{page_index_for, settings_id};

    /// 齿轮入口定位：`Some("result_panel")` 必须落在该节在导航里的真实序号上
    /// （不是硬编码 0，否则「从结果集进来」会落到首页）；未知 id / None 回首页。
    #[test]
    fn page_index_lands_on_the_requested_section() {
        // 期望取自**建页用的**同一份顺序（`ordered_sections`），而不是登记顺序：
        // 侧栏页号以骨架的 page 顺序为准（见 `page_index_for` 的注释）。
        let sections = crate::registry::nav_groups::ordered_sections();
        let expected = sections
            .iter()
            .position(|(id, _)| *id == "result_panel")
            .expect("登记表里必须有结果集节");
        assert_eq!(page_index_for(Some("result_panel")), expected);
        assert_eq!(page_index_for(None), 0);
        assert_eq!(page_index_for(Some("no-such-section")), 0);
    }

    /// 切节靠换 keyed-state id：同一计数必须稳定（否则每帧重建丢用户选择），
    /// 不同计数必须不同（否则「窗口已开着再跳某节」停在旧页）。
    #[test]
    fn settings_id_changes_only_with_the_section_counter() {
        assert_eq!(settings_id(0), settings_id(0));
        assert_ne!(settings_id(0), settings_id(1));
        assert_ne!(settings_id(7), settings_id(8));
    }

    /// 资源域四叶的页号接在登记节之后，且彼此相邻、顺序与 `RESOURCE_SECTIONS` 一致。
    ///
    /// 这条是装配契约：`build` 在 14 页之后追加四页，`page_index_for` 若算错，
    /// 「打开设置 → 落在认证档案」会静默跳到别的页。
    #[test]
    fn resource_pages_sit_right_after_the_registry_sections() {
        let ordered_len = crate::registry::nav_groups::ordered_sections().len();
        for (ix, (id, _)) in crate::registry::nav_groups::RESOURCE_SECTIONS
            .iter()
            .enumerate()
        {
            assert_eq!(
                page_index_for(Some(*id)),
                ordered_len + ix,
                "资源叶 {id} 的页号应为 {ordered_len} + {ix}"
            );
        }
    }
}
