//! 项目模型定义
//!
//! 项目身份 = **名册（`project_info`）+ 项目内 `project.json`**，两者只映射
//! `id / name / display_name / description` 四项。路径、状态、时间戳、置顶 / 软删
//! 都是"用户视角"或"本机视角"，**只存在于名册**，不写进项目文件——项目被拷走或换台
//! 机器打开时，这些字段本来就该重新判定。
//!
//! 本项目**没有版本概念**：`Version` / `Versioned<T>` / `version_count` / `created_by`
//! 已在刀 C 删除（它们从未接入任何业务数据，只让"版本"一词在界面上有两个含义）。
//! 需要快照台账的地方（分析归档 `analytics_resource`）自己维护，不借用项目模型。
//!
//! 磁盘布局见 `docs/architecture/project/project-directory-layout.md`。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// `project.json` 的结构版本（**不是项目版本**，只用于结构升级时识别老文件）。
pub const PROJECT_FILE_SCHEMA: u32 = 2;

/// 项目路径类型
///
/// 支持本地路径和网络路径（DuckLake 预留）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectPath {
    /// 本地项目路径
    Local { path: PathBuf },
    /// 网络项目路径（DuckLake 预留）
    Remote { url: String, project_id: String },
}

impl ProjectPath {
    /// 创建本地项目路径
    pub fn local<P: Into<PathBuf>>(path: P) -> Self {
        ProjectPath::Local { path: path.into() }
    }

    /// 创建远程项目路径（DuckLake 预留）
    pub fn remote(url: impl Into<String>, project_id: impl Into<String>) -> Self {
        ProjectPath::Remote {
            url: url.into(),
            project_id: project_id.into(),
        }
    }

    /// 检查是否为本地项目
    pub fn is_local(&self) -> bool {
        matches!(self, ProjectPath::Local { .. })
    }

    /// 检查是否为远程项目
    pub fn is_remote(&self) -> bool {
        matches!(self, ProjectPath::Remote { .. })
    }

    /// 获取本地路径（如果是本地项目）
    pub fn local_path(&self) -> Option<&PathBuf> {
        match self {
            ProjectPath::Local { path } => Some(path),
            _ => None,
        }
    }

    /// 获取项目元数据目录路径（本地项目）。
    ///
    /// 目录名常量在 [`crate::store::RS_META_DIR_NAME`]——**路径约定只有那一处权威**。
    /// 库文件路径请走 `ProjectStore::{meta_dir, project_db_path}`（与分析库
    /// `analytics.duckdb` 同级），本类型不再自带一套推导：v1 的
    /// `.RSmeta/meta/project.db`、`.RSmeta/analytics/data.duckdb`、`.RSmeta/queries`
    /// 早已随扁平化布局废弃，留着只会把调用方带错。
    pub fn meta_dir(&self) -> Option<PathBuf> {
        self.local_path()
            .map(|p| p.join(crate::store::RS_META_DIR_NAME))
    }
}

impl Default for ProjectPath {
    fn default() -> Self {
        ProjectPath::Local {
            path: PathBuf::new(),
        }
    }
}

/// 项目状态（**名册字段**，项目文件里不存）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    /// 活跃状态
    #[default]
    Active,
    /// 已归档
    Archived,
    /// 同步中（DuckLake 预留）
    Syncing,
    /// 离线状态（DuckLake 预留）
    Offline,
}

/// 项目身份（运行时视图）
///
/// 只有"项目自己知道、且换台机器也成立"的字段；`path` 是打开时的实际路径，
/// 不落盘（`project.json` 不写路径，名册才有）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    /// 项目唯一标识（= 名册 `project_info.id`）
    pub id: String,
    /// 项目名（= 目录名）
    pub name: String,
    /// 展示名（空则界面回落到 `name`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// 备注
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 本项目**本次打开**所在的路径（不写进 `project.json`）
    #[serde(skip)]
    pub path: ProjectPath,
}

/// 项目配置
#[derive(Debug, Clone, Serialize, Deserialize, Default, specta::Type)]
pub struct ProjectConfig {
    /// 项目设置
    #[specta(skip)]
    pub settings: HashMap<String, serde_json::Value>,
    /// 默认连接ID
    pub default_connection_id: Option<String>,
    /// 扩展配置
    #[specta(skip)]
    pub extensions: HashMap<String, serde_json::Value>,
}

/// `project.json` 的落盘形态（schema 2，**严格模式**）
///
/// 只映射名册的四项：`id / name / display_name / description`。
/// 明确不写：`path`、`status`、`is_pinned`、`pinned_at`、`removed_at`、
/// `last_opened_at`、`created_at`、`created_by`、`version_count`。
///
/// `deny_unknown_fields` 是刻意的：旧文件里的 `path` / `status` / `version_count`
/// 会让反序列化直接失败，而不是被静默忽略后写回一份"看似正常"的新文件——
/// 旧布局一律删除重建，不做迁移。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    /// 结构版本（`PROJECT_FILE_SCHEMA`）
    pub schema: u32,
    /// 项目标识（名册主键）
    pub id: String,
    /// 项目名（= 目录名）
    pub name: String,
    /// 展示名（缺省 = 用 `name`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// 备注
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl ProjectFile {
    /// 由运行时身份生成落盘形态。
    ///
    /// 显示名缺省时**按名字写出去**：口径是「显示名 = 名字」，不搞两套命名；
    /// 文件里显式留一份，外部工具（脚本 / 编辑器）不用再猜这个字段怎么回落。
    pub fn from_info(info: &ProjectInfo) -> Self {
        Self {
            schema: PROJECT_FILE_SCHEMA,
            id: info.id.clone(),
            name: info.name.clone(),
            display_name: Some(
                info.display_name
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| info.name.clone()),
            ),
            description: info.description.clone(),
        }
    }

    /// 解析并校验为运行时身份（`path` 取打开时的实际路径）。
    ///
    /// 校验失败返回**人类可读**的原因，由调用方包成领域错误——这里不依赖
    /// `shared::error`，避免 models 层再引一层错误类型。
    pub fn into_info(self, path: &std::path::Path) -> Result<ProjectInfo, String> {
        if self.schema != PROJECT_FILE_SCHEMA {
            return Err(format!(
                "project.json 结构版本为 {}，本版本只认 {}（旧布局不做迁移，请删除旧项目后重建）",
                self.schema, PROJECT_FILE_SCHEMA
            ));
        }
        if self.id.trim().is_empty() {
            return Err("project.json 缺少 id".to_string());
        }
        if self.name.trim().is_empty() {
            return Err("project.json 缺少 name".to_string());
        }
        Ok(ProjectInfo {
            id: self.id,
            name: self.name,
            display_name: self.display_name,
            description: self.description,
            path: ProjectPath::local(path),
        })
    }
}

/// 项目（完整结构）
#[derive(Debug, Clone)]
pub struct Project {
    /// 项目身份
    pub info: ProjectInfo,
    /// 项目配置
    pub config: ProjectConfig,
}

impl Project {
    /// 创建新项目
    pub fn new(name: impl Into<String>, path: ProjectPath) -> Self {
        Self {
            info: ProjectInfo {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.into(),
                display_name: None,
                description: None,
                path,
            },
            config: ProjectConfig::default(),
        }
    }

    /// 获取项目元数据目录
    pub fn meta_dir(&self) -> Option<PathBuf> {
        self.info.path.meta_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_project_path_local() {
        let path = ProjectPath::local("/tmp/my-project");
        assert!(path.is_local());
        assert!(!path.is_remote());
        assert!(path.local_path().is_some());
    }

    #[test]
    fn test_project_path_remote() {
        let path = ProjectPath::remote("https://ducklake.io", "proj-123");
        assert!(!path.is_local());
        assert!(path.is_remote());
        assert!(path.local_path().is_none());
    }

    #[test]
    fn test_project_creation() {
        let path = ProjectPath::local("/tmp/test-project");
        let project = Project::new("Test Project", path);

        assert_eq!(project.info.name, "Test Project");
        assert!(project.info.display_name.is_none());
        assert!(project.info.description.is_none());
    }

    #[test]
    fn project_file_round_trips_only_roster_fields() {
        let root = std::path::Path::new("/tmp/sales-2026");
        let file = ProjectFile {
            schema: PROJECT_FILE_SCHEMA,
            id: "40b1e081".to_string(),
            name: "sales-2026".to_string(),
            display_name: Some("2026 销售分析".to_string()),
            description: Some("季度销售".to_string()),
        };
        let json = serde_json::to_string(&file).unwrap();
        assert!(json.contains("\"schema\":2"));
        assert!(!json.contains("path"));
        assert!(!json.contains("status"));

        let parsed: ProjectFile = serde_json::from_str(&json).unwrap();
        let info = parsed.into_info(root).unwrap();
        assert_eq!(info.id, "40b1e081");
        assert_eq!(info.display_name.as_deref(), Some("2026 销售分析"));
        assert_eq!(info.path, ProjectPath::local(root));
    }

    #[test]
    fn project_file_writes_display_name_as_name_by_default() {
        // 口径：显示名 = 名字。没有自定义显示名时，文件里也要有这一项，
        // 否则外部工具读到的是「缺字段」而不是「等于名字」。
        let info = ProjectInfo {
            id: "40b1e081".to_string(),
            name: "sales-2026".to_string(),
            display_name: None,
            description: None,
            path: ProjectPath::local(std::path::Path::new("/tmp/sales-2026")),
        };
        let file = ProjectFile::from_info(&info);
        assert_eq!(file.display_name.as_deref(), Some("sales-2026"));

        let json = serde_json::to_string(&file).unwrap();
        assert!(
            json.contains("\"display_name\":\"sales-2026\""),
            "实际：{json}"
        );
    }

    #[test]
    fn old_project_json_is_rejected_not_silently_upgraded() {
        // 旧布局（schema 缺失 + path/status/version_count）必须直接失败
        let legacy = r#"{
            "id": "x",
            "name": "old",
            "description": null,
            "path": {"type": "local", "path": "D:/old"},
            "status": "active",
            "version_count": 3
        }"#;
        let err = serde_json::from_str::<ProjectFile>(legacy).unwrap_err();
        assert!(
            err.to_string().contains("schema") || err.to_string().contains("unknown field"),
            "应报结构不符，实际：{err}"
        );
    }

    #[test]
    fn schema_mismatch_is_reported_in_chinese() {
        let file = ProjectFile {
            schema: 1,
            id: "x".to_string(),
            name: "old".to_string(),
            display_name: None,
            description: None,
        };
        let err = file.into_info(std::path::Path::new("/tmp/x")).unwrap_err();
        assert!(err.contains("结构版本"));
    }
}
