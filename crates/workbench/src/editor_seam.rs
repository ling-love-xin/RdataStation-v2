// 责任: 工作台与编辑器实现之间的唯一接缝（插座 + 契约），本模块不 import 任何编辑器 crate。
//
// 背景与约束（对应 `docs/architecture/editor/editor-design-optimal-2026-11.md` §10.1 与
// `tools/editor-gates.ps1` ② 之三）：
// - 工作台只允许经 `rds-app` 的 adapter 触达编辑器；`use editor_model / editor_ui /
//   editor_runtime / editor_services::` 不得出现在 `crates/app` 之外。
// - 因此工作台**不能**拿编辑器类型当参数或返回值。这里只用两种东西：
//   1. 不透明字符串钥匙 [`DocKey`]（工作台只当它是一个 key，不解释其内容）；
//   2. `gpui_kit` 自己的类型（`AnyElement` / `Window` / `App`）。
// - 具体实现由 `rds-app` 提供（M5-3b 下一步），工作台只负责保存插座、摆位、转发点击。
//
// 契约口径：
// - `open_*` 由工作台的事件路径（导航 / 拖拽 / Quick Open / 文件树）调用，**必须**带 `Window`；
//   返回值只用于让工作台把新面板挂进 dock，失败时给出可直接展示的中文原因。
// - `panel(key)` 每帧调用一次，返回的闭包捕获的是**实体句柄**（不是每帧重建视图）：
//   调用方只能 `update` + `into_any_element`，不得在闭包里 new 一个视图。
// - `documents()` 只读快照（标题 / 脏标 / 只读标），供 tab 条与状态栏；不得在里面做 I/O。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::dock::DockArea;
use gpui_kit::{AnyElement, App, Entity, Window};

/// 文档钥匙：工作台侧的不透明标识。
///
/// 只做「同一个 / 不同一个」的比较与展示，不解析内容。编辑器侧用自己的文档号填充，
/// 工作台**不得**把它当路径或数据库 id 使用。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocKey(String);

impl DocKey {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 一份文档在 tab 条 / 状态栏上需要的全部信息（只读快照）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentFace {
    pub key: DocKey,
    /// 展示标题（已由编辑器侧定好：文件名或「未命名 N」）。
    pub title: String,
    pub dirty: bool,
    pub read_only: bool,
}

/// 一次**文件**打开的回执：钥匙 + 这次是不是只做了"激活已开文档"。
///
/// 为什么要这一位：打开路径上有一次性副作用（草稿的预选连接只对**新建**文档生效，
/// 否则会覆盖用户在同路径文档里手改过的绑定），工作台必须知道这次到底是新建还是复用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedDoc {
    pub key: DocKey,
    /// `true` = 同路径文档已经在编辑器里，本次只激活、没重读文件（内容不会被冲掉）。
    pub activated: bool,
}

/// 单个文档面板的挂载闭包：捕获实体句柄，调用时只做 update + into_any_element。
pub type PanelFactory = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// 工作台对编辑器的全部需求（闭合后 workbench 不再需要旧 `editor` crate）。
///
/// 只列工作台**自己发起**的动作；编辑器内部行为（执行、补全、结果集、历史）不经过这里——
/// 那是编辑器 crate 内部的事，工作台不参与。
pub trait EditorGateway {
    /// 当前打开的全部文档（tab 条顺序即返回顺序）。
    fn documents(&self) -> Vec<DocumentFace>;

    /// 当前活动文档（没有文档时为 `None`）。
    fn active(&self) -> Option<DocKey>;

    /// 取某个文档的面板挂载闭包；钥匙不认识时返回 `None`（工作台据此不建 tab）。
    ///
    /// 只给"内容元素"，**不注册进 Dock**：Dock 要的是 `PanelHandle`（标签名 / 脏点 / zoom
    /// 入口都在那一层），而面板类型只有 `rds-app` 认识。要真正挂上，用 [`Self::mount`]。
    fn panel(&self, key: &DocKey) -> Option<PanelFactory>;

    /// 把某个文档的面板挂进中央 Dock（`DockPlacement::Center`，多 tab 合并到同一组）。
    ///
    /// 为什么是工作台传 `area` 而不是实现方自己记：`DockArea` 是宿主状态，工作台本来就是
    /// 它的属主；实现方只负责"把实体包成 `PanelHandle` 并注册"这一步（那一步需要面板的具体
    /// 类型，工作台不认得——门禁 ② 之四）。`Err(原因)` = 面板还没建好／钥匙不认识。
    fn mount(
        &self,
        key: &DocKey,
        area: &Entity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String>;

    /// 打开一条查询：`sql` 为空 = 新建空文档；`run` = 打开后立即执行；
    /// `conn` = 要绑定的连接 id（`None` = 未绑定，文档只读）。
    ///
    /// 失败原因必须是可直接展示的中文（不返回错误类型：工作台不解释错误码）。
    fn open_query(
        &self,
        sql: &str,
        run: bool,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String>;

    /// 打开一个文件（同路径已在编辑器里时由实现方负责只激活、不重读）。
    ///
    /// `read_only` 是「项目只读」这类外部约束；文件自身能否编辑不在这里判断。
    /// `conn` 是打开时就该预选的连接（草稿带绑定 / 发起方判定）；`None` = 不绑定，文档只读。
    /// 已打开的同路径文档**不**改绑：连接归已开的这份文档说了算。
    fn open_file(
        &self,
        path: &Path,
        read_only: bool,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<OpenedDoc, String>;

    /// 往当前活动文档尾部追加一段 SQL（导航拖拽 / 「生成 SQL」共用）。
    ///
    /// 需要窗口是因为实现方要写编辑内核（`EditorState` 的文本变更走窗口回调）。
    fn append_sql(&self, snippet: &str, window: &mut Window, cx: &mut App);

    /// 切到某个文档（tab 点击 / Quick Open 命中）。
    fn focus(&self, key: &DocKey, cx: &mut App);

    /// 把某个文档的光标落到第 `line` 行第 `column` 列（**0 起**），并把该行滚进视口。
    ///
    /// 用途：搜索结果「打开并跳到第 N 行」、草稿书签、跳行命令。行列换算与滚动都是编辑器
    /// 内核的事（工作台不自己算行高），所以这里只传目标行列。
    /// `Err(原因)` = 面板还没建好／钥匙不认识。
    fn reveal(
        &self,
        key: &DocKey,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String>;

    /// 另存为：把这份文档的当前文本写到 `path`。
    ///
    /// 路径由调用方用**宿主自己的文件对话框**选好（`App::prompt_for_new_path`），接缝不负责发问；
    /// 成功后文档路径 / 标题跟着换，`DocumentId` 不变（结果集 / 书签继续有效）。
    /// `Err(原因)` = 文档没打开 / 只读文档不许写 / 落盘失败（均为可直接展示的中文串）。
    fn save_as(&self, key: &DocKey, path: &Path, cx: &mut App) -> Result<(), String>;

    /// 普通保存（`ctrl-s`）：写回文档当前路径，不换路径也不换标题。
    ///
    /// 成功返回落盘路径（供状态栏提示与"已保存"回声）；`Err(原因)` 里有一类是"这份文档还没有
    /// 落点"，那种情况调用方应改走 [`Self::save_as`]，而不是把它当失败丢掉。
    fn save(&self, key: &DocKey, cx: &mut App) -> Result<std::path::PathBuf, String>;

    /// 关闭某个文档。
    ///
    /// `Err(原因)` = 拒绝关闭（未保存改动等），工作台据此不关 tab、把原因显示出来；
    /// 成功才由工作台摘 tab。
    fn close(&self, key: &DocKey, cx: &mut App) -> Result<(), String>;
}

/// 插座：`Shared` 里的一个槽位，装配期由 `rds-app` 放入实现。
///
/// 与 `Shared::editor_bridge`（连接对话框的两个闭包）同一手法：工作台不持有实现类型，
/// 只持有 `Rc<dyn EditorGateway>`；未装时全部动作静默为空（面板显示空态）。
pub type GatewaySlot = Rc<RefCell<Option<Rc<dyn EditorGateway>>>>;

/// 空插座。
pub fn slot() -> GatewaySlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取实现（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn gateway(slot: &GatewaySlot) -> Option<Rc<dyn EditorGateway>> {
    slot.borrow().clone()
}

/// 文档元数据检查器：绝对路径 + 当前项目根（`None` = 项目外）→ 属性面板要画的分组
/// （空 vec = 这份文件没有文档级元数据）。
///
/// 为什么是独立插座、不作为 `EditorGateway` 的方法：属性面板在**编辑区之外**（草稿箱右键），
/// 而且文档可能还没打开（编辑区里没有这个 `DocKey`），拿不到 `documents()` 里的对应项；
/// 元数据按**路径**定位才是对的语义。实现方是 `rds-app`（只有它认识 `editor_model` 的两层元数据
/// 与 `WorkbenchMeta` 的读写口径），工作台只当"一段可调用的读取器"，不 import 编辑器 crate。
///
/// 项目根为什么**当参数传**而不是让实现方持有 `Shared`：插座挂在 `Shared` 上，
/// 检查器再持一个 `Shared` 克隆就成了 `Shared → 槽 → 检查器 → Shared` 的 Rc 环（永不释放）。
pub type MetaInspector =
    Rc<dyn Fn(&std::path::Path, Option<&std::path::Path>) -> Vec<shared::doc_meta_view::MetaGroup>>;

/// 检查器插座（与 [`GatewaySlot`] 同手法：未装配时读方拿到空 vec）。
pub type MetaInspectorSlot = Rc<RefCell<Option<MetaInspector>>>;

/// 空检查器插座。
pub fn meta_slot() -> MetaInspectorSlot {
    Rc::new(RefCell::new(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::Shared;

    /// 记录调用的假实现：工作台侧只验证「插座能装能取、动作原样转发」。
    struct FakeGateway {
        calls: RefCell<Vec<String>>,
        documents: Vec<DocumentFace>,
    }

    impl FakeGateway {
        fn new(documents: Vec<DocumentFace>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                documents,
            }
        }

        fn log(&self, what: &str) {
            self.calls.borrow_mut().push(what.to_string());
        }
    }

    impl EditorGateway for FakeGateway {
        fn documents(&self) -> Vec<DocumentFace> {
            self.documents.clone()
        }

        fn active(&self) -> Option<DocKey> {
            self.documents.first().map(|face| face.key.clone())
        }

        fn panel(&self, key: &DocKey) -> Option<PanelFactory> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return None;
            }
            self.log("panel");
            // 闭包内容由 app 侧的真实现填；这里只证明「拿得到闭包」，不构造元素
            Some(Rc::new(|_window, _cx| unreachable!("socket 测试不调用面板闭包")))
        }

        /// 假实现只记一次调用：真注册要面板具体类型，socket 层不该拿得到实体
        fn mount(
            &self,
            key: &DocKey,
            _area: &Entity<DockArea>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(format!("没有这份文档：{}", key.as_str()));
            }
            self.log(&format!("mount:{}", key.as_str()));
            Ok(())
        }

        fn open_query(
            &self,
            sql: &str,
            run: bool,
            conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<DocKey, String> {
            self.log(&format!(
                "open_query:{sql}:{run}:{}",
                conn.unwrap_or("<none>")
            ));
            Ok(DocKey::new("doc-1"))
        }

        fn open_file(
            &self,
            path: &Path,
            read_only: bool,
            conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<OpenedDoc, String> {
            self.log(&format!(
                "open_file:{}:{read_only}:{}",
                path.display(),
                conn.unwrap_or("<none>")
            ));
            Ok(OpenedDoc {
                key: DocKey::new("doc-2"),
                activated: false,
            })
        }

        fn append_sql(&self, snippet: &str, _window: &mut Window, _cx: &mut App) {
            self.log(&format!("append_sql:{snippet}"));
        }

        fn focus(&self, key: &DocKey, _cx: &mut App) {
            self.log(&format!("focus:{}", key.as_str()));
        }

        fn reveal(
            &self,
            key: &DocKey,
            line: usize,
            column: usize,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(format!("没有这份文档：{}", key.as_str()));
            }
            self.log(&format!("reveal:{}:{line}:{column}", key.as_str()));
            Ok(())
        }

        fn save_as(&self, key: &DocKey, path: &Path, _cx: &mut App) -> Result<(), String> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(format!("没有这份文档：{}", key.as_str()));
            }
            self.log(&format!("save_as:{}:{}", key.as_str(), path.display()));
            Ok(())
        }

        fn save(
            &self,
            key: &DocKey,
            _cx: &mut App,
        ) -> Result<std::path::PathBuf, String> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(format!("没有这份文档：{}", key.as_str()));
            }
            self.log(&format!("save:{}", key.as_str()));
            Ok(std::path::PathBuf::from(format!("{}.sql", key.as_str())))
        }

        fn close(&self, key: &DocKey, _cx: &mut App) -> Result<(), String> {
            self.log(&format!("close:{}", key.as_str()));
            Ok(())
        }
    }

    fn face(key: &str) -> DocumentFace {
        DocumentFace {
            key: DocKey::new(key),
            title: format!("{key}.sql"),
            dirty: false,
            read_only: false,
        }
    }

    /// 编译期事实：接缝必须对象安全（`Rc<dyn EditorGateway>` 是三处装配点的落地形态）。
    #[test]
    fn gateway_is_object_safe() {
        fn assert_object_safe(_: &dyn EditorGateway) {}
        let fake = FakeGateway::new(vec![face("a")]);
        assert_object_safe(&fake);
    }

    #[test]
    fn slot_is_empty_until_assembled() {
        let shared = Shared::with_connections(Vec::new(), None);
        assert!(shared.editor_gateway().is_none());
    }

    #[test]
    fn installed_gateway_is_visible_through_clones() {
        let shared = Shared::with_connections(Vec::new(), None);
        let fake = Rc::new(FakeGateway::new(vec![face("a")]));
        shared.install_editor_gateway(fake.clone());
        let clone = shared.clone();
        let got = clone.editor_gateway().expect("插座应跨克隆共享");
        assert_eq!(got.documents(), vec![face("a")]);
        drop(got);
        assert_eq!(Rc::strong_count(&fake), 2);
    }

    #[test]
    fn second_install_replaces_the_first() {
        let shared = Shared::with_connections(Vec::new(), None);
        shared.install_editor_gateway(Rc::new(FakeGateway::new(vec![face("a")])));
        let second = Rc::new(FakeGateway::new(vec![face("b")]));
        shared.install_editor_gateway(second.clone());
        let got = shared.editor_gateway().expect("插座非空");
        assert_eq!(got.documents(), vec![face("b")]);
        drop(got);
        assert_eq!(Rc::strong_count(&second), 2);
    }

    #[test]
    fn panel_factory_only_exists_for_known_documents() {
        let fake = FakeGateway::new(vec![face("known")]);
        assert!(fake.panel(&DocKey::new("known")).is_some());
        assert!(fake.panel(&DocKey::new("unknown")).is_none());
    }

    #[test]
    fn doc_keys_compare_and_expose_their_raw_form() {
        assert_eq!(DocKey::new("x"), DocKey::new("x"));
        assert_ne!(DocKey::new("x"), DocKey::new("y"));
        assert_eq!(DocKey::new("doc-1").as_str(), "doc-1");
    }

    #[test]
    fn meta_inspector_is_empty_until_assembled_and_sees_the_real_path() {
        let shared = Shared::with_connections(Vec::new(), None);
        assert!(shared.doc_meta_groups(std::path::Path::new("C:/a.sql")).is_empty());

        shared.install_doc_meta_inspector(Rc::new(
            |path: &std::path::Path, root: Option<&std::path::Path>| {
                let mut group = shared::doc_meta_view::MetaGroup::new("文档（随文件）");
                group.push("语言", "sql", shared::doc_meta_view::MetaOrigin::Portable);
                group.push(
                    "路径",
                    path.to_string_lossy().to_string(),
                    shared::doc_meta_view::MetaOrigin::Derived,
                );
                group.push(
                    "项目根",
                    root.map(|root| root.display().to_string())
                        .unwrap_or_else(|| "（项目外）".to_string()),
                    shared::doc_meta_view::MetaOrigin::Derived,
                );
                vec![group]
            },
        ));
        let groups = shared.clone().doc_meta_groups(std::path::Path::new("C:/a.sql"));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].rows.len(), 3);
        assert_eq!(groups[0].rows[1].value, "C:/a.sql");
    }
}
