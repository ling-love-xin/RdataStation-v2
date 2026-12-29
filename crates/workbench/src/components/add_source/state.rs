//! 加源向导的**选择状态**（纯数据：不读盘、不查库）。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md`：两种源（数据库源 / 文件源），
//! 文件源五步（类型 → 配置 → 映射 → 预检 → 完成）、数据库源三步（类型 → 配置 → 完成）。
//! 这里只放"用户选了哪一项、走到第几步、每组什么形态、列怎么映射"；
//! 扫描 / 探测由调用方在后台线程跑（`scan` / `probe`），落库在 `services::file_source_jobs`。

use engine::duckdb::file_source::{
    self, ColumnMap, DataForm, Draft, GroupDraft, GroupKind, InstalledObject, Issue, IssueLevel,
    ParamSpec, PoolMode, ProbeTarget, ScanReport, Shape, TryReport, Unit,
};

/// 「自定义编排」二级弹窗停在哪个页签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeTab {
    /// 第 `index` 个单元（一单元一张表）
    Unit(usize),
    /// 「其他」池（没被编进单元的文件）
    Pool,
}

/// 二级弹窗的界面状态：**编排数据本身在 `GroupDraft.units` / `pool_mode`**，
/// 这里只放"看到哪一页、池里勾了谁、新表名敲了什么"。
#[derive(Debug, Clone, PartialEq)]
pub struct Compose {
    pub kind: GroupKind,
    pub tab: ComposeTab,
    /// 池页勾选、待「合成一张」的文件（点按钮才搬走）
    pub picked: Vec<String>,
    /// 池页「新表名」输入框的值
    pub new_name: String,
    /// 池页的提示行（勾选 / 命名被拒时当场说原因；空 = 不显示）
    pub note: String,
}

/// 数据库源第 2 步的选择：挂哪条连接、挂成什么名字、面板只看哪些 schema。
///
/// 口径 §8 / P8：挂载复用 `mount_network_source`（本地加速档），schema 勾选**只作面板
/// 可见性白名单**——DuckDB `ATTACH` 无法按 schema 裁剪。
#[derive(Debug, Clone, PartialEq)]
pub struct DbPick {
    pub conn_id: String,
    /// 显示名（`连接名 · 驱动`），给第 3/4 步的说明与登记用
    pub conn_label: String,
    pub driver: String,
    /// `host:port/db`（文件型是裸路径）：只给第 3 步的 ATTACH 预览用，**不含凭据**
    pub endpoint: String,
    /// 挂载后的 catalog 名（SQL 里写的名字，`alias.schema.table`）
    pub alias: String,
    /// schema 白名单（逗号 / 空白分隔；空 = 不裁剪，全部可见）
    pub schemas: String,
}

impl DbPick {
    pub fn new(
        conn_id: &str,
        conn_label: String,
        driver: String,
        endpoint: String,
        default_alias: String,
    ) -> Self {
        Self {
            conn_id: conn_id.to_string(),
            conn_label,
            driver,
            endpoint,
            alias: default_alias,
            schemas: String::new(),
        }
    }

    /// 白名单解析成列表（空 → 空表 = 不裁剪）。
    pub fn schema_list(&self) -> Vec<String> {
        self.schemas
            .split([',', '，', ' ', '\t', '\n'])
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    }
}

/// 加哪种源（规格 §2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// 数据库源：把一条**已连上的连接**挂成分析源（`ATTACH`，数据留在源库）
    Database,
    /// 文件源：读目录 / 文件，落项目分析库里的一个 `src_<slug>` schema
    File,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Database => "数据库源",
            Self::File => "文件源",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Database => {
                "把一条连接挂进分析库：表留在源库、查询下推，不复制数据（需要该库的 DuckDB 扩展）"
            }
            Self::File => {
                "读本机目录 / 文件（csv / parquet / excel / json / 文本）：在项目分析库里建一个 src_* schema"
            }
        }
    }
}

/// 向导的第几步（序号从 1 起，给步骤条用）。
///
/// 与原型对齐的五步：类型 → 配置 → 映射 → 预检 → 完成。
/// **数据库源没有"映射"这一步**（它不落对象，只有 ATTACH）：配置完直接跳到完成，
/// 见 [`Wizard::advance`]。映射步只对文件源存在，列映射 / 读入参数都在那里定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 选类型：数据库源 / 文件源
    Kind,
    /// 配置：来源（路径 / 递归 / 排除）+ 扫描结果 + 每组形态 + 建在哪
    Configure,
    /// 映射：列保留 / 改名 / 类型 + reader 参数 + SQL 预览（文件源专属）
    Mapping,
    /// 预检：配置映射出的 SQL + 解析（执行前后都跑的那套校验）
    Scan,
    /// 执行：落 schema + 写登记 / 挂载 catalog，并给出结果
    Run,
}

impl Step {
    pub const ALL: [Self; 5] = [
        Self::Kind,
        Self::Configure,
        Self::Mapping,
        Self::Scan,
        Self::Run,
    ];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|step| *step == self)
            .map(|index| index + 1)
            .unwrap_or(1)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Kind => "类型",
            Self::Configure => "配置",
            Self::Mapping => "映射",
            Self::Scan => "预检",
            Self::Run => "完成",
        }
    }

    /// 前一步（第一步没有前一步）。
    pub fn prev(self) -> Option<Self> {
        let index = self.index();
        (index > 1).then(|| Self::ALL[index - 2])
    }

    pub fn next(self) -> Option<Self> {
        Self::ALL.get(self.index()).copied()
    }
}

/// 一次执行的结果（第 4 步的落点；`objects` 是 `information_schema` 的真实枚举）。
#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub ok: bool,
    /// 给人看的一句话（成功 = 已写入/已挂载；失败 = 原因）
    pub note: String,
    /// 文件源建出来的对象（库源为空：挂载不建对象）
    pub objects: Vec<InstalledObject>,
    /// 库源挂上后的实际 catalog 名（文件源为 `None`）
    pub alias: Option<String>,
}

/// 一次加源的选择（对话框一开一份，关掉即丢）。
#[derive(Debug, Clone, PartialEq)]
pub struct Wizard {
    pub step: Step,
    pub kind: Option<SourceKind>,
    /// 文件源的草稿（数据库源走 `analysis_sources`，不用这个）。
    pub draft: Draft,
    /// 扫描结果（`None` = 还没扫 / 没扫成）。
    pub scan: Option<ScanReport>,
    /// 扫描进行中（后台线程在跑）：这时「下一步」置灰，避免拿旧结论提交。
    pub scanning: bool,
    /// 已经在用的 schema（`src_*`），派生 schema 名时避让。
    pub taken_schemas: Vec<String>,
    /// schema 被用户钉住了（选了已有 schema = 追加到那个源）：名字变化不再重新派生
    pub schema_pinned: bool,
    /// 「自定义编排」弹窗是否开着 / 停在哪页（`None` = 没开）
    pub compose: Option<Compose>,
    /// 数据库源第 2 步的选择（`None` = 还没选连接）
    pub db: Option<DbPick>,
    /// 第 2 步「记住凭据」：勾了就把它加密写进项目登记（`analysis_sources.secret_enc`），
    /// 重开项目不必再去连接记录里找口令。明文只在执行那一刻出现，落库即密文。
    pub remember_secret: bool,
    /// 第 3 步编辑器里的 SQL（文件源 = `plan()` 的产物；库源 = 只读 ATTACH 预览）
    pub sql: Option<String>,
    /// SQL 被手改过：此后配置变化不覆盖它，执行也以编辑器里这段为准
    pub sql_edited: bool,
    /// 映射步的探测结果（`None` = 还没探 / 探失败）
    pub probe: Option<Vec<ProbeTarget>>,
    /// 探测中（后台线程在跑 `DESCRIBE`）：这时不能离开映射步
    pub probing: bool,
    /// 映射步左栏选中的目标（`probe` 的下标）
    pub map_sel: usize,
    /// 最近一次试查的结论（成功 = 行数/列数；失败 = 内核原话）
    pub try_note: Option<(bool, String)>,
    /// 最近一次试查搬回来的前 N 行（原型 `#tryOut` 那张小表）；失败 / 没试 → `None`
    pub try_report: Option<TryReport>,
    /// 探针进度：已经探完的组数 / 一共要探的组数（映射页 L1 进度条就吃这两个数，
    /// 「全部探完才许离开映射页」也按它们判）
    pub probe_done: usize,
    pub probe_plan: usize,
    /// 列映射表「只看冲突」：只留类型/覆盖有问题的那几行
    pub only_conflict: bool,
    /// 执行中（文件源 = 后台线程在装）
    pub running: bool,
    /// 最近一次执行结果（`None` = 还没执行过）
    pub run: Option<RunOutcome>,
    /// 「挑文件」弹窗的筛选词（点「筛选」才生效：输入框变化不会让整个对话框重绘）
    pub pick_query: Option<String>,
}

impl Wizard {
    pub fn new(taken_schemas: Vec<String>) -> Self {
        Self {
            step: Step::Kind,
            kind: None,
            draft: Draft::empty(),
            scan: None,
            scanning: false,
            taken_schemas,
            schema_pinned: false,
            compose: None,
            db: None,
            remember_secret: false,
            sql: None,
            sql_edited: false,
            probe: None,
            probing: false,
            map_sel: 0,
            try_note: None,
            try_report: None,
            probe_done: 0,
            probe_plan: 0,
            only_conflict: false,
            running: false,
            run: None,
            pick_query: None,
        }
    }

    pub fn pick(&mut self, kind: SourceKind) {
        self.kind = Some(kind);
    }

    /// 按源名派生 schema（`src_<slug>`，重名避让）。名字空 → 也给一个可用名字，只作展示。
    pub fn schema_for(&self, name: &str) -> String {
        file_source::schema_for(name, &self.taken_schemas)
    }

    /// 加一个根（目录或文件）。去重：同一路径重复选不叠加。
    pub fn add_roots(&mut self, roots: Vec<String>) {
        for root in roots {
            let root = root.trim().to_string();
            if root.is_empty() {
                continue;
            }
            if !self
                .draft
                .roots
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&root))
            {
                self.draft.roots.push(root);
            }
        }
    }

    /// 去掉第 `index` 个根（越界忽略）。
    pub fn remove_root(&mut self, index: usize) {
        if index < self.draft.roots.len() {
            self.draft.roots.remove(index);
        }
    }

    pub fn set_recurse(&mut self, recurse: bool) {
        self.draft.recurse = recurse;
    }

    /// 追加一条排除规则（目录名"包含即跳过"）。空 / 重复返回 `false`。
    ///
    /// 规则写进源登记，重建沿用（原型第 2B 节 chips）。
    pub fn add_exclude(&mut self, pattern: &str) -> bool {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return false;
        }
        if self
            .draft
            .excludes
            .iter()
            .any(|known| known.eq_ignore_ascii_case(pattern))
        {
            return false;
        }
        self.draft.excludes.push(pattern.to_string());
        true
    }

    /// 去掉一条排除规则（不存在忽略）。
    pub fn remove_exclude(&mut self, pattern: &str) {
        self.draft
            .excludes
            .retain(|known| !known.eq_ignore_ascii_case(pattern));
    }

    pub fn set_read_non_data(&mut self, read: bool) {
        self.draft.read_non_data = read;
    }

    /// 把界面上的名字写进草稿，并给出即将落库的 schema。
    ///
    /// 返回 `false` 表示名字空（不写 schema，调用方把它当"还不能走"）。
    pub fn apply_name(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        self.draft.name = name.to_string();
        // 用户钉过 schema（选已有 = 追加）就不再按名字派生
        if !self.schema_pinned {
            self.draft.schema = self.schema_for(name);
        }
        true
    }

    /// 钉住 schema：非空 = 追加到这个已有源；空 = 回到「按源名派生」。
    ///
    /// 追加只属于文件源（数据库源一个连接就是一个源，复用 SECRET 而已）。
    pub fn pin_schema(&mut self, schema: &str) {
        let schema = schema.trim();
        if schema.is_empty() {
            self.schema_pinned = false;
            let name = self.draft.name.clone();
            if !name.is_empty() {
                self.draft.schema = self.schema_for(&name);
            }
            return;
        }
        self.schema_pinned = true;
        self.draft.schema = schema.to_string();
    }

    /// 进扫描前的一步：把草稿收口成"只用来扫"的副本（不含组，组的形态由上一次扫描给）。
    ///
    /// **名字不参与放行**：扫描只认路径，源名是"建在哪"那一段的事。原先这里要求
    /// 名字非空，用户先选目录再填名字时永远扫不出来（表里全是 0），现在名字空也照扫。
    pub fn scan_request(&mut self, name: &str) -> Option<Draft> {
        if self.draft.roots.is_empty() {
            return None;
        }
        // 名字有就收下（schema 跟着派生）；没有也不拦扫描
        self.apply_name(name);
        let mut draft = self.draft.clone();
        draft.groups.clear();
        Some(draft)
    }

    pub fn mark_scanning(&mut self) {
        self.scanning = true;
    }

    /// 收下扫描结果：组一律重建（形态回到该组默认），避免拿旧骨架配新文件。
    ///
    /// 探测结果一起作废：文件清单变了，上一轮的列与覆盖度就不是这份数据的事实了。
    pub fn apply_scan(&mut self, mut report: ScanReport) {
        self.scanning = false;
        // 重扫保留用户的选择：排除项按路径留存（新扫到的文件默认纳入），
        // 刚才是"已选"、这次扫不到的文件要报一条（不能装作没发生过）
        let mut gone = 0usize;
        for group in &mut report.groups {
            if let Some(old) = self.draft.groups.iter().find(|old| old.kind == group.kind) {
                // 「刚才还选着、这次扫不到」——只有这些值得报一条
                gone += old
                    .files
                    .iter()
                    .filter(|file| {
                        old.is_selected(&file.path)
                            && !group.files.iter().any(|new| new.path == file.path)
                    })
                    .count();
                group.excluded = old.excluded.clone();
                // 排除集里只留仍存在的路径（消失的排除项自己作废）
                let scanned_files = group.files.clone();
                group.replace_files(scanned_files);
            }
        }
        if gone > 0 {
            report.issues.push(Issue::warn(format!(
                "{gone} 个已选文件这次没扫到（可能被移走或删了）；确认后再装"
            )));
        }
        self.draft.groups = report.groups.clone();
        self.scan = Some(report);
        self.probe = None;
        self.probing = false;
        self.probe_done = 0;
        self.probe_plan = 0;
        self.map_sel = 0;
        self.pick_query = None;
        self.clear_try();
    }

    /// 扫描失败（后台线程 panic / 路径读不了）：清空结果，让"下一步"保持置灰。
    pub fn fail_scan(&mut self) {
        self.scanning = false;
        self.scan = None;
        self.draft.groups.clear();
        self.probe = None;
        self.probing = false;
        self.probe_done = 0;
        self.probe_plan = 0;
    }

    pub fn set_group_form(&mut self, kind: GroupKind, form: DataForm) {
        if let Some(group) = self.draft.group_mut(kind) {
            group.form = form;
        }
    }

    /// 「其他」池怎么落地（原型第 2B 节 csv 编排摘要里的两个单选）。
    ///
    /// 只对自定义编排生效：单元内的文件不受影响，池里剩下的才按这个走。
    pub fn set_pool_mode(&mut self, kind: GroupKind, mode: PoolMode) {
        if let Some(group) = self.draft.group_mut(kind) {
            group.pool_mode = mode;
        }
        self.sql_stale();
    }

    /// 改组形态。不可用的形态（如 excel 合并）静默忽略：UI 不该给出那个按钮。
    pub fn set_group_shape(&mut self, kind: GroupKind, shape: Shape) {
        let Some(group) = self.draft.group_mut(kind) else {
            return;
        };
        let allowed = match kind {
            GroupKind::Csv | GroupKind::Parquet => {
                matches!(shape, Shape::Union | Shape::PerFile | Shape::Units)
            }
            GroupKind::Json => matches!(shape, Shape::Union | Shape::PerFile),
            GroupKind::Excel => shape == Shape::PerFile,
            GroupKind::Text => matches!(shape, Shape::Lines | Shape::Whole),
            GroupKind::NonData => shape == Shape::Whole,
        };
        if allowed {
            group.shape = shape;
            if shape != Shape::Units {
                group.units.clear();
            }
        }
    }

    pub fn group(&self, kind: GroupKind) -> Option<&GroupDraft> {
        self.draft.group(kind)
    }

    // ---------- 挑文件：组只是分类，导入粒度在文件 ----------

    /// 勾选 / 取消勾选一个文件。
    ///
    /// 取消勾选同时把文件从单元里移出（见 `GroupDraft::set_selected`）：留着"单元里有、
    /// 但不读"的文件等于两套事实，重建时必然打架。
    pub fn set_file_selected(&mut self, kind: GroupKind, path: &str, on: bool) {
        let Some(group) = self.draft.group_mut(kind) else {
            return;
        };
        group.set_selected(path, on);
        // 一个都不读了就别再挂着「自定义编排」：形态退回每文件一表、单元清空
        if group.selected_count() == 0 && group.shape == Shape::Units {
            group.shape = Shape::PerFile;
            group.units.clear();
        }
        self.selection_changed();
    }

    /// 全选 / 全不选一组。
    pub fn select_all_files(&mut self, kind: GroupKind, all: bool) {
        let Some(group) = self.draft.group_mut(kind) else {
            return;
        };
        if all {
            group.select_all();
        } else {
            group.select_none();
            if group.shape == Shape::Units {
                group.shape = Shape::PerFile;
            }
        }
        self.selection_changed();
    }

    /// 只勾搜索命中的那些（原型「仅选匹配」）。
    pub fn keep_only_files(&mut self, kind: GroupKind, keep: &[String]) {
        let Some(group) = self.draft.group_mut(kind) else {
            return;
        };
        let files: Vec<String> = group.files.iter().map(|file| file.path.clone()).collect();
        group.excluded = files
            .into_iter()
            .filter(|path| !keep.iter().any(|kept| kept == path))
            .collect();
        group.units.retain_mut(|unit| {
            unit.files
                .retain(|path| keep.iter().any(|kept| kept == path));
            !unit.files.is_empty()
        });
        if group.selected_count() == 0 && group.shape == Shape::Units {
            group.shape = Shape::PerFile;
            group.units.clear();
        }
        self.selection_changed();
    }

    /// 「挑文件」弹窗的筛选词（`None` / 空 = 不过滤）。
    pub fn set_pick_query(&mut self, query: Option<String>) {
        self.pick_query = query.filter(|text| !text.trim().is_empty());
    }

    /// 清单变了：探测结论与生成的 SQL 都作废（枚举 / 覆盖度都是按旧清单算的）。
    fn selection_changed(&mut self) {
        self.probe = None;
        self.clear_try();
        if !self.sql_edited {
            self.sql = None;
        }
    }

    // ---------- 映射步：探测 + 列映射 + 读入参数 ----------

    /// 开探：`plan` = 一共要探几组（L1 进度条的分母）。
    ///
    /// 映射页没有"抽查"这个选项了：探针一律全量，代价由这条进度条承载。
    pub fn mark_probing(&mut self, plan: usize) {
        self.probing = true;
        self.probe_done = 0;
        self.probe_plan = plan;
        self.probe = None;
        self.clear_try();
    }

    /// 收下一组探测结果（逐组回来，进度条跟着走一截）。
    ///
    /// **保留用户已经改过的行**（按源列名对齐），新列按默认补进来。
    /// 这样"重扫 / 重探"不会把改名、丢列、改类型的手工活抹掉。
    pub fn push_probe(&mut self, targets: Vec<ProbeTarget>) {
        for target in &targets {
            let Some(group) = self.draft.group_mut(target.kind) else {
                continue;
            };
            let mut next = Vec::with_capacity(target.columns.len());
            for column in &target.columns {
                match group
                    .mapping
                    .iter()
                    .find(|map| map.src.eq_ignore_ascii_case(&column.name))
                {
                    Some(existing) => next.push(existing.clone()),
                    None => next.push(ColumnMap::from_probe(column)),
                }
            }
            group.mapping = next;
        }
        let mut all = self.probe.take().unwrap_or_default();
        all.extend(targets);
        self.map_sel = self.map_sel.min(all.len().saturating_sub(1));
        self.probe = Some(all);
        self.probe_done = (self.probe_done + 1).min(self.probe_plan);
    }

    /// 探完收口：取消失败分支之外唯一把 `probing` 落下去的地方。
    pub fn finish_probe(&mut self) {
        self.probing = false;
        self.probe_done = self.probe_plan;
    }

    /// 收下整批探测结果（一次性返回的路径用；逐组的走 [`Self::push_probe`]）。
    pub fn apply_probe(&mut self, targets: Vec<ProbeTarget>) {
        self.probe_plan = self.probe_plan.max(1);
        self.push_probe(targets);
        self.finish_probe();
    }

    pub fn fail_probe(&mut self, note: &str) {
        self.probing = false;
        self.probe = None;
        self.try_note = Some((false, note.to_string()));
    }

    pub fn select_target(&mut self, index: usize) {
        if index < self.targets().len() {
            self.map_sel = index;
            self.clear_try();
        }
    }

    /// 探测到的目标（左栏一列）；没探过 → 空。
    pub fn targets(&self) -> &[ProbeTarget] {
        self.probe.as_deref().unwrap_or(&[])
    }

    pub fn target(&self) -> Option<&ProbeTarget> {
        self.targets().get(self.map_sel)
    }

    pub fn set_map_keep(&mut self, kind: GroupKind, src: &str, keep: bool) {
        if let Some(map) = self.map_row_mut(kind, src) {
            map.keep = keep;
        }
        self.sql_stale();
    }

    pub fn set_map_to(&mut self, kind: GroupKind, src: &str, to: &str) {
        if let Some(map) = self.map_row_mut(kind, src) {
            map.to = to.trim().to_string();
        }
        self.sql_stale();
    }

    /// `None` / 空串 = 不 CAST（按 reader 推出来的类型原样出）。
    pub fn set_map_type(&mut self, kind: GroupKind, src: &str, ty: Option<&str>) {
        let ty = ty.map(str::trim).filter(|ty| !ty.is_empty());
        if let Some(map) = self.map_row_mut(kind, src) {
            map.ty = ty.map(str::to_string);
        }
        self.sql_stale();
    }

    pub fn set_group_param(&mut self, kind: GroupKind, key: &str, value: &str) {
        if let Some(group) = self.draft.group_mut(kind) {
            group.set_param(key, value);
        }
        self.sql_stale();
    }

    /// 一组该渲染哪些读入参数（白名单来自内核实测，见 `GroupKind::param_specs`）。
    pub fn param_specs(&self, kind: GroupKind) -> &'static [ParamSpec] {
        kind.param_specs()
    }

    /// 映射本身的问题（空名 / 重名 / 含引号 / 一列都不留）。
    ///
    /// 这些在执行前必须挡住：目标列名是拼进 `SELECT … AS "x"` 的标识符。
    pub fn mapping_issues(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        for target in self.targets() {
            let Some(group) = self.draft.group(target.kind) else {
                continue;
            };
            let mut seen: Vec<String> = Vec::new();
            let mut kept = 0usize;
            for map in group.mapping.iter().filter(|map| map.keep) {
                kept += 1;
                let name = map.to.trim();
                if name.is_empty() {
                    issues.push(Issue::error(format!(
                        "{} · {}：目标列名为空",
                        target.label, map.src
                    )));
                    continue;
                }
                if name.contains('"') {
                    issues.push(Issue::error(format!(
                        "{} · {}：目标列名不能含双引号",
                        target.label, map.src
                    )));
                }
                if seen.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                    issues.push(Issue::error(format!(
                        "{}：目标列名 `{name}` 重复",
                        target.label
                    )));
                } else {
                    seen.push(name.to_string());
                }
            }
            if kept == 0 {
                issues.push(Issue::error(format!("{}：至少要保留一列", target.label)));
            }
        }
        issues
    }

    pub fn try_note(&self) -> Option<(bool, String)> {
        self.try_note.clone()
    }

    pub fn set_try_note(&mut self, ok: bool, note: String) {
        self.try_note = Some((ok, note));
        if !ok {
            self.try_report = None;
        }
    }

    /// 试查开始：清掉上一次的行，只留一句"正在试查…"。
    pub fn mark_trying(&mut self, note: &str) {
        self.try_report = None;
        self.try_note = Some((true, note.to_string()));
    }

    /// 试查成功：结论文案 + 前 N 行一起收下（面板照原型摆成小表）。
    pub fn set_try_report(&mut self, report: TryReport) {
        self.try_note = Some((true, report.note.clone()));
        self.try_report = Some(report);
    }

    pub fn try_report(&self) -> Option<&TryReport> {
        self.try_report.as_ref()
    }

    /// L1 进度条：已经探完的组数 / 一共要探的组数。
    pub fn probe_progress(&self) -> (usize, usize) {
        (self.probe_done, self.probe_plan)
    }

    /// 映射页的冲突总数（探针汇总行上的「冲突 N 处」）。
    pub fn conflict_count(&self) -> usize {
        self.targets()
            .iter()
            .map(|target| target.issues.len())
            .sum()
    }

    /// 全部目标都探完了吗——映射页「确认映射」的闸门。
    pub fn probe_complete(&self) -> bool {
        !self.probing
            && self.probe.is_some()
            && self.probe_plan > 0
            && self.probe_done >= self.probe_plan
    }

    pub fn only_conflict(&self) -> bool {
        self.only_conflict
    }

    pub fn set_only_conflict(&mut self, only: bool) {
        self.only_conflict = only;
    }

    fn clear_try(&mut self) {
        self.try_note = None;
        self.try_report = None;
    }

    fn map_row_mut(&mut self, kind: GroupKind, src: &str) -> Option<&mut ColumnMap> {
        self.draft
            .group_mut(kind)?
            .mapping
            .iter_mut()
            .find(|map| map.src == src)
    }

    /// 映射 / 参数改了：配置生成的 SQL 就该重算（手改过的保持手改，不覆盖）。
    fn sql_stale(&mut self) {
        self.clear_try();
        if !self.sql_edited {
            self.sql = None;
        }
    }

    /// 扫描到、且真有文件的组（非数据组也列出来：读不读由开关决定，行要给用户看见）。
    pub fn visible_groups(&self) -> impl Iterator<Item = &GroupDraft> {
        self.draft
            .groups
            .iter()
            .filter(|group| !group.files.is_empty())
    }

    /// 估算：会产出的对象数。
    pub fn planned_objects(&self) -> usize {
        self.draft.object_count()
    }

    /// 估算：会被物化成表（快照）的对象数。
    pub fn materialized_objects(&self) -> usize {
        self.draft
            .effective_groups()
            .filter(|group| group.form == DataForm::Materialized)
            .map(GroupDraft::object_count)
            .sum()
    }

    /// 非数据组里"默认不读"的文件数（只在开关关着时算）。
    pub fn unread_non_data(&self) -> usize {
        if self.draft.read_non_data {
            return 0;
        }
        self.draft
            .group(GroupKind::NonData)
            .map(|group| group.files.len().saturating_sub(group.selected_count()))
            .unwrap_or(0)
    }

    /// 扫到的文件总数（"合计 69 个文件"）。
    pub fn scanned_files(&self) -> usize {
        self.draft
            .groups
            .iter()
            .map(|group| group.files.len())
            .sum()
    }

    /// 真会读的文件数（"已选 61"）。
    pub fn selected_files(&self) -> usize {
        self.draft
            .groups
            .iter()
            .map(|group| group.selected_count())
            .sum()
    }

    /// 扫到但没勾的文件数（"不读 8 个"）。
    pub fn unselected_files(&self) -> usize {
        self.scanned_files().saturating_sub(self.selected_files())
    }

    /// 能不能离开当前步。
    ///
    /// `name` / `alias` 是输入框的当前值（这两个值不每帧写回 `draft`，由调用方传进来比对）。
    pub fn can_advance(&self, name: &str, alias: &str) -> bool {
        match self.step {
            Step::Kind => self.kind.is_some(),
            Step::Configure => match self.kind {
                Some(SourceKind::File) => {
                    if name.trim().is_empty() || self.draft.roots.is_empty() || self.scanning {
                        return false;
                    }
                    match self.scan.as_ref() {
                        Some(report) => {
                            !report.has_error() && self.draft.effective_groups().next().is_some()
                        }
                        None => false,
                    }
                }
                Some(SourceKind::Database) => {
                    let Some(db) = self.db.as_ref() else {
                        return false;
                    };
                    // 别名要能当 SQL 标识符用（折不出 ascii 的名字允许显示，但不能当 catalog 名）
                    !db.conn_id.is_empty() && !file_source::slug(alias).is_empty()
                }
                None => false,
            },
            // 映射步：探测到场（且是**全量**探完的）才能走（库源不经过这一步）
            Step::Mapping => match self.kind {
                Some(SourceKind::File) => {
                    self.probe_complete()
                        && !self
                            .mapping_issues()
                            .iter()
                            .any(|issue| issue.level == IssueLevel::Error)
                }
                _ => false,
            },
            // 预检步：文件源要求 SQL 备好且没有 error（手改的也过同一套白名单）
            Step::Scan => match self.kind {
                Some(SourceKind::File) => self.sql.is_some() && !self.has_sql_error(),
                Some(SourceKind::Database) => self.db.is_some(),
                None => false,
            },
            // 执行步的必填项就是「能点执行」
            Step::Run => true,
        }
    }

    /// 预检步专用：用**编辑器里当前这段 SQL**判能不能走（编辑器是每帧现读的，
    /// 不进 `self.sql` 直到用户点「下一步」/「执行」——这样打字不会污染状态）。
    pub fn can_advance_with_sql(&self, name: &str, alias: &str, sql: &str) -> bool {
        if self.step == Step::Scan && self.kind == Some(SourceKind::File) {
            return !file_source::check(sql, &self.draft.schema)
                .iter()
                .any(|issue| issue.level == IssueLevel::Error);
        }
        self.can_advance(name, alias)
    }

    /// 前进一步（不满足条件返回 `false`，由调用方决定提示）。
    pub fn advance(&mut self, name: &str, alias: &str) -> bool {
        if !self.can_advance(name, alias) {
            return false;
        }
        // 名字与 schema 在这一步收口：面板登记用的就是 `draft.name` / `draft.schema`
        match self.kind {
            Some(SourceKind::File) => {
                self.apply_name(name);
            }
            Some(SourceKind::Database) => {
                if let Some(db) = self.db.as_mut() {
                    db.alias = alias.trim().to_string();
                }
            }
            None => {}
        }
        // 数据库源不落对象、没有列映射：配置完直接到完成步（对齐原型：2 → 5）
        let next = match (self.step, self.kind) {
            (Step::Configure, Some(SourceKind::Database)) => Some(Step::Run),
            _ => self.step.next(),
        };
        match next {
            Some(next) => {
                self.step = next;
                // 进预检步就把 SQL 备好（手改过的不覆盖）；库源直奔完成步，
                // ATTACH 预览也要在这时备好——执行步要显示它。
                if self.step == Step::Scan
                    || (self.step == Step::Run && self.kind == Some(SourceKind::Database))
                {
                    self.prepare_check();
                }
                true
            }
            // 最后一步没有"下一步"：执行由执行步自己的按钮发起
            None => false,
        }
    }

    // ---------- 数据库源第 2 步 ----------

    /// 选连接（同一条重复点不改已敲的别名 / 白名单）。返回 `true` = 选择真的变了。
    pub fn pick_db(
        &mut self,
        conn_id: &str,
        conn_label: String,
        driver: String,
        endpoint: String,
        default_alias: String,
    ) -> bool {
        let same = self.db.as_ref().is_some_and(|db| db.conn_id == conn_id);
        if same {
            return false;
        }
        self.db = Some(DbPick::new(
            conn_id,
            conn_label,
            driver,
            endpoint,
            default_alias,
        ));
        true
    }

    pub fn set_db_schemas(&mut self, schemas: &str) {
        if let Some(db) = self.db.as_mut() {
            db.schemas = schemas.to_string();
        }
    }

    pub fn db(&self) -> Option<&DbPick> {
        self.db.as_ref()
    }

    // ---------- 第 3 步：SQL 映射与预检 ----------

    /// 进第 3 步前把 SQL 备好（文件源按配置生成；库源只生成只读预览）。
    ///
    /// 手改过的 SQL（`sql_edited`）不重新生成：配置变了也不覆盖用户那一段——
    /// 要不要按新配置重来由「从配置重新生成」决定。
    pub fn prepare_check(&mut self) {
        match self.kind {
            Some(SourceKind::File) => {
                if !self.sql_edited {
                    self.sql = Some(file_source::plan(&self.draft));
                }
            }
            Some(SourceKind::Database) => {
                self.sql = self.db.as_ref().map(db_attach_preview);
                // 库源的手改不生效（挂载走连接通道），预览恒按最新别名生成
                self.sql_edited = false;
            }
            None => {}
        }
    }

    /// 编辑器里那段 SQL（没备好 → 空串）。
    pub fn sql_text(&self) -> &str {
        self.sql.as_deref().unwrap_or("")
    }

    pub fn set_sql(&mut self, text: String) {
        self.sql = Some(text);
        self.sql_edited = true;
    }

    /// 「从配置重新生成」：丢掉手改，回到 `plan()`。
    pub fn regenerate_sql(&mut self) {
        self.sql_edited = false;
        self.prepare_check();
    }

    /// 第 3 步的校验结论（文件源过 `check`；库源没有 DDL，空 = 没有要拦的）。
    pub fn issues(&self) -> Vec<Issue> {
        match self.kind {
            Some(SourceKind::File) => file_source::check(self.sql_text(), &self.draft.schema),
            Some(SourceKind::Database) | None => Vec::new(),
        }
    }

    pub fn has_sql_error(&self) -> bool {
        self.issues()
            .iter()
            .any(|issue| issue.level == IssueLevel::Error)
    }

    // ---------- 第 4 步：执行 ----------

    pub fn mark_running(&mut self) {
        self.running = true;
        self.run = None;
    }

    pub fn finish_run(
        &mut self,
        ok: bool,
        note: String,
        objects: Vec<InstalledObject>,
        alias: Option<String>,
    ) {
        self.running = false;
        self.run = Some(RunOutcome {
            ok,
            note,
            objects,
            alias,
        });
    }

    /// 能不能点「执行」（执行中 / 校验有错 / 还没选连接都不行）。
    pub fn can_run(&self) -> bool {
        if self.running || self.step != Step::Run {
            return false;
        }
        match self.kind {
            Some(SourceKind::File) => self.sql.is_some() && !self.has_sql_error(),
            Some(SourceKind::Database) => self.db.as_ref().is_some_and(|db| !db.alias.is_empty()),
            None => false,
        }
    }

    /// 「再建一个」：回到第 1 步，清掉上一次的 SQL / 探测与执行结果（已占用的 schema 名单保留）。
    pub fn restart(&mut self) {
        self.step = Step::Kind;
        self.kind = None;
        self.draft = Draft::empty();
        self.scan = None;
        self.scanning = false;
        self.compose = None;
        self.db = None;
        self.sql = None;
        self.sql_edited = false;
        self.probe = None;
        self.probing = false;
        self.map_sel = 0;
        self.clear_try();
        self.running = false;
        self.run = None;
    }

    /// 退一步。数据库源的完成步背后是「配置」（中间两步根本不存在）。
    pub fn back(&mut self) -> bool {
        let prev = match (self.step, self.kind) {
            (Step::Run, Some(SourceKind::Database)) => Some(Step::Configure),
            _ => self.step.prev(),
        };
        match prev {
            Some(prev) => {
                self.step = prev;
                true
            }
            None => false,
        }
    }

    // ---------- 自定义编排（二级弹窗） ----------

    /// 打开编排：组形态切到 `units`，单元为空时按原型先建一个（前 3 个文件）。
    ///
    /// 返回 `false` 表示这一组不支持编排（excel / 文本 / 非数据）。
    pub fn begin_compose(&mut self, kind: GroupKind) -> bool {
        if self.draft.group(kind).is_none() {
            return false;
        }
        let supported = matches!(kind, GroupKind::Csv | GroupKind::Parquet);
        if !supported {
            return false;
        }
        self.set_group_shape(kind, Shape::Units);
        let Some(group) = self.draft.group_mut(kind) else {
            return false;
        };
        if group.units.is_empty() {
            // 默认单元只收「已勾选」的前 3 个：没勾的文件不读，别先塞进单元再打脸
            let first = group.selected().next().cloned();
            if let Some(first) = first {
                let name = file_source::table_name_for(&first.path, &[]);
                let files = group
                    .selected()
                    .take(3)
                    .map(|file| file.path.clone())
                    .collect();
                group.units.push(Unit { name, files });
            }
        }
        self.compose = Some(Compose {
            kind,
            tab: ComposeTab::Unit(0),
            picked: Vec::new(),
            new_name: String::new(),
            note: String::new(),
        });
        self.compose_fix_tab();
        true
    }

    pub fn compose(&self) -> Option<&Compose> {
        self.compose.as_ref()
    }

    /// 编排弹窗对应的组（弹窗开着却没组 → `None`，界面按关闭处理）。
    pub fn compose_group(&self) -> Option<&GroupDraft> {
        self.compose
            .as_ref()
            .and_then(|compose| self.draft.group(compose.kind))
    }

    pub fn compose_group_mut(&mut self) -> Option<&mut GroupDraft> {
        let Compose { kind, .. } = self.compose.clone()?;
        self.draft.group_mut(kind)
    }

    pub fn compose_set_tab(&mut self, tab: ComposeTab) {
        if let Some(compose) = self.compose.as_mut() {
            compose.tab = tab;
        }
        self.compose_fix_tab();
    }

    /// 改单元表名（空名 / 折不出 ascii / 和别的单元重名都拒绝，并给出原因）。
    pub fn compose_rename(&mut self, index: usize, name: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err("表名不能空");
        }
        if file_source::slug(name).is_empty() {
            return Err("表名要有字母或数字");
        }
        let Some(group) = self.compose_group_mut() else {
            return Err("编排已关闭");
        };
        if group
            .units
            .iter()
            .enumerate()
            .any(|(i, unit)| i != index && unit.name == name)
        {
            return Err("名字重复了，换一个");
        }
        match group.units.get_mut(index) {
            Some(unit) => {
                unit.name = name.to_string();
                Ok(())
            }
            None => Err("这个单元已经不在了"),
        }
    }

    /// 把一个文件从单元里移回「其他」池；单元被移空就删掉。
    pub fn compose_move_to_pool(&mut self, index: usize, path: &str) {
        let Some(group) = self.compose_group_mut() else {
            return;
        };
        if let Some(unit) = group.units.get_mut(index) {
            unit.files.retain(|file| file != path);
        }
        if group
            .units
            .get(index)
            .is_some_and(|unit| unit.files.is_empty())
        {
            group.units.remove(index);
        }
        self.compose_fix_tab();
    }

    pub fn compose_delete_unit(&mut self, index: usize) {
        if let Some(group) = self.compose_group_mut()
            && index < group.units.len()
        {
            group.units.remove(index);
        }
        self.compose_fix_tab();
    }

    pub fn compose_toggle_pick(&mut self, path: &str, picked: bool) {
        let Some(compose) = self.compose.as_mut() else {
            return;
        };
        compose.picked.retain(|known| known != path);
        if picked {
            compose.picked.push(path.to_string());
        }
    }

    pub fn compose_set_new_name(&mut self, name: &str) {
        if let Some(compose) = self.compose.as_mut() {
            compose.new_name = name.to_string();
        }
    }

    /// 池页提示（错误原因 / 成功回执都走这一行，空串 = 清掉）。
    pub fn compose_set_note(&mut self, note: impl Into<String>) {
        if let Some(compose) = self.compose.as_mut() {
            compose.note = note.into();
        }
    }

    /// 把池里勾中的文件合成一个新单元（一个文件也能成单元，语义与"每文件一表"不同：名字归你）。
    pub fn compose_add_unit(&mut self) -> Result<(), &'static str> {
        let Some(compose) = self.compose.clone() else {
            return Err("编排已关闭");
        };
        if compose.picked.is_empty() {
            return Err("先勾至少一个文件");
        }
        let name = compose.new_name.trim().to_string();
        if name.is_empty() {
            return Err("给这张表起个名");
        }
        if file_source::slug(&name).is_empty() {
            return Err("表名要有字母或数字");
        }
        let Some(group) = self.compose_group_mut() else {
            return Err("编排已关闭");
        };
        if group.units.iter().any(|unit| unit.name == name) {
            return Err("名字重复了，换一个");
        }
        group.units.push(Unit {
            name,
            files: compose.picked.clone(),
        });
        let index = group.units.len() - 1;
        if let Some(compose) = self.compose.as_mut() {
            compose.picked.clear();
            compose.new_name.clear();
            compose.tab = ComposeTab::Unit(index);
        }
        Ok(())
    }

    /// 「其他」池的处置，直接写进草稿（估算 / 汇总即时跟着变）。
    pub fn compose_set_pool_mode(&mut self, mode: PoolMode) {
        if let Some(group) = self.compose_group_mut() {
            group.pool_mode = mode;
        }
    }

    /// 完成：形态已在 `begin_compose` 定为 `units`，这里只收弹窗。
    pub fn compose_finish(&mut self) {
        self.compose = None;
    }

    /// 取消：一个单元都没留下时退回「每文件一表」（不含糊地留个 0 张的 units）。
    pub fn compose_cancel(&mut self) {
        let Some(compose) = self.compose.take() else {
            return;
        };
        let empty = self
            .draft
            .group(compose.kind)
            .is_some_and(|group| group.units.is_empty());
        if empty {
            self.set_group_shape(compose.kind, Shape::PerFile);
        }
    }

    /// 页签落在不存在的单元上时纠正（删单元 / 移空之后必调）。
    fn compose_fix_tab(&mut self) {
        let Some(compose) = self.compose.clone() else {
            return;
        };
        let units = self
            .draft
            .group(compose.kind)
            .map(|group| group.units.len())
            .unwrap_or(0);
        let tab = match compose.tab {
            ComposeTab::Unit(index) if index < units => ComposeTab::Unit(index),
            ComposeTab::Unit(_) if units > 0 => ComposeTab::Unit(units - 1),
            ComposeTab::Unit(_) | ComposeTab::Pool => ComposeTab::Pool,
        };
        if let Some(compose) = self.compose.as_mut() {
            compose.tab = tab;
        }
    }
}

/// 一个根路径末尾那段（列表里只显示它，完整路径挂在 tooltip）。
pub fn root_tail(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// 库源第 3 步的 ATTACH 预览：**只读、不含凭据**。
///
/// 真正挂载走连接通道（`mount_network_source` → `ensure_on_instance`），凭据从连接取；`r`n/// 挂载成功后**恒写登记**（v4 铁律 #2：源定义持久、只有凭据分落不落盘）；
/// 这段文本只是把"要挂成什么"给用户看一眼，所以不拼口令、不拼真实 Secret。
fn db_attach_preview(db: &DbPick) -> String {
    let scheme = match db.driver.as_str() {
        "postgresql" => "postgres",
        other => other,
    };
    format!(
        "-- 库源：{label} → catalog {alias}（直连，不落数据）\n\
         -- 源定义会写进项目登记（`analysis_sources`），重开项目仍在\n\
         -- 示意：真正挂载走挂载通道，手改这段不生效\n\
         ATTACH '{scheme}://{endpoint}' AS {alias} (TYPE {scheme}, READ_ONLY);",
        label = db.conn_label,
        alias = db.alias,
        scheme = scheme,
        endpoint = db.endpoint,
    )
}

#[cfg(test)]
mod tests {
    use super::{ComposeTab, SourceKind, Step, Wizard};
    use engine::duckdb::file_source::{
        DataForm, GroupDraft, GroupKind, PoolMode, ScanReport, Shape, SourceFile, plan,
    };

    fn file(path: &str, size: u64) -> SourceFile {
        SourceFile {
            path: path.to_string(),
            size,
        }
    }

    fn scanned(csv: usize, parquet: usize) -> ScanReport {
        let mut groups = vec![GroupDraft::new(
            GroupKind::Csv,
            (0..csv)
                .map(|i| file(&format!("D:/data/{i}.csv"), 10))
                .collect(),
        )];
        if parquet > 0 {
            groups.push(GroupDraft::new(
                GroupKind::Parquet,
                (0..parquet)
                    .map(|i| file(&format!("D:/data/{i}.parquet"), 20))
                    .collect(),
            ));
        }
        ScanReport {
            groups,
            skipped: Vec::new(),
            issues: Vec::new(),
            excel_ready: true,
        }
    }

    #[test]
    fn kind_must_be_picked_before_leaving_the_first_step() {
        let mut wizard = Wizard::new(Vec::new());
        assert_eq!(wizard.step, Step::Kind);
        assert!(!wizard.advance("", ""), "没选类型不许下一步");
        wizard.pick(SourceKind::File);
        assert!(wizard.advance("", ""));
        assert_eq!(wizard.step, Step::Configure);
    }

    #[test]
    fn file_step_needs_a_name_a_root_and_a_clean_scan() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.pick(SourceKind::File);
        assert!(wizard.advance("", ""));
        assert!(!wizard.can_advance("", ""), "名字空不放行");
        assert!(!wizard.can_advance("销售", ""), "没选来源不放行");
        wizard.add_roots(vec!["D:/data".to_string()]);
        assert!(!wizard.can_advance("销售", ""), "还没扫不放行");
        wizard.apply_scan(scanned(3, 2));
        assert!(wizard.can_advance("销售", ""));
        assert!(wizard.advance("销售", ""));
        assert_eq!(wizard.step, Step::Mapping, "文件源先去映射设计器");
        assert_eq!(
            wizard.draft.schema, "src",
            "中文名不硬翻，落 src_ 的基名兜底"
        );
        assert!(!wizard.can_advance("销售", ""), "还没探测过不放行");
        // 探测是"按组分批"的：先开探（给分母）再收口，才算探完
        wizard.mark_probing(1);
        wizard.apply_probe(Vec::new());
        assert!(wizard.can_advance("销售", ""));
        assert!(wizard.advance("销售", ""));
        assert_eq!(wizard.step, Step::Scan);
    }

    #[test]
    fn database_step_needs_a_connection_and_an_ascii_alias() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.pick(SourceKind::Database);
        assert!(wizard.advance("", ""));
        assert!(!wizard.can_advance("", ""), "没选连接不放行");
        assert!(wizard.pick_db(
            "G_shop",
            "店铺库 · mysql".to_string(),
            "mysql".to_string(),
            "10.0.0.5:3306/shop".to_string(),
            "shop".to_string()
        ));
        assert!(
            wizard.can_advance("", "shop"),
            "选了连接 + 别名可当标识符 → 放行"
        );
        assert!(!wizard.can_advance("", ""), "别名空不放行");
        assert!(
            !wizard.can_advance("", "店铺"),
            "中文别名折不出 ascii，不能当 catalog 名"
        );
        wizard.set_db_schemas("ods, dwd  dws");
        wizard.advance("", " shop ");
        assert_eq!(
            wizard.db().unwrap().alias,
            "shop",
            "别名在这一步收口（去空白）"
        );
        assert_eq!(
            wizard.db().unwrap().schema_list(),
            vec!["ods".to_string(), "dwd".to_string(), "dws".to_string()],
            "白名单按逗号 / 空白切"
        );
        // 库源没有列映射 / 预检：配置完直接到完成步（对齐原型 2 → 5）
        assert_eq!(wizard.step, Step::Run);
    }

    #[test]
    fn picking_the_same_connection_keeps_the_edits() {
        let mut wizard = Wizard::new(Vec::new());
        assert!(wizard.pick_db(
            "G_shop",
            "店铺库".to_string(),
            "mysql".to_string(),
            "10.0.0.5:3306/shop".to_string(),
            "shop".to_string()
        ));
        wizard.set_db_schemas("ods");
        assert!(
            !wizard.pick_db(
                "G_shop",
                "店铺库".to_string(),
                "mysql".to_string(),
                "10.0.0.5:3306/shop".to_string(),
                "shop_2".to_string()
            ),
            "同一条连接 = 没变"
        );
        let db = wizard.db().unwrap();
        assert_eq!(db.alias, "shop", "同一条连接重复点不改已敲的别名");
        assert_eq!(db.schemas, "ods");
    }

    /// 进预检步就把配置映射成 SQL；手改后校验以编辑器为准，重新生成能回到配置版。
    #[test]
    fn check_step_generates_sql_and_respects_hand_edits() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.pick(SourceKind::File);
        wizard.draft.name = "销售".to_string();
        wizard.draft.schema = "src_sales".to_string();
        wizard.draft.groups = vec![GroupDraft::new(
            GroupKind::Csv,
            vec![file(r"D:\d\a.csv", 1), file(r"D:\d\b.csv", 2)],
        )];
        wizard.prepare_check();
        assert_eq!(
            wizard.sql_text(),
            plan(&wizard.draft),
            "配置没改前 = plan()"
        );
        assert!(!wizard.has_sql_error(), "{:?}", wizard.issues());

        wizard.step = Step::Scan;
        wizard.set_sql("DROP SCHEMA src_sales CASCADE;".to_string());
        assert!(wizard.has_sql_error(), "手改的 SQL 也过白名单");
        assert!(!wizard.can_advance("", ""), "有 error 不许离开预检步");

        wizard.regenerate_sql();
        assert!(!wizard.has_sql_error());
        assert_eq!(wizard.sql_text(), plan(&wizard.draft));
        assert!(!wizard.sql_edited);

        // 预检步的放行判据看编辑器里那段（不是 state 里旧的）
        wizard.step = Step::Scan;
        let good = wizard.sql_text().to_string();
        assert!(wizard.can_advance_with_sql("", "", &good));
        assert!(!wizard.can_advance_with_sql("", "", "DROP SCHEMA src_sales CASCADE;"));
    }

    /// 库源没有 DDL：第 3 步给的是**只读** ATTACH 预览，别名在、凭据不在。
    #[test]
    fn db_preview_shows_the_alias_without_credentials() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.pick(SourceKind::Database);
        wizard.pick_db(
            "G_shop",
            "店铺库 · mysql".to_string(),
            "mysql".to_string(),
            "10.0.0.5:3306/shop".to_string(),
            "shop".to_string(),
        );
        wizard.advance("", "");
        wizard.advance("", "shop");
        assert_eq!(wizard.step, Step::Run);
        let sql = wizard.sql_text();
        assert!(sql.contains("AS shop"), "{sql}");
        assert!(sql.contains("mysql://10.0.0.5:3306/shop"), "{sql}");
        assert!(!sql.to_lowercase().contains("password"), "{sql}");
        assert!(!wizard.has_sql_error(), "库源不该有 DDL 校验错误");
    }

    /// 执行状态：跑起来就不能重复点；结果落地；「再建一个」回到第 1 步。
    #[test]
    fn run_state_blocks_double_click_and_restarts_clean() {
        let mut wizard = Wizard::new(vec!["src_used".to_string()]);
        wizard.pick(SourceKind::File);
        wizard.draft.schema = "src_sales".to_string();
        wizard.draft.groups = vec![GroupDraft::new(
            GroupKind::Csv,
            vec![file(r"D:\d\a.csv", 1)],
        )];
        wizard.step = Step::Run;
        wizard.prepare_check();
        assert!(wizard.can_run());

        wizard.mark_running();
        assert!(!wizard.can_run(), "执行中不许再点");

        wizard.finish_run(true, "已写入分析库".to_string(), Vec::new(), None);
        let run = wizard.run.clone().expect("结果");
        assert!(run.ok);
        assert_eq!(run.note, "已写入分析库");

        wizard.restart();
        assert_eq!(wizard.step, Step::Kind);
        assert!(wizard.kind.is_none());
        assert!(wizard.sql.is_none());
        assert!(wizard.run.is_none());
        assert_eq!(
            wizard.taken_schemas,
            vec!["src_used".to_string()],
            "占用名单要留着"
        );
    }

    #[test]
    fn roots_are_deduped_and_removable() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.add_roots(vec!["D:/data".into(), " D:/data ".into(), "".into()]);
        wizard.add_roots(vec!["D:/other".into()]);
        assert_eq!(
            wizard.draft.roots,
            vec!["D:/data".to_string(), "D:/other".to_string()]
        );
        wizard.remove_root(0);
        assert_eq!(wizard.draft.roots, vec!["D:/other".to_string()]);
    }

    #[test]
    fn group_shapes_respect_the_reader() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.apply_scan(scanned(4, 2));
        // excel 不能合并；文本不能合并；按行 / 整文件才是它的两种形态
        wizard.set_group_shape(GroupKind::Csv, Shape::PerFile);
        assert_eq!(wizard.group(GroupKind::Csv).unwrap().shape, Shape::PerFile);
        assert_eq!(wizard.group(GroupKind::Csv).unwrap().object_count(), 4);
        wizard.set_group_shape(GroupKind::Csv, Shape::Union);
        assert_eq!(wizard.group(GroupKind::Csv).unwrap().object_count(), 1);
        wizard.set_group_shape(GroupKind::Text, Shape::Union);
        assert_eq!(
            wizard.group(GroupKind::Csv).unwrap().shape,
            Shape::Union,
            "不存在的组不该被创建"
        );
    }

    #[test]
    fn materialized_count_follows_each_group_form() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.apply_scan(scanned(3, 2));
        // 原型默认：csv 合并成一表（1 张），parquet 每文件一表（2 张）
        assert_eq!(wizard.planned_objects(), 3);
        assert_eq!(wizard.materialized_objects(), 0);
        wizard.set_group_shape(GroupKind::Csv, Shape::PerFile);
        assert_eq!(
            wizard.planned_objects(),
            5,
            "csv 每文件一表 3 张 + parquet 每文件一表 2 张"
        );
        wizard.set_group_form(GroupKind::Parquet, DataForm::Materialized);
        assert_eq!(wizard.materialized_objects(), 2);
        assert_eq!(wizard.planned_objects(), 5, "形态不影响张数");
    }

    #[test]
    fn schema_avoids_taken_names() {
        let wizard = Wizard::new(vec!["src_sales".to_string()]);
        assert_eq!(wizard.schema_for("sales"), "src_sales_2");
        assert_eq!(wizard.schema_for("销售月报"), "src");
    }

    #[test]
    fn compose_seeds_a_unit_and_moves_files_to_pool() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.apply_scan(scanned(5, 0));
        assert!(wizard.begin_compose(GroupKind::Csv), "csv 支持编排");
        let group = wizard.compose_group().unwrap();
        assert_eq!(group.shape, Shape::Units);
        assert_eq!(group.units.len(), 1, "空单元时按原型先建一个");
        assert_eq!(group.units[0].files.len(), 3, "前 3 个文件进首个单元");
        assert_eq!(group.pool().len(), 2, "其余留在其他池");
        assert_eq!(wizard.planned_objects(), 3, "1 单元 + 2 张池表");

        // 把单元里的一个文件移回池：单元还在 → 仍是 3 张
        let path = group.units[0].files[0].clone();
        wizard.compose_move_to_pool(0, &path);
        assert_eq!(wizard.compose_group().unwrap().units[0].files.len(), 2);
        assert_eq!(wizard.compose_group().unwrap().pool().len(), 3);

        // 全部移空 → 单元消失，页签回「其他」
        for path in wizard.compose_group().unwrap().units[0].files.clone() {
            wizard.compose_move_to_pool(0, &path);
        }
        assert!(wizard.compose_group().unwrap().units.is_empty());
        assert_eq!(wizard.compose().unwrap().tab, ComposeTab::Pool);
    }

    #[test]
    fn compose_pool_mode_changes_the_estimate() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.apply_scan(scanned(5, 0));
        wizard.begin_compose(GroupKind::Csv);
        wizard.compose_set_pool_mode(PoolMode::Union);
        assert_eq!(wizard.planned_objects(), 2, "1 单元 + 池里全并 1 张");
        assert_eq!(wizard.compose_group().unwrap().pool_mode, PoolMode::Union);
    }

    #[test]
    fn compose_adds_and_renames_units_with_guards() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.apply_scan(scanned(4, 0));
        wizard.begin_compose(GroupKind::Csv);
        // 池里现在有 1 个文件（0..3 被首单元拿走）
        let pool: Vec<String> = wizard
            .compose_group()
            .unwrap()
            .pool()
            .iter()
            .map(|file| file.path.clone())
            .collect();
        assert_eq!(pool.len(), 1);
        wizard.compose_toggle_pick(&pool[0], true);
        assert!(wizard.compose_add_unit().is_err(), "没起名不许合成");
        wizard.compose_set_new_name("0");
        assert!(wizard.compose_add_unit().is_err(), "重名不许合成");
        wizard.compose_set_new_name("sales_q2");
        assert!(wizard.compose_add_unit().is_ok());
        let group = wizard.compose_group().unwrap();
        assert_eq!(group.units.len(), 2);
        assert!(group.pool().is_empty());
        assert_eq!(wizard.compose().unwrap().tab, ComposeTab::Unit(1));

        // 改名：空 / 重复 / 折不出 ascii 都拒绝
        assert!(wizard.compose_rename(1, "  ").is_err());
        assert!(wizard.compose_rename(1, "0").is_err());
        assert!(wizard.compose_rename(1, "第二季度").is_err());
        assert!(wizard.compose_rename(1, "sales_q3").is_ok());
    }

    #[test]
    fn compose_cancel_reverts_an_empty_layout() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.apply_scan(scanned(2, 0));
        wizard.begin_compose(GroupKind::Csv);
        for path in wizard.compose_group().unwrap().units[0].files.clone() {
            wizard.compose_move_to_pool(0, &path);
        }
        wizard.compose_cancel();
        let group = wizard.group(GroupKind::Csv).unwrap();
        assert_eq!(group.shape, Shape::PerFile, "单元清空后取消退回每文件一表");
        assert!(wizard.compose().is_none());

        // 有单元时取消：保留 units 形态
        wizard.begin_compose(GroupKind::Csv);
        wizard.compose_cancel();
        assert_eq!(wizard.group(GroupKind::Csv).unwrap().shape, Shape::Units);
    }

    #[test]
    fn compose_is_closed_for_groups_without_union_reader() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.apply_scan(ScanReport {
            groups: vec![
                GroupDraft::new(GroupKind::Csv, vec![file("D:/data/a.csv", 10)]),
                GroupDraft::new(GroupKind::Excel, vec![file("D:/data/a.xlsx", 10)]),
                GroupDraft::new(GroupKind::Text, vec![file("D:/data/a.log", 10)]),
            ],
            skipped: Vec::new(),
            issues: Vec::new(),
            excel_ready: true,
        });
        assert!(!wizard.begin_compose(GroupKind::Text), "文本组没有编排");
        assert!(!wizard.begin_compose(GroupKind::Excel), "excel 组没有编排");
        assert!(wizard.compose().is_none());
        assert!(wizard.begin_compose(GroupKind::Csv), "csv 组可以编排");
    }

    #[test]
    fn steps_walk_forward_and_back_without_wrapping() {
        assert_eq!(Step::Run.next(), None);
        assert_eq!(Step::Kind.prev(), None);
        let mut wizard = Wizard::new(Vec::new());
        assert!(!wizard.back(), "第一步没有前一步");
        wizard.pick(SourceKind::File);
        wizard.advance("", "");
        wizard.add_roots(vec!["D:/data".into()]);
        wizard.apply_scan(scanned(1, 0));
        let mut walked = vec![wizard.step.index()];
        // 走到映射步之后先"探完"，否则「确认映射」不放行
        while wizard.advance("销售", "") {
            walked.push(wizard.step.index());
            if wizard.step == Step::Mapping {
                // 探测走"开探 → 收口"：只塞 `probe` 不再等于探完
                wizard.mark_probing(1);
                wizard.apply_probe(Vec::new());
            }
        }
        assert_eq!(walked, vec![2, 3, 4, 5]);
        assert!(wizard.back());
        assert_eq!(wizard.step, Step::Scan);
    }
}
