//! 项目目录布局的**唯一解析点**（设计见
//! `docs/architecture/project/project-directory-layout.md`）。
//!
//! 项目是产品的最小单位：没有项目就没有工作区。一个项目目录长这样：
//!
//! ```text
//! <项目根>/
//! ├── .RSmeta/                  # 项目私有元数据（点号开头：资源管理器里默认隐藏）
//! │   ├── project.json          # 名册 project_info 的镜像（id/name/display_name/description）
//! │   ├── project.db            # 项目库：连接、设置、历史等项目内资产
//! │   ├── analytics.duckdb     # 分析库（分析归档「表」档的本体）
//! │   ├── config/settings.json # 项目设置
//! │   ├── metadata/            # L2 元数据缓存（与全局同构）
//! │   │   ├── index.sqlite     # 本域缓存索引
//! │   │   └── conn/<fp>.sqlite # 一源库一份缓存
//! │   ├── doc-meta/            # 文档元数据（编辑器侧车）
//! │   ├── cas/                 # 分析归档「文件」档的内容寻址存储
//! │   ├── secrets/             # 项目级凭据
//! │   ├── duckdb/              # 用户连接库（直连 duckdb 文件）的扩展落点
//! │   ├── trash/               # 项目内软删除
//! │   └── project.lock         # 单实例锁
//! ├── scratchpad/              # 草稿箱（用户可见草稿；新建时只建 `mock/`）
//! ├── resources/               # 分析归档「文件」档的原始文件
//! └── data/                    # 项目自有数据文件（示例项目才有，普通项目按需创建）
//! ```
//!
//! **为什么放在 `rds-paths`**：`store` / `database` / `engine` 都要拼这些路径，而它们
//! 都不能依赖 `rds-project`（会成环）。本 crate 在依赖图最底层，是唯一没有环的落点。
//!
//! **调用契约**：除本文件外，任何 crate 都不要再手写 `".RSmeta"` / `"project.db"` /
//! `"metadata"` 这类字面量——换一个名字要改 N 处，且必漏。

use std::path::{Path, PathBuf};

/// 项目元数据目录名（点号开头：随项目走、默认隐藏、且不会被误当资产目录）。
pub const META_DIR_NAME: &str = ".RSmeta";

/// 项目库文件名。
pub const PROJECT_DB_FILE: &str = "project.db";
/// 项目配置快照文件名。
pub const PROJECT_JSON_FILE: &str = "project.json";
/// 项目分析库文件名。
pub const ANALYTICS_DB_FILE: &str = "analytics.duckdb";
/// 项目设置子目录名。
pub const CONFIG_DIR_NAME: &str = "config";
/// 项目设置文件名。
pub const SETTINGS_FILE: &str = "settings.json";
/// 项目元数据缓存目录名（与全局 `<RDS_HOME>/data/system/metadata` 同构）。
pub const METADATA_DIR_NAME: &str = "metadata";
/// 元数据缓存载荷子目录名（一个源库一份 `<fp>.sqlite`）。
pub const METADATA_CONN_DIR_NAME: &str = "conn";
/// 元数据缓存索引文件名。
pub const METADATA_INDEX_FILE: &str = "index.sqlite";
/// 文档元数据目录名。
pub const DOC_META_DIR_NAME: &str = "doc-meta";
/// 草稿箱目录名。
pub const SCRATCHPAD_DIR_NAME: &str = "scratchpad";
/// 草稿箱演示数据目录名（新建项目只建这一个子目录）。
pub const SCRATCHPAD_MOCK_DIR_NAME: &str = "mock";
/// 草稿箱配置文件（位于 `.RSmeta/scratchpad/` 内）。
pub const SCRATCHPAD_CONFIG_FILE: &str = "config.json";
/// 草稿箱 per-file 元信息子目录名（`.RSmeta/scratchpad/meta/`）。
pub const SCRATCHPAD_META_SUBDIR: &str = "meta";
/// 分析归档「文件」档的内容寻址存储目录名。
pub const CAS_DIR_NAME: &str = "cas";
/// 项目级凭据目录名。
pub const SECRETS_DIR_NAME: &str = "secrets";
/// 项目级凭据目录下、**分析引擎**子目录名（引擎实例一份）。
pub const SECRETS_ENGINE_DIR_NAME: &str = "engine";
/// 项目级凭据目录下、**用户连接**子目录名（其下再按 `conn_id` 分）。
pub const SECRETS_CONNECTIONS_DIR_NAME: &str = "connections";
/// 项目级应用层凭据钥匙文件名（位于 `secrets/` 根，32 字节裸 DEK）。
///
/// 与 DuckDB 自管的 `engine/`、`connections/` 子目录并列但不进它们的 secret 自动加载树。
/// 见 `docs/architecture/security/project-scoped-vault.md`。
pub const PROJECT_KEY_FILE: &str = "project.key";
/// 用户连接库（DuckDB 文件）的项目级落点目录名。
pub const DUCKDB_DIR_NAME: &str = "duckdb";
/// 其中 DuckDB 扩展的安装目录名（DuckDB 会再追加 `<版本>/<平台>`）。
pub const DUCKDB_EXTENSIONS_DIR_NAME: &str = "extensions";
/// 引擎扩展的**能力白名单**（字节仍在系统目录，这里只放 policy）。
pub const ENGINE_EXTENSIONS_POLICY_FILE: &str = "engine_extensions.policy";
/// 用户连接扩展的白名单 + 指纹 + 自动加载开关。
pub const CONNECTION_EXTENSIONS_POLICY_FILE: &str = "connection_extensions.policy";
/// 项目内软删除目录名。
pub const TRASH_DIR_NAME: &str = "trash";
/// 单实例锁文件名。
pub const LOCK_FILE: &str = "project.lock";
/// 用户可见资产目录名（分析归档「文件」档本体）。
pub const RESOURCES_DIR_NAME: &str = "resources";
/// 项目数据目录名（示例项目默认带一份，普通项目按需创建）。
pub const DATA_DIR_NAME: &str = "data";

/// 一个项目的全部目录/文件位置。构造后不可变，所有方法都是纯拼接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPaths {
    root: PathBuf,
}

impl ProjectPaths {
    /// 以项目根目录构造（不校验存在性：创建流程需要先拿路径再建目录）。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// 项目根目录（用户在文件管理器里看到的那个目录）。
    pub fn root(&self) -> &Path {
        &self.root
    }

    // ---------- 项目私有元数据：`.RSmeta/` ----------

    /// `.RSmeta/`：项目私有元数据的根。
    pub fn meta_dir(&self) -> PathBuf {
        self.root.join(META_DIR_NAME)
    }

    /// `.RSmeta/project.db`：项目库（连接 / 设置 / 历史等项目内资产）。
    pub fn project_db(&self) -> PathBuf {
        self.meta_dir().join(PROJECT_DB_FILE)
    }

    /// `.RSmeta/project.json`：名册 `project_info` 的项目侧镜像。
    pub fn project_json(&self) -> PathBuf {
        self.meta_dir().join(PROJECT_JSON_FILE)
    }

    /// `.RSmeta/analytics.duckdb`：项目分析库。
    pub fn analytics_db(&self) -> PathBuf {
        self.meta_dir().join(ANALYTICS_DB_FILE)
    }

    /// `.RSmeta/config/`：项目设置目录。
    pub fn config_dir(&self) -> PathBuf {
        self.meta_dir().join(CONFIG_DIR_NAME)
    }

    /// `.RSmeta/config/settings.json`：项目设置文件。
    pub fn settings(&self) -> PathBuf {
        self.config_dir().join(SETTINGS_FILE)
    }

    /// `.RSmeta/metadata/`：项目域 L2 元数据缓存根（与全局 `data/system/metadata` 同构）。
    pub fn metadata_dir(&self) -> PathBuf {
        self.meta_dir().join(METADATA_DIR_NAME)
    }

    /// `.RSmeta/metadata/conn/`：一个源库一份 `<fp>.sqlite`。
    pub fn metadata_conn_dir(&self) -> PathBuf {
        self.metadata_dir().join(METADATA_CONN_DIR_NAME)
    }

    /// `.RSmeta/metadata/index.sqlite`：项目域缓存索引。
    pub fn metadata_index(&self) -> PathBuf {
        self.metadata_dir().join(METADATA_INDEX_FILE)
    }

    /// `.RSmeta/doc-meta/`：文档元数据（编辑器侧车）。
    pub fn doc_meta_dir(&self) -> PathBuf {
        self.meta_dir().join(DOC_META_DIR_NAME)
    }

    /// `scratchpad/`：草稿箱仓储根。
    ///
    /// **为什么在项目根而不是 `.RSmeta` 下**：草稿是用户内容（SQL / 数据文件），
    /// 需要能被用户直接看到、复制、备份；`.RSmeta` 是机器私有区，用户不该进去翻。
    pub fn scratchpad_dir(&self) -> PathBuf {
        self.root.join(SCRATCHPAD_DIR_NAME)
    }

    /// `scratchpad/mock/`：草稿箱演示数据（新建项目唯一预建的草稿子目录）。
    pub fn scratchpad_mock_dir(&self) -> PathBuf {
        self.scratchpad_dir().join(SCRATCHPAD_MOCK_DIR_NAME)
    }

    /// `.RSmeta/scratchpad/`：草稿箱自身的元数据目录（`config.json` 在这里）。
    pub fn scratchpad_meta_dir(&self) -> PathBuf {
        self.meta_dir().join(SCRATCHPAD_DIR_NAME)
    }

    /// `.RSmeta/scratchpad/meta/`：草稿的 per-file sidecar 根
    /// （`meta/<相对目录>/<文件名>.meta.json`）。
    ///
    /// 三处曾经各写一份这串拼接（草稿箱存储、归档登记、归档作业），改名字必漏。
    pub fn scratchpad_sidecar_root(&self) -> PathBuf {
        self.scratchpad_meta_dir().join(SCRATCHPAD_META_SUBDIR)
    }

    /// `.RSmeta/cas/`：分析归档「文件」档的内容寻址存储。
    pub fn cas_dir(&self) -> PathBuf {
        self.meta_dir().join(CAS_DIR_NAME)
    }

    /// `.RSmeta/secrets/`：项目级凭据（DuckDB secret 子树 + 应用层 DEK）。
    pub fn secrets_dir(&self) -> PathBuf {
        self.meta_dir().join(SECRETS_DIR_NAME)
    }

    /// `.RSmeta/secrets/project.key`：项目应用层密文的 DEK（32 字节裸随机）。
    ///
    /// 该文件由加密路径按需创建；解密路径只读，缺失时不得补建（避免一次失败尝试
    /// 用新钥匙顶替旧钥匙，导致旧密文永久不可解）。
    pub fn project_key(&self) -> PathBuf {
        self.secrets_dir().join(PROJECT_KEY_FILE)
    }

    /// `.RSmeta/secrets/engine/`：**分析引擎**实例的凭据目录（一个项目一份）。
    ///
    /// 与用户连接分开两棵子树，因为 DuckDB 启动时会把 `secret_directory` 下**直接**
    /// 存放的 `.duckdb_secret` 自动载入：混在一层，引擎会看到用户连接的全部凭据。
    pub fn secrets_engine_dir(&self) -> PathBuf {
        self.secrets_dir().join(SECRETS_ENGINE_DIR_NAME)
    }

    /// `.RSmeta/secrets/connections/<conn_id>/`：**用户连接**自己的凭据目录。
    ///
    /// 一个连接一份：两条 duckdb 连接各自持有独立实例，凭据不该互相看见。
    /// `conn_id` 由调用方保证是已净化的标识（连接 id 的字符集由 `connection` 侧约束）。
    pub fn secrets_connection_dir(&self, conn_id: &str) -> PathBuf {
        self.secrets_dir()
            .join(SECRETS_CONNECTIONS_DIR_NAME)
            .join(conn_id)
    }

    /// `.RSmeta/duckdb/`：**用户连接库**（直连的 DuckDB 文件）的项目级落点根。
    ///
    /// 与**引擎扩展**（`<RDS_HOME>/third_party/duckdb`，系统级、全项目共用）不是一回事：
    /// 这里是用户自己那条 duckdb 连接在项目内留下的凭据与扩展，随项目走，
    /// 既不该写到 `~/.duckdb`（C 盘），也不该落进系统级目录与其他项目串味。
    pub fn duckdb_dir(&self) -> PathBuf {
        self.meta_dir().join(DUCKDB_DIR_NAME)
    }

    /// `.RSmeta/duckdb/extensions/`：用户连接库的 DuckDB 扩展目录。
    ///
    /// 交给 `SET extension_directory` 的是这一层；DuckDB 会自己再追加
    /// `<内核版本>/<平台>`（如 `v2.0.1/windows_amd64`）。
    pub fn duckdb_extensions_dir(&self) -> PathBuf {
        self.duckdb_dir().join(DUCKDB_EXTENSIONS_DIR_NAME)
    }

    /// `.RSmeta/duckdb/engine_extensions.policy`：引擎扩展的能力白名单。
    ///
    /// 只放 policy，不放字节：引擎扩展的 `.duckdb_extension` 仍在
    /// `<RDS_HOME>/third_party/duckdb`（系统级、全项目共用一份，避免每项目几十 MB 冗余）。
    /// 文件缺失 = 未表态，由 `store::duckdb_policy` 给出默认值，读取时不落盘。
    pub fn engine_extensions_policy(&self) -> PathBuf {
        self.duckdb_dir().join(ENGINE_EXTENSIONS_POLICY_FILE)
    }

    /// `.RSmeta/duckdb/connection_extensions.policy`：用户连接扩展的白名单 / 指纹 / 自动加载。
    ///
    /// 与引擎侧分开两个文件：用户可单独打开一侧的自动加载，不影响另一侧。
    pub fn connection_extensions_policy(&self) -> PathBuf {
        self.duckdb_dir().join(CONNECTION_EXTENSIONS_POLICY_FILE)
    }

    /// `.RSmeta/trash/`：项目内软删除。
    pub fn trash_dir(&self) -> PathBuf {
        self.meta_dir().join(TRASH_DIR_NAME)
    }

    /// `.RSmeta/project.lock`：单实例锁文件。
    pub fn lock_file(&self) -> PathBuf {
        self.meta_dir().join(LOCK_FILE)
    }

    // ---------- 用户可见目录 ----------

    /// `resources/`：分析归档「文件」档的原始文件。
    pub fn resources_dir(&self) -> PathBuf {
        self.root.join(RESOURCES_DIR_NAME)
    }

    /// `data/`：项目自有数据文件。
    pub fn data_dir(&self) -> PathBuf {
        self.root.join(DATA_DIR_NAME)
    }

    /// 建出**新建项目应当存在**的目录（幂等）。
    ///
    /// 只建 `.RSmeta` 骨架：`resources/` / `data/` 属于内容目录，由首次写入方按需创建
    /// （示例项目的这两份由示例包直接带进来，普通项目不该空着）。
    pub fn ensure_layout(&self) -> std::io::Result<()> {
        for dir in [
            self.meta_dir(),
            self.config_dir(),
            self.metadata_conn_dir(),
            self.doc_meta_dir(),
            self.cas_dir(),
            self.secrets_dir(),
            self.duckdb_extensions_dir(),
            self.trash_dir(),
            self.scratchpad_mock_dir(),
        ] {
            std::fs::create_dir_all(&dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_anchored_at_project_root() {
        let p = ProjectPaths::new("D:/p/A1");
        assert_eq!(p.meta_dir(), Path::new("D:/p/A1/.RSmeta"));
        assert_eq!(p.project_db(), Path::new("D:/p/A1/.RSmeta/project.db"));
        assert_eq!(
            p.metadata_conn_dir(),
            Path::new("D:/p/A1/.RSmeta/metadata/conn")
        );
        assert_eq!(
            p.metadata_index(),
            Path::new("D:/p/A1/.RSmeta/metadata/index.sqlite")
        );
        assert_eq!(p.scratchpad_dir(), Path::new("D:/p/A1/scratchpad"));
        assert_eq!(
            p.scratchpad_mock_dir(),
            Path::new("D:/p/A1/scratchpad/mock")
        );
        assert_eq!(p.resources_dir(), Path::new("D:/p/A1/resources"));
    }

    /// 引擎与用户连接的凭据必须落在**两棵不同的子树**下——DuckDB 会把
    /// `secret_directory` 下直接存放的 `.duckdb_secret` 自动载入，混层就是串味。
    #[test]
    fn secrets_are_split_between_engine_and_each_connection() {
        let p = ProjectPaths::new("D:/p/A1");
        assert_eq!(
            p.secrets_engine_dir(),
            Path::new("D:/p/A1/.RSmeta/secrets/engine")
        );
        assert_eq!(
            p.secrets_connection_dir("conn-001"),
            Path::new("D:/p/A1/.RSmeta/secrets/connections/conn-001")
        );
        assert_eq!(
            p.secrets_connection_dir("conn-002"),
            Path::new("D:/p/A1/.RSmeta/secrets/connections/conn-002")
        );
        assert_ne!(
            p.secrets_engine_dir(),
            p.secrets_connection_dir("engine"),
            "连接名恰好叫 engine 也不能和引擎目录重合"
        );
        assert_eq!(
            p.project_key(),
            Path::new("D:/p/A1/.RSmeta/secrets/project.key"),
            "项目 DEK 放在 secrets 根，与 engine/connections 子树并列"
        );
    }

    #[test]
    fn extension_policies_live_under_project_duckdb_dir() {
        let p = ProjectPaths::new("D:/p/A1");
        assert_eq!(
            p.engine_extensions_policy(),
            Path::new("D:/p/A1/.RSmeta/duckdb/engine_extensions.policy")
        );
        assert_eq!(
            p.connection_extensions_policy(),
            Path::new("D:/p/A1/.RSmeta/duckdb/connection_extensions.policy")
        );
    }

    #[test]
    fn ensure_layout_creates_skeleton_only() {
        let root = std::env::temp_dir().join(format!("rds-paths-proj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = ProjectPaths::new(&root);
        p.ensure_layout().expect("建目录");

        assert!(p.meta_dir().is_dir());
        assert!(p.metadata_conn_dir().is_dir());
        assert!(p.scratchpad_mock_dir().is_dir());
        // 内容目录不预建
        assert!(!p.resources_dir().exists());
        assert!(!p.data_dir().exists());
        // 已删除的旧目录不再出现
        assert!(!p.meta_dir().join("queries").exists());
        assert!(!p.meta_dir().join("project_metadata").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 建出来的目录集合**逐项钉死**：多一个少一个都要在这里显式改，
    /// 免得文档（§3.2）和代码各自漂——"新建项目"与"示例项目"必须同一套骨架。
    #[test]
    fn layout_skeleton_is_exactly_the_documented_set() {
        let root = std::env::temp_dir().join(format!("rds-paths-skel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        ProjectPaths::new(&root).ensure_layout().expect("建目录");

        let mut dirs = Vec::new();
        collect_dirs(&root, &root, &mut dirs);
        dirs.sort();

        assert_eq!(
            dirs,
            vec![
                ".RSmeta".to_string(),
                ".RSmeta/cas".to_string(),
                ".RSmeta/config".to_string(),
                ".RSmeta/doc-meta".to_string(),
                ".RSmeta/duckdb".to_string(),
                ".RSmeta/duckdb/extensions".to_string(),
                ".RSmeta/metadata".to_string(),
                ".RSmeta/metadata/conn".to_string(),
                ".RSmeta/secrets".to_string(),
                ".RSmeta/trash".to_string(),
                "scratchpad".to_string(),
                "scratchpad/mock".to_string(),
            ],
            "项目骨架就是这 12 个目录；`.RSmeta/scratchpad/` 是首次写 sidecar 时才建的"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    fn collect_dirs(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
            collect_dirs(root, &path, out);
        }
    }
}
