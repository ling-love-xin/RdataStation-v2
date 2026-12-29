// 责任: `KernelPort` 的工作台实现——本机内核注册表的探测快照（`rds_kernel::detect_kernels`）。
//
// 口径（与旧 `editor::ports::editor_kernels` 同源）：
//   - 探测会起子进程（`python --version` + `find_spec` 查 ipykernel，几十到几百毫秒），
//     所以首次 `list()` 返回空并在后台线程探测一次，完成后写内存快照；`list()` 是纯内存读；
//   - 只上报 `ready == true` 的内核：契约 `KernelInfo` 没有"不可用原因"字段，
//     摆出不可用条目只会让菜单多一行点了没反应的项（旧实现把 `note` 给界面，新契约没有）。
//
// 已知缺口（**未决，需拍板**）：
//   - `restart` 需要"正在跑的内核会话注册表"（旧 `KernelSession` 由分析模式持有，工作台没有统一
//     会话容器），新栈尚未有该容器。这里如实返回**不可重试**错误，而不是假成功——按钮点下去会
//     显示"本版不提供重启"，等 M7 内核通道接入会话管理后再实现；
//   - 探测结果不会随"用户新装内核"刷新（要重启应用），与旧实现一致。
//
// 测试：`with_specs` 注入固定快照（不起子进程），断言投影口径（只留 ready、语言字符串、
// `restart` 的拒绝原因可读）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use editor_model::contract::ContractError;
use editor_model::contract::svc::{KernelInfo, KernelPort};
use editor_model::ids::{KernelRef, LangId};
use editor_model::session::ExecTarget;
use rds_kernel::{KernelLanguage, KernelSpec};

pub struct WorkbenchKernels {
    specs: Arc<Mutex<Vec<KernelSpec>>>,
    started: Arc<AtomicBool>,
}

impl WorkbenchKernels {
    /// 生产装配：首次 `list()` 时起后台探测
    pub fn new() -> Self {
        Self {
            specs: Arc::new(Mutex::new(Vec::new())),
            started: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 固定快照（测试 / 宿主已自行探测时用）
    pub fn with_specs(specs: Vec<KernelSpec>) -> Self {
        Self {
            specs: Arc::new(Mutex::new(specs)),
            started: Arc::new(AtomicBool::new(true)),
        }
    }

    /// 探测快照的共享句柄（同一个 Arc 同时给执行侧 `KernelBackend`：探一次、两边读同一份）
    pub fn specs(&self) -> Arc<Mutex<Vec<KernelSpec>>> {
        Arc::clone(&self.specs)
    }

    /// 立刻起后台探测（生产启动时调一次）
    ///
    /// 不调也能用——首次 `list()` 会自己起；但执行侧（`KernelBackend`）读的是同一份快照，
    /// 若用户先按运行、后开内核菜单，那时快照还是空的，执行会报"不在注册表里"。
    /// 启动即探一次，让两条路径看到的都是同一份已就绪的清单。
    pub fn start_detection(&self) {
        self.ensure_started();
    }

    fn ensure_started(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let specs = Arc::clone(&self.specs);
        std::thread::spawn(move || {
            let detected = rds_kernel::detect_kernels();
            if let Ok(mut guard) = specs.lock() {
                *guard = detected;
            }
        });
    }
}

impl Default for WorkbenchKernels {
    fn default() -> Self {
        Self::new()
    }
}

impl KernelPort for WorkbenchKernels {
    fn list(&self) -> Vec<KernelInfo> {
        self.ensure_started();
        let specs = self
            .specs
            .lock()
            .map(|specs| specs.clone())
            .unwrap_or_default();
        specs
            .iter()
            .filter(|spec| spec.ready)
            .map(project)
            .collect()
    }

    fn restart(&self, _kernel_id: &str) -> Result<(), ContractError> {
        Err(ContractError::new(
            "内核会话尚未接入，本版不提供重启（等 M7 内核通道）",
        ))
    }

    /// 与内核菜单读同一份快照、走同一套优先级（`resolve_kernel` 是唯一的解析实现）
    ///
    /// 不在本文件重写"显式 id → 会话默认 → 第一个可用"的次序：那一份逻辑在 services，
    /// 两处各写一遍必然分叉（菜单说能用、执行说不在注册表里）。
    fn resolve(
        &self,
        source: Option<&ExecTarget>,
        lang: LangId,
    ) -> Result<KernelRef, ContractError> {
        // 与 `list()` 同口径：没探过就先起一次（装配已在启动时探过，这里只是兜底）
        self.ensure_started();
        let specs = self
            .specs
            .lock()
            .map_err(|_| ContractError::new("内核快照锁已损坏，重启应用后再试"))?;
        let spec = editor_services::kernel::resolve_kernel(&specs, source, None, lang)?;
        Ok(KernelRef::new(spec.id))
    }
}

/// 一个内核条目 → 契约形状（纯函数）
pub fn project(spec: &KernelSpec) -> KernelInfo {
    KernelInfo {
        id: spec.id.clone(),
        label: spec.display_name.clone(),
        language: match spec.language {
            KernelLanguage::Python => "python",
            KernelLanguage::R => "r",
            KernelLanguage::Julia => "julia",
        }
        .to_string(),
    }
}
