// 责任: 执行通道的生产装配——一条专用 runtime 当 `Spawner`，把 `ConnectionExecutor`（接 `SqlGateway`）、
//       `ProcessBackend` 与 `KernelBackend`（刀 D-1，内核会话按内核常驻）注册进 `ExecRuntime`；
//       runtime 由本结构持有，保证 `Spawner` 的句柄不死。
//
// 为什么单独一条 runtime（而不是复用 `WorkbenchSqlGateway` 里那条）：`ConnectionExecutor::run` 的 future
// 里是**同步**调用 `gateway.query`（契约如此），`query` 又要等引擎的 async 执行返回，于是这条 future
// 会占住一个 worker 线程直到查询结束。如果两个用途共用同一条 runtime，并发到 `max_parallel` 时
// 引擎自己的 async 任务就没有线程可用（互相等死）。分两条：本文件开 4 个 worker 专门"被占"，
// 网关那条 2 个 worker 专门跑引擎 future。
//
// 并发口径与 worker 数对齐：`ExecRuntime` 默认 `DEFAULT_MAX_PARALLEL = 4`，这里也开 4 个 worker，
// 保证"同时跑的每一格"都有一个线程等它——多开只是占内存，少开会把并行变成串行。
//
// 超时口径：Process 后端的单次硬超时来自设置 `editor.env_timeout_ms`（默认 60 秒，
// `SettingsService::env_timeout_ms`）。装配层只把值塞进一个共享单元，设置变更时由安装层
// 改写单元；后端每次开跑现读，做到"改后下一次执行即用"。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::ExecService;
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::session::BackendKind;
use editor_runtime::exec::{ExecRuntime, Spawner, DEFAULT_MAX_PARALLEL};
use editor_services::backend::ProcessBackend;
use editor_services::kernel::KernelBackend;
use editor_services::sql::analysis::AnalysisGateway;
use editor_services::sql::executor::{ChannelSwitch, ConnectionExecutor, SqlGateway};
use rds_kernel::KernelSpec;

/// 脚本超时的出厂值（毫秒）——设置项 `editor.env_timeout_ms` 的默认值与之同值。
/// 只在装配时还没读到设置（或设置缺失）时当种子用，不再是运行期的唯一来源
pub const SCRIPT_TIMEOUT_MS: u64 = 60_000;

/// 装配好的执行通道：`service` 交给 `EditorAdapter`，`runtime` 自己拿着当保活句柄
pub struct WorkbenchExec {
    /// 保活：`Spawner` 捏的是这条 runtime 的 `Handle`，runtime 被 drop 后 spawn 会静默失败
    _runtime: Arc<tokio::runtime::Runtime>,
    exec: ExecRuntime,
    service: Arc<dyn ExecService>,
    /// 连接后端的通道开关（宿主切通道的唯一入口；执行器本体不重建）
    channel: ChannelSwitch,
    /// 脚本超时的活单元：安装层在设置变更时改写它，`ProcessBackend` 每次开跑现读
    process_timeout: Arc<AtomicU64>,
}

impl WorkbenchExec {
    /// 交给 `EditorAdapter::new(ports, exec)` 的那一半
    pub fn service(&self) -> Arc<dyn ExecService> {
        Arc::clone(&self.service)
    }

    /// 通道开关（交给网关：工具栏下拉切换 → 宿主 → 这里 → 执行器的门控与信封）
    pub fn channel_switch(&self) -> ChannelSwitch {
        self.channel.clone()
    }

    /// 脚本超时单元（安装层拿去随设置变更写值；后端每跑一次现读）
    pub fn process_timeout(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.process_timeout)
    }

    /// 已注册的后端种类（启动自检：缺哪一种就在日志里说清楚）
    pub fn registered(&self) -> Vec<BackendKind> {
        self.exec.registered()
    }
}

/// 装配一条执行通道
///
/// `channel` 是连接后端的**写源库门控档**（会话层决定的执行位置）；生产默认 `Source`。
///
/// 只接源库档（测试替身 / 不支持分析通道的宿主都走这条）：加速与联邦两档会如实报
/// 「还没接上」，不会回落源库执行。
pub fn assemble_exec(
    gateway: Arc<dyn SqlGateway>,
    channel: ExecChannel,
    process_timeout_ms: u64,
) -> Result<WorkbenchExec, ContractError> {
    assemble_exec_with(gateway, None, channel, process_timeout_ms)
}

/// 同 [`assemble_exec`]，额外接上**分析通道执行面**（刀 4：加速 / 联邦两档的会话出口）
pub fn assemble_exec_with(
    gateway: Arc<dyn SqlGateway>,
    analysis: Option<Arc<dyn AnalysisGateway>>,
    channel: ExecChannel,
    process_timeout_ms: u64,
) -> Result<WorkbenchExec, ContractError> {
    assemble_exec_with_kernels(
        gateway,
        analysis,
        channel,
        process_timeout_ms,
        Arc::new(Mutex::new(Vec::new())),
    )
}

/// 全量装配：再加**内核后端**（刀 D-1）
///
/// `kernel_specs` 与 `WorkbenchKernels` 共用同一份探测快照（`WorkbenchKernels::specs()`）：
/// 菜单里看到的 ready 内核就是后端能启动的那些，不另探一遍（重复探测既慢，又可能与菜单不一致）。
/// 空表照常注册——`available()` 为 `false`，内核请求会被 `dispatch::validate` 如实拒绝，
/// 连接 / 进程两条链不受影响。
pub fn assemble_exec_with_kernels(
    gateway: Arc<dyn SqlGateway>,
    analysis: Option<Arc<dyn AnalysisGateway>>,
    channel: ExecChannel,
    process_timeout_ms: u64,
    kernel_specs: Arc<Mutex<Vec<KernelSpec>>>,
) -> Result<WorkbenchExec, ContractError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(DEFAULT_MAX_PARALLEL)
        .enable_all()
        .thread_name("rds-editor-exec-rt")
        .build()
        .map_err(|error| ContractError::new(format!("执行 runtime 建不起来：{error}")))?;
    let handle = runtime.handle().clone();
    // `spawn` 而不是 `block_on`：`submit` 从 UI 线程调用时没有 tokio 上下文
    let spawner: Arc<Spawner> = Arc::new(move |future: BoxFuture<'static, ()>| {
        handle.spawn(future);
    });

    let mut connection = ConnectionExecutor::new(gateway, channel);
    if let Some(analysis) = analysis {
        connection = connection.with_analysis(analysis);
    }
    // 先从句柄取一份再把它交出去：执行器进 `Arc` 之后宿主持有的就是这份开关
    let switch = connection.switch_handle();
    // 超时单元在装配时定种子，之后由安装层按设置改写（`WorkbenchExec::process_timeout`）
    let process_timeout = Arc::new(AtomicU64::new(process_timeout_ms));
    let exec = ExecRuntime::new(spawner)
        .with_parallelism(DEFAULT_MAX_PARALLEL)
        .with_backend(Arc::new(connection))
        .with_backend(Arc::new(ProcessBackend::with_live_timeout(Arc::clone(
            &process_timeout,
        ))))
        .with_backend(Arc::new(KernelBackend::new(kernel_specs)));

    let service: Arc<dyn ExecService> = Arc::new(exec.clone());
    Ok(WorkbenchExec {
        _runtime: Arc::new(runtime),
        exec,
        service,
        channel: switch,
        process_timeout,
    })
}
