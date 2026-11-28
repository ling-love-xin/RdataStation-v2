// 责任: `EnvPort` 的工作台实现——内置解释器探测 + 全局库 `script_environments` 里的自定义环境。
//
// 口径（与旧 `editor::ports::editor_env` 的 SystemEnvPort 同源，去掉执行/管理面）：
//   - 内置清单：`python`（PATH 候选 `python` → `py`，Windows Store 桩退出码 49 会落到 `py`）、
//     `rscript`（`Rscript`）、`rustc`（`rustc`）；探测 = 跑一次 `--version`，成功即可用；
//   - 自定义环境从 `engine::persistence::script_env_store::ScriptEnvStore::list()` 读，命令是用户填的；
//   - `kind` 沿用存储侧的持久化键（`python` / `rscript` / `rustc` / `custom`），不另造一套词。
//
// 已知缺口：
//   - 新契约只有 `list` / `get`，**没有增删改**——旧 modal 的管理能力不在本端口，等设置侧承接；
//   - 探测是子进程（`--version`），必须离开渲染路径：首次 `list()` 返回空并起一次后台探测，
//     探测完写进内存快照；页面要自己重绘（与 `MetadataPort` 同一套"未加载返回空"的约定）；
//   - `installed` 只回答"命令能报出版本"，不回答"能不能跑完脚本"（后者要执行路径才知道）。
//
// 测试：`with_envs` 注入固定快照（不跑子进程）；`probe_command` 单测只断言"不 panic 且确定性"，
// 不把"本机装没装 python"写成断言（那是环境事实，不是行为合同）。

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

use editor_model::contract::svc::{EnvInfo, EnvPort};
use engine::persistence::script_env_store::ScriptEnvStore;

/// 内置解释器：`(id, 展示名, 持久化 kind, 候选命令, 展示默认命令)`
const BUILTIN_ENVS: &[(&str, &str, &str, &[&str])] = &[
    ("python", "Python", "python", &["python", "py"]),
    ("rscript", "R", "rscript", &["Rscript"]),
    ("rustc", "Rust", "rustc", &["rustc"]),
];

pub struct WorkbenchEnv {
    envs: Arc<Mutex<Vec<EnvInfo>>>,
    started: Arc<AtomicBool>,
}

impl WorkbenchEnv {
    /// 生产装配：首次 `list()` 时才起后台探测（装配期不碰子进程）
    pub fn new() -> Self {
        Self {
            envs: Arc::new(Mutex::new(Vec::new())),
            started: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 固定快照（测试 / 宿主已自行探测时用）
    pub fn with_envs(envs: Vec<EnvInfo>) -> Self {
        Self {
            envs: Arc::new(Mutex::new(envs)),
            started: Arc::new(AtomicBool::new(true)),
        }
    }

    fn ensure_started(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let envs = Arc::clone(&self.envs);
        std::thread::spawn(move || {
            let probed = probe_all();
            if let Ok(mut guard) = envs.lock() {
                *guard = probed;
            }
        });
    }
}

impl Default for WorkbenchEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl EnvPort for WorkbenchEnv {
    fn list(&self) -> Vec<EnvInfo> {
        self.ensure_started();
        self.envs.lock().map(|envs| envs.clone()).unwrap_or_default()
    }
}

/// 内置 + 自定义一起探测（在后台线程跑，允许慢）
fn probe_all() -> Vec<EnvInfo> {
    let mut envs = Vec::with_capacity(BUILTIN_ENVS.len());
    for (id, label, kind, candidates) in BUILTIN_ENVS {
        let resolved = candidates.iter().find(|candidate| probe_version(candidate));
        envs.push(EnvInfo {
            id: (*id).to_string(),
            label: (*label).to_string(),
            kind: (*kind).to_string(),
            command: resolved.unwrap_or(&candidates[0]).to_string(),
            installed: resolved.is_some(),
        });
    }
    if let Some(store) = global_store() {
        if let Ok(rows) = store.list() {
            for row in rows {
                let installed = probe_version(&row.command);
                envs.push(EnvInfo {
                    id: row.id,
                    label: row.name,
                    kind: row.kind,
                    command: row.command,
                    installed,
                });
            }
        }
    }
    envs
}

/// 全局库未就绪 = 只有内置环境（如实，不假装记得用户配置）
fn global_store() -> Option<ScriptEnvStore> {
    engine::migration::get_global_db_manager().and_then(|manager| manager.get_script_env_store().ok())
}

/// 跑一次 `--version`：能起进程且退出码为 0 才算可用
pub fn probe_version(command: &str) -> bool {
    Command::new(command)
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}
