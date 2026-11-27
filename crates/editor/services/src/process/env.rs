// 责任: 执行环境的目录——内置解释器的探测结果、自定义环境的增删改判据、以及「env id → 可执行命令」
//       的解析；探测本身（跑一次 `--version`）作为注入的纯回调，目录构造无隐藏 I/O。
//
// 为什么要注入探测：探测结果依机器而异（有没有 kernelspec、装没装 ipykernel）。把 `probe`
// 当参数传进来，测试才能把「python 桩退出码 49 → 回退 py」这类判据钉死，而不受本机状态影响。

use std::collections::BTreeMap;

use editor_model::contract::svc::{EnvInfo, EnvPort};
use rds_kernel::{KernelLanguage, KernelSpec};

/// 环境种类（内置三种；自定义环境也归到其中一类，决定用哪种候选探测）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvKind {
    Python,
    RScript,
    Rustc,
}

impl EnvKind {
    /// 落盘 / 设置里的键（`script_environments` 表的 `kind` 列）
    pub fn key(&self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::RScript => "rscript",
            Self::Rustc => "rustc",
        }
    }

    /// 环境选择器 / 管理弹窗里的名字
    pub fn label(&self) -> &'static str {
        match self {
            Self::Python => "Python",
            Self::RScript => "R",
            Self::Rustc => "Rust",
        }
    }

    /// 认不出就是 `None`（不兜底到 Python：那会让"未知类型"静默按 Python 跑）
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "python" => Some(Self::Python),
            "rscript" => Some(Self::RScript),
            "rustc" => Some(Self::Rustc),
            _ => None,
        }
    }
}

/// 一个内置环境：候选命令按优先级探测，参数进执行（代码走 stdin，不拼命令行）
#[derive(Debug, Clone, Copy)]
pub struct BuiltinEnv {
    pub id: &'static str,
    pub kind: EnvKind,
    /// 候选命令：Windows 上 `python` 可能是 Store 桩（`--version` 退出码 49），此时回退 `py`
    pub candidates: &'static [&'static str],
    /// 解释器自身参数（`-u` 无缓冲 / `--vanilla` 不带用户环境）
    pub args: &'static [&'static str],
}

pub const BUILTIN_ENVS: &[BuiltinEnv] = &[
    BuiltinEnv {
        id: "python",
        kind: EnvKind::Python,
        candidates: &["python", "py"],
        args: &["-u"],
    },
    BuiltinEnv {
        id: "rscript",
        kind: EnvKind::RScript,
        candidates: &["Rscript"],
        args: &["--vanilla"],
    },
    BuiltinEnv {
        id: "rustc",
        kind: EnvKind::Rustc,
        candidates: &["rustc"],
        args: &[],
    },
];

/// 解析成功后的可执行命令（执行器用它拼 `RunSpec`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCommand {
    pub command: String,
    pub args: Vec<String>,
}

/// 一条环境记录（内置只读 / 自定义可改）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvRecord {
    pub id: String,
    pub label: String,
    pub kind: EnvKind,
    /// 展示命令 = 实际解析成功的那个（venv 绝对路径 / `python` / `py`），选择器与执行器说同一句话
    pub command: String,
    pub args: Vec<String>,
    /// `--version` 解出的版本号；`None` = 未安装 / 不可达（运行按钮该灰）
    pub version: Option<String>,
    pub readonly: bool,
}

impl EnvRecord {
    pub fn installed(&self) -> bool {
        self.version.is_some()
    }

    /// 端口 DTO（`editor_model::contract::svc::EnvInfo`）
    pub fn info(&self) -> EnvInfo {
        EnvInfo {
            id: self.id.clone(),
            label: self.label.clone(),
            kind: self.kind.key().to_string(),
            command: self.command.clone(),
            installed: self.installed(),
        }
    }
}

/// 自定义环境（来自全局库的 `script_environments` 表；服务层不持有存储，只接只读行）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomEnvRow {
    pub id: String,
    pub name: String,
    pub kind_key: String,
    pub command: String,
    pub args: Vec<String>,
}

/// 管理弹窗提交的草稿（服务层只做判据，落盘由宿主写库）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvDraft {
    pub name: String,
    pub kind: EnvKind,
    pub command: String,
    pub args: Vec<String>,
}

/// 增删改被拒的原因（每种都有自己的文案：不能把"内置只读"和"没装"混成一句）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvError {
    EmptyName,
    EmptyCommand,
    NotFound,
    BuiltinReadOnly,
    DuplicateId,
}

impl EnvError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::EmptyName => "环境名称不能为空",
            Self::EmptyCommand => "命令不能为空",
            Self::NotFound => "环境不存在（可能已被删除）",
            Self::BuiltinReadOnly => "内置环境是系统探测的，不能在这里改",
            Self::DuplicateId => "环境 id 已存在",
        }
    }
}

/// 环境目录：内置 + 自定义的当前快照，以及 env id → 可执行命令的映射
///
/// 渲染路径零 I/O：`list` / `get` / `resolve` 只读内存。
#[derive(Debug, Clone, Default)]
pub struct EnvCatalog {
    records: Vec<EnvRecord>,
    resolved: BTreeMap<String, ResolvedCommand>,
}

impl EnvCatalog {
    /// 建目录（启动装配时调用一次）：内置逐个探测 + 自定义行逐个探测
    ///
    /// `probe` 对每个候选命令问一次 `--version`，返回版本号；`None` = 不可用。
    pub fn discover(
        kernels: &[KernelSpec],
        custom: &[CustomEnvRow],
        probe: &dyn Fn(&str) -> Option<String>,
    ) -> Self {
        let mut catalog = Self::default();
        for builtin in BUILTIN_ENVS {
            // Python 优先用内核注册表的解释器：分析单元跑哪个 python，通用脚本就跑哪个，
            // 两条执行线不再各挑各的（PATH 上的 python 可能与内核环境无关）
            let kernel_first = if builtin.kind == EnvKind::Python {
                python_command_from_kernelspecs(kernels)
            } else {
                None
            };
            let picked = kernel_first
                .and_then(|command| probe(&command).map(|version| (command, version)))
                .or_else(|| {
                    builtin
                        .candidates
                        .iter()
                        .find_map(|command| {
                            probe(command).map(|version| ((*command).to_string(), version))
                        })
                });
            let command = picked
                .as_ref()
                .map(|(command, _)| command.clone())
                .unwrap_or_else(|| builtin.candidates[0].to_string());
            let version = picked.map(|(_, version)| version);
            let record = EnvRecord {
                id: builtin.id.to_string(),
                label: builtin.kind.label().to_string(),
                kind: builtin.kind,
                command: command.clone(),
                args: builtin.args.iter().map(|arg| arg.to_string()).collect(),
                version,
                readonly: true,
            };
            if record.installed() {
                catalog.resolved.insert(
                    record.id.clone(),
                    ResolvedCommand {
                        command: record.command.clone(),
                        args: record.args.clone(),
                    },
                );
            }
            catalog.records.push(record);
        }

        for row in custom {
            let kind = EnvKind::from_key(&row.kind_key).unwrap_or(EnvKind::Python);
            let version = probe(&row.command);
            let record = EnvRecord {
                id: row.id.clone(),
                label: row.name.clone(),
                kind,
                command: row.command.clone(),
                args: row.args.clone(),
                version,
                readonly: false,
            };
            if record.installed() {
                catalog.resolved.insert(
                    record.id.clone(),
                    ResolvedCommand {
                        command: record.command.clone(),
                        args: record.args.clone(),
                    },
                );
            }
            catalog.records.push(record);
        }
        catalog
    }

    pub fn list(&self) -> Vec<EnvInfo> {
        self.records.iter().map(EnvRecord::info).collect()
    }

    /// 按 id 找（找不到 `None`，不兜底到第一个）
    pub fn get(&self, id: &str) -> Option<EnvInfo> {
        self.record(id).map(EnvRecord::info)
    }

    pub fn record(&self, id: &str) -> Option<&EnvRecord> {
        self.records.iter().find(|record| record.id == id)
    }

    pub fn records(&self) -> &[EnvRecord] {
        &self.records
    }

    /// env id → 可执行命令；未安装 / 未注册 = `None`（调用方据此置灰运行按钮并给原因）
    pub fn resolve(&self, id: &str) -> Option<ResolvedCommand> {
        self.resolved.get(id).cloned()
    }

    /// 已装的内置环境（执行器下拉的默认候选）
    pub fn installed_builtins(&self) -> Vec<&EnvRecord> {
        self.records
            .iter()
            .filter(|record| record.readonly && record.installed())
            .collect()
    }

    /// 新增自定义环境：只做判据与落定，返回归一后的记录（宿主拿它写库）
    pub fn add_custom(
        &mut self,
        id: &str,
        draft: &EnvDraft,
        probe: &dyn Fn(&str) -> Option<String>,
    ) -> Result<EnvRecord, EnvError> {
        let name = draft.name.trim();
        let command = draft.command.trim();
        if name.is_empty() {
            return Err(EnvError::EmptyName);
        }
        if command.is_empty() {
            return Err(EnvError::EmptyCommand);
        }
        if self.records.iter().any(|record| record.id == id) {
            return Err(EnvError::DuplicateId);
        }
        let record = EnvRecord {
            id: id.to_string(),
            label: name.to_string(),
            kind: draft.kind,
            command: command.to_string(),
            args: draft.args.clone(),
            version: probe(command),
            readonly: false,
        };
        self.store(record.clone());
        Ok(record)
    }

    /// 改自定义环境：内置只读，命令变了一定重新探测（旧版本号不能沿用到新命令）
    pub fn update_custom(
        &mut self,
        id: &str,
        draft: &EnvDraft,
        probe: &dyn Fn(&str) -> Option<String>,
    ) -> Result<EnvRecord, EnvError> {
        let name = draft.name.trim();
        let command = draft.command.trim();
        if name.is_empty() {
            return Err(EnvError::EmptyName);
        }
        if command.is_empty() {
            return Err(EnvError::EmptyCommand);
        }
        let current = self.record(id).ok_or(EnvError::NotFound)?.clone();
        if current.readonly {
            return Err(EnvError::BuiltinReadOnly);
        }
        let record = EnvRecord {
            id: id.to_string(),
            label: name.to_string(),
            kind: draft.kind,
            command: command.to_string(),
            args: draft.args.clone(),
            version: probe(command),
            readonly: false,
        };
        self.store(record.clone());
        Ok(record)
    }

    /// 删自定义环境：内置拒绝；删完同时清掉解析缓存（否则执行器还拿着旧命令）
    pub fn remove(&mut self, id: &str) -> Result<EnvRecord, EnvError> {
        let current = self.record(id).ok_or(EnvError::NotFound)?.clone();
        if current.readonly {
            return Err(EnvError::BuiltinReadOnly);
        }
        self.records.retain(|record| record.id != id);
        self.resolved.remove(id);
        Ok(current)
    }

    fn store(&mut self, record: EnvRecord) {
        if record.installed() {
            self.resolved.insert(
                record.id.clone(),
                ResolvedCommand {
                    command: record.command.clone(),
                    args: record.args.clone(),
                },
            );
        } else {
            self.resolved.remove(&record.id);
        }
        match self.records.iter_mut().find(|existing| existing.id == record.id) {
            Some(existing) => *existing = record,
            None => self.records.push(record),
        }
    }
}

/// 契约端口实现（M2-9 签名对齐）：`get` 走 `EnvPort` 的默认 list 内 find，不另写一份兜底；
/// 渲染路径只读内存快照，`list` 是纯计算、不触发探测。
impl EnvPort for EnvCatalog {
    fn list(&self) -> Vec<EnvInfo> {
        self.records.iter().map(EnvRecord::info).collect()
    }
}

/// 从内核注册表里挑 Python 环境该用的解释器
///
/// 优先 `ks:` 条目（kernelspec 给的是装了 ipykernel 的那个 venv/conda 的**绝对路径**），
/// 没有再认旧探测条目；要求 `ready` 且命令非空——拿一个起不来的条目只会把报错换个说法。
pub fn python_command_from_kernelspecs(specs: &[KernelSpec]) -> Option<String> {
    let usable = |spec: &KernelSpec| {
        spec.language == KernelLanguage::Python && spec.ready && !spec.command.is_empty()
    };
    specs
        .iter()
        .find(|spec| spec.id.starts_with("ks:") && usable(spec))
        .or_else(|| specs.iter().find(|spec| usable(spec)))
        .map(|spec| spec.command.clone())
}

/// 解析 `--version` 输出里的版本号：取第一行第一个以数字开头的词
///
/// `Python 3.12.1` → `3.12.1`；`rustc 1.75.0 (…)` → `1.75.0`；
/// `R scripting front-end version 4.3.2 (…)` → `4.3.2`；没有数字词 → `None`。
pub fn parse_version_line(line: &str) -> Option<String> {
    line.split_whitespace()
        .find(|word| word.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(str::to_string)
}

/// 真探测（`command --version`，一次进程往返）：只在装配与增删改时调用
///
/// 两路输出都看（Rscript 的版本走 stderr）；非零退出（Windows Store 的 python 桩是 49）
/// = `None`，如实报未安装。探测用同步进程而非 `process::run`：这里不需要超时/取消，
/// 一次 `--version` 不返回属于解释器本身坏了。
pub fn probe_version(command: &str) -> Option<String> {
    let output = std::process::Command::new(command)
        .arg("--version")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.lines().next().and_then(parse_version_line)
}
