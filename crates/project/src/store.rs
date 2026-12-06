//! 项目存储管理
//!
//! 负责项目的创建、加载、保存和管理。
//! 支持本地项目（现阶段）和远程项目（DuckLake 预留）。
//!
//! 项目目录结构：
//! {project_path}/
//! ├── .RSmeta/                       # 项目私有元数据（布局唯一来源：`paths::ProjectPaths`）
//! │   ├── project.json               # 名册 project_info 的项目侧镜像
//! │   ├── project.db                 # 项目库（连接 / 设置 / 历史等项目内资产）
//! │   ├── analytics.duckdb           # 项目分析库
//! │   ├── config/settings.json       # 项目设置
//! │   ├── metadata/                 # L2 元数据缓存（与全局 `data/system/metadata` 同构）
//! │   │   ├── index.sqlite
//! │   │   └── conn/<fp>.sqlite
//! │   ├── scratchpad/               # 草稿箱（只预建 `mock/`）
//! │   ├── doc-meta/ cas/ secrets/ trash/
//! │   └── project.lock
//! ├── resources/                     # 用户可见资产（分析归档「文件」档）
//! └── data/                          # 项目自有数据文件（示例项目默认带一份）
//!
//! 目录名一律从 [`paths::ProjectPaths`] 取，本模块不再手写字面量。

use std::fs;
use std::path::Path;

use crate::models::{Project, ProjectConfig, ProjectInfo, ProjectPath};
use engine::migration::{MigrationManager, MigrationType};
use engine::persistence;
use paths::ProjectPaths;
use shared::error::CoreError;

/// 项目元数据目录名称（**唯一来源**：`paths::project::META_DIR_NAME`，`service` 与 `lock` 复用）。
pub const RS_META_DIR_NAME: &str = paths::project::META_DIR_NAME;

/// 项目元数据数据库文件名
const PROJECT_DB_NAME: &str = paths::project::PROJECT_DB_FILE;

/// 项目配置文件名
const PROJECT_JSON_NAME: &str = paths::project::PROJECT_JSON_FILE;

/// 分析数据库文件名
const ANALYTICS_DB_NAME: &str = paths::project::ANALYTICS_DB_FILE;

/// `ProjectConfig.extensions` 里记录「最近一次打开本项目的构建标识」的键。
///
/// 走自由扩展槽（`.RSmeta/config/settings.json` 的 `extensions`）：
/// 不新增 `ProjectInfo` 字段、不需要 `project.json` 的旧文件兼容处理、也不需要
/// `project.db` 迁移。**只写不展示**——项目里已有一套「资产版本链」
/// （`Version` / `version_count` / `list_versions`），界面上再出现一个「版本」
/// 会被当成后者。
pub const BUILD_TAG_KEY: &str = "rds.build_tag";

/// 项目存储
///
/// 管理单个项目的持久化操作
pub struct ProjectStore {
    /// 项目信息
    info: ProjectInfo,
    /// 配置缓存
    config: Option<ProjectConfig>,
}

impl ProjectStore {
    /// 创建新项目
    ///
    /// # Arguments
    ///
    /// * `name` - 项目名称
    /// * `path` - 项目路径（本地）
    ///
    /// # Returns
    ///
    /// 返回创建的项目存储实例
    pub fn create(name: impl Into<String>, path: &Path) -> Result<Self, CoreError> {
        // `.RSmeta` 骨架由布局唯一入口建（不再有 `queries/`、`project_metadata/`）
        let layout = ProjectPaths::new(path);
        layout.ensure_layout().map_err(|e| {
            persistence::io_to_core_error(e, &layout.meta_dir(), "create directory")
        })?;
        let meta_dir = layout.meta_dir();

        // 创建项目
        let project_path = ProjectPath::local(path);
        let project = Project::new(name, project_path);

        let store = Self {
            info: project.info,
            config: Some(project.config),
        };

        // 保存初始配置（settings.json）
        store.save_config()?;

        // 执行项目级迁移（创建 project.db 和表结构）
        let migration_manager = MigrationManager::new();

        let project_db_path = meta_dir.join(PROJECT_DB_NAME);
        migration_manager.migrate(&project_db_path, MigrationType::ProjectMeta)?;

        // 分析库必须走 DuckDB 迁移器：`MigrationManager` 是 rusqlite 实现，会给
        // `analytics.duckdb` 写出 SQLite 格式的文件——该文件 DuckDB 仍能正常读写
        // （内置 SQLite 存储后端），因此不会报错，但存储格式与迁移账本会和 DuckDB
        // 原生库分裂（详见 `engine::migration::duckdb` 的模块与函数注释）。
        // 这里写全路径而非 `use`：`duckdb` 这个模块名会和测试里的 duckdb crate 撞名。
        let analytics_db_path = meta_dir.join(ANALYTICS_DB_NAME);
        engine::migration::duckdb::migrate_at_path(
            &analytics_db_path,
            MigrationType::ProjectAnalysis,
        )?;

        // 保存项目信息（project.json + 同步到 project.db）
        store.save_info()?;

        Ok(store)
    }

    /// 加载已有项目
    ///
    /// # Arguments
    ///
    /// * `path` - 项目路径
    ///
    /// # Returns
    ///
    /// 返回加载的项目存储实例
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        let meta_dir = path.join(RS_META_DIR_NAME);

        // 本版起只认 `.RSmeta/`：旧结构（`.rdata-station/`）不再识别、不再迁移。
        if !meta_dir.exists() {
            return Err(persistence::persistence_to_core_error(
                &meta_dir.display().to_string(),
                "load",
                "Project metadata directory not found",
            ));
        }

        // 加载项目信息（权威源 = project.json，镜像 project.db 只在 JSON 缺失时兜底；
        // 与 `save_info` 的「JSON 权威、SQLite 镜像」约定一致，见该函数文档注释）
        let info_path = meta_dir.join(PROJECT_JSON_NAME);
        let mut info: ProjectInfo = if info_path.exists() {
            let content = fs::read_to_string(&info_path)
                .map_err(|e| persistence::io_to_core_error(e, &info_path, "read"))?;
            serde_json::from_str(&content).map_err(|e| {
                persistence::deserialize_to_core_error("json", &content, &e.to_string())
            })?
        } else {
            // project.json 不存在，尝试从 project.db 读取
            let db_path = meta_dir.join(PROJECT_DB_NAME);
            if db_path.exists() {
                match Self::load_project_info_from_db(&db_path, path) {
                    Ok(info) => info,
                    Err(_) => {
                        // 数据库读取失败，使用默认名称
                        Project::new("Unnamed Project", ProjectPath::local(path)).info
                    }
                }
            } else {
                // 数据库也不存在，使用默认名称
                Project::new("Unnamed Project", ProjectPath::local(path)).info
            }
        };

        // 打开路径是权威：迁移/移动后 project.json 里的 path 可能过期
        // （2026-10-11 示例项目残留 Roaming 旧路径，导致 save_info 写回旧位置失败）。
        // 只对 Local 类型修正；Remote（DuckLake 预留）不在这里处理。
        if info.path.local_path().map(|p| p != path).unwrap_or(false) {
            info.path = ProjectPath::local(path.to_path_buf());
        }

        Ok(Self { info, config: None })
    }

    /// 获取项目信息
    pub fn info(&self) -> &ProjectInfo {
        &self.info
    }

    /// 获取项目信息（可变）
    pub fn info_mut(&mut self) -> &mut ProjectInfo {
        &mut self.info
    }

    /// 加载配置
    pub fn load_config(&mut self) -> Result<ProjectConfig, CoreError> {
        if let Some(ref config) = self.config {
            return Ok(config.clone());
        }

        let config_path = self
            .info
            .path
            .local_path()
            .map(|p| ProjectPaths::new(p).settings());

        let config = if let Some(path) = config_path {
            if path.exists() {
                let content = fs::read_to_string(&path)
                    .map_err(|e| persistence::io_to_core_error(e, &path, "read"))?;
                serde_json::from_str(&content).map_err(|e| {
                    persistence::deserialize_to_core_error("json", &content, &e.to_string())
                })?
            } else {
                ProjectConfig::default()
            }
        } else {
            ProjectConfig::default()
        };

        self.config = Some(config.clone());
        Ok(config)
    }

    /// 就地改配置并落盘（U3 默认连接等）。
    ///
    /// 「读 → 改 → 写」一次完成，避免调用方分成三步时漏掉缓存同步——`save_config`
    /// 序列化的是**缓存**（`self.config`），不是磁盘。
    pub fn update_config(
        &mut self,
        update: impl FnOnce(&mut ProjectConfig),
    ) -> Result<(), CoreError> {
        let mut config = self.load_config()?;
        update(&mut config);
        self.config = Some(config);
        self.save_config()
    }

    /// 保存配置
    pub fn save_config(&self) -> Result<(), CoreError> {
        let config = self.config.as_ref().ok_or_else(|| {
            persistence::persistence_to_core_error("config", "save", "Config not loaded")
        })?;

        let config_path = self
            .info
            .path
            .local_path()
            .map(|p| ProjectPaths::new(p).settings())
            .ok_or_else(|| {
                persistence::persistence_to_core_error("config", "save", "Invalid project path")
            })?;

        let content = serde_json::to_string_pretty(config)
            .map_err(|e| persistence::serialize_to_core_error("json", &e.to_string()))?;

        fs::write(&config_path, content)
            .map_err(|e| persistence::io_to_core_error(e, &config_path, "write"))?;

        Ok(())
    }

    /// 保存项目信息到 project.json（**权威源**）。
    ///
    /// 双真相源约定：**`project.json` 是权威，`project.db` 的 `project` 表只是镜像**。
    /// - 读：`load` 优先从 `project.json` 反序列化，镜像只在 JSON 缺失时兜底；
    /// - 写：所有项目信息变更必须经 `save_info`（或其上层 `update_info`）这一个入口，
    ///   这里把 JSON 与镜像一并写，避免某处只写一边造成静默分裂。
    ///
    /// `project.json` 承担「可迁移 / 可 diff / 便于排障」，`project.db` 的 `project` 表
    /// 只为「项目级查询 / 与 SQLite 侧其他表同库」提供镜像；两者不同步时以 JSON 为准，
    /// 下次任意一次 `save_info` 会用 JSON 覆盖镜像。
    pub fn save_info(&self) -> Result<(), CoreError> {
        let info_path = self
            .info
            .path
            .local_path()
            .map(|p| ProjectPaths::new(p).project_json())
            .ok_or_else(|| {
                persistence::persistence_to_core_error("project", "save", "Invalid project path")
            })?;

        let content = serde_json::to_string_pretty(&self.info)
            .map_err(|e| persistence::serialize_to_core_error("json", &e.to_string()))?;

        fs::write(&info_path, content)
            .map_err(|e| persistence::io_to_core_error(e, &info_path, "write"))?;

        // 同步到 project.db 的 project_info 表（镜像，见本函数文档注释）
        self.sync_project_info_to_db()?;

        Ok(())
    }

    /// 同步项目信息到 project.db
    ///
    /// 保持 project.json 和 project_info 表数据一致
    fn sync_project_info_to_db(&self) -> Result<(), CoreError> {
        let meta_dir = self
            .info
            .path
            .local_path()
            .map(|p| p.join(RS_META_DIR_NAME))
            .ok_or_else(|| {
                persistence::persistence_to_core_error("project", "sync", "Invalid project path")
            })?;

        let db_path = meta_dir.join(PROJECT_DB_NAME);

        if !db_path.exists() {
            // project.db 尚未创建，跳过
            return Ok(());
        }

        let conn = rusqlite::Connection::open(&db_path).map_err(|e| {
            persistence::persistence_to_core_error("project.db", "open", &e.to_string())
        })?;

        conn.execute(
            "INSERT OR REPLACE INTO project
             (id, name, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            [
                &self.info.id,
                &self.info.name,
                self.info.description.as_deref().unwrap_or(""),
                &self.info.created_at.timestamp().to_string(),
                &self.info.updated_at.timestamp().to_string(),
            ],
        )
        .map_err(|e| persistence::persistence_to_core_error("project", "sync", &e.to_string()))?;

        Ok(())
    }

    /// 从 project.db 加载项目信息
    fn load_project_info_from_db(
        db_path: &Path,
        project_path: &Path,
    ) -> Result<ProjectInfo, CoreError> {
        let conn = rusqlite::Connection::open(db_path).map_err(|e| {
            persistence::persistence_to_core_error("project.db", "open", &e.to_string())
        })?;

        let mut stmt = conn
            .prepare("SELECT id, name, description, created_at, updated_at FROM project LIMIT 1")
            .map_err(|e| {
                persistence::persistence_to_core_error("project", "query", &e.to_string())
            })?;

        let info = stmt
            .query_row([], |row| {
                let id: String = row.get(0)?;
                let name: String = row.get(1)?;
                let description: Option<String> = row.get(2)?;
                let created_at: i64 = row.get(3)?;
                let updated_at: i64 = row.get(4)?;

                Ok(ProjectInfo {
                    id,
                    name,
                    description,
                    path: ProjectPath::local(project_path),
                    status: crate::models::ProjectStatus::Active,
                    created_at: chrono::DateTime::from_timestamp(created_at, 0).unwrap_or_default(),
                    updated_at: chrono::DateTime::from_timestamp(updated_at, 0).unwrap_or_default(),
                    last_opened_at: None,
                    created_by: None,
                    version_count: 0,
                })
            })
            .map_err(|e| {
                persistence::persistence_to_core_error("project", "load", &e.to_string())
            })?;

        Ok(info)
    }

    /// 更新项目信息
    pub fn update_info<F>(&mut self, f: F) -> Result<(), CoreError>
    where
        F: FnOnce(&mut ProjectInfo),
    {
        f(&mut self.info);
        self.save_info()
    }

    /// 获取项目元数据目录路径
    pub fn meta_dir(&self) -> Result<std::path::PathBuf, CoreError> {
        self.info
            .path
            .local_path()
            .map(|p| ProjectPaths::new(p).meta_dir())
            .ok_or_else(|| {
                persistence::persistence_to_core_error(
                    "project",
                    "meta_dir",
                    "Invalid project path",
                )
            })
    }

    /// 获取项目数据库路径
    pub fn project_db_path(&self) -> Result<std::path::PathBuf, CoreError> {
        self.info
            .path
            .local_path()
            .map(|p| ProjectPaths::new(p).project_db())
            .ok_or_else(|| {
                persistence::persistence_to_core_error(
                    "project",
                    "project_db_path",
                    "Invalid project path",
                )
            })
    }

    // to_project / load_connections / load_queries 已于 2026-10-01 移除（v1 遗留 stub，
    // `SQL read not yet implemented` 恒返回空 Vec，无生产调用方）。`Project.connections` /
    // `Project.queries` 与 `ConnectionRef` / `QueryRef` 类型保留在 `models.rs` 作为 DuckLake
    // 三期预留；届时由三期实现真正的连接/查询持久化读取。见
    // `docs/architecture/project/project-wiring-matrix.md`。
}

// ========== 项目打开自检 ==========

/// 项目打开时检测缺失的外部驱动文件
///
/// 比对项目的 project_drivers 表与全局 driver_files 表，
/// 返回本机未安装的驱动列表，供前端弹窗提示用户安装。
///
/// # Arguments
///
/// * `project_path` - 项目根目录路径
///
/// # Returns
///
/// 返回缺失驱动的列表，每个缺失驱动包含 driver_id、driver_name 和 download_url
pub async fn check_project_missing_drivers(
    project_path: &std::path::Path,
) -> Result<Vec<engine::driver::MissingDriver>, CoreError> {
    use engine::driver::MissingDriver;
    use engine::migration::get_global_db_manager;

    let global_db = get_global_db_manager()
        .ok_or_else(|| CoreError::from("Global database not initialized".to_string()))?;

    let meta_dir = project_path.join(RS_META_DIR_NAME);
    let project_db_path = meta_dir.join(PROJECT_DB_NAME);

    if !project_db_path.exists() {
        return Ok(Vec::new());
    }

    let enabled: Vec<String> = {
        let conn = rusqlite::Connection::open(&project_db_path)
            .map_err(|e| CoreError::from(format!("打开项目数据库失败: {}", e)))?;

        let mut stmt = conn
            .prepare("SELECT driver_id FROM project_drivers WHERE enabled = 1")
            .map_err(|e| CoreError::from(format!("查询项目驱动失败: {}", e)))?;

        let result: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| CoreError::from(format!("读取项目驱动失败: {}", e)))?
            .filter_map(|r| r.ok())
            .collect();
        result
    };

    let drivers = global_db
        .get_all_drivers()
        .await
        .map_err(|e| CoreError::from(format!("获取驱动列表失败: {}", e)))?;

    let mut missing = Vec::new();
    for driver in drivers {
        if !enabled.contains(&driver.id) {
            continue;
        }
        // 插件驱动（`driver_kind = 'sidecar'`）不按「驱动文件装没装」判：它由插件本身提供，
        // 停用/卸载时 `drivers` 行会被删掉（`plugin_driver_store::prune_stale_plugin_driver_rows`），
        // 走这里只会得到「缺失驱动 MySQL (sqlx)，下载地址为空」这种无从操作的假警报。
        if driver.driver_kind == "sidecar" {
            continue;
        }
        if driver.driver_kind != "native" {
            let version = driver.version.as_deref().unwrap_or("0.0.0");
            let installed = global_db
                .is_driver_installed(&driver.id, version)
                .await
                .map_err(|e| CoreError::from(format!("检查驱动安装状态失败: {}", e)))?;
            if !installed {
                missing.push(MissingDriver {
                    driver_id: driver.id,
                    driver_name: driver.name,
                    download_url: driver.download_url.unwrap_or_default(),
                });
            }
        }
    }

    Ok(missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::error::CoreError;
    use std::path::PathBuf;

    fn test_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rdata_test_project_store_{}", name));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn test_project_store_create() -> Result<(), CoreError> {
        // 每次用唯一目录：上一轮的 duckdb 文件可能仍被映射，删不掉会污染断言
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let project_path = test_temp_dir("create").join(format!("test-project-{stamp}"));

        let store = ProjectStore::create("Test Project", &project_path).expect("创建项目失败");

        assert_eq!(store.info().name, "Test Project");
        let layout = ProjectPaths::new(&project_path);
        assert!(layout.meta_dir().exists());
        // 新布局：缓存目录与全局同构（`metadata/conn`），旧 `project_metadata/` 不再创建
        assert!(layout.metadata_conn_dir().exists());
        assert!(layout.analytics_db().exists());
        assert!(layout.config_dir().exists());
        assert!(layout.scratchpad_mock_dir().exists());
        assert!(!layout.meta_dir().join("queries").exists());
        assert!(!layout.meta_dir().join("project_metadata").exists());
        // 内容目录不预建
        assert!(!layout.resources_dir().exists());
        Ok(())
    }

    #[test]
    fn test_project_store_load() -> Result<(), CoreError> {
        let project_path = test_temp_dir("load").join("test-project");

        // 先创建
        let _ = ProjectStore::create("Test Project", &project_path)?;

        // 再加载
        let store = ProjectStore::load(&project_path)?;
        assert_eq!(store.info().name, "Test Project");
        Ok(())
    }

    #[test]
    fn test_dual_layer_assembled() -> Result<(), CoreError> {
        let project_path = test_temp_dir("dual_layer").join("proj");
        let store = ProjectStore::create("双层架构验证", &project_path)?;
        let meta_dir = project_path.join(RS_META_DIR_NAME);

        // 层 1：SQLite 元数据库 project.db（系统级共享/项目元数据载体）
        let db_path = store.project_db_path()?;
        assert!(db_path.exists(), "project.db 应存在");
        let conn = rusqlite::Connection::open(&db_path).map_err(|e| {
            persistence::persistence_to_core_error("project.db", "open", &e.to_string())
        })?;
        let cnt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='project'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| {
                persistence::persistence_to_core_error("project.db", "query", &e.to_string())
            })?;
        assert_eq!(cnt, 1, "project.db 应含 project 元数据表");
        // 元数据已落库（create 时 save_info 同步）
        let name: String = conn
            .query_row("SELECT name FROM project LIMIT 1", [], |r| r.get(0))
            .map_err(|e| {
                persistence::persistence_to_core_error("project.db", "query", &e.to_string())
            })?;
        assert_eq!(name, "双层架构验证");

        // 层 2：DuckDB 分析引擎 analytics.duckdb（项目级分析数据 / mock 落盘目标）
        let analytics_path = meta_dir.join(ANALYTICS_DB_NAME);
        assert!(analytics_path.exists(), "analytics.duckdb 应存在");
        // 格式断言：必须是 DuckDB **原生**格式。只断言「能被 duckdb::Connection 打开」
        // 是无效的——DuckDB 内置 SQLite 存储后端（`duckdb_databases().type = 'sqlite'`），
        // SQLite 格式的同名文件同样能打开，断言会假通过（该缺陷曾据此逃过整套测试）。
        // 判定口径收敛到 `shared::duckdb_open::assert_native_format`（生产路径同一个函数）。
        shared::duckdb_open::assert_native_format(&analytics_path)
            .expect("analytics.duckdb 必须是 DuckDB 原生格式");
        let dconn = duckdb::Connection::open(&analytics_path).map_err(|e| {
            persistence::persistence_to_core_error("analytics.duckdb", "open", &e.to_string())
        })?;
        let v: i64 = dconn.query_row("SELECT 1", [], |r| r.get(0)).map_err(|e| {
            persistence::persistence_to_core_error("analytics.duckdb", "query", &e.to_string())
        })?;
        assert_eq!(v, 1, "DuckDB 分析引擎可执行 SQL");
        // 分析引擎可写（mock 生成数据的落点）
        dconn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS smoke_data(id BIGINT);
                 INSERT INTO smoke_data VALUES (42);",
            )
            .map_err(|e| {
                persistence::persistence_to_core_error("analytics.duckdb", "write", &e.to_string())
            })?;
        let v2: i64 = dconn
            .query_row("SELECT id FROM smoke_data", [], |r| r.get(0))
            .map_err(|e| {
                persistence::persistence_to_core_error("analytics.duckdb", "query", &e.to_string())
            })?;
        assert_eq!(v2, 42, "分析引擎写入后可读回");
        Ok(())
    }

    /// 项目级物理隔离：项目 A/B 的元数据缓存域互不可见
    #[test]
    fn test_project_level_isolation() -> Result<(), CoreError> {
        let base = test_temp_dir("isolation");
        let proj_a = ProjectStore::create("项目A", &base.join("proj-a"))?;
        let proj_b = ProjectStore::create("项目B", &base.join("proj-b"))?;

        let dir_a = ProjectPaths::new(base.join("proj-a")).metadata_conn_dir();
        let dir_b = ProjectPaths::new(base.join("proj-b")).metadata_conn_dir();
        assert_ne!(dir_a, dir_b, "两个项目的缓存域必须是不同目录");
        assert!(dir_a.is_dir() && dir_b.is_dir());
        assert_eq!(proj_a.info().name, "项目A");
        assert_eq!(proj_b.info().name, "项目B");
        Ok(())
    }

    /// 系统级共享资产闭环：元数据库写读（供应商主数据"清理一次、到处可用"的载体）
    #[test]
    fn test_system_shared_meta_roundtrip() -> Result<(), CoreError> {
        let base = test_temp_dir("shared_roundtrip");
        let store = ProjectStore::create("共享资产验证", &base.join("proj"))?;
        let db = store.project_db_path()?;

        // 写入共享资产（以全局连接记录为例：系统级共享，跨项目可用）
        {
            let conn = rusqlite::Connection::open(&db).map_err(|e| {
                persistence::persistence_to_core_error("project.db", "open", &e.to_string())
            })?;
            conn.execute(
                "INSERT OR REPLACE INTO connections(id, name, driver) VALUES ('conn-global-001', '供应商主数据', 'duckdb')",
                [],
            )
            .map_err(|e| {
                persistence::persistence_to_core_error("project.db", "insert", &e.to_string())
            })?;
        }

        // 重新打开（模拟另一项目复用共享资产）→ 数据仍可读
        let conn2 = rusqlite::Connection::open(&db).map_err(|e| {
            persistence::persistence_to_core_error("project.db", "open", &e.to_string())
        })?;
        let n: i64 = conn2
            .query_row(
                "SELECT COUNT(*) FROM connections WHERE id='conn-global-001'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| {
                persistence::persistence_to_core_error("project.db", "query", &e.to_string())
            })?;
        assert_eq!(n, 1, "共享资产落库后可读回（一次写入、到处可用）");
        Ok(())
    }
}
