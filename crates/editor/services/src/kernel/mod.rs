// 责任: 内核的服务侧两件事——把「这一格该用哪个内核」解析出来（纯策略，可断言），
//       以及把 `rds_kernel` 的 ZMQ 会话包成一个不会假装成功的客户端（启动 / 执行 / 中断 / 收尾）。
//
// 不拆理由: 解析与启动共用同一份内核快照与同一套错误文案（"不可用 / 不在注册表 / 没有可用"）；
// 拆开会让"菜单灰不灰"和"真起不起来"两处口径分叉。
//
// 为什么客户端这么薄：ZMQ 四通道、消息签名、连接文件、进程生命周期都在 `rds_kernel`
// （`crates/kernel`）。这里只负责把它的错误翻成 `ContractError`、把平台限制提前讲清楚。

pub mod backend;
pub mod protocol;

use editor_model::contract::ContractError;
use editor_model::ids::{KernelRef, LangId};
use editor_model::session::ExecTarget;
use rds_kernel::{
    KernelEventEnvelope, KernelInterruptMode, KernelLanguage, KernelSession, KernelSpec,
};

pub use backend::KernelBackend;
pub use protocol::{
    InterruptPlan, MIME_RANK, TurnEnd, error_text, interrupt_plan, message_value, on_windows,
    parse_message, rich_outputs, stream_chunk,
};

/// 单元语言 → 内核语言（SQL / Markdown 不跑内核）
///
/// 用 `LangId` 的注册 id 认，不认扩展名：同一门语言在编辑器里可能有多个档（`python`、
/// `python-venv`），那是执行源，不是内核语言。
pub fn kernel_language_of(lang: LangId) -> Option<KernelLanguage> {
    match lang.as_str() {
        "python" => Some(KernelLanguage::Python),
        "r" => Some(KernelLanguage::R),
        "julia" => Some(KernelLanguage::Julia),
        _ => None,
    }
}

/// 中断计划（照内核声明的中断方式 + 当前平台算）
pub fn plan_interrupt(spec: &KernelSpec) -> InterruptPlan {
    interrupt_plan(spec.launch.interrupt_mode, on_windows())
}

/// 解析一个内核类单元**实际要用的内核**
///
/// 优先级（与执行源菜单一一对应）：
/// 1. 显式 `ExecTarget::Kernel(id)`：按 id 找；未 ready → Err（带原因）
/// 2. 会话默认（上次用过的、且语言匹配）：ready 才用；失效静默落到第 3 步
/// 3. 注册表里第一个 ready 的同语言内核（venv 在系统 python 前，靠注册表顺序）
/// 4. 一个都没有 → Err（把每个同语言内核的未就绪原因列出来）
///
/// 旧 id 兼容：`ks:` 前缀是 kernelspec 命名空间，查不到就是真失效（报错）；
/// 旧探测 id（`python` / `python-venv` / `r` / `julia`）查不到时退化为同语言第一个可用，
/// 免得老笔记永久卡在"内核不在注册表里"。
pub fn resolve_kernel(
    specs: &[KernelSpec],
    source: Option<&ExecTarget>,
    session_default: Option<&str>,
    lang: LangId,
) -> Result<KernelSpec, ContractError> {
    let Some(kernel_language) = kernel_language_of(lang) else {
        return Err(ContractError::new(format!(
            "{} 单元不跑内核（只有 Python / R / Julia 走内核）",
            lang.as_str()
        )));
    };
    let ready = |spec: &KernelSpec| spec.language == kernel_language && spec.ready;

    if let Some(ExecTarget::Kernel(kernel)) = source {
        let wanted = kernel.as_str();
        if let Some(spec) = specs.iter().find(|spec| spec.id == wanted) {
            if !spec.ready {
                return Err(ContractError::new(format!(
                    "内核「{}」不可用：{}",
                    spec.display_name,
                    spec.note.unwrap_or("未就绪")
                )));
            }
            return Ok(spec.clone());
        }
        if wanted.starts_with("ks:") {
            return Err(ContractError::new(format!(
                "内核「{wanted}」不在注册表里（重启后可能已被卸载）"
            )));
        }
    }

    if let Some(default_id) = session_default
        && let Some(spec) = specs.iter().find(|spec| spec.id == default_id)
        && ready(spec)
    {
        return Ok(spec.clone());
    }

    specs
        .iter()
        .find(|spec| ready(spec))
        .cloned()
        .ok_or_else(|| {
            let notes: Vec<String> = specs
                .iter()
                .filter(|spec| spec.language == kernel_language)
                .map(|spec| match spec.note {
                    Some(note) => format!("{}：{note}", spec.display_name),
                    None => spec.display_name.clone(),
                })
                .collect();
            let language = kernel_language.label();
            if notes.is_empty() {
                ContractError::new(format!("本机没有检测到 {language} 解释器"))
            } else {
                ContractError::new(format!(
                    "本机没有可用的 {language} 内核：{}",
                    notes.join("；")
                ))
            }
        })
}

/// 一个已启动的内核（包 `rds_kernel::KernelSession`）
///
/// 只在服务侧走：启动失败就 `Err`，不留半死会话（`spawn_spec` 自己保证这一点）。
pub struct KernelClient {
    session: KernelSession,
    spec: KernelSpec,
    last_msg_id: Option<String>,
}

impl KernelClient {
    /// 按注册表条目启动（未 ready 直接拒绝，别让用户等一次必失败的启动）
    pub fn start(spec: &KernelSpec) -> Result<Self, ContractError> {
        if !spec.ready {
            return Err(ContractError::new(format!(
                "内核「{}」不可用：{}",
                spec.display_name,
                spec.note.unwrap_or("未就绪")
            )));
        }
        let kernel_name = spec.id.trim_start_matches("ks:").to_string();
        let session = KernelSession::spawn_spec(&spec.launch, &kernel_name)
            .map_err(|error| ContractError::new(format!("内核启动失败：{error}")))?;
        Ok(Self {
            session,
            spec: spec.clone(),
            last_msg_id: None,
        })
    }

    pub fn spec(&self) -> &KernelSpec {
        &self.spec
    }

    /// 最近一次执行的归属 id（消费事件时只认它，见 `KernelEventEnvelope`）
    pub fn last_msg_id(&self) -> Option<&str> {
        self.last_msg_id.as_deref()
    }

    /// 提交一段代码；返回本次 `msg_id`
    pub fn execute(&mut self, code: impl Into<String>) -> String {
        let msg_id = self.session.execute(code.into());
        self.last_msg_id = Some(msg_id.clone());
        msg_id
    }

    /// 中断。**不假装成功**：信号式中断在 Windows 上返回 `Restart`，不会发一个内核不认的请求。
    ///
    /// 调用方在拿到 `Restart` 时应：展示 `plan.notice(language)` → `shutdown()` → 重新 `start()`。
    pub fn interrupt(&self) -> InterruptPlan {
        let plan = plan_interrupt(&self.spec);
        if plan == InterruptPlan::Request {
            self.session.interrupt();
        }
        plan
    }

    /// 回送 `input()` 的值（不回送内核会一直阻塞）
    pub fn input(&self, value: impl Into<String>) {
        self.session.input(value.into());
    }

    /// 请求关闭（线程发 `shutdown_request`，进程不退出再强杀）
    pub fn shutdown(&self) {
        self.session.shutdown();
    }

    /// 取走事件流（只能取一次）
    pub fn take_events(&mut self) -> tokio::sync::mpsc::UnboundedReceiver<KernelEventEnvelope> {
        self.session.take_events()
    }
}

/// 中断方式的可读说明（菜单 / 提示文案用；不需要真实内核即可断言）
pub fn interrupt_notice(mode: KernelInterruptMode, language: &str) -> Option<String> {
    interrupt_plan(mode, on_windows()).notice(language)
}

/// `KernelRef` 是否指向注册表里这条（`resolve_kernel` 的调用方做菜单勾选时用）
pub fn matches_ref(spec: &KernelSpec, kernel: &KernelRef) -> bool {
    spec.id == kernel.as_str()
}
