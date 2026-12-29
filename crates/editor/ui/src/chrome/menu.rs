// 责任: 右键菜单的内容模型——把命令表按语义切成若干个带标题的节（"文件 / 编辑 / 运行 / 导航 /
// 语言服务 / 结果"），每节内的顺序、可用性、开关态都由本层算定；渲染侧只按 id 挂事件。
//
// 边界：`PopupMenu` 不暴露内部项（上游只给 `is_empty()`），所以"菜单长什么样"必须是本文件的
// 纯函数结果，窗口测试不许去读菜单结构（gpui-kit-dev 的既有口径）。

use editor_model::command::{Place, SpecView, UiState};
use editor_model::ids::CommandId;
use editor_model::spec::Shape;

use super::toolbar::Group;

/// 一节菜单
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub group: Group,
    pub items: Vec<Item>,
}

/// 一条菜单项
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: CommandId,
    pub title: &'static str,
    pub action: &'static str,
    pub enabled: bool,
    /// 开关型命令的当前状态（菜单项渲染成勾选态）
    pub toggled: bool,
}

/// 菜单快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuModel {
    sections: Vec<Section>,
}

impl MenuModel {
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    /// 全部项（顺序 = 节顺序 + 节内顺序；用于"无遗漏"断言与命令面板取数）
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.sections
            .iter()
            .flat_map(|section| section.items.iter())
    }

    pub fn find(&self, id: CommandId) -> Option<&Item> {
        self.items().find(|item| item.id == id)
    }
}

/// 菜单节的顺序（固定，不随文档类型变化；只随语言能力置灰）
const ORDER: &[Group] = &[
    Group::File,
    Group::Edit,
    Group::Run,
    Group::Navigate,
    Group::Output,
    Group::Lsp,
];

/// 从命令表 + 状态位算出本帧菜单
///
/// 只取 `Place::Menu`；与工具栏不同的是**不按 `group_of` 之外的规则过滤**——工具栏少一个命令
/// 属于漏按钮，菜单少一个命令属于功能不可达，所以这里对表外 id 刻意保留（组归属未知才丢弃）。
pub fn build(spec: &SpecView, ui: &UiState, bookmarked: bool, lsp_on: bool) -> MenuModel {
    let mut sections: Vec<Section> = Vec::new();
    for group in ORDER {
        sections.push(Section {
            group: *group,
            items: Vec::new(),
        });
    }
    for command in editor_model::command::placed(Place::Menu) {
        let Some(group) = super::toolbar::group_of(command.id) else {
            continue;
        };
        let Some(section) = sections.iter_mut().find(|section| section.group == group) else {
            continue;
        };
        let toggled = match command.id.as_str() {
            "editor.toggle-bookmark" => bookmarked,
            "editor.toggle-lsp" => lsp_on,
            // 遇错即停（刀 D-8）：勾选态取快照位，菜单不自存
            "editor.stop-on-error" => ui.stop_on_error,
            _ => false,
        };
        section.items.push(Item {
            id: command.id,
            title: command.title,
            action: command.action.tag(),
            enabled: command.enabled(spec, ui),
            toggled,
        });
    }
    // 空节不渲染（例如只读态下"结果"节仍有导出项，这里只防未来某组一个命令都不在菜单）
    sections.retain(|section| !section.items.is_empty());
    MenuModel { sections }
}

/// 形状在菜单里的展示名（文件节的"新建"类动作由宿主提供时用它做副标题）
pub fn shape_label(shape: Shape) -> &'static str {
    match shape {
        Shape::Single => "单文档",
        Shape::Cells => "单元格",
    }
}
