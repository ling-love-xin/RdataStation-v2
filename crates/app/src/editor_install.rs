// 责任: 启动期把编辑器整套装进工作台插座——七端口 + 执行通道 + 适配器 + 接缝实现，一处做完。
//
// 边界：
//   - 工作台只认插座（`Shared::install_editor_gateway`），编辑器类型全部留在本 crate；本文件是
//     两侧唯一被同时看见的地方，改装配顺序只改这里；
//   - 装配失败**不拖垮应用**：返回可直接写日志的中文原因，工作台以空态继续（编辑器不可用
//     比整个窗口起不来好）；
//   - 执行通道的 runtime 必须活到进程结束：`Spawner` 捏的是它的 `Handle`，`WorkbenchExec`
//     一 drop 就 spawn 失败且不报错。所以放在本模块的 `EXEC` 里常驻，不交给窗口闭包。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use editor_model::channel::ExecChannel;
use editor_services::sql::analysis::AnalysisGateway;
use workbench::panels::Shared;

use crate::editor_adapter::EditorAdapter;
use crate::editor_exec_pump::ExecPump;
use crate::editor_gateway::AppEditorGateway;
use crate::editor_ports::{
    WorkbenchAnalysis, WorkbenchKernels, WorkbenchMeta, WorkbenchSqlGateway,
    assemble_exec_with_kernels, assemble_with_kernels,
};

/// 执行通道常驻句柄（进程内只允许一份：再装一份会让两套 runtime 各自持有半条链）
static EXEC: OnceLock<crate::editor_ports::WorkbenchExec> = OnceLock::new();

/// 装配并装上插座；`Err(原因)` 是给人看的一句话，调用方写日志即可
///
/// `process_timeout_ms` 是脚本执行超时的**种子**（调用方读设置 `editor.env_timeout_ms` 传入）。
/// 装配在这里拿不到 `cx`，所以运行期的更新走下面设置变更钩子，后端每次开跑现读。
pub fn install(shared: &Shared, process_timeout_ms: u64) -> Result<(), String> {
    // 内核探测快照只探一次：菜单（`KernelPort::list`）与执行侧（`KernelBackend`）读同一份；
    // 装配时就起后台探测，别等用户先开内核菜单才填快照
    let kernels = Arc::new(WorkbenchKernels::new());
    kernels.start_detection();
    let ports = assemble_with_kernels(shared, Arc::clone(&kernels)).map_err(|missing| {
        let names: Vec<&str> = missing.iter().map(|slot| slot.title()).collect();
        format!("编辑器端口缺 {} 个：{}", missing.len(), names.join("、"))
    })?;

    let gateway = WorkbenchSqlGateway::new().map_err(|error| error.message().to_string())?;
    // 分析通道执行面（刀 4）：加速 / 联邦两档的会话出口。建不起来**不拖垮编辑器**——
    // 那两档会如实报"还没接上"，源库档照常可用（比整块编辑器不可用轻得多）。
    let analysis: Option<Arc<dyn AnalysisGateway>> = match WorkbenchAnalysis::new() {
        Ok(analysis) => Some(Arc::new(analysis)),
        Err(error) => {
            tracing::error!(target: "app.editor", "分析通道执行面没起来：{}（加速 / 联邦两档将不可用）", error.message());
            None
        }
    };
    let exec = assemble_exec_with_kernels(
        Arc::new(gateway),
        analysis,
        // 连接后端的写源库门控档：生产默认源库。**运行期可切**——工具栏通道下拉经
        // `sql.channel` → 网关 → `ChannelSwitch` 改它，不需要重建执行器（重建会丢在飞请求）
        ExecChannel::Source,
        process_timeout_ms,
        kernels.specs(),
    )
    .map_err(|error| error.message().to_string())?;
    let service = exec.service();
    // 通道开关先取出来再交出去：`EXEC` 是 `OnceLock`，set 之后就再也拿不到 `exec` 了
    let channel_switch = exec.channel_switch();
    // 脚本超时单元同理先取出来：设置变更钩子要拿它改值（后端每次开跑现读）
    let process_timeout = exec.process_timeout();
    EXEC.set(exec)
        .map_err(|_| "执行通道已经装过一份，不能重复装配".to_string())?;

    let adapter = EditorAdapter::new(ports.clone(), Arc::clone(&service));
    // 记忆写回口带的是"装配那一刻的项目根"快照（不持 `Shared`，避免 Shared → 槽 → 网关 → 元数据口 → Shared 的 Rc 环）；
    // 切项目由上层重装，与其它端口同一条口径。
    let meta = WorkbenchMeta::with_root(shared.project_root());
    let gateway = AppEditorGateway::new_with_meta(adapter, Some(Rc::new(meta)));
    // 会话作用域：与元数据口同一口径，装配那一刻快照项目身份（切项目由上层重装）。
    // 未打开项目 → 空串（无项目窗口的会话自成一份，不污染任何项目）。
    let project_id = shared
        .project_root()
        .and_then(|root| crate::editor_ports::project_id_of(&root))
        .unwrap_or_default();
    gateway.set_project_id(project_id);
    // 诊断链路（M7 F-6c）：目录快照 + 连接方言由网关直接读两个端口——诊断不是
    // "打开 / 执行"的必需端口，所以不塞进 `Ports` 七槽（门禁钉的是七槽）；
    // `ports` 在适配器与网关之间共享同一份 `Arc`，两处读到的是同一套连接与元数据。
    gateway.attach_diagnostics(Arc::clone(&ports.connection), Arc::clone(&ports.metadata));
    // 通道开关（C1）：工具栏下拉 → `sql.channel` → 这里 → 执行器的门控与结果信封
    gateway.attach_channel(channel_switch);
    // 回执泵与网关共用同一份结果存储：执行入口登记宿主、泵取回执、宿主投影，
    // 三处读的必须是同一个 `EditorResultStore`，否则结果会落到没人看的那一份。
    let pump = Rc::new(RefCell::new(ExecPump::new(service, gateway.result_store())));
    gateway.attach_pump(Rc::clone(&pump));
    // 文档命令口（刀 B-1b）：面板的宿主类命令（`doc.save` / `doc.save-as` / `doc.open` /
    // `panel.close`）在本网关只转交，落点在工作台（文件对话框 / 活动文档 / 未保存确认）。
    // 递插座而不是回调：工作台在首帧装配（`init_workspace`）里才注入，共用一个槽才能后装先见。
    gateway.attach_doc_commands(shared.doc_command_slot.clone());
    // Dock 标签 ✕ 的带 key 关闭口：与 doc_commands 同一插座时序，工作台首帧注入实现。
    gateway.attach_document_close(shared.document_close_slot.clone());
    // 结果区三条 I/O 口（M7-3-4b-2b-2 / K5d-3）：导出要系统保存对话框（`rfd` 在工作台）、
    // 目录形态导出要文件夹选择框、引用页「打开目标对象」要回树定位（`Shared::request_reveal`）
    // ——三件事的能力都在工作台那层，这里只递插座；工作台首帧 `init_workspace` 里注入端口。
    gateway.attach_result_io(
        shared.export_path_slot.clone(),
        shared.export_dir_slot.clone(),
        shared.reveal_object_slot.clone(),
        shared.engine_table_slot.clone(),
        shared.insight_result_set_slot.clone(),
    );
    {
        let weak_gateway = Rc::downgrade(&gateway);
        gateway.attach_open_result_sql(Rc::new(move |sql, conn, window, cx| {
            let gateway = weak_gateway
                .upgrade()
                .ok_or_else(|| "编辑器网关已释放".to_string())?;
            workbench::editor_seam::EditorGateway::open_query(
                gateway.as_ref(),
                sql,
                false,
                conn,
                window,
                cx,
            )
            .map(|_| ())
        }));
    }
    // 结果集样式重应用口（M7 F-1）：设置页改了结果集偏好 → 工作台 `on_settings_changed`
    // 调这个口，由本网关把改动重灌到所有**已打开**的结果区宿主（`ResultStylePort` 无
    // `Window` 参数：重灌的是面板字段，下一帧自己重绘）。
    // 用弱引用捕获：`Shared` 持有这个口，口若强持网关就是 `Shared → 口 → 网关` 的 Rc 环
    // （与上面几个 sink 同一条口径）。
    {
        let weak_gateway = Rc::downgrade(&gateway);
        shared.install_result_style(Rc::new(move |app: &mut gpui_kit::App| {
            if let Some(gateway) = weak_gateway.upgrade() {
                gateway.reapply_result_style(app);
            }
        }));
    }
    // 书签 gutter 两档重应用口（书签回归刀 3）：设置页改了「悬停显示书签说明」/
    // 「常显书签列」→ 工作台 `on_settings_changed` 调这个口，由本网关重灌到所有已打开的
    // 编辑视图。同样用弱引用（`Shared → 口 → 网关` 会成环）。
    {
        let weak_gateway = Rc::downgrade(&gateway);
        shared.install_bookmark_options(Rc::new(move |app: &mut gpui_kit::App| {
            // 脚本执行超时（`editor.env_timeout_ms`，立即生效档）：只改这个共享单元，
            // 后端下一次开跑现读——不重建执行器，也不打断在飞的请求。
            // 放在网关升级之外：网关不在也该把设置值落下去，否则下次装配还是旧种子。
            process_timeout.store(
                settings::SettingsService::env_timeout_ms(app),
                Ordering::Relaxed,
            );
            if let Some(gateway) = weak_gateway.upgrade() {
                gateway.reapply_bookmark_options(app);
                // 同一个"设置变了"节拍顺手把编辑行为三开关也重灌（刀 D-14）：
                // 自动换行 / 自动闭合 / 智能缩进在旧栈由 render 同步，新栈原本零消费点。
                gateway.reapply_edit_prefs(app);
                // 折叠五项（总开关 / 缩进折叠 / 自定义开闭关键字 / 箭头显示时机）同一拍重灌：
                // 覆盖层决定候选，正文收到即重装高亮工厂；总开关与箭头时机下一帧落内核。
                gateway.reapply_fold_options(app);
                // 显示行号同一拍重灌（`editor.show_line_numbers`）：内核落值同样在正文渲染时。
                gateway.reapply_line_numbers(app);
            }
        }));
    }
    // 失败回流（N5-3）：结果槽里的错误卡由结果区自己画；工作台全局红条只由
    // `EditorSignal::ExecutionFailed` 订阅弹（`notification::notify_error`）。
    // 同步拒绝走命令出口的视图事件；**已提交后的泵异步失败**在这里补桥到同一事件链，
    // 两条路径互斥（见 `AppEditorGateway::report_pump_failure`），不会同一次失败双红条。
    {
        let weak_gateway = Rc::downgrade(&gateway);
        pump.borrow_mut()
            .set_failure_sink(Rc::new(move |failures, cx| {
                for failure in failures {
                    tracing::warn!("执行失败：{}", failure.reason);
                }
                let Some(gateway) = weak_gateway.upgrade() else {
                    return;
                };
                gateway.report_pump_failure(failures, cx);
            }));
    }
    // 成功回流（刀 B-2f）：草稿元数据回写的原料。泵每帧把"跑成功的文档"交过来，
    // 网关只记 `DocKey`（工作台每秒 `take_exec_receipts` 取走）。用弱引用捕获：
    // 网关持有泵、泵若要强持有网关就是 Rc 环。
    {
        let weak_gateway = Rc::downgrade(&gateway);
        pump.borrow_mut()
            .set_success_sink(Rc::new(move |documents, _cx| {
                let Some(gateway) = weak_gateway.upgrade() else {
                    return;
                };
                for document in documents {
                    gateway.push_execution_succeeded(document);
                }
            }));
    }
    // 审计回流（C6e）：回执泵把每条终态信封的审计徽标交过来，网关写进该文档的状态栏。
    // 同样用弱引用捕获网关（泵被网关持有，强持有就是 Rc 环）。
    {
        let weak_gateway = Rc::downgrade(&gateway);
        pump.borrow_mut()
            .set_audit_sink(Rc::new(move |document, audit, cx| {
                let Some(gateway) = weak_gateway.upgrade() else {
                    return;
                };
                gateway.push_audit(document, audit, cx);
            }));
    }
    // 批量执行续跑（M7-F-4 `ExecBatch`）+ 逐格「全部运行」（刀 D-4）：每条终态信封到账后由泵问
    // 网关"这条文档还有下一条吗"。三样事实随问一起递（句柄认格号、种类与原文认成败）。
    // 同样用弱引用捕获网关（泵被网关持有，强持有就是 Rc 环）。
    {
        let weak_gateway = Rc::downgrade(&gateway);
        pump.borrow_mut()
            .set_advance_sink(Rc::new(move |document, handle, kind, reason| {
                let Some(gateway) = weak_gateway.upgrade() else {
                    return;
                };
                gateway.advance_batch_queue(document, handle, kind, reason);
            }));
    }
    let socket: Rc<dyn workbench::editor_seam::EditorGateway> = gateway;
    shared.install_editor_gateway(socket);
    // 属性面板扩组：同一个装配点顺手装"文档元数据读取器"（不依赖执行通道成败，
    // 所以放在网关之后单独装；装失败也不该让上层看到 Err——它是纯读取）。
    shared.install_doc_meta_inspector(crate::editor_meta_view::inspector());
    // 历史面板（M7 F-8b）：面板实体归本 crate（只有这里认识 `editor_ui`），工作台只摆位。
    // 端口用 `ports.history` —— 与适配器同一份 `Arc`，面板读到的历史与网关读到的是同一套。
    crate::history_panel_install::install(shared, Arc::clone(&ports.history));

    Ok(())
}
