// 责任: `MetaPort` 的工作台实现——把文档元数据的"两层、两个载体"落到真实文件系统。
//
// 载体（为什么是两个）：
//   - 便携层（书签 / 编码换行缩进 / 绑定意图）落 `file-meta` 的同目录 sidecar
//     `.{name}.meta.json`：它随文件被复制、归档、进版本库，换成别人打开也有意义；
//   - 本机层（上次实际连接 / 光标 / 折叠 / 字号 / 结果布局）落项目 `.RSmeta/doc-meta/`，
//     项目外的文件落应用数据根：这些换个环境就该重来，不能跟着文件跑。
//
// 与 `file-meta` 的分工（不升级它的结构）：
//   - `FileMeta` 的 `extra` 里放 `editor.doc`（`Editor` 命名空间，与草稿箱 `scratchpad.*` 并列）；
//   - `FileMeta.bookmarks` 仍同步写一份 `line + label`，旧编辑器（M6 前）仍能读；
//   - 不碰 `FileMeta.schema_version`：`analytics_resource` 的归档用整份 `FileMeta` 的
//     canonical bytes 算元数据 hash（`payload/manifest.rs:187-191`），改版本号会让旧资产全部失配。
//
// 写入口径：
//   - 一律原子写（同目录临时文件 + rename），失败保留旧文件——半份 JSON 等于"书签全丢"；
//   - 便携层为空时删除 sidecar（只在它也确实没有别人的 key 时），不建空文件；
//   - 本机层为空时删除本机缓存文件。

use std::path::{Path, PathBuf};
use std::rc::Rc;

use editor_model::contract::svc::{DocSnapshot, MetaPort};
use editor_model::contract::ContractError;
use editor_model::meta::codec::{self, EXTRA_DOC};
use editor_model::meta::types::{DocMeta, LastUsed, LocalDocState};
use workbench::panels::Shared;

/// 项目内元数据根（与草稿箱 `scratchpad/meta`、资产库 `.RSmeta` 同根）
const MODULE_DIR: &str = ".RSmeta";
/// 项目内本机层子目录
const LOCAL_DIR: &str = "doc-meta";

/// 文档元数据端口：项目根每调用现取（切项目后自然换根），测试可注入固定根
pub struct WorkbenchMeta {
    project_root: Rc<dyn Fn() -> Option<PathBuf>>,
}

impl WorkbenchMeta {
    /// 生产装配：项目根跟随工作台 `Shared`
    pub fn new(shared: Shared) -> Self {
        Self {
            project_root: Rc::new(move || shared.project_root()),
        }
    }

    /// 测试 / 嵌入装配：固定项目根（`None` = 项目外，落应用数据根）
    pub fn with_root(root: Option<PathBuf>) -> Self {
        Self {
            project_root: Rc::new(move || root.clone()),
        }
    }

    /// 便携层载体：草稿箱文件落**集中元数据目录**（与草稿箱自己的 sidecar 同源），
    /// 其他文件落 `file-meta` 的同目录 sidecar。
    ///
    /// 为什么分流：书签按铁律只对草稿箱文件持久化，而草稿箱的连接/标签本就写在
    /// `.RSmeta/scratchpad/meta/`；同一份 `DocMeta` 若还写文件旁 `.{name}.meta.json`，
    /// 会出现两个 sidecar 各存一半（书签在这、标签在那），并且污染 `scratchpad/` 目录。
    ///
    /// `pub(crate)`：属性面板的「来源」组要显示同一条真实路径（不能再自己拼一份）。
    pub(crate) fn portable_path(&self, path: &str) -> PathBuf {
        match self.scratchpad_relative(path) {
            Some((root, relative)) => scratchpad::sidecar_path_for(&root, &relative),
            None => file_meta::meta_path(Path::new(path)),
        }
    }

    /// 文件是否在草稿箱：`Some((项目根, 相对路径))`；`None` = 外部文件（书签不持久化）
    fn scratchpad_relative(&self, path: &str) -> Option<(PathBuf, String)> {
        let root = (self.project_root)()?;
        let dir = root.join(scratchpad::MODULE_DIR_NAME);
        let relative = Path::new(path).strip_prefix(&dir).ok()?;
        Some((root, relative.to_string_lossy().replace('\\', "/")))
    }

    /// 本机层载体：项目内按相对路径分层，项目外按路径摘要扁平命名
    ///
    /// `pub(crate)`：属性面板要显示"这条记忆存在哪"（`editor_meta_view` 的"来源"组）。
    pub(crate) fn local_path(&self, path: &str) -> PathBuf {
        let file = Path::new(path);
        if let Some(root) = (self.project_root)()
            && let Ok(relative) = file.strip_prefix(&root) {
                let mut name = relative.to_string_lossy().replace('\\', "/");
                name.push_str(".json");
                return root.join(MODULE_DIR).join(LOCAL_DIR).join(name);
            }
        paths::data_dir()
            .join(MODULE_DIR)
            .join(LOCAL_DIR)
            .join(format!("{}.json", path_key(path)))
    }

    /// 读便携层 + 旧字段兜底线索（`file-meta` 的 `last_connection` 是上一版写进去的记忆）
    ///
    /// 书签只对草稿箱文件有效：外部文件即使旧 sidecar 里还留着书签也不加载
    /// （否则「不支持书签的文件」会凭空长出书签，下次保存又得清掉）。
    /// 草稿箱文件集中 sidecar 里没有书签时，回退读一次文件旁的旧位置（迁移期）。
    fn read_portable(&self, path: &str) -> Result<(DocMeta, Option<String>), ContractError> {
        let target = self.portable_path(path);
        let shell = file_meta::read_meta_at(&target)
            .map_err(|error| ContractError::new(format!("元数据读取失败 {}: {error}", target.display())))?;
        let legacy = shell.last_connection.clone();
        let mut meta = match shell.extra.get(EXTRA_DOC) {
            Some(value) => codec::doc_meta_from_value(value).map_err(|error| {
                ContractError::new(format!("元数据解析失败 {}: {error}", target.display()))
            })?,
            None => DocMeta::default(),
        };
        match self.scratchpad_relative(path) {
            Some(_) => {
                if meta.bookmarks.is_empty()
                    && let Ok(legacy_meta) = file_meta::read_meta(Path::new(path))
                {
                    meta.bookmarks = legacy_meta
                        .bookmarks
                        .into_iter()
                        .map(|bookmark| editor_model::meta::types::Bookmark {
                            line: bookmark.line,
                            label: bookmark.label,
                            anchor: String::new(),
                        })
                        .collect();
                }
            }
            None => meta.bookmarks.clear(),
        }
        Ok((meta, legacy))
    }

    /// 读本机层（文件不存在 = 空）
    fn read_local(&self, path: &str) -> Result<LocalDocState, ContractError> {
        let target = self.local_path(path);
        if !target.exists() {
            return Ok(LocalDocState::default());
        }
        let text = std::fs::read_to_string(&target)
            .map_err(|error| ContractError::new(format!("本机元数据读取失败 {}: {error}", target.display())))?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| ContractError::new(format!("本机元数据解析失败 {}: {error}", target.display())))?;
        codec::local_state_from_value(&value)
            .map_err(|error| ContractError::new(format!("本机元数据结构不符 {}: {error}", target.display())))
    }
}

impl MetaPort for WorkbenchMeta {
    fn snapshot(&self, path: &str) -> Result<DocSnapshot, ContractError> {
        let (portable, legacy) = self.read_portable(path)?;
        let mut local = self.read_local(path)?;
        // 旧 sidecar 的 `last_connection` 是"上次实际用的连接"：只读兜底当本机记忆，
        // 不升级成意图（无法判断它当初是声明还是顺手选的），也不回写
        if local.last_used.is_none()
            && let Some(id) = legacy
                && !id.is_empty() {
                    local.last_used = Some(LastUsed {
                        id,
                        label: String::new(),
                        fingerprint: None,
                        at_ms: 0,
                    });
                }
        Ok(DocSnapshot { portable, local })
    }

    fn save_doc(&self, path: &str, meta: &DocMeta) -> Result<(), ContractError> {
        let target = self.portable_path(path);
        // 铁律：书签只对草稿箱文件持久化（草稿箱书签分组扫的就是这份 sidecar）。
        // 外部文件的书签是会话内临时物，不落盘；编码 / 缩进 / 绑定意图仍照旧写，
        // 它们与草稿箱无关、换环境也有意义。
        let mut meta = meta.clone();
        if self.scratchpad_relative(path).is_none() {
            meta.bookmarks.clear();
        }
        let meta = &meta;
        let mut shell = if target.exists() {
            file_meta::read_meta_at(&target).map_err(|error| {
                ContractError::new(format!("元数据读取失败 {}: {error}", target.display()))
            })?
        } else {
            file_meta::FileMeta::default()
        };

        if meta.is_empty() {
            shell.extra.remove(EXTRA_DOC);
            shell.bookmarks.clear();
        } else {
            let value = codec::doc_meta_to_value(meta)
                .map_err(|error| ContractError::new(format!("元数据编码失败: {error}")))?;
            shell.extra.insert(EXTRA_DOC.to_string(), value);
            // 同步旧字段：旧编辑器（M6 前）读的是 `bookmarks`
            shell.bookmarks = meta
                .bookmarks
                .iter()
                .map(|bookmark| file_meta::Bookmark {
                    line: bookmark.line,
                    label: bookmark.label.clone(),
                })
                .collect();
        }

        // 全空 = 这个 sidecar 没有存在意义（也可能是我们刚清掉自己那段）
        if shell.extra.is_empty() && shell.bookmarks.is_empty() {
            if target.exists() {
                std::fs::remove_file(&target).map_err(|error| {
                    ContractError::new(format!("元数据清理失败 {}: {error}", target.display()))
                })?;
            }
            return Ok(());
        }
        write_json_atomic(&target, &shell)
    }

    /// 草稿箱文件的便携层落在集中目录（`.RSmeta/scratchpad/meta/`），
    /// 正是草稿箱「书签」分组扫的那一份 → 写完要通知它作废缓存。
    fn portable_is_shared(&self, path: &str) -> bool {
        self.scratchpad_relative(path).is_some()
    }

    fn save_local(&self, path: &str, state: &LocalDocState) -> Result<(), ContractError> {
        let target = self.local_path(path);
        if state.is_empty() {
            if target.exists() {
                std::fs::remove_file(&target).map_err(|error| {
                    ContractError::new(format!("本机元数据清理失败 {}: {error}", target.display()))
                })?;
            }
            return Ok(());
        }
        write_json_atomic(&target, state)
    }
}

/// 原子写 JSON：同目录临时文件 + rename（失败时旧文件原样保留）
fn write_json_atomic(target: &Path, value: &impl serde::Serialize) -> Result<(), ContractError> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| {
                ContractError::new(format!("元数据目录创建失败 {}: {error}", parent.display()))
            })?;
        }
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| ContractError::new(format!("元数据编码失败: {error}")))?;
    let staging = target.with_extension("json.tmp");
    std::fs::write(&staging, text)
        .map_err(|error| ContractError::new(format!("元数据写入失败 {}: {error}", staging.display())))?;
    std::fs::rename(&staging, target).map_err(|error| {
        ContractError::new(format!("元数据落位失败 {}: {error}", target.display()))
    })
}

/// 项目外本机缓存的扁平键：路径字符串的 FNV-1a 64（稳定、无随机种子）
fn path_key(path: &str) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for byte in path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:016x}")
}
