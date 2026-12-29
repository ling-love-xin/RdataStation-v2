// 责任: 编辑器的**唯一装配点**——7 个宿主端口的注入表：谁实现、哪个预设要用、缺了报什么名字。
//
// 口径：
//   - ui / runtime / services 都不构造端口（它们只吃 trait 对象），所以"没有实现"必须在这里报错，
//     而不是在渲染路径上兜一个空实现（那会让"连接不可用"变成"看起来能用但点了没反应"）；
//   - 每个预设需要的端口是**纯数据表**（`Slot::needed_by`），渲染与执行都按它取；
//   - 事件路径（`ensure_connected` / `read` / `write` / `restart`）由宿主在自己的线程上调用，
//     本表只登记"有没有"，不在这里触发 I/O。

use std::sync::Arc;

use editor_model::contract::svc::{
    ConnectionPort, EnvPort, FilePort, HistoryPort, KernelPort, MetadataPort, ProjectPort,
};
use editor_model::spec::preset::{ALL as ALL_PRESETS, Preset};

/// 端口编号（枚举序即注入表顺序，也是缺项报名的顺序）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Connection,
    Metadata,
    File,
    Env,
    Kernel,
    History,
    Project,
}

impl Slot {
    /// 七个端口，顺序即表序
    pub const ALL: [Slot; 7] = [
        Slot::Connection,
        Slot::Metadata,
        Slot::File,
        Slot::Env,
        Slot::Kernel,
        Slot::History,
        Slot::Project,
    ];

    /// 配置键（不随展示文案变）
    pub const fn key(self) -> &'static str {
        match self {
            Slot::Connection => "connection",
            Slot::Metadata => "metadata",
            Slot::File => "file",
            Slot::Env => "env",
            Slot::Kernel => "kernel",
            Slot::History => "history",
            Slot::Project => "project",
        }
    }

    /// 展示名
    pub const fn title(self) -> &'static str {
        match self {
            Slot::Connection => "连接",
            Slot::Metadata => "元数据",
            Slot::File => "文件",
            Slot::Env => "运行环境",
            Slot::Kernel => "内核",
            Slot::History => "执行历史",
            Slot::Project => "项目",
        }
    }

    /// 这个预设要不要它
    ///
    /// - 通用（text）：读写文件 + 项目只读锁；
    /// - SQL：再加连接与元数据（补全 / 列注释），执行历史要记；
    /// - 分析（notebook）：环境与内核，连接与元数据只在"单元跑 SQL"时才需要——但单元能覆盖执行源，
    ///   所以两者都列上（宁可要求注入，也不让某个单元点了没反应）。
    ///
    /// 不是 `const fn`：`const` 里不能 match `&str`（E0658），而预设的键是 `&'static str`。
    pub fn needed_by(self, preset: Preset) -> bool {
        match preset {
            Preset { key: "text", .. } => matches!(self, Slot::File | Slot::Project),
            Preset { key: "sql", .. } => matches!(
                self,
                Slot::Connection | Slot::Metadata | Slot::File | Slot::History | Slot::Project
            ),
            _ => matches!(
                self,
                Slot::Connection
                    | Slot::Metadata
                    | Slot::File
                    | Slot::Env
                    | Slot::Kernel
                    | Slot::History
                    | Slot::Project
            ),
        }
    }
}

/// 某个预设的端口清单（按 [`Slot::ALL`] 顺序过滤）
pub fn plan(preset: Preset) -> Vec<Slot> {
    Slot::ALL
        .into_iter()
        .filter(|slot| slot.needed_by(preset))
        .collect()
}

/// 装配完成后的端口集合
#[derive(Clone)]
pub struct Ports {
    pub connection: Arc<dyn ConnectionPort>,
    pub metadata: Arc<dyn MetadataPort>,
    pub file: Arc<dyn FilePort>,
    pub env: Arc<dyn EnvPort>,
    pub kernel: Arc<dyn KernelPort>,
    pub history: Arc<dyn HistoryPort>,
    pub project: Arc<dyn ProjectPort>,
}

/// 注入表的逐行描述（供启动日志 / 迁移文档一行一条地读）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub slot: Slot,
    /// 这些预设需要它（按 `ALL_PRESETS` 的 key 拼出，空 = 没有任何预设需要 → 不该存在）
    pub presets: &'static str,
}

/// 整张表：七个端口 × 需要它的预设
pub const TABLE: [Row; 7] = [
    Row {
        slot: Slot::Connection,
        presets: "sql, analysis",
    },
    Row {
        slot: Slot::Metadata,
        presets: "sql, analysis",
    },
    Row {
        slot: Slot::File,
        presets: "text, sql, analysis",
    },
    Row {
        slot: Slot::Env,
        presets: "analysis",
    },
    Row {
        slot: Slot::Kernel,
        presets: "analysis",
    },
    Row {
        slot: Slot::History,
        presets: "sql, analysis",
    },
    Row {
        slot: Slot::Project,
        presets: "text, sql, analysis",
    },
];

/// 一份可读的表（`key → title：哪些预设`），启动日志与文档共用
pub fn describe() -> Vec<String> {
    TABLE
        .iter()
        .map(|row| {
            format!(
                "{}（{}）：{}",
                row.slot.key(),
                row.slot.title(),
                row.presets
            )
        })
        .collect()
}

/// 注入表缺项（构建时逐项填，缺的最后一次性报出来）
#[derive(Default)]
pub struct Builder {
    connection: Option<Arc<dyn ConnectionPort>>,
    metadata: Option<Arc<dyn MetadataPort>>,
    file: Option<Arc<dyn FilePort>>,
    env: Option<Arc<dyn EnvPort>>,
    kernel: Option<Arc<dyn KernelPort>>,
    history: Option<Arc<dyn HistoryPort>>,
    project: Option<Arc<dyn ProjectPort>>,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn connection(mut self, port: Arc<dyn ConnectionPort>) -> Self {
        self.connection = Some(port);
        self
    }

    pub fn metadata(mut self, port: Arc<dyn MetadataPort>) -> Self {
        self.metadata = Some(port);
        self
    }

    pub fn file(mut self, port: Arc<dyn FilePort>) -> Self {
        self.file = Some(port);
        self
    }

    pub fn env(mut self, port: Arc<dyn EnvPort>) -> Self {
        self.env = Some(port);
        self
    }

    pub fn kernel(mut self, port: Arc<dyn KernelPort>) -> Self {
        self.kernel = Some(port);
        self
    }

    pub fn history(mut self, port: Arc<dyn HistoryPort>) -> Self {
        self.history = Some(port);
        self
    }

    pub fn project(mut self, port: Arc<dyn ProjectPort>) -> Self {
        self.project = Some(port);
        self
    }

    /// 还缺哪些（按 [`Slot::ALL`] 顺序）
    pub fn missing(&self) -> Vec<Slot> {
        let mut missing = Vec::new();
        if self.connection.is_none() {
            missing.push(Slot::Connection);
        }
        if self.metadata.is_none() {
            missing.push(Slot::Metadata);
        }
        if self.file.is_none() {
            missing.push(Slot::File);
        }
        if self.env.is_none() {
            missing.push(Slot::Env);
        }
        if self.kernel.is_none() {
            missing.push(Slot::Kernel);
        }
        if self.history.is_none() {
            missing.push(Slot::History);
        }
        if self.project.is_none() {
            missing.push(Slot::Project);
        }
        missing
    }

    /// 全齐才给出 [`Ports`]；缺项报名字（不带语言、不带兜底实现）
    pub fn build(self) -> Result<Ports, Vec<Slot>> {
        if !self.missing().is_empty() {
            return Err(self.missing());
        }
        // 逐项取：`missing()` 已确认全在，这里用 `let ... else` 而不是 `expect`（门禁 ⑤ 不给生产代码开后门）
        let Self {
            connection,
            metadata,
            file,
            env,
            kernel,
            history,
            project,
        } = self;
        let (
            Some(connection),
            Some(metadata),
            Some(file),
            Some(env),
            Some(kernel),
            Some(history),
            Some(project),
        ) = (connection, metadata, file, env, kernel, history, project)
        else {
            unreachable!("missing() 已确认七项齐全")
        };
        Ok(Ports {
            connection,
            metadata,
            file,
            env,
            kernel,
            history,
            project,
        })
    }
}

/// 表自检：表序 == 枚举序、每行的 `presets` 字面串与 `needed_by` 逐字一致、
/// 每个预设至少有一个端口，且没有任何一行是"谁都不需要"
pub fn assert_table_consistent() -> Result<(), String> {
    let slots: Vec<Slot> = TABLE.iter().map(|row| row.slot).collect();
    if slots != Slot::ALL.to_vec() {
        return Err(format!("表序与 Slot::ALL 不一致：{slots:?}"));
    }
    for row in TABLE.iter() {
        let expected = ALL_PRESETS
            .iter()
            .filter(|preset| row.slot.needed_by(**preset))
            .map(|preset| preset.key)
            .collect::<Vec<&'static str>>()
            .join(", ");
        if expected != row.presets {
            return Err(format!(
                "端口 {} 的 presets 写成「{}」，needed_by 实际是「{expected}」",
                row.slot.key(),
                row.presets
            ));
        }
        if expected.is_empty() {
            return Err(format!("端口 {} 没有任何预设需要", row.slot.key()));
        }
    }
    for preset in ALL_PRESETS.iter() {
        if plan(*preset).is_empty() {
            return Err(format!("预设 {} 没有任何端口", preset.key));
        }
    }
    Ok(())
}
