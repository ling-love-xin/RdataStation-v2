// 责任: 进程树的终止策略——Windows 用 `taskkill /PID <pid> /T /F`（只杀解释器会留下它 spawn 的子进程），
//       其它平台如实降级（由调用方杀直接子进程，并说明树可能残留）。
//
// 为什么单独成文件：这是"杀得对不对"的全部判据（argv 形状、平台分支、失败文案），
// 和"怎么启动 / 怎么收输出"不是一件事。运行期的取消 / 超时策略在 M3，不在这里。

use std::process::Command;

/// 一次终止的结论（调用方据此在结果卡 / 日志里写清"树有没有杀干净"）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillReport {
    pub succeeded: bool,
    pub detail: String,
}

impl KillReport {
    fn ok(detail: impl Into<String>) -> Self {
        Self {
            succeeded: true,
            detail: detail.into(),
        }
    }

    fn failed(detail: impl Into<String>) -> Self {
        Self {
            succeeded: false,
            detail: detail.into(),
        }
    }
}

/// 终止计划（纯判据：测试可以在两个平台上各断言一次，不必真起进程）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillPlan {
    /// Windows：`taskkill /PID <pid> /T /F`
    Taskkill { pid: u32 },
    /// 没有 pid（spawn 尚未返回 / 已回收）：退回杀直接子进程
    DirectOnly,
    /// 非 Windows：没有等价的"按 pid 杀整棵树"命令，退回杀直接子进程
    DirectOnlyUnsupportedTree { pid: u32 },
}

/// 当前平台是否 Windows（判据只在这里读一次，测试可覆盖两个分支）
pub fn on_windows() -> bool {
    cfg!(windows)
}

pub fn kill_plan(pid: Option<u32>, on_windows: bool) -> KillPlan {
    match (pid, on_windows) {
        (Some(pid), true) => KillPlan::Taskkill { pid },
        (Some(pid), false) => KillPlan::DirectOnlyUnsupportedTree { pid },
        (None, _) => KillPlan::DirectOnly,
    }
}

/// `taskkill` 的参数（唯一构造点；顺序错 `/F` 不生效是 Windows 上踩过的坑）
pub fn taskkill_args(pid: u32) -> Vec<String> {
    vec![
        "/PID".to_string(),
        pid.to_string(),
        "/T".to_string(),
        "/F".to_string(),
    ]
}

/// 计划对应的一句说明（写进结果卡；`Taskkill` 成功时不必提示，由调用方决定）
pub fn describe(plan: KillPlan) -> String {
    match plan {
        KillPlan::Taskkill { pid } => format!("taskkill /PID {pid} /T /F"),
        KillPlan::DirectOnly => "终止直接子进程（没有 pid，整棵树可能残留）".to_string(),
        KillPlan::DirectOnlyUnsupportedTree { pid } => format!(
            "终止直接子进程 {pid}（当前平台无「按 pid 杀整棵树」的等价命令，孙进程可能残留）"
        ),
    }
}

/// 真终止（Windows 走 taskkill；其它平台如实返回未执行，由调用方杀直接子进程）
pub fn kill_tree(pid: Option<u32>) -> KillReport {
    match kill_plan(pid, on_windows()) {
        KillPlan::Taskkill { pid } => {
            // stderr / stdout 一律丢弃：taskkill 的 "SUCCESS"/"ERROR" 文案是本地化的，
            // 判定只认退出码，不认文字
            match Command::new("taskkill").args(taskkill_args(pid)).output() {
                Ok(output) if output.status.success() => {
                    KillReport::ok(format!("taskkill /PID {pid} /T /F"))
                }
                Ok(output) => KillReport::failed(format!(
                    "taskkill 退出码 {:?}（进程树可能已部分退出）",
                    output.status.code()
                )),
                Err(error) => KillReport::failed(format!("taskkill 启动失败：{error}")),
            }
        }
        plan => KillReport::failed(describe(plan)),
    }
}

/// 是否"树没杀干净"（结果卡用：整棵树的残留要让人看见，不能当成功）
pub fn tree_may_linger(report: &KillReport) -> bool {
    !report.succeeded && report.detail.contains("残留")
}
