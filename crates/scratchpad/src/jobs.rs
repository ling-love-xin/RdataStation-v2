//! 草稿箱后台任务（加载 / 导入与粘贴 / 清空回收站 / 内容搜索与替换）。
//!
//! 为什么需要：草稿箱有两类操作会明显拖慢 UI——① render 要读盘（首次进入、操作后重载、
//! 展开文件夹）；② 搬运字节或遍历全树的操作（导入、复制粘贴、清空回收站、全文搜索、
//! 批量替换）。直接在 UI 线程 `block_on` 都会冻结界面。
//! 本模块沿用 `nav_jobs` 的成熟模式：**单一工作线程 + tokio 运行时**串行执行任务，
//! 视图只提交任务、轮询原子量并取回结果队列，不参与阻塞。
//!
//! 任务类型：
//! - `LoadRoot`：模块根 + 外部引用可用性 + 回收站 + （已展开过的）子目录缓存刷新；
//! - `LoadDir`：展开文件夹时的单目录懒加载；
//! - `LoadRefDir`：展开**外部引用目录**时的单层浏览（路径在项目外，只读，独立队列）；
//! - `FlattenFiles`：一次拿全的**扁平文件清单**（Quick Open 的文件源；与树形加载分开的理由见 `FlattenFiles` 变体）；
//! - `Import` / `Paste`：复制字节（导入外部文件、复制粘贴）；
//! - `EmptyTrash`：删除回收站内可能很大的 payload；
//! - `Search` / `ReplaceAll`：遍历全树搜索，以及「匹配 → 逐文件写回 → 重新搜索」。
//!
//! 不同步的设计原则：**只改元数据或只做 rename 的操作**（新建/重命名/剪切移动/删除入回收站/
//! 回收站还原/引用增删改）仍留在事件路径同步执行——它们是单次系统调用（微秒~毫秒级），
//! 迁到后台反而增加状态同步成本。
//!
//! 过期结果防护：`LoadRoot` 携带自增 `seq`，视图只接受不小于已应用序号的结果，
//! 避免「连续两次重载，先发的后到」把旧数据盖回去。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

use crate::{
    DiffResult, ExternalReferenceStatus, FlatFile, REPLACE_PLAN_MAX_FILES, ReplacePlan,
    ReplaceRequest, ScratchpadBookmarkRow, ScratchpadEntry, ScratchpadStore, SearchMatch,
    TrashEntry,
};

/// 模块根加载结果（回传主线程）。
pub struct LoadResult {
    /// 请求序号（用于丢弃过期结果）。
    pub seq: u64,
    /// 模块根直接子条目（失败时为 `Err`）。
    pub entries: Result<Vec<ScratchpadEntry>, String>,
    /// 外部引用可用性（路径存在性在后台探测）。
    pub refs: Vec<ExternalReferenceStatus>,
    /// 项目级回收站条目。
    pub trash: Vec<TrashEntry>,
    /// 之前已展开过的子目录 → 重新拉取的内容（避免「操作后展开态看起来空了」）。
    pub children: Vec<(String, Vec<ScratchpadEntry>)>,
}

/// 子目录懒加载结果（回传主线程）。
pub struct DirResult {
    pub parent: String,
    pub result: Result<Vec<ScratchpadEntry>, String>,
}

/// 外部引用目录的一个直接子项（只读浏览用，**不进入**草稿库模型）。
///
/// 为什么不复用 [`ScratchpadEntry`]：那个类型带草稿侧语义（相对路径 / 类型色 / 标签），
/// 外部路径没有「相对模块根」这层，塞进去要一路塞空值，反而更容易用错。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefChild {
    pub name: String,
    /// 绝对路径（原样拼自父目录，不 canonicalize：符号链接按字面走）。
    pub path: PathBuf,
    pub is_dir: bool,
}

/// 外部引用目录单层浏览结果。
pub struct RefDirResult {
    /// 被展开的目录（绝对路径，同时是缓存键）。
    pub dir: PathBuf,
    pub result: Result<RefDirPayload, String>,
}

/// 外部目录一层的载荷。
#[derive(Debug, Clone)]
pub struct RefDirPayload {
    pub children: Vec<RefChild>,
    /// 超出 [`REF_DIR_LIMIT`] 被截断（UI 要说「只列了前 N 项」）。
    pub truncated: bool,
}

/// 外部引用目录单层最多列多少项。
///
/// 与扁平清单的 [`FLAT_FILE_LIMIT`] 不同：这里只是「看一眼目录里有什么」，
/// 200 项足够，超出的部分对只读浏览没有价值，反而拖慢渲染。
pub const REF_DIR_LIMIT: usize = 200;

/// 扁平文件清单的结果载荷（Quick Open 的文件源）。
pub struct FileListPayload {
    /// 归属项目根：消费侧据此比对（切项目后旧清单不得闻进新会话）。
    pub project_root: PathBuf,
    /// `None` = 读盘失败（消费侧保持上一次清单 / 空态，原因记日志）。
    pub files: Option<Vec<FlatFile>>,
    /// 是否被 [`FLAT_FILE_LIMIT`] 截断（UI 要说「没全列」，不说「就这么多」）。
    pub truncated: bool,
}

/// 扁平清单一次最多回传多少个文件。
///
/// 上限存在的理由与渲染上限不同：这里是**防一个目录里有几万个文件时把整张表搬进内存**；
/// 超限只截不掉项，`truncated` 会一路传到 UI。
pub const FLAT_FILE_LIMIT: usize = 500;

/// 搜索 / 替换任务的结果载荷（回传主线程）。
pub struct SearchPayload {
    pub scanned: usize,
    pub truncated: bool,
    pub matches: Vec<SearchMatch>,
    /// 替换任务才有值：`(替换总处数, 受影响文件数)`。
    pub replaced: Option<(usize, usize)>,
    /// 因「预览之后文件被改过」被跳过的文件数（只有执行替换才可能非 0）。
    pub skipped: usize,
}

/// 写操作结果（回传主线程；前端按变体决定文案、刷新与通知）。
pub enum OpResult {
    /// 导入外部文件（复制进模块根）。
    Import { outcome: Result<(), String> },
    /// 粘贴（剪切 = 移动，复制 = 递归复制）。
    Paste {
        cut: bool,
        outcome: Result<(), String>,
    },
    /// 清空回收站。
    EmptyTrash { outcome: Result<(), String> },
    /// 内容搜索 / 替换后刷新（`replaced` 非空表示本次由替换发起）。
    Search {
        query: String,
        is_regex: bool,
        case_sensitive: bool,
        replaced: Option<(usize, usize)>,
        outcome: Result<SearchPayload, String>,
    },
    /// 批量替换的预览计划（零写盘）；`request` 原样带回，确认时按它入队。
    ReplacePlan {
        request: ReplaceRequest,
        outcome: Result<ReplacePlan, String>,
    },
    /// 冲突 Diff：磁盘内容 vs 编辑器缓冲（行级）。
    Diff {
        relative_path: String,
        outcome: Result<DiffResult, String>,
    },
    /// 书签管理面扫描（跨文件书签，含便签 label）。
    Bookmarks {
        outcome: Result<Vec<ScratchpadBookmarkRow>, String>,
    },
}

enum Job {
    /// 加载模块根（`parents` = 需要刷新缓存的已展开子目录）。
    LoadRoot {
        seq: u64,
        project_root: PathBuf,
        parents: Vec<String>,
    },
    /// 懒加载单个子目录。
    LoadDir {
        project_root: PathBuf,
        parent: String,
    },
    /// 懒加载外部引用目录的一层（只读浏览，路径在项目外）。
    LoadRefDir { dir: PathBuf },
    /// 扁平文件清单（Quick Open 的文件源）。
    ///
    /// 为什么不复用 `LoadRoot`：树形加载是**按层**的（`depth` + 已展开子目录缓存），
    /// 搜索需要的是「一次拿全的平表」；两者深度、生命周期与消费方都不同，
    /// 硬塞进同一个载荷会让两边都得处理对方的字段。
    FlattenFiles { project_root: PathBuf },
    /// 导入外部文件（逐个复制进模块根）。
    Import {
        project_root: PathBuf,
        paths: Vec<PathBuf>,
        /// 落点（模块内相对路径；空串 = 模块根）。系统剪贴板粘贴时用它尊重选中目录。
        target: String,
    },
    /// 粘贴（`cut = true` 走 `move_entry`，否则走递归 `copy_entry`）。
    Paste {
        project_root: PathBuf,
        cut: bool,
        paths: Vec<String>,
        target: String,
    },
    /// 书签管理面：扫描草稿目录全部文件的 sidecar 书签（含便签）。
    LoadBookmarks { project_root: PathBuf },
    /// 清空项目级回收站。
    EmptyTrash { project_root: PathBuf },
    /// 内容搜索（结果回填到中央编辑区）。
    Search {
        project_root: PathBuf,
        query: String,
        case_sensitive: bool,
        is_regex: bool,
        whole_word: bool,
        include: Option<String>,
        exclude: Option<String>,
    },
    /// 批量替换：匹配 → 逐文件写回 → 重新搜索（一次任务里完成，避免中间态）。
    ///
    /// 2026-12-10 起它只负责**执行**：写之前逐文件比对 `stamps` 里的内容指纹，
    /// 对不上（预览后被人改过）就跳过并计入 `skipped`，不覆盖别人的改动。
    ReplaceAll {
        project_root: PathBuf,
        request: ReplaceRequest,
        /// 预览时刻的 `(相对路径, 内容指纹)`。
        stamps: Vec<(String, u64)>,
    },
    /// 批量替换的预览：只算不写（`Job::ReplaceAll` 的前半段）。
    ReplacePlan {
        project_root: PathBuf,
        request: ReplaceRequest,
    },
    /// 单文件替换（侧栏搜索结果树 hover 文件节点的 ⇄）：只对指定文件写回，
    /// 完成后全量重搜（`include`/`exclude` 保留原范围，重搜结果口径与 ReplaceAll 一致）。
    ReplaceOne {
        project_root: PathBuf,
        query: String,
        replacement: String,
        case_sensitive: bool,
        is_regex: bool,
        whole_word: bool,
        preserve_case: bool,
        include: Option<String>,
        exclude: Option<String>,
        file: String,
    },
    /// 冲突 Diff：磁盘上当前内容（左）vs 编辑器缓冲（右），行级差异回传主线程。
    Diff {
        project_root: PathBuf,
        relative_path: String,
        other_content: String,
    },
}

/// 共享状态：任务队列 + 未完成计数 + 结果队列。
struct Shared {
    tx: Sender<Job>,
    /// 未完成的模块根加载（排队 + 执行中）。
    pending_roots: AtomicUsize,
    /// 未完成的子目录加载。
    pending_dirs: AtomicUsize,
    /// 未完成的外部引用目录浏览。
    pending_ref_dirs: AtomicUsize,
    /// 未完成的扁平清单加载。
    pending_flats: AtomicUsize,
    /// 未完成的写操作 / 搜索替换任务。
    pending_ops: AtomicUsize,
    /// 书签 sidecar 被外部（编辑器）改写 → 作废书签分区的缓存。
    ///
    /// 为什么不复用 [`watch`](crate::watch)：监控只盯 `{项目}/scratchpad/`，而书签按铁律
    /// 落在 `.RSmeta/scratchpad/meta/`（不监听，避免模块自身写配置时自激刷新）。
    /// 于是编辑器保存书签后由宿主显式置位，面板轮询同一拍消费（标记法，与 watcher 同构）。
    bookmarks_dirty: AtomicBool,
    load_results: Mutex<Vec<LoadResult>>,
    dir_results: Mutex<Vec<DirResult>>,
    ref_dir_results: Mutex<Vec<RefDirResult>>,
    flat_results: Mutex<Vec<FileListPayload>>,
    op_results: Mutex<Vec<OpResult>>,
}

/// 扁平清单的递归深度：**整棵树**。
///
/// 以前卡 32 层，理由是"防符号链接 / 错误嵌套"，但 `scan_dir_tree` 根本不跟随符号链接
/// （`DirEntry::file_type` 不 follow，链接目录既不进树也不递归），不存在环；
/// 超过 32 层的真实目录被截断反而让 Quick Open 少文件。真正该防的是**条目数**，
/// 那由调用方的 `limit` 截断（`flatten_files` 会把「没全列」回传出去）。
const FLAT_LIST_MAX_DEPTH: u32 = crate::store::UNBOUNDED_DEPTH;

/// 搜索上下文行数（与面板展示一致：命中行前后各 2 行）。
const SEARCH_CONTEXT_LINES: usize = 2;

static JOBS: OnceLock<Shared> = OnceLock::new();
/// 模块根加载请求序号（单调递增）。
static LOAD_SEQ: AtomicU64 = AtomicU64::new(1);

fn shared() -> &'static Shared {
    JOBS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("rds-scratchpad-jobs".to_string())
            .spawn(move || worker(rx))
            .expect("failed to spawn scratchpad jobs worker");
        Shared {
            tx,
            pending_roots: AtomicUsize::new(0),
            pending_dirs: AtomicUsize::new(0),
            pending_flats: AtomicUsize::new(0),
            pending_ops: AtomicUsize::new(0),
            pending_ref_dirs: AtomicUsize::new(0),
            bookmarks_dirty: AtomicBool::new(false),
            load_results: Mutex::new(Vec::new()),
            dir_results: Mutex::new(Vec::new()),
            ref_dir_results: Mutex::new(Vec::new()),
            flat_results: Mutex::new(Vec::new()),
            op_results: Mutex::new(Vec::new()),
        }
    })
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn worker(rx: mpsc::Receiver<Job>) {
    // tokio 运行时随工作线程存活；存储层（tokio::fs）依赖它。
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            // 运行时建不起来：把所有已入队任务以错误结果交回，并归零计数，
            // 否则待办计数永远 >0，轮询印会一直转。
            tracing::error!("[ScratchpadJobs] runtime init failed: {e}");
            while let Ok(job) = rx.recv() {
                let unavailable = format!("后台运行时不可用: {e}");
                match job {
                    Job::LoadRoot { seq, .. } => {
                        lock(&shared().load_results).push(LoadResult {
                            seq,
                            entries: Err(unavailable),
                            refs: Vec::new(),
                            trash: Vec::new(),
                            children: Vec::new(),
                        });
                        shared().pending_roots.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::LoadDir { parent, .. } => {
                        lock(&shared().dir_results).push(DirResult {
                            parent,
                            result: Err(unavailable),
                        });
                        shared().pending_dirs.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::LoadRefDir { dir } => {
                        lock(&shared().ref_dir_results).push(RefDirResult {
                            dir,
                            result: Err(unavailable),
                        });
                        shared().pending_ref_dirs.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::FlattenFiles { project_root } => {
                        lock(&shared().flat_results).push(FileListPayload {
                            project_root,
                            files: None,
                            truncated: false,
                        });
                        shared().pending_flats.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::Import { .. } => {
                        lock(&shared().op_results).push(OpResult::Import {
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::Paste { .. } => {
                        lock(&shared().op_results).push(OpResult::Paste {
                            cut: false,
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::EmptyTrash { .. } => {
                        lock(&shared().op_results).push(OpResult::EmptyTrash {
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::Search {
                        query,
                        case_sensitive,
                        is_regex,
                        ..
                    } => {
                        lock(&shared().op_results).push(OpResult::Search {
                            query,
                            is_regex,
                            case_sensitive,
                            replaced: None,
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::ReplaceAll { request, .. } => {
                        lock(&shared().op_results).push(OpResult::Search {
                            query: request.query,
                            is_regex: request.is_regex,
                            case_sensitive: request.case_sensitive,
                            replaced: None,
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::ReplacePlan { request, .. } => {
                        lock(&shared().op_results).push(OpResult::ReplacePlan {
                            request,
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::ReplaceOne {
                        query,
                        case_sensitive,
                        is_regex,
                        ..
                    } => {
                        lock(&shared().op_results).push(OpResult::Search {
                            query,
                            is_regex,
                            case_sensitive,
                            replaced: None,
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::Diff { relative_path, .. } => {
                        lock(&shared().op_results).push(OpResult::Diff {
                            relative_path,
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                    Job::LoadBookmarks { .. } => {
                        lock(&shared().op_results).push(OpResult::Bookmarks {
                            outcome: Err(unavailable),
                        });
                        shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            }
            return;
        }
    };
    while let Ok(job) = rx.recv() {
        match job {
            Job::LoadRoot {
                seq,
                project_root,
                parents,
            } => {
                let store = ScratchpadStore::new(project_root);
                let loaded = rt.block_on(async {
                    // 先确保目录/元数据就绪（幂等，纯 create_dir_all）。
                    if let Err(e) = store.ensure_dir().await {
                        return Err(e.to_string());
                    }
                    let entries = store
                        .list_local_entries(0)
                        .await
                        .map_err(|e| e.to_string())?;
                    let refs = store.external_reference_status().await.unwrap_or_default();
                    let trash = store.list_trash().await.unwrap_or_default();
                    let mut children: Vec<(String, Vec<ScratchpadEntry>)> = Vec::new();
                    for parent in parents {
                        // 已被删除的目录忽略（下次展开时自然不可用）。
                        if let Ok(kids) = store.list_directory_entries(&parent).await {
                            children.push((parent, kids));
                        }
                    }
                    Ok::<_, String>((entries, refs, trash, children))
                });
                let result = match loaded {
                    Ok((entries, refs, trash, children)) => LoadResult {
                        seq,
                        entries: Ok(entries),
                        refs,
                        trash,
                        children,
                    },
                    Err(e) => LoadResult {
                        seq,
                        entries: Err(e),
                        refs: Vec::new(),
                        trash: Vec::new(),
                        children: Vec::new(),
                    },
                };
                lock(&shared().load_results).push(result);
                shared().pending_roots.fetch_sub(1, Ordering::SeqCst);
            }
            Job::LoadDir {
                project_root,
                parent,
            } => {
                let store = ScratchpadStore::new(project_root);
                let result = rt
                    .block_on(store.list_directory_entries(&parent))
                    .map_err(|e| e.to_string());
                lock(&shared().dir_results).push(DirResult { parent, result });
                shared().pending_dirs.fetch_sub(1, Ordering::SeqCst);
            }
            Job::LoadRefDir { dir } => {
                // 项目外的路径：走标准库同步读（工作线程上，本来就不许回调 UI 线程）。
                let result = list_ref_dir_one_level(&dir, REF_DIR_LIMIT);
                lock(&shared().ref_dir_results).push(RefDirResult { dir, result });
                shared().pending_ref_dirs.fetch_sub(1, Ordering::SeqCst);
            }
            Job::FlattenFiles { project_root } => {
                let store = ScratchpadStore::new(project_root.clone());
                let loaded = rt.block_on(async {
                    let entries = store
                        .list_local_entries(FLAT_LIST_MAX_DEPTH)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>(store.flatten_files(&entries, FLAT_FILE_LIMIT))
                });
                let (files, truncated) = match loaded {
                    Ok((files, truncated)) => (Some(files), truncated),
                    Err(error) => {
                        tracing::warn!("[ScratchpadJobs] 扁平文件清单读取失败: {error}");
                        (None, false)
                    }
                };
                lock(&shared().flat_results).push(FileListPayload {
                    project_root,
                    files,
                    truncated,
                });
                shared().pending_flats.fetch_sub(1, Ordering::SeqCst);
            }
            Job::Import {
                project_root,
                paths,
                target,
            } => {
                let store = ScratchpadStore::new(project_root);
                let outcome = rt.block_on(async {
                    // 与同步版同口径：逐个导入，任一失败则报错（已成功的保留）。
                    for path in &paths {
                        store
                            .import_external_entry(path, &target)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    Ok(())
                });
                lock(&shared().op_results).push(OpResult::Import { outcome });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::Paste {
                project_root,
                cut,
                paths,
                target,
            } => {
                let store = ScratchpadStore::new(project_root);
                let outcome = rt.block_on(async {
                    for path in &paths {
                        if cut {
                            store
                                .move_entry(path, &target)
                                .await
                                .map_err(|e| e.to_string())?;
                        } else {
                            store
                                .copy_entry(path, &target)
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Ok(())
                });
                lock(&shared().op_results).push(OpResult::Paste { cut, outcome });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::EmptyTrash { project_root } => {
                let store = ScratchpadStore::new(project_root);
                let outcome = rt.block_on(store.empty_trash()).map_err(|e| e.to_string());
                lock(&shared().op_results).push(OpResult::EmptyTrash { outcome });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::Diff {
                project_root,
                relative_path,
                other_content,
            } => {
                let store = ScratchpadStore::new(project_root);
                let outcome = rt
                    .block_on(store.diff_with_content(
                        &relative_path,
                        &other_content,
                        "磁盘",
                        "编辑器",
                    ))
                    .map_err(|e| e.to_string());
                lock(&shared().op_results).push(OpResult::Diff {
                    relative_path,
                    outcome,
                });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::LoadBookmarks { project_root } => {
                let store = ScratchpadStore::new(project_root);
                let outcome = rt
                    .block_on(store.scan_bookmarks())
                    .map_err(|e| e.to_string());
                lock(&shared().op_results).push(OpResult::Bookmarks { outcome });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::Search {
                project_root,
                query,
                case_sensitive,
                is_regex,
                whole_word,
                include,
                exclude,
            } => {
                // 搜索后端已抽到独立 crate（用户点名 2026-10-10：rds-search 供命令面板复用）。
                // root 传草稿箱目录：命中 file 是相对模块根的路径（与 replace_in_file 等一致）。
                let root = project_root.join(crate::MODULE_DIR_NAME);
                let outcome = rt.block_on(async {
                    let res = content_search::search_directory(
                        &root,
                        &query,
                        case_sensitive,
                        is_regex,
                        whole_word,
                        SEARCH_CONTEXT_LINES,
                        include.as_deref(),
                        exclude.as_deref(),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    Ok(SearchPayload {
                        scanned: res.total_files_scanned,
                        truncated: res.truncated,
                        matches: res
                            .matches
                            .into_iter()
                            .map(search_match_to_payload)
                            .collect(),
                        replaced: None,
                        skipped: 0,
                    })
                });
                lock(&shared().op_results).push(OpResult::Search {
                    query,
                    is_regex,
                    case_sensitive,
                    replaced: None,
                    outcome,
                });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::ReplaceAll {
                project_root,
                request,
                stamps,
            } => {
                // store 持有 root 所有权（move）；搜索借用 clone，避免 E0382。
                let store = ScratchpadStore::new(project_root.clone());
                let root = project_root.join(crate::MODULE_DIR_NAME);
                let query = request.query.clone();
                let (is_regex, case_sensitive) = (request.is_regex, request.case_sensitive);
                let include = request.include.clone();
                let exclude = request.exclude.clone();
                let outcome = rt.block_on(async {
                    // 执行阶段只认**预览阶段给出的文件清单**（`stamps`）：重新搜一遍会把
                    // 预览之后新增的命中一起改掉，那样用户确认的就不是他看到的那些。
                    let mut total = 0usize;
                    let mut changed = 0usize;
                    let mut skipped = 0usize;
                    for (file, fingerprint) in &stamps {
                        let r = store
                            .replace_in_file_if_unchanged(file, &request, *fingerprint)
                            .await
                            .map_err(|e| format!("{file}: {e}"))?;
                        if r.stale {
                            skipped += 1;
                        } else if r.replaced > 0 {
                            changed += 1;
                            total += r.replaced;
                        }
                    }
                    let after = content_search::search_directory(
                        &root,
                        &query,
                        case_sensitive,
                        is_regex,
                        request.whole_word,
                        SEARCH_CONTEXT_LINES,
                        include.as_deref(),
                        exclude.as_deref(),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    Ok(SearchPayload {
                        scanned: after.total_files_scanned,
                        truncated: after.truncated,
                        matches: after
                            .matches
                            .into_iter()
                            .map(search_match_to_payload)
                            .collect(),
                        replaced: Some((total, changed)),
                        skipped,
                    })
                });
                let replaced = match &outcome {
                    Ok(p) => p.replaced,
                    Err(_) => None,
                };
                lock(&shared().op_results).push(OpResult::Search {
                    query,
                    is_regex,
                    case_sensitive,
                    replaced,
                    outcome,
                });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::ReplacePlan {
                project_root,
                request,
            } => {
                let store = ScratchpadStore::new(project_root.clone());
                let root = project_root.join(crate::MODULE_DIR_NAME);
                let outcome = rt.block_on(async {
                    // 第一段：搜出候选文件（与执行阶段同一个搜索口径）。
                    let found = content_search::search_directory(
                        &root,
                        &request.query,
                        request.case_sensitive,
                        request.is_regex,
                        request.whole_word,
                        SEARCH_CONTEXT_LINES,
                        request.include.as_deref(),
                        request.exclude.as_deref(),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    let mut files: Vec<String> = found.matches.iter().map(|m| m.file.clone()).collect();
                    files.sort();
                    files.dedup();

                    // 第二段：逐文件「只算不写」，攒出预览 + 指纹。
                    let mut plan = ReplacePlan::default();
                    for file in &files {
                        match store.plan_replace_in_file(file, &request).await {
                            Ok(Some(entry)) => {
                                plan.total_hits += entry.hits;
                                plan.total_files += 1;
                                if plan.files.len() < REPLACE_PLAN_MAX_FILES {
                                    plan.files.push(entry);
                                } else {
                                    plan.truncated = true;
                                }
                            }
                            // 无命中（搜到但替换口径不认）：不算文件、不算跳过。
                            Ok(None) => {}
                            // 读不了 / 非 UTF-8：计入跳过，不静默。
                            Err(error) => {
                                tracing::warn!(file = %file, %error, "scratchpad: 替换预览跳过文件");
                                plan.skipped += 1;
                            }
                        }
                    }
                    Ok(plan)
                });
                lock(&shared().op_results).push(OpResult::ReplacePlan { request, outcome });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
            Job::ReplaceOne {
                project_root,
                query,
                replacement,
                case_sensitive,
                is_regex,
                whole_word,
                preserve_case,
                include,
                exclude,
                file,
            } => {
                // 单文件替换：只对指定文件写回，随后全量重搜（与 ReplaceAll 同口径返回）。
                let store = ScratchpadStore::new(project_root.clone());
                let root = project_root.join(crate::MODULE_DIR_NAME);
                let outcome = rt.block_on(async {
                    let r = store
                        .replace_in_file(
                            &file,
                            &query,
                            &replacement,
                            is_regex,
                            case_sensitive,
                            whole_word,
                            preserve_case,
                        )
                        .await
                        .map_err(|e| format!("{file}: {e}"))?;
                    let after = content_search::search_directory(
                        &root,
                        &query,
                        case_sensitive,
                        is_regex,
                        whole_word,
                        SEARCH_CONTEXT_LINES,
                        include.as_deref(),
                        exclude.as_deref(),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    Ok(SearchPayload {
                        scanned: after.total_files_scanned,
                        truncated: after.truncated,
                        matches: after
                            .matches
                            .into_iter()
                            .map(search_match_to_payload)
                            .collect(),
                        replaced: Some((r.replaced, usize::from(r.replaced > 0))),
                        skipped: 0,
                    })
                });
                let replaced = match &outcome {
                    Ok(p) => p.replaced,
                    Err(_) => None,
                };
                lock(&shared().op_results).push(OpResult::Search {
                    query,
                    is_regex,
                    case_sensitive,
                    replaced,
                    outcome,
                });
                shared().pending_ops.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }
}

/// `content_search::SearchMatch` → 草稿箱载荷模型（字段名不同：`line_number` vs 后端 `line`，
/// 其余同名；serde 版本留在 models.rs 供跨边界导出）。
fn search_match_to_payload(m: content_search::SearchMatch) -> crate::SearchMatch {
    crate::SearchMatch {
        file: m.file,
        line_number: m.line_number,
        line_content: m.line_content,
        before_context: m.before_context,
        after_context: m.after_context,
        match_spans: m.match_spans,
    }
}

/// 提交模块根加载，返回本次请求序号（视图据此丢弃过期结果）。
pub fn enqueue_root_load(project_root: &Path, parents: Vec<String>) -> u64 {
    let seq = LOAD_SEQ.fetch_add(1, Ordering::SeqCst);
    shared().pending_roots.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::LoadRoot {
        seq,
        project_root: project_root.to_path_buf(),
        parents,
    });
    seq
}

/// 失效所有在途加载：推进序号，使后续到达的旧结果被视图丢弃。
///
/// 场景：项目被关闭/切换时，先前项目目录的加载结果不得回填到新会话。
pub fn invalidate_loads() -> u64 {
    LOAD_SEQ.fetch_add(1, Ordering::SeqCst)
}

/// 提交子目录懒加载。
pub fn enqueue_dir_load(project_root: &Path, parent: &str) {
    shared().pending_dirs.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::LoadDir {
        project_root: project_root.to_path_buf(),
        parent: parent.to_string(),
    });
}

/// 提交外部引用目录的单层浏览（只读；`dir` 为绝对路径）。
pub fn enqueue_ref_dir_load(dir: &Path) {
    shared().pending_ref_dirs.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::LoadRefDir {
        dir: dir.to_path_buf(),
    });
}

/// 读一个外部目录的直接子项：**目录在前、同类按名称小写排序**，超 `limit` 截断。
///
/// 排序在这里定（而不是渲染里）：只读浏览的稳定顺序属于数据，不属于视图；
/// 渲染层拿到什么就照什么画，排序规则因此可单测。
pub(crate) fn list_ref_dir_one_level(dir: &Path, limit: usize) -> Result<RefDirPayload, String> {
    let reader = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut children = Vec::new();
    for entry in reader.flatten() {
        // `file_type()` 不 follow 符号链接（与 `scan_dir_tree` 同口径）：
        // 链接按「非目录」显示，避免链接成环时无限下钻。
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let name = entry.file_name().to_string_lossy().to_string();
        children.push(RefChild {
            path: entry.path(),
            name,
            is_dir,
        });
    }
    children.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    let truncated = children.len() > limit;
    children.truncate(limit);
    Ok(RefDirPayload {
        children,
        truncated,
    })
}

/// 提交扁平文件清单（Quick Open 的文件源）。
pub fn enqueue_flatten_files(project_root: &Path) {
    shared().pending_flats.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::FlattenFiles {
        project_root: project_root.to_path_buf(),
    });
}

/// 是否仍有在途的扁平清单加载（消费侧据此避免重复入队）。
pub fn has_pending_file_list() -> bool {
    shared().pending_flats.load(Ordering::SeqCst) > 0
}

/// 是否仍有未完成的草稿箱任务（加载 / 写操作 / 搜索替换 / 扁平清单）。
pub fn has_pending() -> bool {
    let s = shared();
    s.pending_roots.load(Ordering::SeqCst) > 0
        || s.pending_dirs.load(Ordering::SeqCst) > 0
        || s.pending_ref_dirs.load(Ordering::SeqCst) > 0
        || s.pending_flats.load(Ordering::SeqCst) > 0
        || s.pending_ops.load(Ordering::SeqCst) > 0
}

/// 取走已完成的模块根加载结果。
pub fn drain_loads() -> Vec<LoadResult> {
    std::mem::take(&mut *lock(&shared().load_results))
}

/// 取走已完成的子目录加载结果。
pub fn drain_dirs() -> Vec<DirResult> {
    std::mem::take(&mut *lock(&shared().dir_results))
}

/// 取走已完成的外部引用目录浏览结果。
pub fn drain_ref_dirs() -> Vec<RefDirResult> {
    std::mem::take(&mut *lock(&shared().ref_dir_results))
}

/// 取走已完成的扁平文件清单。
pub fn drain_file_lists() -> Vec<FileListPayload> {
    std::mem::take(&mut *lock(&shared().flat_results))
}

/// 取走已完成的写操作 / 搜索替换结果。
pub fn drain_ops() -> Vec<OpResult> {
    std::mem::take(&mut *lock(&shared().op_results))
}

/// 提交导入（逐个复制外部条目进草稿箱；文件与目录都认）。
///
/// `target` 是模块内相对落点（空串 = 模块根）：导入对话框给空串，
/// 系统剪贴板粘贴把「选中目录」传进来。
pub fn enqueue_import(project_root: &Path, paths: Vec<PathBuf>, target: &str) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::Import {
        project_root: project_root.to_path_buf(),
        paths,
        target: target.to_string(),
    });
}

/// 提交粘贴（`cut` 为剪切移动，否则为递归复制）。
pub fn enqueue_paste(project_root: &Path, cut: bool, paths: Vec<String>, target: &str) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::Paste {
        project_root: project_root.to_path_buf(),
        cut,
        paths,
        target: target.to_string(),
    });
}

/// 提交清空回收站。
pub fn enqueue_empty_trash(project_root: &Path) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::EmptyTrash {
        project_root: project_root.to_path_buf(),
    });
}

/// 提交内容搜索。
#[allow(clippy::too_many_arguments)]
pub fn enqueue_search(
    project_root: &Path,
    query: &str,
    case_sensitive: bool,
    is_regex: bool,
    whole_word: bool,
    include: Option<String>,
    exclude: Option<String>,
) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::Search {
        project_root: project_root.to_path_buf(),
        query: query.to_string(),
        case_sensitive,
        is_regex,
        whole_word,
        include,
        exclude,
    });
}

/// 提交批量替换的**预览计划**（只算不写，2026-12-10 W1「替换两阶段」）。
pub fn enqueue_replace_plan(project_root: &Path, request: ReplaceRequest) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::ReplacePlan {
        project_root: project_root.to_path_buf(),
        request,
    });
}

/// 提交批量替换的**执行**（`stamps` = 预览时刻的内容指纹；对不上就跳过该文件）。
pub fn enqueue_replace_all(
    project_root: &Path,
    request: ReplaceRequest,
    stamps: Vec<(String, u64)>,
) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::ReplaceAll {
        project_root: project_root.to_path_buf(),
        request,
        stamps,
    });
}

/// 提交单文件替换（侧栏搜索结果树 hover 文件节点 ⇄；内含替换后的全量重新搜索）。
#[allow(clippy::too_many_arguments)]
pub fn enqueue_replace_one(
    project_root: &Path,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    is_regex: bool,
    whole_word: bool,
    preserve_case: bool,
    include: Option<String>,
    exclude: Option<String>,
    file: &str,
) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::ReplaceOne {
        project_root: project_root.to_path_buf(),
        query: query.to_string(),
        replacement: replacement.to_string(),
        case_sensitive,
        is_regex,
        whole_word,
        preserve_case,
        include,
        exclude,
        file: file.to_string(),
    });
}

/// 冲突 Diff：磁盘内容（左）vs 编辑器缓冲（右）。
///
/// 只在「外部改动 + 该文件在编辑器里有未保存修改」时发起；`other_content` 由调用方
/// 从编辑器缓冲区取（草稿箱读不到编辑器，见 `host::ScratchpadHost::draft_content`）。
pub fn enqueue_diff(project_root: &Path, relative_path: &str, other_content: String) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::Diff {
        project_root: project_root.to_path_buf(),
        relative_path: relative_path.to_string(),
        other_content,
    });
}

/// 入队书签管理面扫描（跨文件书签 + 便签；结果经 `OpResult::Bookmarks` 回填）。
pub fn enqueue_bookmarks(project_root: &Path) {
    shared().pending_ops.fetch_add(1, Ordering::SeqCst);
    let _ = shared().tx.send(Job::LoadBookmarks {
        project_root: project_root.to_path_buf(),
    });
}

/// 置位「书签 sidecar 已变」（写侧：编辑器把书签落进 `.RSmeta/scratchpad/meta/` 后调用）。
///
/// 只作废面板缓存，不直接入队扫描：面板可能没展开、也可能正被别的窗口共享，
/// 由面板下一次轮询自己决定要不要重扫（与 `watch` 的标记法同一套节奏）。
pub fn mark_bookmarks_dirty() {
    shared().bookmarks_dirty.store(true, Ordering::SeqCst);
}

/// 读取并清零「书签 sidecar 已变」（读侧：面板轮询每拍调用一次）。
pub fn take_bookmarks_dirty() -> bool {
    shared().bookmarks_dirty.swap(false, Ordering::SeqCst)
}

/// 结果队列的**进程级测试锁**（跨 crate 测试用）
///
/// 为什么要有它：结果队列是**进程级共享**的（[`JOBS`] 全局单例），本 crate 自己的测试
/// 用 [`tests::TEST_LOCK`] 串行执行；**别的 crate**（workbench 的 quick_open 端到端用例）
/// 也经 `enqueue_*` + `drain_*` 消费同一队列——它们若不同步，并行跑全量测试时会互相
/// drain 走对方的结果（实测 quick_open 用例 20s 超时）。
///
/// **仅测试用**：生产代码无调用；跨 crate 必须 `pub`（`#[cfg(test)]` 的项对依赖 crate
/// 不可见——依赖按普通构建编译）。锁体即 [`tests::TEST_LOCK`] 的同一份。
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    // 注意：不通配导入（`use gpui_kit::*` 会把 gpui 的 `test` 宏带入作用域）。
    use super::*;
    use std::time::{Duration, Instant};

    /// 结果队列是**进程级共享**的，测试之间会互相取走结果 —— 用锁串行执行。
    /// 与跨 crate 的 [`super::test_lock`] 同一把锁（外部用例也持它，全量并行才不会互抢）。
    fn lock_tests() -> std::sync::MutexGuard<'static, ()> {
        super::test_lock()
    }

    /// 书签脏标记：置位 → 取一次读到，再取归零（与 watcher 的 `ChangeFlag` 同一语义）。
    ///
    /// 持锁：标记是进程级单例，别的用例（尤其扫书签的 store 用例）不能同时消费它。
    #[test]
    fn bookmarks_dirty_marks_and_clears() {
        let _guard = lock_tests();
        // 清一个干净起点（前序用例可能留过位）
        let _ = take_bookmarks_dirty();
        assert!(!take_bookmarks_dirty(), "初始应为未变更");
        mark_bookmarks_dirty();
        assert!(take_bookmarks_dirty(), "置位后应读到变更");
        assert!(!take_bookmarks_dirty(), "取走后应清零");
    }

    /// 临时项目目录（每个用例一个，避免互扰）。
    fn temp_project(tag: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("rds_sp_jobs_{tag}_{}_{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp project");
        dir
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().expect("tokio runtime")
    }

    /// 轮询等待结果（真实工作线程 + 真实文件系统，给足 20 s）。
    fn wait_for<T>(what: &str, mut take: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Some(value) = take() {
                return value;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("等待「{what}」超时（20 s）");
    }

    /// 按请求序号取出模块根加载结果（丢弃别人的）。
    fn wait_load(seq: u64) -> LoadResult {
        wait_for("模块根加载", || {
            let mut found = None;
            for r in drain_loads() {
                if r.seq == seq {
                    found = Some(r);
                }
            }
            found
        })
    }

    #[test]
    fn root_load_returns_entries_and_reports_failure() {
        let _guard = lock_tests();
        let project = temp_project("root");
        let store = ScratchpadStore::new(project.clone());
        let rt = rt();
        rt.block_on(store.create_entry("a.sql", None, false))
            .unwrap();
        rt.block_on(store.create_entry("data", None, true)).unwrap();
        // 先建文件：`save_file` 走 `resolve_path(必须已存在)`，它改的是既有文件的内容。
        rt.block_on(store.create_entry("b.csv", Some("data"), false))
            .unwrap();
        rt.block_on(store.save_file("data/b.csv", "x,y")).unwrap();

        // 带已展开子目录：重拉时一并回传子项（面板用它刷新缓存）。
        let seq = enqueue_root_load(&project, vec!["data".to_string()]);
        assert!(has_pending(), "入队后应有在途任务");
        let result = wait_load(seq);
        let entries = result.entries.expect("根列表应成功");
        assert_eq!(entries.len(), 2, "模块根应有 2 个条目");
        assert_eq!(result.children.len(), 1, "已展开子目录应被刷新");
        assert_eq!(result.children[0].1.len(), 1);

        // 轮询空闲后 `has_pending` 回落（面板靠它决定何时停掉「加载中…」）。
        wait_for("待办清零", || (!has_pending()).then_some(()));

        // 失败路径：把项目根指向一个**文件**，`create_dir_all` 必然失败。
        // 注意相对路径的基准是 `{项目}/scratchpad/`，所以那个文件在 `scratchpad/` 下：
        // 写成 `{项目}/a.sql` 是个不存在的路径，`create_dir_all` 反而会成功建出目录。
        let broken = project.join("scratchpad").join("a.sql");
        let seq_err = enqueue_root_load(&broken, Vec::new());
        let failed = wait_load(seq_err);
        assert!(failed.entries.is_err(), "非目录项目根应回传错误");

        std::fs::remove_dir_all(&project).ok();
    }

    /// 扁平文件清单：一次拿全（含子目录）、只留文件、按相对路径排序，并把截断说出来。
    #[test]
    fn flatten_files_job_lists_every_file_in_one_pass() {
        let _guard = lock_tests();
        let project = temp_project("flat");
        let store = ScratchpadStore::new(project.clone());
        let rt = rt();
        rt.block_on(store.create_entry("z_last.sql", None, false))
            .unwrap();
        rt.block_on(store.create_entry("notes", None, true))
            .unwrap();
        rt.block_on(store.create_entry("a.md", Some("notes"), false))
            .unwrap();
        rt.block_on(store.save_file("notes/a.md", "# 笔记"))
            .unwrap();

        enqueue_flatten_files(&project);
        assert!(has_pending_file_list(), "入队后应有在途清单");
        let payload = wait_for("扁平清单", || {
            drain_file_lists()
                .into_iter()
                .find(|p| p.project_root == project)
        });
        let files = payload.files.expect("清单应成功");
        assert!(!payload.truncated, "两个文件不应触顶");
        // 相对路径是身份（`/` 分隔），目录不占行；排序按路径。
        let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(paths, vec!["notes/a.md", "z_last.sql"]);
        assert_eq!(files[0].name, "a.md", "主文本是文件名");
        assert_eq!(files[0].folder, "notes", "右侧展示所在目录");
        assert_eq!(files[1].folder, "", "根下的文件没有目录前缀");
        assert!(files[0].path.is_file(), "行要带可打开的绝对路径");

        // 失败路径：项目根指向一个文件（`ensure_dir` 必失败）→ `files: None`
        let broken = project.join("scratchpad").join("z_last.sql");
        enqueue_flatten_files(&broken);
        let failed = wait_for("失败清单", || {
            drain_file_lists()
                .into_iter()
                .find(|p| p.project_root == broken)
        });
        assert!(failed.files.is_none(), "读盘失败应回传 None 而不是空清单");

        wait_for("清单待办清零", || {
            (!has_pending_file_list()).then_some(())
        });
        std::fs::remove_dir_all(&project).ok();
    }

    #[test]
    fn paste_job_moves_and_copies() {
        let _guard = lock_tests();
        let project = temp_project("paste");
        let store = ScratchpadStore::new(project.clone());
        let rt = rt();
        rt.block_on(store.create_entry("dir", None, true)).unwrap();
        rt.block_on(store.create_entry("a.sql", None, false))
            .unwrap();
        rt.block_on(store.save_file("a.sql", "select 1")).unwrap();

        // 复制：
        enqueue_paste(&project, false, vec!["a.sql".to_string()], "dir");
        wait_for("复制结果", || {
            matches!(
                drain_ops().as_slice(),
                [OpResult::Paste {
                    outcome: Ok(()),
                    ..
                }]
            )
            .then_some(())
        });
        // 复制到别的目录：保留原名（2026-12-10 修，之前固定 _copy）。
        assert!(
            project.join("scratchpad/dir/a.sql").is_file(),
            "跨目录复制应保留原名"
        );

        // 剪切到另一个空目录（`dir` 里已有同名副本，`move_entry` 撞名会拒绝，不是本次要验的）。
        rt.block_on(store.create_entry("dir2", None, true)).unwrap();
        enqueue_paste(&project, true, vec!["a.sql".to_string()], "dir2");
        wait_for("剪切结果", || {
            matches!(
                drain_ops().as_slice(),
                [OpResult::Paste {
                    cut: true,
                    outcome: Ok(()),
                    ..
                }]
            )
            .then_some(())
        });
        assert!(
            !project.join("scratchpad/a.sql").exists(),
            "剪切后原文件应已移走"
        );
        assert!(project.join("scratchpad/dir2/a.sql").is_file());

        std::fs::remove_dir_all(&project).ok();
    }

    #[test]
    fn import_and_empty_trash_jobs() {
        let _guard = lock_tests();
        let project = temp_project("import");
        let outside = temp_project("outside");
        let source = outside.join("raw.csv");
        std::fs::write(&source, "a,b").unwrap();

        enqueue_import(&project, vec![source.clone()], "");
        wait_for("导入结果", || {
            matches!(
                drain_ops().as_slice(),
                [OpResult::Import { outcome: Ok(()) }]
            )
            .then_some(())
        });
        assert!(
            project.join("scratchpad/raw.csv").is_file(),
            "导入应复制进模块根"
        );

        // 删一个文件入回收站，再清空。
        let store = ScratchpadStore::new(project.clone());
        let rt = rt();
        rt.block_on(store.delete_entry("raw.csv")).unwrap();
        assert_eq!(rt.block_on(store.list_trash()).unwrap().len(), 1);
        enqueue_empty_trash(&project);
        wait_for("清空回收站结果", || {
            matches!(
                drain_ops().as_slice(),
                [OpResult::EmptyTrash { outcome: Ok(()) }]
            )
            .then_some(())
        });
        assert!(rt.block_on(store.list_trash()).unwrap().is_empty());

        std::fs::remove_dir_all(&project).ok();
        std::fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn search_and_replace_jobs_share_one_payload() {
        let _guard = lock_tests();
        let project = temp_project("replace");
        let store = ScratchpadStore::new(project.clone());
        let rt = rt();
        rt.block_on(store.create_entry("a.sql", None, false))
            .unwrap();
        rt.block_on(store.save_file("a.sql", "select ID from t\nselect id from t\n"))
            .unwrap();

        // 搜索：不区分大小写 → 两行命中（无包含/排除过滤）。
        enqueue_search(&project, "id", false, false, false, None, None);
        let payload = wait_for("搜索结果", || {
            drain_ops().into_iter().find_map(|r| match r {
                OpResult::Search {
                    replaced: None,
                    outcome: Ok(payload),
                    ..
                } => Some(payload),
                _ => None,
            })
        });
        assert_eq!(payload.matches.len(), 2);
        assert!(payload.replaced.is_none(), "搜索任务不带替换汇总");

        // 替换（2026-12-10 起两阶段）：先出**预览**（零写盘）→ 再按预览里的指纹执行。
        let request = ReplaceRequest {
            query: "id".to_string(),
            replacement: "key".to_string(),
            case_sensitive: false,
            is_regex: false,
            whole_word: false,
            preserve_case: false,
            include: None,
            exclude: None,
        };
        enqueue_replace_plan(&project, request.clone());
        let plan = wait_for("替换预览", || {
            drain_ops().into_iter().find_map(|r| match r {
                OpResult::ReplacePlan {
                    outcome: Ok(plan), ..
                } => Some(plan),
                _ => None,
            })
        });
        assert_eq!(plan.total_hits, 2, "两行各一处命中");
        assert_eq!(plan.total_files, 1);
        assert_eq!(plan.skipped, 0);
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].file, "a.sql");
        assert_eq!(plan.files[0].hunks.len(), 2, "逐行对照：两行都会变");
        assert_eq!(plan.files[0].hunks[0].before, "select ID from t");
        assert_eq!(plan.files[0].hunks[0].after, "select key from t");
        assert_eq!(
            rt.block_on(store.read_file("a.sql")).unwrap(),
            "select ID from t\nselect id from t\n",
            "预览阶段不得写盘"
        );

        let stamps: Vec<(String, u64)> = plan
            .files
            .iter()
            .map(|f| (f.file.clone(), f.fingerprint))
            .collect();
        enqueue_replace_all(&project, request, stamps);
        let payload = wait_for("替换结果", || {
            drain_ops().into_iter().find_map(|r| match r {
                OpResult::Search {
                    replaced: Some(_),
                    outcome: Ok(payload),
                    ..
                } => Some(payload),
                _ => None,
            })
        });
        assert_eq!(payload.replaced, Some((2, 1)), "2 处替换，1 个文件");
        assert_eq!(payload.skipped, 0, "计划后未改动 → 没有跳过");
        assert!(payload.matches.is_empty(), "重搜结果应为空");
        assert_eq!(
            rt.block_on(store.read_file("a.sql")).unwrap(),
            "select key from t\nselect key from t\n"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[test]
    fn dir_load_returns_children_only() {
        let _guard = lock_tests();
        let project = temp_project("dir");
        let store = ScratchpadStore::new(project.clone());
        let rt = rt();
        rt.block_on(store.create_entry("dir", None, true)).unwrap();
        rt.block_on(store.create_entry("x.sql", Some("dir"), false))
            .unwrap();
        rt.block_on(store.create_entry("sub", Some("dir"), true))
            .unwrap();

        enqueue_dir_load(&project, "dir");
        let result = wait_for("子目录加载", || drain_dirs().into_iter().next());
        assert_eq!(result.parent, "dir");
        let kids = result.result.expect("子目录列表应成功");
        assert_eq!(kids.len(), 2);
        assert!(
            kids.iter().any(|k| k.name == "sub") && kids.iter().any(|k| k.name == "x.sql"),
            "应回传该目录的直接子项"
        );

        std::fs::remove_dir_all(&project).ok();
    }
}
