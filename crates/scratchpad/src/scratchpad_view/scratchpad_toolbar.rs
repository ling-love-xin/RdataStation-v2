// 责任: 草稿箱工具栏的目录与布局口径——8 个按钮的目录、出厂布局（左 6 右 2）、
// 设置串的解码、以及旧配置（`scratchpad.toolbar` 那份 BTreeMap）的一次性迁移。
//
// 边界: 只做「目录 ↔ 布局 ↔ 字符串」三者的换算，不画东西（面板在 `rds-toolbar-ui`、
// 工具栏在 `chrome.rs`）、不落盘（写设置在 `chrome.rs::persist_toolbar_cfg`）。
// 布局的排布规则一条都不在这里重写——移动 / 显隐 / 编码全走 `rds-toolbar`。
//
// 为什么单独成文件: 这三件事同生共死（目录改了迁移就要跟着改），而它们与视图状态无关；
// 放进 `scratchpad_view.rs` 会把面板口径混进渲染状态，放进 `chrome.rs` 又会让那个文件更大。

use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use settings::model::ToolbarButtonCfg;
use toolbar_layout::{Layout, Side, ToolbarItem};

/// 草稿箱工具栏按钮（⋯ 自定义面板里的目录；`⋯` 入口本身不在目录里——它恒显）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScratchpadToolbarItem {
    Search,
    NewFile,
    NewFolder,
    Reference,
    Import,
    /// 打开磁盘上的文件到编辑器（**原地打开**，不复制进草稿箱——复制是 [`Self::Import`]）
    Open,
    Sort,
    Refresh,
}

impl ScratchpadToolbarItem {
    /// 全部按钮（目录序：也是「没有 `order` 时」的默认次序）
    pub const ALL: [ScratchpadToolbarItem; 8] = [
        Self::Search,
        Self::NewFile,
        Self::NewFolder,
        Self::Reference,
        Self::Import,
        Self::Open,
        Self::Sort,
        Self::Refresh,
    ];

    /// 稳定标识（既是编码串里的名字，也是旧配置 `scratchpad.toolbar` 的键；与 `from_str` 互逆）
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::NewFile => "new_file",
            Self::NewFolder => "new_folder",
            Self::Reference => "reference",
            Self::Import => "import",
            Self::Open => "open",
            Self::Sort => "sort",
            Self::Refresh => "refresh",
        }
    }

    /// 稳定标识 → 按钮；未知标识返回 `None`（旧配置里出现陌生键时忽略）
    pub fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "search" => Self::Search,
            "new_file" => Self::NewFile,
            "new_folder" => Self::NewFolder,
            "reference" => Self::Reference,
            "import" => Self::Import,
            "open" => Self::Open,
            "sort" => Self::Sort,
            "refresh" => Self::Refresh,
            _ => return None,
        })
    }

    /// 出厂所在槽（左 6 右 2：排序与刷新贴右缘）
    pub fn default_side(self) -> Side {
        match self {
            Self::Sort | Self::Refresh => Side::Secondary,
            _ => Side::Primary,
        }
    }
}

impl ToolbarItem for ScratchpadToolbarItem {
    fn all() -> &'static [Self] {
        &Self::ALL
    }

    fn code(self) -> &'static str {
        self.as_str()
    }

    fn from_code(name: &str) -> Option<Self> {
        Self::from_str(name)
    }

    fn label(self) -> &'static str {
        // 与统一之前 ⋯ 菜单里的文案逐字一致（面板窄，长句会被省略号截掉）
        match self {
            Self::Search => "搜索入口",
            Self::NewFile => "新建文件",
            Self::NewFolder => "新建目录",
            Self::Reference => "引用入口",
            Self::Import => "导入入口",
            Self::Open => "打开文件",
            Self::Sort => "排序",
            Self::Refresh => "刷新",
        }
    }

    fn visible_by_default(self) -> bool {
        true
    }

    /// 草稿箱的按钮都可以藏——`⋯` 入口不在目录里，所以藏光了也还点得到它
    fn fixed_visible(self) -> bool {
        false
    }

    /// 出厂只有一段：左槽 6 个按钮之间没有竖线（统一之前就是这样，不擅自给用户造分组）
    fn default_groups() -> &'static [&'static [Self]] {
        &[&Self::ALL]
    }
}

/// 出厂布局：左 6 右 2
///
/// 新模型里组是换区的最小单位（组内的项不能换区），所以「左 6 右 2」= 主槽一组 6 项、
/// 副槽一组 2 项。**重置也回这里**（不是 `Layout::reset`——那会把副区清空变成单区）。
pub fn factory_layout() -> Layout<ScratchpadToolbarItem> {
    let mut primary: Vec<&str> = Vec::new();
    let mut secondary: Vec<&str> = Vec::new();
    for id in ScratchpadToolbarItem::ALL {
        match id.default_side() {
            Side::Primary => primary.push(id.as_str()),
            Side::Secondary => secondary.push(id.as_str()),
        }
    }
    let code = format!(
        "v2:{{{}}};{{{}}}",
        primary.join(","),
        secondary.join(",")
    );
    Layout::decode(&code).unwrap_or_else(Layout::default_layout)
}

/// 设置串 → 布局（空串 / 解不开都回出厂：布局是偏好，坏了不该让面板开不出来）
pub fn layout_from_code(code: &str) -> Layout<ScratchpadToolbarItem> {
    let code = code.trim();
    if code.is_empty() {
        return factory_layout();
    }
    Layout::decode(code).unwrap_or_else(factory_layout)
}

/// 旧配置（`scratchpad.toolbar`）→ 布局
///
/// 逐项口径与统一之前完全一致：
/// - 键不存在 = 显示 + 出厂槽；
/// - `side` 只有显式 `"right"` 才算右，其余一律左（旧 UI 的兜底）；
/// - `order >= 0` 参与全局排序，`-1` 用目录序（旧 UI 的 `default_order`）。
///
/// 旧配置没有「组」的概念，所以迁移结果不造分隔符。旧表**只读不写**：迁移结果只进内存，
/// 用户下次动面板才写新键（`persist_toolbar_cfg`），磁盘上的旧表原样留着供回退版本读。
pub fn layout_from_legacy(cfg: &BTreeMap<String, ToolbarButtonCfg>) -> Layout<ScratchpadToolbarItem> {
    let catalog_order = |id: ScratchpadToolbarItem| {
        ScratchpadToolbarItem::ALL
            .iter()
            .position(|x| *x == id)
            .unwrap_or(usize::MAX) as i32
    };
    let mut order: Vec<ScratchpadToolbarItem> = ScratchpadToolbarItem::ALL.to_vec();
    order.sort_by_key(|id| {
        cfg.get(id.as_str())
            .map(|c| c.order)
            .filter(|o| *o >= 0)
            .unwrap_or_else(|| catalog_order(*id))
    });

    let mut primary: Vec<String> = Vec::new();
    let mut secondary: Vec<String> = Vec::new();
    for id in order {
        let (side, visible) = match cfg.get(id.as_str()) {
            Some(c) => (
                if c.side == "right" {
                    Side::Secondary
                } else {
                    Side::Primary
                },
                c.visible,
            ),
            None => (id.default_side(), true),
        };
        let code = if visible {
            id.as_str().to_string()
        } else {
            format!("~{}", id.as_str())
        };
        match side {
            Side::Primary => primary.push(code),
            Side::Secondary => secondary.push(code),
        }
    }

    // 主槽空 = 旧配置把 8 个按钮全放右槽（坏数据）：编码串格式要求主槽非空，回出厂布局，
    // 而不是拿一个解不开的串让面板开不出来。
    if primary.is_empty() {
        return factory_layout();
    }
    let code = format!("v2:{{{}}};{{{}}}", primary.join(","), secondary.join(","));
    Layout::decode(&code).unwrap_or_else(factory_layout)
}

/// 布局 → 设置串；等于出厂布局时写空串（保持「空串 = 未定制」这一条语义）
pub fn code_of_layout(layout: &Layout<ScratchpadToolbarItem>) -> String {
    if *layout == factory_layout() {
        String::new()
    } else {
        layout.encode()
    }
}

/// 面板里每一项的图标（组件库的全量图标名；草稿箱不再自带 svg 路径）
///
/// 用 `assets::IconName`（全量 Lucide 目录）而非 `component::IconName`（精简枚举）：
/// 面板的 `CustomizeConfig` 收的就是前者，`Link` / `Inbox` 这些只在全量目录里。
pub fn icon_of_item(id: ScratchpadToolbarItem) -> Option<IconName> {
    Some(match id {
        ScratchpadToolbarItem::Search => IconName::Search,
        ScratchpadToolbarItem::NewFile => IconName::Plus,
        ScratchpadToolbarItem::NewFolder => IconName::Folder,
        ScratchpadToolbarItem::Reference => IconName::Link,
        ScratchpadToolbarItem::Import => IconName::Inbox,
        ScratchpadToolbarItem::Open => IconName::FolderOpen,
        ScratchpadToolbarItem::Sort => IconName::SortAscending,
        ScratchpadToolbarItem::Refresh => IconName::RefreshCw,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        ScratchpadToolbarItem, code_of_layout, factory_layout, layout_from_code, layout_from_legacy,
    };
    use settings::model::ToolbarButtonCfg;
    use std::collections::BTreeMap;
    use toolbar_layout::{Side, ToolbarItem as _};

    fn cfg(side: &str, visible: bool, order: i32) -> ToolbarButtonCfg {
        ToolbarButtonCfg {
            visible,
            side: side.to_string(),
            order,
        }
    }

    #[test]
    fn the_factory_layout_keeps_six_left_and_two_right() {
        let layout = factory_layout();
        let primary = layout
            .groups(Side::Primary)
            .into_iter()
            .flat_map(|group| group.items.iter().map(|item| item.id))
            .collect::<Vec<_>>();
        let secondary = layout
            .groups(Side::Secondary)
            .into_iter()
            .flat_map(|group| group.items.iter().map(|item| item.id))
            .collect::<Vec<_>>();
        assert_eq!(
            primary,
            vec![
                ScratchpadToolbarItem::Search,
                ScratchpadToolbarItem::NewFile,
                ScratchpadToolbarItem::NewFolder,
                ScratchpadToolbarItem::Reference,
                ScratchpadToolbarItem::Import,
                ScratchpadToolbarItem::Open,
            ],
            "左槽 6 个，且顺序与统一之前一致（引用在导入前）"
        );
        assert_eq!(
            secondary,
            vec![
                ScratchpadToolbarItem::Sort,
                ScratchpadToolbarItem::Refresh
            ],
            "排序与刷新贴右缘"
        );
        assert_eq!(
            layout.group_count(),
            2,
            "出厂两区各一组：组是换区单位，跨区不能同组"
        );
    }

    #[test]
    fn an_empty_or_broken_code_falls_back_to_the_factory_layout() {
        assert_eq!(layout_from_code(""), factory_layout());
        assert_eq!(layout_from_code("   "), factory_layout());
        assert_eq!(layout_from_code("unknown;x;y"), factory_layout());
        // 出厂布局编码后写空串（「空串 = 未定制」语义靠它成立）
        assert_eq!(code_of_layout(&factory_layout()), "");
    }

    #[test]
    fn a_customized_layout_round_trips_through_the_settings_string() {
        let mut layout = factory_layout();
        assert!(layout.set_visible(ScratchpadToolbarItem::Sort, false));
        // 组是换区单位：Refresh 在副区那一组里，换区搬的是整组
        let group = layout
            .group_of_item(ScratchpadToolbarItem::Refresh)
            .map(|(group, _)| group)
            .expect("刷新项在出厂布局里属于副区那一组");
        assert!(layout.flip_side(toolbar_layout::NodeRef::Group(group)));
        let code = code_of_layout(&layout);
        assert!(!code.is_empty(), "改过的布局必须真的写串");
        assert_eq!(layout_from_code(&code).encode(), layout.encode());
    }

    #[test]
    fn legacy_configuration_migrates_item_by_item() {
        // 旧表：搜索隐藏、新建文件放右、排序 order=0 / 刷新 order=1（全局重排）
        let mut legacy = BTreeMap::new();
        legacy.insert("search".to_string(), cfg("left", false, -1));
        legacy.insert("new_file".to_string(), cfg("right", true, -1));
        legacy.insert("sort".to_string(), cfg("right", true, 0));
        legacy.insert("refresh".to_string(), cfg("right", true, 1));
        legacy.insert("open".to_string(), cfg("left", true, 8));

        let layout = layout_from_legacy(&legacy);

        assert!(
            !layout.is_visible(ScratchpadToolbarItem::Search),
            "旧键 visible=false → 布局里的隐藏项（面板仍有一行可重开）"
        );
        assert_eq!(
            layout.side_of(ScratchpadToolbarItem::NewFile),
            Some(Side::Secondary),
            "旧键 side=right → 副槽"
        );
        assert_eq!(
            layout.side_of(ScratchpadToolbarItem::Import),
            Some(Side::Primary),
            "旧键不存在 → 出厂槽"
        );
        // 两槽的成员集合与旧表一致（一个不丢、一个不多）
        let mut migrated: Vec<ScratchpadToolbarItem> = layout
            .groups(Side::Primary)
            .into_iter()
            .chain(layout.groups(Side::Secondary))
            .flat_map(|group| group.items.iter().map(|item| item.id))
            .collect();
        migrated.sort();
        let mut expected = ScratchpadToolbarItem::ALL.to_vec();
        expected.sort();
        assert_eq!(migrated, expected);
    }

    #[test]
    fn a_legacy_table_that_puts_everything_right_falls_back_to_factory() {
        let mut legacy = BTreeMap::new();
        for id in ScratchpadToolbarItem::ALL {
            legacy.insert(id.as_str().to_string(), cfg("right", true, -1));
        }
        assert_eq!(
            layout_from_legacy(&legacy),
            factory_layout(),
            "主槽空的编码串解不开：坏数据回出厂，不能把面板搞成开不出来"
        );
    }

    #[test]
    fn every_catalog_item_has_a_stable_code_and_a_label() {
        for id in ScratchpadToolbarItem::ALL {
            assert_eq!(
                ScratchpadToolbarItem::from_code(id.code()),
                Some(id),
                "code / from_code 必须互逆"
            );
            assert!(!id.label().is_empty(), "面板要显示名");
        }
    }
}