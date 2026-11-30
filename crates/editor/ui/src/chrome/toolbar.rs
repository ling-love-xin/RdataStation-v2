// 责任: 面板工具栏的内容模型——只回答"这一格按钮叫什么、在哪一组、亮不亮、按下去发哪个标签"，
// 不持有任何视图状态、不碰 `Button` 组件、不派发动作。
//
// 边界：命令清单与谓词全部来自 `model::command::COMMANDS`，本文件只做三件事——
//   1. 按 `Place::Toolbar` 过滤（顺序仍取命令表顺序，不另排）；
//   2. 把扁平表切成视觉分组（组间由渲染侧插 `Separator`）；
//   3. 把两个"开关型"命令（书签 / 语言服务）映射成 `toggled`。
// 新增组 = 改 `group_of` 一处；表外 id 返回 `None`，由测试钉死"工具栏不得出现未知命令"。

use editor_model::command::{SpecView, UiState};
use editor_model::ids::CommandId;

/// 工具栏分组（从左到右的顺序即枚举顺序）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// 保存 / 另存为 / 打开
    File,
    /// 注释 / 格式化
    Edit,
    /// 执行 / 运行脚本
    Run,
    /// 书签
    Navigate,
    /// 导出结果
    Output,
    /// 语言服务开关
    Lsp,
}

impl Group {
    /// 组标题（右键菜单与命令面板的标题复用同一套词）
    pub const fn title(self) -> &'static str {
        match self {
            Group::File => "文件",
            Group::Edit => "编辑",
            Group::Run => "运行",
            Group::Navigate => "导航",
            Group::Output => "结果",
            Group::Lsp => "语言服务",
        }
    }
}

/// 工具栏里的一格
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub group: Group,
    pub id: CommandId,
    pub title: &'static str,
    /// `dispatch` 的稳定标签（点下去交给 ui dispatch 映射）
    pub action: &'static str,
    pub enabled: bool,
    /// 开关型命令的当前状态（书签已打 / 语言服务已开）
    pub toggled: bool,
}

/// 一次渲染用的工具栏快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarModel {
    entries: Vec<Entry>,
}

impl ToolbarModel {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 本帧出现的组（顺序 = `Group` 枚举顺序）
    pub fn groups(&self) -> Vec<Group> {
        let mut out: Vec<Group> = Vec::new();
        for entry in &self.entries {
            if !out.contains(&entry.group) {
                out.push(entry.group);
            }
        }
        out
    }

    /// 这一格是不是某组的第一格（渲染侧在这里之前插竖分隔线）
    pub fn starts_group(&self, index: usize) -> bool {
        match (index, index.checked_sub(1).and_then(|i| self.entries.get(i))) {
            (0, _) => true,
            (_, None) => true,
            (_, Some(prev)) => {
                self.entries
                    .get(index)
                    .map(|cur| cur.group != prev.group)
                    .unwrap_or(false)
            }
        }
    }

    pub fn by_group(&self, group: Group) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.group == group)
            .collect()
    }
}

/// 从命令表 + 状态位算出本帧工具栏
///
/// `bookmarked` = 光标所在行已有书签；`lsp_on` = 语言服务对本文档处于开启态。
/// 两者都只影响 `toggled`（亮不亮仍由谓词决定，避免"开关看着是开的但点不动"）。
pub fn build(spec: &SpecView, ui: &UiState, bookmarked: bool, lsp_on: bool) -> ToolbarModel {
    let mut entries = Vec::new();
    for command in editor_model::command::placed(editor_model::command::Place::Toolbar) {
        let Some(group) = group_of(command.id) else {
            // 表内命令必有组；这里不 panic，靠测试 `toolbar_covers_every_toolbar_command` 拦住
            continue;
        };
        let toggled = match command.id.as_str() {
            "editor.toggle-bookmark" => bookmarked,
            "editor.toggle-lsp" => lsp_on,
            _ => false,
        };
        entries.push(Entry {
            group,
            id: command.id,
            title: command.title,
            action: command.action.tag(),
            enabled: command.enabled(spec, ui),
            toggled,
        });
    }
    ToolbarModel { entries }
}

/// 命令 id → 组（唯一映射表；**命令表里每一条都必须在这里登记**，
/// 工具栏只取其中 `Place::Toolbar` 的那几条，菜单取全部）
pub fn group_of(id: CommandId) -> Option<Group> {
    let group = match id.as_str() {
        "editor.save" | "editor.save-as" | "editor.open" | "editor.close" | "editor.history" => {
            Group::File
        }
        "editor.toggle-comment" | "editor.format" | "editor.complete" => Group::Edit,
        "editor.execute"
        | "editor.execute-current"
        | "editor.execute-selection"
        | "editor.execute-new-set"
        | "editor.run-script"
        | "editor.execute-all" => Group::Run,
        "editor.toggle-bookmark"
        | "editor.next-bookmark"
        | "editor.prev-bookmark"
        | "editor.bookmark-note" => Group::Navigate,
        "editor.export-result" => Group::Output,
        "editor.toggle-lsp" | "editor.signature-help" | "editor.function-manual" => Group::Lsp,
        _ => return None,
    };
    Some(group)
}
