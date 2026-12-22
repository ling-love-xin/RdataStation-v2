// 继承父模块（mock_view）的全部 use 绑定
use super::*;

use std::time::Duration;

/// 后台任务种类（决定任务干什么、收尾时怎么归置结果）。
///
/// 分两组：**生成类**（`Generate` / `Scenario`）自己产出结果；
/// **出口类**（`Persist*` / `Export` / `Scratchpad*`）消费上一次生成的结果，
/// 因此把 `MockGenInfo` 带在身上——工作线程靠它找到内存临时表、拿到目标表名与列定义，
/// 而视图侧不能把「最近一次结果」另存一份隐式状态（两处状态必然漂移）。
///
/// 出口类**不读表配置**：场景模板产出的多张表与表配置无关，出口只认结果自己（见 [`MockGenInfo`]）。
#[derive(Debug, Clone)]
pub enum MockJobKind {
    /// 只生成到内存临时表（**不写库**）
    Generate,
    /// 场景模板：按工作副本一次生成多张临时表（**不写库**；逐表进度）
    ///
    /// 带的是**编辑过的模板**（关系挂在列的 `dependency` 上），不是模板 id：
    /// 用户改完关系直接生成，再去引擎按 id 重取会丢掉编辑。
    Scenario(Box<ScenarioTemplate>),
    /// 出口：批量落库——**每条落点自带 schema 与撞名处理方式**，逐条推进、逐条报进度
    ///
    /// 三个入口（中央单表 / 工作集多选 / 场景多选）都拍平成这一种：单表就是一条、
    /// 工作集多选是同 schema 的多条、场景多选是「每场景一个 schema」的多条。
    /// 统一成一种的代价只在装配层多一个循环，好处是撞名这种事只有一套判定。
    PersistBatch(
        /// 落点（顺序即执行顺序）
        Vec<LandItem>,
    ),
    /// 出口：把已生成结果导出为文件（路径由调用方在系统对话框里选好）
    Export {
        /// 已生成结果
        info: MockGenInfo,
        /// 文件格式
        format: MockExportFormat,
        /// 目标路径
        path: String,
    },
    /// 出口：把已生成结果保存到草稿箱（`{项目}/scratchpad/mock/`）
    Scratchpad {
        /// 已生成结果
        info: MockGenInfo,
        /// 文件格式
        format: MockExportFormat,
    },
    /// 出口：把多张已生成结果**依次**存到草稿箱（`{项目}/scratchpad/mock/`；逐张报进度）
    ///
    /// 与 [`Self::PersistAll`] 对称：落库走分析库 schema，草稿箱走 CSV 文件。
    /// 批量先固定 CSV（最通用）；后续要支持 Parquet/Xlsx 再挂 dropdown。
    ScratchpadAll {
        /// 逐张的落点（结果 + 可选子目录）
        items: Vec<ScratchpadItem>,
        /// 文件格式
        format: MockExportFormat,
    },
    /// 出口：把多张已生成结果导出到**同一个目录**（每张一个文件，逐张报进度）。
    ///
    /// 与 [`Self::Export`] 的关系同 [`Self::ScratchpadAll`] 与 [`Self::Scratchpad`]：
    /// 单张导出由调用方在系统对话框里挑**文件**路径；批量导出只让用户挑一次**目录**，
    /// 每张的文件名在这里就已经定好（与表名逐字一致，撞名时由视图追加 `(2)` 后传给这里）。
    ExportAll {
        /// 逐张的落点（结果 + 完整文件路径）
        items: Vec<ExportItem>,
        /// 文件格式
        format: MockExportFormat,
    },
}

/// 批量导出里的一项：哪张结果，写到哪个路径。
///
/// 路径在**事件路径**里拼好（选目录 + 撞名处理都在视图侧，属人机交互），
/// 工作线程只负责逐张写——线程里再问一次「文件在不在」就成了两套判定。
#[derive(Debug, Clone)]
pub struct ExportItem {
    /// 已生成结果
    pub info: MockGenInfo,
    /// 完整目标路径
    pub path: String,
}

/// 批量存草稿箱里的一项：哪张结果，进草稿箱的哪个子目录。
///
/// 子目录只用于**场景集**出口（`scratchpad/mock/<场景名>/<表名>.csv`）：
/// 场景是容器，草稿箱里也该看得出「这几张是一套」。工作集出口不传（直接落 `mock/`）。
#[derive(Debug, Clone)]
pub struct ScratchpadItem {
    /// 已生成结果
    pub info: MockGenInfo,
    /// `scratchpad/mock/` 下的子目录名（一般就是场景名）
    pub subdir: Option<String>,
}

/// 一条落点：把一张已生成结果写进 `<schema>.<结果表名>`。
///
/// 表名取自结果自己（[`MockGenInfo::table_name`]）；撞名时的新名字由用户在确认框里填，
/// 填完就地把 `info.table_name` 改成那个名字——**落库名字与 mock 里写的表名完全一致**，
/// 不加任何前后缀（撞名才改名，且改名是用户自己输入的）。
#[derive(Debug, Clone)]
pub struct LandItem {
    /// 目标 schema（工作集落库固定 `mock`；场景落库 = 场景名）
    pub schema: String,
    /// 已生成结果（`table_name` 已是最终落库名）
    pub info: MockGenInfo,
    /// 撞名处理方式（用户已选定）
    pub mode: LandMode,
}

/// 落库方式（撞名时由用户在确认对话框里二选一）。
///
/// 没有「追加」这一档：同一张表再生成一遍是**另一份数据**，不是接着往上写。
/// 整表追加既会让行数与参数脱钩，也没有一个能自洽的断点——需要合表就落库后自己 SQL。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LandMode {
    /// 建新表：同名已存在即报错（不覆盖既有表）
    #[default]
    Create,
    /// 覆盖同名表（表结构随新结果重建）
    Replace,
}

impl MockJobKind {
    /// 是否包含**生成阶段**。
    ///
    /// 两个后果：只有生成阶段能取消（引擎按批响应）；只有生成类收尾时要作废旧预览
    /// （它把临时表重建了，而出口类只读不改，临时表与预览仍彼此一致）。
    pub fn generates(&self) -> bool {
        matches!(self, Self::Generate | Self::Scenario(_))
    }

    /// 进度量纲是否按「张表」计（而非批次 / 行）。
    ///
    /// 场景生成与多表落库 / 批量草稿箱都是一次处理多张表，`rows_total` 为 0，
    /// 面板据此把 `batches_done / batches_total` 读作表计数。落库只有一条时仍按单表报行。
    pub fn by_table(&self) -> bool {
        match self {
            Self::Scenario(_) | Self::ScratchpadAll { .. } | Self::ExportAll { .. } => true,
            Self::PersistBatch(items) => items.len() > 1,
            _ => false,
        }
    }

    /// 是否**以当前表配置为输入**（目标表 / 列 / 行数）。
    ///
    /// 只有 `Generate` 是：场景模板自带表与列（表配置不参与也不被改写），
    /// 三个出口只看已生成的结果（见 [`MockGenInfo`])。
    /// 面板据此决定要不要先校验表配置（表名 / 行数输入 / 至少一列）。
    pub fn uses_draft(&self) -> bool {
        matches!(self, Self::Generate)
    }

    /// 任务开始时的阶段（进度条形态与文案据此切换；进行中时以宿主上报的阶段为准）。
    pub fn phase(&self) -> MockJobPhase {
        match self {
            Self::Generate | Self::Scenario(_) => MockJobPhase::Generating,
            Self::PersistBatch(_) => MockJobPhase::Writing,
            Self::Export { .. }
            | Self::ExportAll { .. }
            | Self::Scratchpad { .. }
            | Self::ScratchpadAll { .. } => MockJobPhase::Exporting,
        }
    }

    /// 本次任务处理的行数（文案用）：生成类按表配置设定，出口类按已生成结果。
    ///
    /// 场景模板的总行数写在模板里（表配置不参与），因此这里给 0——面板对场景任务
    /// 按「张表」报进度（见 `render_job_row`），不拿行数当量纲。
    pub fn rows_total(&self, draft: &MockTableConfig) -> u32 {
        match self {
            Self::Generate => draft.options.rows,
            Self::Scenario(_) | Self::ScratchpadAll { .. } | Self::ExportAll { .. } => 0,
            Self::PersistBatch(items) if items.len() > 1 => 0,
            Self::PersistBatch(items) => items.first().map_or(0, |item| item.info.row_count),
            Self::Export { info, .. } | Self::Scratchpad { info, .. } => info.row_count,
        }
    }

    /// 进行中的一行文案（面板结果区）。
    pub fn running_label(&self) -> String {
        match self {
            Self::Generate => "生成中…".to_string(),
            Self::Scenario(template) => format!("按场景模板「{}」生成中…", template.name),
            Self::PersistBatch(items) if items.len() == 1 => {
                let item = &items[0];
                format!(
                    "写入 {} 中…（{} 行）",
                    item.schema,
                    with_thousands(item.info.row_count as u64)
                )
            }
            Self::PersistBatch(items) => {
                let schemas: Vec<&str> = {
                    let mut seen: Vec<&str> = Vec::new();
                    for item in items {
                        if !seen.contains(&item.schema.as_str()) {
                            seen.push(item.schema.as_str());
                        }
                    }
                    seen
                };
                format!("落库 {} 张表中…（{}）", items.len(), schemas.join("、"))
            }
            Self::Export { path, .. } => format!("导出中…（{path}）"),
            Self::Scratchpad { .. } => "保存到草稿箱中…".to_string(),
            Self::ScratchpadAll { items, .. } => format!("存草稿箱 {} 张表中…", items.len()),
            Self::ExportAll { items, .. } => format!("导出 {} 张表中…", items.len()),
        }
    }
}

/// 后台任务完成结果。
#[derive(Debug, Clone)]
pub enum MockJobDone {
    /// 生成完成
    Generated(MockGenInfo),
    /// 场景生成完成（多张临时表；顺序即模板里的表序）
    ScenarioGenerated {
        /// 模板名（结果区文案与来源标注）
        template_name: String,
        /// 逐表结果（含预览）
        tables: Vec<MockGenInfo>,
    },
    /// 落库完成：成功的落点（`schema.表名` + 表内行数）与失败的落点（同形态 + 可读原因）
    ///
    /// 不用「全成功或全失败」：已落的表不回滚（回滚别人的数据比留下已落的多张更危险）。
    PersistedAll {
        /// 落库成功的表（`schema.表名`）
        landed: Vec<(String, i64)>,
        /// 落库失败的表（`schema.表名` + 可读原因）
        failed: Vec<(String, String)>,
    },
    /// 导出 / 草稿箱完成（可读文案由装配层给，含落地路径）
    Exported {
        /// 结果文案
        message: String,
    },
    /// 批量存草稿箱完成：成功的表名与失败的表（表名 + 可读原因）
    ///
    /// 与 [`Self::PersistedAll`] 同口径：已存的不回滚，失败的单独列出来。
    ScratchpadAll {
        /// 保存成功的表名
        saved: Vec<String>,
        /// 保存失败的表（表名 + 可读原因）
        failed: Vec<(String, String)>,
    },
    /// 批量导出完成：成功的文件名与失败的表（表名 + 可读原因）
    ///
    /// 与 [`Self::ScratchpadAll`] 同口径：已写的文件不回滚，失败的单独列出来。
    ExportedAll {
        /// 写成功的文件名
        saved: Vec<String>,
        /// 写失败的表（表名 + 可读原因）
        failed: Vec<(String, String)>,
    },
}

/// 后台任务阶段。
///
/// 生成阶段有批次粒度回调；写入与落盘跑在 DuckDB / 文件系统内部，
/// 拿不到中间进度，所以进度条改走不定量形态（`Progress::loading`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MockJobPhase {
    /// 生成行数据
    #[default]
    Generating,
    /// 写入分析库
    Writing,
    /// 写出文件（导出 / 草稿箱）
    Exporting,
}

impl MockJobPhase {
    /// 能否给出定量百分比（只有生成阶段能）。
    pub fn is_quantified(self) -> bool {
        matches!(self, Self::Generating)
    }

    /// 阶段文案（进度行 / 详情摘要用）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Generating => "生成中",
            Self::Writing => "写入项目分析库中",
            Self::Exporting => "写出文件中",
        }
    }
}

/// 后台任务进度快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MockJobProgress {
    /// 当前阶段
    pub phase: MockJobPhase,
    /// 已完成「量」（单表生成 = 批次；场景模板 = 张表）。
    /// 量纲由任务种类决定（见 `MockJobKind::rows_total`：场景任务为 0 行，按张表报）。
    pub batches_done: usize,
    /// 总量（单表生成 = 总批次；场景模板 = 总表数）。首次回调前为 0，表示「尚未开始」
    pub batches_total: usize,
    /// 本次任务的行数（文案用；场景模板为 0，因为行数写在模板里、表配置不参与）
    pub rows_total: u32,
}

impl MockJobProgress {
    /// 完成百分比（0.0~100.0；非生成阶段或总批次未知时为 0）。
    pub fn percent(&self) -> f32 {
        if self.batches_total == 0 {
            return 0.0;
        }
        (self.batches_done as f32 / self.batches_total as f32 * 100.0).clamp(0.0, 100.0)
    }

    /// 已完成行数（批次粒度估算：向下取整到批）。
    ///
    /// `rows_total` 为 0 时恒为 0——场景模板任务就是这种（量纲是「张表」，不是行），
    /// 面板对这类任务改用 `batches_done / batches_total` 报「{done} / {total} 张表」。
    pub fn rows_done(&self) -> u32 {
        if self.batches_total == 0 {
            return 0;
        }
        let per_batch = (self.rows_total as f64 / self.batches_total as f64).ceil() as u32;
        (self.batches_done as u32 * per_batch).min(self.rows_total)
    }

    /// 状态栏 / 清单的短文案（`◐ Mock 生成中 40%`；出口类拿不到百分比 → 只给阶段名）。
    ///
    /// 文案与量纲都留在 mock crate（与 `MockJobPhase::label` 同源），宿主自己拼一份会在
    /// 阶段改名时静默不一致。
    pub fn chip_text(self) -> String {
        if self.phase.is_quantified() {
            format!("◐ Mock 生成中 {:.0}%", self.percent())
        } else {
            format!("◐ Mock {}", self.phase.label())
        }
    }
}

/// 后台任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockJobState {
    /// 无任务
    Idle,
    /// 进行中（可取消）
    Running(MockJobProgress),
}

/// 清单行（右 Dock 表名那一行）的进度形态。
///
/// **为什么是三态而不是一律百分比**：集合任务（场景 N 张表 / 批量落库）报的是「张数」，
/// 那是个清单级的量纲，压到某一行上就成了假读数（第 3 行显示 30% 是什么？）。
/// 逐表推进的真相是「哪些过了、正在过哪张」，三态才说得准。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowProgress {
    /// 定量：这张表自己的生成进度（单表任务；0~100 取整，行线不需要小数点后两位）
    Determinate(u8),
    /// 正在处理这张表，但量纲不到行（集合任务当前那张 / 出口阶段的写入与写出）
    Active,
    /// 已处理完（集合任务里排在当前之前的那些表）
    Done,
}

/// 清单行的进度形态（**纯函数**，便于单测：不碰面板实体）。
///
/// - `by_table`（集合任务）：排在当前之前的 = 已过，当前这张 = 正在过，后面的 = 还没轮到；
/// - 单表任务：只有**任务目标**那一行有进度（与 `table_status` 的判定同口径），
///   生成阶段给百分比，出口阶段（写库 / 写文件）拿不到中间进度 → 只说在动。
pub fn row_progress_of(
    by_table: bool,
    progress: MockJobProgress,
    index: usize,
    is_target: bool,
) -> Option<RowProgress> {
    if by_table {
        return if index < progress.batches_done {
            Some(RowProgress::Done)
        } else if index == progress.batches_done {
            Some(RowProgress::Active)
        } else {
            None
        };
    }
    if !is_target {
        return None;
    }
    Some(if progress.phase.is_quantified() {
        RowProgress::Determinate(progress.percent().round().clamp(0.0, 100.0) as u8)
    } else {
        RowProgress::Active
    })
}

/// 任务的对外快照（状态栏读它；视图内一律读面板自己的状态，不绕这一层）。
///
/// 为何单独有它：状态栏在宿主 crate，而它要的四个读数（文案 / 百分比 / ETA / 能不能取消）
/// 分属 mock 的三个方法——让宿主各调一次既啰嗦又容易漏掉「出口类不可取消」这条口径。
#[derive(Debug, Clone, Copy)]
pub struct MockJobStatus {
    /// 进度（文案 / 百分比 / 阶段都由它派生）
    pub progress: MockJobProgress,
    /// 剩余时间（`None` = 样本还不够，不报）
    pub eta: Option<Duration>,
    /// 能否取消（只有含生成阶段的任务能）
    pub cancellable: bool,
    /// 已请求取消
    pub cancel_requested: bool,
}

impl MockJobStatus {
    /// 状态栏文案（`◐ Mock 生成中 40%`）
    pub fn label(&self) -> String {
        self.progress.chip_text()
    }
    /// 百分比（出口类为 0；那时进度条走不定量形态）
    pub fn percent(&self) -> f32 {
        self.progress.percent()
    }
    /// 进度条是否走不定量形态（出口类拿不到中间进度）
    pub fn indeterminate(&self) -> bool {
        !self.progress.phase.is_quantified()
    }
}
