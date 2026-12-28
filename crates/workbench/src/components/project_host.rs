//! 项目视图的宿主桥（M1 / A3）
//!
//! `project` crate 自带项目视图（`project::ui`），但不依赖 workbench 与 settings；
//! 工作台在这里把 `Shared` 的状态句柄、视图重绘、编辑区、排序偏好与打开后刷新
//! 注入为 `ProjectUiHost`。

use std::rc::Rc;

use gpui_kit::*;

use crate::editor_seam::EditorGateway;
use crate::panels::Shared;
use crate::view::WorkbenchView;

/// 重绘桥：把 `WeakEntity<WorkbenchView>` 包成项目视图可调用的 notifier。
///
/// 用弱引用以避免宿主 ↔ 视图的引用环（host 存在 `WorkbenchView` 字段里）。
struct ViewNotifier(WeakEntity<WorkbenchView>);

impl project::ui::ProjectUiNotifier for ViewNotifier {
    fn notify(&self, cx: &mut App) {
        let _ = self.0.update(cx, |_, cx| cx.notify());
    }
}

/// 编辑区桥：把 M1 的未保存草稿拦截接到**编辑器文档**上（B12）
///
/// 旧实现只读 `EditorService` 的文档列表；那套随旧编辑器退场（刀 B）。
/// 现在草稿真相在编辑器实现里，工作台只经接缝读：未命名（`DocumentFace::untitled`）+
/// 文本非空 = 需要看管的草稿。
///
/// **接缝为唯一源**（刀 B-2b）：B-1a 的「接缝优先、旧 `EditorShared` 兜底」双源已删除——
/// 旧服务不再产生新文档（面板已换新栈），那条兜底只会把切换前的历史状态带进判定。
/// 网关未装（构造期首帧之前）或接缝里没有任何文档，草稿清单就为空，不另找第二份真相。
///
/// 为什么持 `Shared` 而不是装配时取一次 `Rc<dyn EditorGateway>`：`build_host` 跑在
/// 工作台构造期，此时 `rds-app` 还没把网关装进插座（装配顺序：工作台先建、应用后装）。
/// 插座是 `Rc<RefCell<Option<…>>>`，每次用时现取，装没装都对。
///
/// 口很窄：有路径的文档是真实文件，项目切换不该碰它们。
struct EditorBridge {
    shared: Shared,
    /// 宿主句柄（只有 `clear` 要它：关面板需要 Dock 与窗口）
    host: WeakEntity<WorkbenchView>,
}

impl EditorBridge {
    /// 编辑器网关（未装配 → `None`）
    fn gateway(&self) -> Option<Rc<dyn EditorGateway>> {
        self.shared.editor_gateway()
    }

    /// 草稿清单（统一成字符串钥匙）：返回 `(草稿, 当前活动钥匙)`
    fn drafts(&self, cx: &App) -> (Vec<(String, String)>, Option<String>) {
        drafts_from(self.gateway(), cx)
    }
}

/// 草稿清单的取值规则（独立成函数：`EditorBridge` 要 `WeakEntity` 宿主，测不了它本身）
///
/// 规则：只认接缝。未命名（`DocumentFace::untitled`）+ 文本非空 = 要看管的草稿；
/// 控制台档（`transient`）**不算草稿**：它的内容只活到关闭那一刻，收进项目根的草稿
/// 等于把一个"关掉就该没"的东西偷偷存下来；网关未装 / 接缝无文档 → 空清单（不退回旧服务）。
fn drafts_from(
    gateway: Option<Rc<dyn EditorGateway>>,
    cx: &App,
) -> (Vec<(String, String)>, Option<String>) {
    let Some(gateway) = gateway else {
        return (Vec::new(), None);
    };
    let faces = gateway.documents();
    let active = gateway.active().map(|key| key.as_str().to_string());
    let drafts = faces
        .into_iter()
        .filter(|face| face.untitled && !face.transient)
        .filter_map(|face| {
            let content = gateway.content(&face.key, cx)?;
            (!content.trim().is_empty()).then(|| (face.key.as_str().to_string(), content))
        })
        .collect();
    (drafts, active)
}

/// 从草稿清单里挑"要存哪一份"：活动优先，否则第一份（用户看得到哪份就存哪份）
fn pick_draft(drafts: &[(String, String)], active: Option<&str>) -> String {
    let found = active.and_then(|key| {
        drafts
            .iter()
            .find(|(draft, _)| draft == key)
            .map(|(_, sql)| sql.clone())
    });
    found
        .or_else(|| drafts.first().map(|(_, sql)| sql.clone()))
        .unwrap_or_default()
}

impl project::ui::ProjectEditorBridge for EditorBridge {
    fn is_dirty(&self, cx: &App) -> bool {
        !self.drafts(cx).0.is_empty()
    }

    fn sql(&self, cx: &App) -> String {
        let (drafts, active) = self.drafts(cx);
        pick_draft(&drafts, active.as_deref())
    }

    fn clear(&self, window: &mut Window, cx: &mut App) {
        // 关掉未命名文档 = 草稿已处理（已另存到项目根 / 用户选择丢弃）
        let _ = self.host.update(cx, |view, cx| {
            view.close_untitled_editor_documents(window, cx)
        });
    }

    /// `clear` 之后草稿已不存在（未命名文档已关）——不需要另一个“清脏”动作
    fn mark_clean(&self) {}
}

/// 组装项目视图宿主（在 `WorkbenchView::new` 中调用一次）。
pub fn build_host(
    shared: &Shared,
    entity: WeakEntity<WorkbenchView>,
) -> project::ui::ProjectUiHost {
    let save_sort: Rc<dyn Fn(project::ui::ProjectSort, &mut App)> =
        Rc::new(|sort, cx| settings::SettingsService::set_project_sort_mode(sort.key(), cx));

    let on_opened = {
        let shared = shared.clone();
        let view = entity.clone();
        Rc::new(move |cx: &mut App| {
            let root = shared.project.borrow().as_ref().map(|p| p.root.clone());
            tracing::info!(root = ?root, "【探针】on_opened：项目已打开/切换完成，宿主刷新连接与资源");
            // 刀 4（2026-12-10）：分析引擎的根 = 项目库文件，**换项目就是换根**。
            // 必须先把上一个项目的实例与根连接拆掉，再发布新底座——否则旧根连接还攥着
            // 上个项目的 `analytics.duckdb`（Windows 单句柄：切回来会撞
            // `File is already open ... same PID`），实例上的克隆也还指着旧库。
            rebuild_analysis_engine();
            crate::services::analysis_bases::sync(root.as_deref());
            // 刀 D2：示例项目的演示资产（`resources/` 文件档 + 分析库表档）必须**先于**下面的
            // 刷新落地，否则资产面板与草稿箱会先取到空清单、要用户手动刷新才看得见。
            // 只对内置示例项目生效（自建项目默认没有），幂等且失败只告警。
            crate::services::sample_seed::seed_if_sample(root.as_deref());
            // 欢迎页必须随「有项目」退场：`welcome_forced` 只在标题栏「回家」里被置 true，
            // 早先没有任何复位点，于是开过一次项目后欢迎 tab 会一直留在中央 tab 组里，
            // 切项目后看到的仍是项目列表（而不是编辑器）。
            shared.welcome_forced.set(false);
            refresh_after_open(&shared, cx);
            // 项目锁可能随这次打开换了一档（只读项目 / 另一实例占用）：已打开的文档要立刻
            // 跟着变，不能等下次打开。工作台不认识锁的维度，只喊一声（M7-1c）。
            refresh_editor_locks(&shared, cx);
            // M6：资产库列表随项目切换重新取数——面板可能正开着，不重取会一直
            // 显示上一项目的存档（“切了项目但内容没变”是最难发现的一类错）。
            // 草稿箱同一理由：loaded 缓存不失效会残留上一项目的内容（需手动刷新）。
            if let Some(view) = view.upgrade() {
                view.update(cx, |this, cx| {
                    this.request_resources_refresh(cx);
                    this.request_scratchpad_refresh(cx);
                    // 名册里的「当前」标记要跟着换：否则刚切过去的项目在列表里还是旧标记。
                    this.refresh_project_picker(cx);
                });
            }
        })
    };

    // #21：关闭项目 → 连接列表按无项目作用域刷新（只剩全局 G_），清掉残留
    // P_；选中与导航缓存一并归零（同一 refresh_after_open 逻辑，root=None）。
    let on_closed = {
        let shared = shared.clone();
        let view = entity.clone();
        Rc::new(move |cx: &mut App| {
            // 【探针】关项目这条路径以前完全没有日志，实机出问题是"看不见发生了什么"。
            // 与 `on_opened` 的那条对齐：真机验证时日志里能对上"关 → 中央 tab 落位"。
            tracing::info!("【探针】on_closed：项目已关闭，中央 tab 待落回项目列表");
            // 刀 4：关项目 = 放掉分析引擎（实例 + 根连接），把项目 `analytics.duckdb`
            // 的文件句柄还给系统（否则下次打开/换机器接管会撞"文件已被占用"）。
            // 顺序不能反：实例先死（它持着根连接的克隆），根连接才关得掉。
            rebuild_analysis_engine();
            crate::services::analysis_bases::sync(None);
            refresh_after_open(&shared, cx);
            // 关项目 = 解锁：还开着的文档必须立刻恢复可编辑（否则"关了项目还是打不了字"）
            refresh_editor_locks(&shared, cx);
            // 关项目后中央 tab 要回到项目列表：否则停在上一个项目的空白编辑器上，
            // 用户会以为"项目还开着"。窗口拿不到（回调只有 `&mut App`，且正在
            // 主窗口 update 里），所以只置位，渲染期落位。
            if let Some(view) = view.upgrade() {
                view.update(cx, |this, cx| this.request_picker_focus(cx));
            }
        })
    };

    project::ui::ProjectUiHost::new(
        shared.project_ui.clone(),
        shared.project.clone(),
        Rc::new(ViewNotifier(entity.clone())),
    )
    .with_editor(Rc::new(EditorBridge {
        shared: shared.clone(),
        host: entity,
    }))
    .with_sort_saver(save_sort)
    .with_on_opened(on_opened)
    .with_on_closed(on_closed)
    .with_connections(default_connection_options(shared))
    // 构建标识由宿主提供：project crate 不依赖 workbench / 应用版本。
    // 打开项目时写进 `ProjectConfig.extensions`（`rds.build_tag`），只写不展示。
    .with_build_tag(Rc::new(|| crate::version::info().tag()))
    // 新建项目的「位置」记忆：读上次父目录，成功后写回设置。
    .with_create_location(
        Rc::new(|cx: &App| settings::SettingsService::project_last_create_location(cx)),
        Rc::new(|path: &str, cx: &mut App| {
            settings::SettingsService::set_project_last_create_location(path, cx)
        }),
    )
}

/// 项目锁换了档 → 让编辑器重读全部已打开文档的锁（正文只读位 + 状态栏徽标一起走）。
///
/// 为什么放在这里：项目锁的写入点只有 project 侧（打开 / 关闭项目），工作台只是它的宿主；
/// 编辑器接缝那侧不认"项目"这个概念，只知道"锁变了，重读一遍"。未装配时静默为空
/// （与 `editor_gateway()` 的其余读口同口径）。
fn refresh_editor_locks(shared: &Shared, cx: &mut App) {
    if let Some(gateway) = shared.editor_gateway() {
        gateway.refresh_locks(cx);
    }
}

/// 默认连接的候选来源（U3）：把工作台当前的连接列表（全局 + 当前项目）投影成
/// `project` crate 认得的 `ConnectionOption`（只 id + 名称，不揣连接详情）。
fn default_connection_options(
    shared: &Shared,
) -> Rc<dyn Fn(&App) -> Vec<project::ui::ConnectionOption>> {
    let shared = shared.clone();
    Rc::new(move |_cx: &App| {
        shared
            .connections
            .borrow()
            .iter()
            .map(|conn| project::ui::ConnectionOption {
                id: conn.id.clone(),
                name: conn.name.clone(),
            })
            .collect()
    })
}

/// 项目切换时的 mock 临时表清理。
///
/// 内存库是**进程级单例**：上一项目生成的 `temp_mock_*` 不切项目就一直在（架构 §9-I1/I2），
/// 既是内存占用（换目标表名就多一张），也让「窗口 = 项目」的隔离打折扣。
/// 这里先取消在跑的任务（避免刚清完又被写回），再删除全部 mock 临时表，
/// 最后让面板作废旧预览（`gen_info` 里的表名已失效）并重读运行日志
/// （日志随项目走，上一个项目的记录不能再摆在这个项目下）；设计态同时重新加载。
fn clear_mock_temp_tables(shared: &Shared, cx: &mut App) {
    let panel = shared.mock_panel.borrow().clone();
    let live = || panel.as_ref().and_then(|panel| panel.upgrade());
    if live().is_some_and(|panel| panel.read(cx).is_running()) {
        crate::services::mock_jobs::cancel();
    }
    // **非阻塞**清理：出口任务（落库 / 导出）不可取消且整段持有内存库连接锁，
    // 在 UI 线程上同步等锁 = 界面假死到那个任务结束。拿不到锁就记一笔，
    // 等它收尾那一拍再清（`mock_host::take_job_done`，那时锁已经空了）；
    // 若那个任务迟迟不回来（或面板已被关掉），下一次切项目会再试一遍。
    let cleared = match crate::services::mock_generator::try_clear_temp_tables() {
        Some(cleared) => cleared.len(),
        None => {
            shared.pending_temp_cleanup.set(true);
            0
        }
    };
    if let Some(panel) = live() {
        panel.update(cx, |panel, cx| {
            panel.forget_generated(cleared, cx);
            // 候选清单是「当前项目」的派生视图：旧项目的分析库表名不能继续摆在新项目下
            panel.refresh_sources(cx);
            panel.refresh_history(cx);
        });
    }
}

/// 项目切换时的**结果集临时表**清理（D54 契约的清场口）。
///
/// `tmp_q_*` 与 mock 的临时表同病：建在**进程级内存库**里，切项目不释放。
/// 结果集 → DuckDB 分析这条链路目前还没接 UI（建表方零调用者），所以现在是**幂等空操作**——
/// 但清场口是 D54 契约的一半，先接上：链路接线后不必回头补，也盖住将来别处建出的
/// Query 来源表。
///
/// **非阻塞**（与 [`clear_mock_temp_tables`] 同一理由）：结果集相关任务在后台持锁且不可取消，
/// UI 线程不排队等锁；拿不到锁就留给下一次切项目再试。
fn clear_result_temp_tables() {
    match engine::duckdb::DuckDBManager::try_drop_in_memory_temp_tables(
        engine::duckdb::TempTableSource::Query,
    ) {
        Ok(Some(cleared)) if !cleared.is_empty() => {
            tracing::info!("[project] 切项目清掉 {} 张结果集临时表", cleared.len());
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("[project] 清理结果集临时表失败: {error}"),
    }
    // 「载入内存」的源表副本（`tmp_l_`）是会话级产物（铁律第 35 条）：切项目一并清掉，
    // 与结果集同一口径、同一非阻塞纪律。它不属于任何项目，留着只会让新项目看到旧项目的表。
    match engine::duckdb::DuckDBManager::try_drop_in_memory_temp_tables(
        engine::duckdb::TempTableSource::Load,
    ) {
        Ok(Some(cleared)) if !cleared.is_empty() => {
            tracing::info!("[project] 切项目清掉 {} 张载入表", cleared.len());
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("[project] 清理载入表失败: {error}"),
    }
    // 整层兜底：登记表之外、仍带旧 `tmp_q_` / `tmp_l_` 前缀的孤儿旧表（历史版本建 / 漏网），
    // 按库扫 `memory` 的 `main` / `rds_tmp` 一并 DROP；在册表不动。
    match engine::duckdb::DuckDBManager::try_drop_legacy_prefix_orphans() {
        Ok(Some(cleared)) if !cleared.is_empty() => {
            tracing::info!("[project] 兜底清掉 {} 张旧前缀孤儿临时表", cleared.len());
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("[project] 兜底清理旧前缀孤儿表失败: {error}"),
    }
}

/// 项目切换时的**加源文件视图**清理（铁律 F 组：`f_*` 也得走清场口）。
///
/// 加源的文件是挂在**进程单例**上的视图（`f_*`），钉着绝对路径：换项目后这些路径
/// 指向上一项目的文件，留着就是拿旧项目的文件算新项目的数。与结果集 / mock 两条
/// 同一纪律——**非阻塞**，拿不到锁留到下次切项目再清。
///
/// 只清视图，**不动 ATTACH 进来的库文件**（那是「源」的另一种形态，该不该留由源的
/// 作用域决定，见 `file_view::clear_file_views`）。
fn clear_file_views() {
    // 索引不用在这儿清：`try_clear_file_views_global` 每真删掉一条视图就忘掉对应别名
    match engine::duckdb::file_view::try_clear_file_views_global() {
        Some(0) => {}
        Some(count) => tracing::info!("[project] 切项目清掉 {count} 个加源文件视图"),
        // 拿不到锁：视图与索引都留到下次（面板可能短暂摆着上一项目的行）
        None => tracing::info!("[project] 加源文件视图留待下次切项目清理（内存库锁被占）"),
    }
}

/// 拆掉分析引擎：实例（及其所有会话克隆）先死，进程根连接后关。
///
/// 为什么是"拆"而不是"重挂底座"：刀 4 之后根连接**本身就是**项目 `analytics.duckdb`
/// 的文件连接（不再是"内存根 + ATTACH 项目库"），所以换项目没法就地换底座——
/// 旧根不死，新根打不开同一个文件（DuckDB 2.0.1：同进程第二条连接必报
/// `File is already open ... same PID`）。下次真正要用分析引擎时按新底座懒建。
fn rebuild_analysis_engine() {
    let had_instance = engine::duckdb::instance::drop_instance();
    shared::duckdb_root::reset();
    tracing::info!(had_instance, "分析引擎已随项目切换拆除（根 = 项目库文件，下次使用时重建）");
}

/// 打开项目后的宿主刷新：连接列表、选中项、导航缓存与结果归属都归零，
/// 避免残留上一项目的数据。
fn refresh_after_open(shared: &Shared, cx: &mut App) {
    // 项目打开/切换后：列表按作用域合一（全局 + 该项目 P_）。
    let root = shared.project.borrow().as_ref().map(|p| p.root.clone());

    // M8：告知洞察规则监听器当前项目——监听器每轮读这个值现算目录，
    // 从而自动跟随项目切换（否则会一直看着启动时那个项目）。
    insight::set_watched_project_root(root.clone());

    // M7：清掉上一项目的 mock 临时表（进程级内存库不会随项目切换释放）。
    clear_mock_temp_tables(shared, cx);

    // D54 清场口：结果集临时表（`tmp_q_`）同一理由清掉（链路未接时是空操作）。
    clear_result_temp_tables();

    // 铁律 F 组：加源的文件视图（`f_*`）也钉着上一项目的路径，一并清掉。
    clear_file_views();

    let (conns, notice) =
        crate::services::workspace_loader::load_connections_for_scope(root.as_deref());
    *shared.connections.borrow_mut() = conns;
    if let Some(n) = notice {
        // 治理（2026-10-30）：连接清册提示统一走 say（写 notice + notify_host + info 日志）。
        shared.say(n, cx);
    }
    let has = !shared.connections.borrow().is_empty();
    shared.selected.set(if has { Some(0) } else { None });
    shared.invalidate_nav_cache();
    // 换项目 = 分析库整份换掉、连接清册整份换掉 → 数据对象清单必然过期
    shared.mark_data_objects_dirty(cx);
    // M7：上面的 `clear_mock_temp_tables` 先跑的，那时连接清册还是**上一个项目**的
    // （作用域含旧项目的 `P_`）；清册换掉后再让 Mock 面板从新的清册派生一次，
    // 否则「导入结构」的候选会挂着旧项目的连接。
    shared.refresh_mock_connections(cx);
}

#[cfg(test)]
mod tests {
    // 显式列举依赖（不要 `use super::*`：父模块的 `use gpui_kit::*` 会跟着进来，
    // `#[gpui_kit::test]` 展开出的裸 `#[test]` 会解析到它自己，无限递归）
    use super::{Shared, clear_file_views, clear_mock_temp_tables, clear_result_temp_tables};
    use super::{drafts_from, pick_draft};
    use crate::editor_seam::{
        DocKey, DocumentFace, EditorGateway, EditorSignalSeat, OpenedDoc, PanelFactory, SaveProblem,
    };
    use gpui_kit::TestAppContext;
    use gpui_kit::{App, Entity, Window};
    use gpui_kit::component::dock::DockArea;
    use mock::mock_view::{MockColumnSpec, MockRunOptions, MockTableConfig};
    use mock::models::{ColumnDataType, ColumnDef, GeneratorConfig, Locale};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    fn draft(table: &str) -> MockTableConfig {
        MockTableConfig {
            table_name: table.to_string(),
            // 注释列（迁移 056）落地后新增：本用例不关心注释，按"没有注释"给空串
            table_comment: String::new(),
            columns: vec![MockColumnSpec {
                id: 0,
                def: ColumnDef {
                    name: "id".to_string(),
                    data_type: ColumnDataType::Integer,
                    generator: GeneratorConfig::AutoIncrement { start: 1, step: 1 },
                    nullable_ratio: 0.0,
                    unique: true,
                    dependency: None,
                },
                confidence: "high".to_string(),
                sample_value: String::new(),
                user_generator: None,
                comment: String::new(),
            }],
            options: MockRunOptions::new(10, Some(1), Locale::ZhCn),
        }
    }

    /// 项目切换：清掉本进程的 mock 临时表（上一项目的试算结果不该继续占内存）。
    ///
    /// 只断言**自己那张表**：内存库是进程级的，别的 lib 用例可能同时也在建表。
    /// 清理又是**非阻塞**的（拿不到内存库锁就留给下一次切项目，见 `clear_mock_temp_tables`），
    /// 所以按生产语义**重试几拍**——B15 的分析用例会在同一进程里持锁跑 DuckDB，
    /// 一次不成就断言失败的话，测的是锁竞争而不是清场口（与结果集那条同一口径）。
    #[gpui_kit::test]
    fn project_switch_clears_mock_temp_tables(cx: &mut TestAppContext) {
        let shared = Shared::with_connections(Vec::new(), None);
        // 纯生成不碰库：临时表落在进程级内存库上，本用例只关心它被清掉
        let info = crate::services::mock_generator::generate_at(&draft("t_switch"))
            .expect("生成应当成功");
        assert!(
            mock::MockEngine::temp_tables()
                .expect("列临时表")
                .contains(&info.temp_table_name),
            "前置条件：临时表应当已建好"
        );

        let mut cleared = false;
        for _ in 0..100 {
            cx.update(|cx| clear_mock_temp_tables(&shared, cx));
            if !mock::MockEngine::temp_tables()
                .expect("列临时表")
                .contains(&info.temp_table_name)
            {
                cleared = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert!(
            cleared,
            "切项目后不应再有上一项目的临时表：{}",
            info.temp_table_name
        );
    }

    /// 内存库里现存的 Query 来源临时表名（测试用）。
    fn live_query_temp_tables() -> Vec<String> {
        engine::duckdb::DuckDBManager::in_memory_temp_tables(engine::duckdb::TempTableSource::Query)
            .expect("列临时表")
    }

    /// 项目切换：清掉本进程的结果集临时表（D54 的清场口；只断言**自己那张表**——
    /// 内存库是进程级的，别的用例可能同时也在建表）。
    ///
    /// 清理是**非阻塞**的（拿不到内存库锁就留给下一次切项目，见 `clear_result_temp_tables`），
    /// 所以这里按生产语义**重试几拍**：并行跑用例时锁常被别的用例占着，
    /// 一次不成就断言失败的话，测的是锁竞争而不是清场口。
    #[gpui_kit::test]
    fn project_switch_clears_result_temp_tables(_cx: &mut TestAppContext) {
        let table = engine::services::duckdb_service::DuckDbService::create_duckdb_temp_table(
            &["id".to_string()],
            &[],
            "test",
        )
        .expect("建表");
        // Query 档去前缀命名：`result_<时间戳>_<随机>`，身份靠登记表 owner（process）识别。
        assert!(
            table.starts_with("result_"),
            "命名口径（D54）：{table}"
        );
        assert!(
            live_query_temp_tables().contains(&table),
            "前置条件：临时表应当已建好"
        );

        let mut cleared = false;
        for _ in 0..100 {
            clear_result_temp_tables();
            if !live_query_temp_tables().contains(&table) {
                cleared = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            cleared,
            "切项目后不应再有结果集临时表（D54 清场口）：{table}"
        );
    }

    /// 视图还在不在（拿不到内存库锁就当作“还在”，让重试循环继续等）
    fn file_view_alive(alias: &str) -> bool {
        match engine::duckdb::DuckDBManager::global().try_lock() {
            Ok(conn) => conn
                .execute_batch(&format!("SELECT count(*) FROM \"{alias}\""))
                .is_ok(),
            Err(_) => true,
        }
    }

    /// 项目切换：加源文件视图（`f_*`）跟着清，面板登记也一并清空（铁律 F 组）。
    ///
    /// 清理是**非阻塞**的（见 `clear_file_views`），所以按生产语义重试几拍——
    /// 一次不成就断言失败的话，测的是锁竞争而不是清场口。
    #[gpui_kit::test]
    fn project_switch_clears_file_views(_cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("rds_switch_files_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        let csv = dir.join("orders.csv");
        std::fs::write(&csv, "id,name\n1,a\n").expect("写 csv");
        let path = csv.to_str().expect("路径").to_string();

        // `load_file_global` 已随数据文件的 `f_*` 老路删除（v2-5）：这里用显式别名建视图，
        // 测的仍是「切项目把文件视图清干净」这个清场口
        let alias = engine::duckdb::file_view::alias_for(&path);
        engine::duckdb::file_view::load_file_as_global(&path, &alias).expect("加载");
        assert!(file_view_alive(&alias), "前置条件：视图应当已建好");

        let mut cleared = false;
        for _ in 0..100 {
            clear_file_views();
            if !file_view_alive(&alias) {
                cleared = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(cleared, "切项目后不应再有加源文件视图：{alias}");
        assert!(
            engine::duckdb::file_view::file_entries()
                .iter()
                .all(|(seen, _)| seen != &alias),
            "文件索引也该跟着清掉"
        );
    }

    // ---------- 刀 B-1a：草稿清单的取值（接缝优先、旧源兜底） ----------

    /// 只填 `documents` / `content` / `active` 三路的假网关：本例只关心草稿清单
    struct SeamGateway {
        faces: Vec<DocumentFace>,
        contents: Vec<(String, String)>,
        active: Option<String>,
    }

    impl EditorGateway for SeamGateway {
        fn documents(&self) -> Vec<DocumentFace> {
            self.faces.clone()
        }

        fn active(&self) -> Option<DocKey> {
            self.active.clone().map(DocKey::new)
        }

        fn content(&self, key: &DocKey, _cx: &App) -> Option<String> {
            self.contents
                .iter()
                .find(|(draft, _)| draft == key.as_str())
                .map(|(_, text)| text.clone())
        }

        fn panel(&self, _key: &DocKey) -> Option<PanelFactory> {
            None
        }

        fn mount(
            &self,
            _key: &DocKey,
            _area: &Entity<DockArea>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            Err("用例不挂面板".to_string())
        }

        fn open_untitled(
            &self,
            _preset: crate::editor_seam::DocPreset,
            _conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<DocKey, String> {
            Err("用例不新建".to_string())
        }

        fn open_console(
            &self,
            _preset: crate::editor_seam::DocPreset,
            _conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<DocKey, String> {
            Err("用例不开控制台".to_string())
        }

        fn open_query(
            &self,
            _sql: &str,
            _run: bool,
            _conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<DocKey, String> {
            Err("用例不打开".to_string())
        }

        fn open_file(
            &self,
            _path: &Path,
            _read_only: bool,
            _conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<OpenedDoc, String> {
            Err("用例不打开".to_string())
        }

        fn append_sql(&self, _key: &DocKey, _snippet: &str, _window: &mut Window, _cx: &mut App) {}

        fn focus(&self, _key: &DocKey, _cx: &mut App) {}

        fn reveal(
            &self,
            _key: &DocKey,
            _line: usize,
            _column: usize,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            Err("用例不跳行".to_string())
        }

        fn save_as(&self, _key: &DocKey, _path: &Path, _cx: &mut App) -> Result<(), SaveProblem> {
            Err(SaveProblem::Other("用例不存盘".to_string()))
        }

        fn save(&self, _key: &DocKey, _cx: &mut App) -> Result<PathBuf, SaveProblem> {
            Err(SaveProblem::Other("用例不存盘".to_string()))
        }

        fn reload(
            &self,
            _key: &DocKey,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            Err("用例不重载".to_string())
        }

        fn close(
            &self,
            _key: &DocKey,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            Ok(())
        }

        fn discard(
            &self,
            _key: &DocKey,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            Ok(())
        }

        fn cancel_execution(&self, _key: &DocKey, _cx: &mut App) -> bool {
            true
        }

        fn signals(&self, _key: &DocKey, _cx: &mut App) -> Option<Entity<EditorSignalSeat>> {
            None
        }

        fn save_sessions(&self, _cx: &App) -> Result<usize, String> {
            Ok(0)
        }

        fn restore_sessions(
            &self,
            _project_root: Option<&std::path::Path>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<Vec<DocKey>, String> {
            Ok(Vec::new())
        }

        fn take_exec_receipts(&self) -> Vec<DocKey> {
            Vec::new()
        }

        /// 假网关不产诊断：本用例只看草稿清单，泵喊一声即返回
        fn refresh_diagnostics(&self, _cx: &mut App) {}

        /// 假网关没有面板实体，锁刷新无所指：本用例只验"喊了没喊"另在 seam 侧覆盖
        fn refresh_locks(&self, _cx: &mut App) {}
    }

    fn face(key: &str, untitled: bool) -> DocumentFace {
        DocumentFace {
            key: DocKey::new(key),
            title: key.to_string(),
            preset: crate::editor_seam::DocPreset::Sql,
            untitled,
            transient: false,
            connection: None,
            path: None,
            dirty: true,
            executing: false,
            read_only: false,
            tier: crate::editor_seam::DocTier::Normal,
            notice: None,
        }
    }

    /// 网关还没装（构造期首帧之前）：没有文档可言，草稿清单为空、不另找第二份真相
    #[gpui_kit::test]
    fn no_gateway_means_no_drafts(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (drafts, active) = drafts_from(None, cx);
            assert!(drafts.is_empty(), "没有网关就没有草稿来源");
            assert!(active.is_none(), "活动文档也取不到");
        });
    }

    /// 接缝里只有**有路径**的文档：那不是草稿（真实文件不该被项目切换拦），清单为空
    #[gpui_kit::test]
    fn documents_with_paths_are_not_drafts(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let seam = SeamGateway {
                // 一份**有路径**的文档：有路径的不算草稿 → 清单应为空
                faces: vec![face("D:/proj/a.sql", false)],
                contents: Vec::new(),
                active: Some("D:/proj/a.sql".to_string()),
            };
            let (drafts, active) = drafts_from(Some(Rc::new(seam)), cx);
            assert!(drafts.is_empty(), "有路径的文档不是草稿");
            assert_eq!(active.as_deref(), Some("D:/proj/a.sql"));
        });
    }

    /// 接缝里的未命名文档按"非空才看管"计；`sql` 取**活动**那份
    #[gpui_kit::test]
    fn the_active_seam_query_is_what_gets_saved(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let seam = SeamGateway {
                faces: vec![face("doc-1", true), face("doc-2", true), face("doc-3", true)],
                contents: vec![
                    ("doc-1".to_string(), "select 1;".to_string()),
                    ("doc-2".to_string(), "select 2;".to_string()),
                    // 空文档不算草稿：不应进入清单
                    ("doc-3".to_string(), "   ".to_string()),
                ],
                active: Some("doc-2".to_string()),
            };
            let (drafts, active) = drafts_from(Some(Rc::new(seam)), cx);
            assert_eq!(drafts.len(), 2, "空白未命名文档不该算草稿");
            assert_eq!(pick_draft(&drafts, active.as_deref()), "select 2;");
        });
    }

    /// 接缝在、但一条文档都没有（文档全关）：草稿清单为空，也不回头读别的源
    #[gpui_kit::test]
    fn an_empty_seam_has_no_drafts(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let seam = SeamGateway {
                faces: Vec::new(),
                contents: Vec::new(),
                active: None,
            };
            let (drafts, active) = drafts_from(Some(Rc::new(seam)), cx);
            assert!(drafts.is_empty());
            assert!(active.is_none());
        });
    }

    /// 控制台档（`transient`）即使有内容也不算草稿：它关掉就该没了，收进项目根等于偷偷存下来
    #[gpui_kit::test]
    fn console_documents_are_never_drafts(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut console = face("console-1", true);
            console.transient = true;
            let seam = SeamGateway {
                faces: vec![console, face("doc-1", true)],
                contents: vec![
                    ("console-1".to_string(), "select 42;".to_string()),
                    ("doc-1".to_string(), "select 1;".to_string()),
                ],
                active: Some("console-1".to_string()),
            };
            let (drafts, active) = drafts_from(Some(Rc::new(seam)), cx);
            assert_eq!(drafts.len(), 1, "控制台不进草稿清单");
            assert_eq!(drafts[0].0, "doc-1");
            // 活动指针仍原样回传：调用方据此知道"用户在看哪份"，但控制台不会被挑来保存
            assert_eq!(active.as_deref(), Some("console-1"));
            assert_eq!(pick_draft(&drafts, active.as_deref()), "select 1;");
        });
    }
}
