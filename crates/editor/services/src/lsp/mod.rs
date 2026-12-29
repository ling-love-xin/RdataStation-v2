// 责任: 语言服务池——"哪门语言起了服务、什么状态、事件归谁"的无 I/O 状态机。
//
// 本目录分工：`positions`（UTF-16 ↔ 字节唯一换算点）/ `framing`（Content-Length 帧）/
// `caps`（initialize → 五个能力位）/ `client`（JSON-RPC 构造与识别）/ `parse`（响应 JSON → 契约类型）/
// `launch`（策略 → 拉起计划、PATH 探测、重启退避）；本文件只管**状态**。
//
// **未落地**：`spawn`、管道读写、等握手（LSP 运行时本身）。落点由门禁 ② 的依赖白名单决定——
// runtime 只许 `editor_model + tokio`，用不了本目录的 `framing` / `client` / `caps`，所以运行时
// 实现应落在**本 crate**，不是 runtime（旧注释写「在 runtime（M3）」与白名单不符，以白名单为准）。
//
// 口径：
// - `Off` 是正常状态：策略关掉时不产生 `Degraded`，状态栏显示"未启用"而不是"失败"。
// - 状态只有四态（`Off` / `Starting` / `Ready` / `Degraded`），没有"装作有服务"的第五态。
// - 事件按 `uri` 认领：服务端推来的诊断要知道那个 `uri` 是哪门语言在管。
// - 重启计数按"一轮"算：握手成功清零；退避耗尽就停在 `Degraded(原因)`，等用户手点。

pub mod caps;
pub mod client;
pub mod framing;
pub mod launch;
pub mod parse;
pub mod positions;

use std::collections::{BTreeMap, BTreeSet};

use editor_model::contract::lsp::{LspStatus, ServerCaps};
use editor_model::ids::LangId;
use editor_model::lang::{LspLaunch, LspPolicy};

use crate::lsp::launch::{LaunchError, LaunchPlan, RestartPolicy};

/// 谁在要求启动（决定 `autostart: false` 时该不该起）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// 打开文档 / 切换语言时的自动尝试
    Autostart,
    /// 用户点了"启动语言服务"
    Manual,
}

/// 池对"要不要起"的答复
#[derive(Debug, Clone, PartialEq)]
pub enum StartDecision {
    /// 策略是 `Off`：没有语言服务（正常）
    Disabled,
    /// 允许启动但关掉了自动启动：等用户点，不改状态
    WaitForUser,
    /// 已经在起或在跑：幂等，不重复拉
    Running,
    /// 该拉起这条计划（池已把状态置为 `Starting`）
    Launch(LaunchPlan),
    /// 重启次数用尽：保持降级，不自动再试
    Exhausted(String),
}

/// 崩了/拉不起来之后的处置
#[derive(Debug, Clone, PartialEq)]
pub enum RetryDecision {
    /// 隔 `delay_ms` 后再拉起这条计划（调用方负责睡，池不睡）
    Retry { plan: LaunchPlan, delay_ms: u64 },
    /// 不再重启：状态已落为 `Degraded(原因)`
    GiveUp(LspStatus),
}

/// 一门语言的服务记录
#[derive(Debug, Clone)]
struct Server {
    status: LspStatus,
    /// 本轮已重启次数（握手成功后清零）
    restarts: u32,
    /// 本轮第几次拉起（0 = 首选，≥1 = 回退；握手成功后清零）
    launches: u32,
    /// 这台服务上打开的文档 uri（关闭最后一个时由调用方决定是否停）
    docs: BTreeSet<String>,
}

impl Server {
    fn new(status: LspStatus) -> Self {
        Self {
            status,
            restarts: 0,
            launches: 0,
            docs: BTreeSet::new(),
        }
    }
}

/// 语言服务池（一个语言一台服务，服务多文档）
#[derive(Debug, Clone)]
pub struct LspHub {
    servers: BTreeMap<LangId, Server>,
    /// `uri` → 语言（事件归属；关闭文档时删）
    uris: BTreeMap<String, LangId>,
    policy: RestartPolicy,
}

impl Default for LspHub {
    fn default() -> Self {
        Self::new(RestartPolicy::default())
    }
}

impl LspHub {
    pub fn new(policy: RestartPolicy) -> Self {
        Self {
            servers: BTreeMap::new(),
            uris: BTreeMap::new(),
            policy,
        }
    }

    /// 某门语言现在的状态（没记录 = `Off`）
    pub fn status(&self, lang: LangId) -> LspStatus {
        self.servers
            .get(&lang)
            .map(|server| server.status.clone())
            .unwrap_or(LspStatus::Off)
    }

    /// 状态栏用：所有起过服务的语言（稳定按 `LangId` 排序）
    pub fn statuses(&self) -> Vec<(LangId, LspStatus)> {
        self.servers
            .iter()
            .map(|(lang, server)| (*lang, server.status.clone()))
            .collect()
    }

    /// 这台服务上手头有几个文档
    pub fn open_docs(&self, lang: LangId) -> usize {
        self.servers
            .get(&lang)
            .map(|server| server.docs.len())
            .unwrap_or(0)
    }

    /// 一个文档打开了：登记归属，并回答"是否该把服务拉起来"
    pub fn doc_opened(
        &mut self,
        lang: LangId,
        uri: &str,
        policy: LspPolicy,
        trigger: Trigger,
    ) -> StartDecision {
        if let Some(previous) = self.uris.insert(uri.to_string(), lang) {
            // 同一 uri 换了语言：旧服务不再认领它（不重复记文档）
            if previous != lang
                && let Some(server) = self.servers.get_mut(&previous)
            {
                server.docs.remove(uri);
            }
        }
        self.servers
            .entry(lang)
            .or_insert_with(|| Server::new(LspStatus::Off))
            .docs
            .insert(uri.to_string());
        self.request_start(lang, policy, trigger)
    }

    /// 一个文档关了：注销归属；返回它原来归哪门语言（该语言是否还有文档由调用方问 `open_docs`）
    pub fn doc_closed(&mut self, uri: &str) -> Option<LangId> {
        let lang = self.uris.remove(uri)?;
        if let Some(server) = self.servers.get_mut(&lang) {
            server.docs.remove(uri);
        }
        Some(lang)
    }

    /// 语言已经没有任何文档：停掉并回到 `Off`（最后一格）；返回是否真的停了
    pub fn stop_if_idle(&mut self, lang: LangId) -> bool {
        let idle = self
            .servers
            .get(&lang)
            .map(|server| server.docs.is_empty())
            .unwrap_or(false);
        if !idle {
            return false;
        }
        self.stop(lang);
        true
    }

    /// 用户关掉语言服务（状态栏开关）：回到 `Off`，清掉本轮计数
    pub fn stop(&mut self, lang: LangId) {
        if let Some(server) = self.servers.get_mut(&lang) {
            server.status = LspStatus::Off;
            server.restarts = 0;
            server.launches = 0;
        }
    }

    /// "要不要起、起哪条"（幂等：已在起/已就绪不重复拉）
    pub fn request_start(
        &mut self,
        lang: LangId,
        policy: LspPolicy,
        trigger: Trigger,
    ) -> StartDecision {
        let launch = match launch::decide(policy) {
            launch::LaunchDecision::Disabled => return StartDecision::Disabled,
            launch::LaunchDecision::Allowed(launch) => launch,
        };
        if trigger == Trigger::Autostart && !policy.autostarts() {
            return StartDecision::WaitForUser;
        }

        let server = self
            .servers
            .entry(lang)
            .or_insert_with(|| Server::new(LspStatus::Off));
        match &server.status {
            LspStatus::Starting | LspStatus::Ready(_) => return StartDecision::Running,
            LspStatus::Off | LspStatus::Degraded(_) => {}
        }

        // 之前耗尽过重启（状态里存着原因）：用户手点才再给一轮，自动触发不再试
        if server.restarts >= self.policy.max_restarts {
            if trigger == Trigger::Autostart {
                let reason = match &server.status {
                    LspStatus::Degraded(reason) => reason.clone(),
                    _ => "重启次数已用尽".to_string(),
                };
                return StartDecision::Exhausted(reason);
            }
            server.restarts = 0;
            server.launches = 0;
        }

        begin(server, launch)
    }

    /// 握手成功：`Ready(caps)`，本轮计数清零（下次崩了从首选重新算）
    pub fn on_ready(&mut self, lang: LangId, caps: ServerCaps) {
        let server = self
            .servers
            .entry(lang)
            .or_insert_with(|| Server::new(LspStatus::Off));
        server.status = LspStatus::Ready(caps);
        server.restarts = 0;
        server.launches = 0;
    }

    /// 拉起就失败（程序不在 / spawn 报错）：先换回退，再退避重启，耗尽落 `Degraded`
    pub fn on_launch_failed(
        &mut self,
        lang: LangId,
        launch: &LspLaunch,
        reason: impl Into<String>,
    ) -> RetryDecision {
        let reason = reason.into();
        let policy = self.policy;
        let server = self
            .servers
            .entry(lang)
            .or_insert_with(|| Server::new(LspStatus::Off));

        // 首选失败且还有回退：马上换回退（不是崩溃，不需要退避）
        if server.launches == 1 && launch.fallback.is_some() {
            let plan = launch::plan_for(*launch, 1);
            server.launches = 2;
            server.status = LspStatus::Starting;
            return RetryDecision::Retry { plan, delay_ms: 0 };
        }

        Self::restart(server, policy, *launch, reason)
    }

    /// 进程退出（崩了 / 被外部杀掉）：退避重启，耗尽落 `Degraded`
    pub fn on_exit(
        &mut self,
        lang: LangId,
        launch: &LspLaunch,
        reason: impl Into<String>,
    ) -> RetryDecision {
        let reason = reason.into();
        let policy = self.policy;
        let server = self
            .servers
            .entry(lang)
            .or_insert_with(|| Server::new(LspStatus::Off));
        Self::restart(server, policy, *launch, reason)
    }

    fn restart(
        server: &mut Server,
        policy: RestartPolicy,
        launch: LspLaunch,
        reason: String,
    ) -> RetryDecision {
        if !policy.allows(server.restarts) {
            server.status = LspStatus::Degraded(reason);
            return RetryDecision::GiveUp(server.status.clone());
        }
        server.restarts = server.restarts.saturating_add(1);
        let plan = launch::plan_for(launch, server.launches.saturating_sub(1));
        let delay_ms = policy.delay_ms(server.restarts);
        server.status = LspStatus::Starting;
        RetryDecision::Retry { plan, delay_ms }
    }

    /// 服务端推来的事件归谁：`uri` 登记过的语言（没登记 = `None`，由调用方丢弃并记一条未知 uri）
    pub fn owner_of(&self, uri: &str) -> Option<LangId> {
        self.uris.get(uri).copied()
    }

    /// 这个 `uri` 上能不能给语义结果（只有 `Ready` 且该语言在管才算）
    pub fn can_serve(&self, uri: &str) -> bool {
        match self.owner_of(uri) {
            Some(lang) => self.status(lang).is_ready(),
            None => false,
        }
    }

    /// 状态栏文案（`LspStatus::label` 的唯一调用点，避免 UI 各处自己拼）
    pub fn indicators(&self) -> Vec<(LangId, String)> {
        self.statuses()
            .into_iter()
            .map(|(lang, status)| (lang, status.label()))
            .collect()
    }
}

/// 拉起的公共动作：取本轮第几次的计划、递增尝试计数、置 `Starting`
fn begin(server: &mut Server, launch: LspLaunch) -> StartDecision {
    let plan = launch::plan_for(launch, server.launches);
    server.launches = server.launches.saturating_add(1);
    server.status = LspStatus::Starting;
    StartDecision::Launch(plan)
}

/// 把探测错误换成"给人看"的降级原因（`Off` 不在此列）
pub fn degradation_reason(lang: LangId, error: &LaunchError) -> String {
    format!("{lang}：{error}")
}
