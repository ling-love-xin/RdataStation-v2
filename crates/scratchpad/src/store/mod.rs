use std::path::{Path, PathBuf};

use tokio::sync::Mutex;

use crate::models::ScratchpadConfig;
use engine::persistence::trash::ProjectTrash;

/// 「整棵树」的深度：`scan_dir_tree` 的 `max_depth` 传它就一撸到底。
///
/// 为什么可以真的不限深：`scan_dir_tree` 与 `copy_dir_contents` 都**不跟随符号链接**
/// （`DirEntry::file_type` 不 follow，链接目录既不进树也不递归），所以不存在环；
/// 其余深度失控的唯一来源是用户自己一层层建目录，那是要展示的东西，不该被截断。
/// 懒加载粒度仍由调用方给 `max_depth` 决定：`0` = 只列这一层（面板展开时按需取）。
pub const UNBOUNDED_DEPTH: u32 = u32::MAX;
/// 草稿箱配置文件名（位于 `.RSmeta/scratchpad/` 内）。
pub(super) const CONFIG_FILE: &str = paths::project::SCRATCHPAD_CONFIG_FILE;
/// 旧回收站目录名（v1 `.scratchpad/.trash`、上一版 `.RSmeta/scratchpad/.trash`）。
/// 复制重名避让的最大尝试次数（`name_copy`、`name_copy_1` …）。
pub(super) const MAX_COPY_ATTEMPTS: usize = 1000;
/// 草稿箱内容目录名（模块根，位于项目根下、可见）。
pub const MODULE_DIR_NAME: &str = paths::project::SCRATCHPAD_DIR_NAME;
/// 新建项目时唯一预建的草稿子目录（演示数据）。
pub const MOCK_DIR_NAME: &str = paths::project::SCRATCHPAD_MOCK_DIR_NAME;

/// 草稿文件 sidecar 的**唯一**路径规则：
/// `{project}/.RSmeta/scratchpad/meta/{相对目录}/{文件名}.meta.json`
///
/// 编辑器写书签（`WorkbenchMeta`）与草稿箱自身写连接/标签（[`ScratchpadStore::sidecar_path`]）
/// 必须落到同一个文件：书签是 `FileMeta.bookmarks`，两边各写一处会变成
/// 「书签在这份、标签在那份」，而且文件旁的 `.{name}.meta.json` 会污染草稿目录。
///
/// 公开成自由函数是为了让 app 侧不复制这条规则（铁律：同类路径只推导一次）。
pub fn sidecar_path_for(project_root: &Path, relative_path: &str) -> PathBuf {
    let p = Path::new(relative_path);
    let mut out = paths::ProjectPaths::new(project_root).scratchpad_sidecar_root();
    if let Some(dir) = p.parent()
        && !dir.as_os_str().is_empty()
    {
        out = out.join(dir);
    }
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    out.join(format!("{name}.meta.json"))
}
/// 回收站条目来源：草稿箱。
pub const ORIGIN_SCRATCHPAD: &str = "scratchpad";

/// 草稿箱存储。
///
/// v2 语义：**草稿箱根目录 = 模块目录 `{project}/scratchpad/`**（每个应用实例即一个项目），
/// 相对路径均以模块根为基准；草稿箱内部元数据（配置 / 文件元数据）落在
/// `{project}/.RSmeta/scratchpad/`，回收站为**项目级** `{project}/.RSmeta/trash/`
/// （与资源模块共用，条目自带来源信息）。
#[derive(Clone)]
pub struct ScratchpadStore {
    /// 项目根目录（定位 `.RSmeta/` 用）。
    project_root: PathBuf,
    /// 草稿箱模块根：`{project}/scratchpad/`（相对路径基准）。
    scratchpad_dir: PathBuf,
    /// 草稿箱内部元数据目录：`{project}/.RSmeta/scratchpad`。
    meta_dir: PathBuf,
    config_path: PathBuf,
    /// 项目级回收站：`{project}/.RSmeta/trash`。
    trash: ProjectTrash,
    config_cache: std::sync::Arc<Mutex<Option<ScratchpadConfig>>>,
}

impl ScratchpadStore {
    pub fn new(project_path: PathBuf) -> Self {
        let layout = paths::ProjectPaths::new(project_path.clone());
        let scratchpad_dir = layout.scratchpad_dir();
        let meta_dir = layout.scratchpad_meta_dir();
        let config_path = meta_dir.join(CONFIG_FILE);
        // `mock/` 由项目创建流程预建（`ProjectPaths::ensure_layout`），存储层打开时不写盘。
        let trash = ProjectTrash::new(&project_path);
        Self {
            project_root: project_path,
            scratchpad_dir,
            meta_dir,
            config_path,
            trash,
            config_cache: std::sync::Arc::new(Mutex::new(None)),
        }
    }
    /// 草稿箱模块根目录：`{project}/scratchpad/`。
    pub fn scratchpad_dir(&self) -> &Path {
        &self.scratchpad_dir
    }
    /// 草稿箱内部元数据目录：`{project}/.RSmeta/scratchpad`。
    pub fn meta_dir(&self) -> &Path {
        &self.meta_dir
    }
    /// 项目根目录。
    pub fn project_root(&self) -> &Path {
        &self.project_root
    }
    /// 项目级回收站。
    pub fn trash(&self) -> &ProjectTrash {
        &self.trash
    }
    /// 绝对路径 → 模块内相对路径（不在模块目录下、或指向内部/隐藏路径时返回 `None`）。
    ///
    /// 与 `resolve_path` 反向：`resolve_path(relative_path_of(p)?)` 回到同一路径。
    /// 给「这个绝对路径是不是草稿」的判定用：打开草稿时预选连接、执行后回写元数据、
    /// 脏点回显都需要先把中央编辑区的路径对回模块内身份。
    pub fn relative_path_of(&self, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(&self.scratchpad_dir).ok()?;
        let parts: Vec<String> = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let first = parts.first()?;
        // 内部/隐藏目录（`.RSmeta` 等）不经 API 读写，与 `resolve_path` 的拒绝规则一致。
        if first.starts_with('.') {
            return None;
        }
        Some(parts.join("/"))
    }
}

mod path_ops;
mod tree;
mod entries;
mod trash;
mod refs;
mod meta;
mod replace;
mod config;
mod tags;

#[cfg(test)]
mod tests;
