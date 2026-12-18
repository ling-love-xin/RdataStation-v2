//! 加源向导的**选择状态**（纯数据：不读盘、不查库）。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md`：两种源（数据库源 / 文件源），
//! 四步（类型 → 配置 → 预检 → 执行）。这里只放"用户选了哪一项、走到第几步、每组什么形态"，
//! 扫描由调用方在后台线程跑（`scan`），落库在 `services::file_source_jobs`。

use engine::duckdb::file_source::{
    self, DataForm, Draft, GroupDraft, GroupKind, ScanReport, Shape,
};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 选类型：数据库源 / 文件源
    Kind,
    /// 配置：来源（路径 / 递归 / 排除）+ 扫描结果 + 每组形态 + 建在哪
    Configure,
    /// 预检：配置映射出的 SQL + 解析（执行前后都跑的那套校验）
    Scan,
    /// 执行：落 schema + 写登记
    Run,
}

impl Step {
    pub const ALL: [Self; 4] = [Self::Kind, Self::Configure, Self::Scan, Self::Run];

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
            Self::Scan => "预检",
            Self::Run => "执行",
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
            if !self.draft.roots.iter().any(|known| known.eq_ignore_ascii_case(&root)) {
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
        self.draft.schema = self.schema_for(name);
        true
    }

    /// 进扫描前的一步：把草稿收口成"只用来扫"的副本（不含组，组的形态由上一次扫描给）。
    pub fn scan_request(&mut self, name: &str) -> Option<Draft> {
        if !self.apply_name(name) || self.draft.roots.is_empty() {
            return None;
        }
        let mut draft = self.draft.clone();
        draft.groups.clear();
        Some(draft)
    }

    pub fn mark_scanning(&mut self) {
        self.scanning = true;
    }

    /// 收下扫描结果：组一律重建（形态回到该组默认），避免拿旧骨架配新文件。
    pub fn apply_scan(&mut self, report: ScanReport) {
        self.scanning = false;
        self.draft.groups = report.groups.clone();
        self.scan = Some(report);
    }

    /// 扫描失败（后台线程 panic / 路径读不了）：清空结果，让"下一步"保持置灰。
    pub fn fail_scan(&mut self) {
        self.scanning = false;
        self.scan = None;
        self.draft.groups.clear();
    }

    pub fn set_group_form(&mut self, kind: GroupKind, form: DataForm) {
        if let Some(group) = self.draft.group_mut(kind) {
            group.form = form;
        }
    }

    /// 改组形态。不可用的形态（如 excel 合并）静默忽略：UI 不该给出那个按钮。
    pub fn set_group_shape(&mut self, kind: GroupKind, shape: Shape) {
        let Some(group) = self.draft.group_mut(kind) else {
            return;
        };
        let allowed = match kind {
            GroupKind::Csv => matches!(shape, Shape::Union | Shape::PerFile | Shape::Units),
            GroupKind::Parquet | GroupKind::Json => matches!(shape, Shape::Union | Shape::PerFile),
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

    /// 扫描到、且真有文件的组（非数据组也列出来：读不读由开关决定，行要给用户看见）。
    pub fn visible_groups(&self) -> impl Iterator<Item = &GroupDraft> {
        self.draft.groups.iter().filter(|group| !group.files.is_empty())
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
            .map(|group| group.files.len())
            .unwrap_or(0)
    }

    /// 能不能离开当前步。
    ///
    /// `name` 是源名输入框的当前值（名字不落 `draft`，所以由调用方传进来比对）。
    pub fn can_advance(&self, name: &str) -> bool {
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
                // 数据库源的第 2 步在刀 10 接入；现在不放行，避免走进空壳
                Some(SourceKind::Database) | None => false,
            },
            // 预检 / 执行两步的必填项随后续刀接入
            Step::Scan | Step::Run => true,
        }
    }

    /// 前进一步（不满足条件返回 `false`，由调用方决定提示）。
    pub fn advance(&mut self, name: &str) -> bool {
        if !self.can_advance(name) {
            return false;
        }
        // 名字与 schema 在这一步收口：面板登记用的就是 `draft.name` / `draft.schema`
        self.apply_name(name);
        match self.step.next() {
            Some(next) => {
                self.step = next;
                true
            }
            // 最后一步没有"下一步"：执行由执行步自己的按钮发起
            None => false,
        }
    }

    pub fn back(&mut self) -> bool {
        match self.step.prev() {
            Some(prev) => {
                self.step = prev;
                true
            }
            None => false,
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

#[cfg(test)]
mod tests {
    use super::{SourceKind, Step, Wizard};
    use engine::duckdb::file_source::{DataForm, GroupDraft, GroupKind, ScanReport, Shape, SourceFile};

    fn file(path: &str, size: u64) -> SourceFile {
        SourceFile { path: path.to_string(), size }
    }

    fn scanned(csv: usize, parquet: usize) -> ScanReport {
        let mut groups = vec![GroupDraft::new(
            GroupKind::Csv,
            (0..csv).map(|i| file(&format!("D:/data/{i}.csv"), 10)).collect(),
        )];
        if parquet > 0 {
            groups.push(GroupDraft::new(
                GroupKind::Parquet,
                (0..parquet).map(|i| file(&format!("D:/data/{i}.parquet"), 20)).collect(),
            ));
        }
        ScanReport { groups, skipped: Vec::new(), issues: Vec::new() }
    }

    #[test]
    fn kind_must_be_picked_before_leaving_the_first_step() {
        let mut wizard = Wizard::new(Vec::new());
        assert_eq!(wizard.step, Step::Kind);
        assert!(!wizard.advance(""), "没选类型不许下一步");
        wizard.pick(SourceKind::File);
        assert!(wizard.advance(""));
        assert_eq!(wizard.step, Step::Configure);
    }

    #[test]
    fn file_step_needs_a_name_a_root_and_a_clean_scan() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.pick(SourceKind::File);
        assert!(wizard.advance(""));
        assert!(!wizard.can_advance(""), "名字空不放行");
        assert!(!wizard.can_advance("销售"), "没选来源不放行");
        wizard.add_roots(vec!["D:/data".to_string()]);
        assert!(!wizard.can_advance("销售"), "还没扫不放行");
        wizard.apply_scan(scanned(3, 2));
        assert!(wizard.can_advance("销售"));
        assert!(wizard.advance("销售"));
        assert_eq!(wizard.step, Step::Scan);
        assert_eq!(wizard.draft.schema, "src", "中文名不硬翻，落 src_ 的基名兜底");
    }

    #[test]
    fn database_step_two_stays_closed_until_it_exists() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.pick(SourceKind::Database);
        assert!(wizard.advance(""));
        assert!(!wizard.can_advance(""), "数据库源第 2 步还没接，不许假装能过");
    }

    #[test]
    fn roots_are_deduped_and_removable() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.add_roots(vec!["D:/data".into(), " D:/data ".into(), "".into()]);
        wizard.add_roots(vec!["D:/other".into()]);
        assert_eq!(wizard.draft.roots, vec!["D:/data".to_string(), "D:/other".to_string()]);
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
        // csv / parquet 的默认形态都是「合并成一表」：两组各 1 张
        assert_eq!(wizard.planned_objects(), 2);
        assert_eq!(wizard.materialized_objects(), 0);
        wizard.set_group_shape(GroupKind::Csv, Shape::PerFile);
        assert_eq!(wizard.planned_objects(), 4, "csv 每文件一表 + parquet 合并 1 张");
        wizard.set_group_form(GroupKind::Parquet, DataForm::Materialized);
        assert_eq!(wizard.materialized_objects(), 1);
        assert_eq!(wizard.planned_objects(), 4, "形态不影响张数");
    }

    #[test]
    fn schema_avoids_taken_names() {
        let wizard = Wizard::new(vec!["src_sales".to_string()]);
        assert_eq!(wizard.schema_for("sales"), "src_sales_2");
        assert_eq!(wizard.schema_for("销售月报"), "src");
    }

    #[test]
    fn steps_walk_forward_and_back_without_wrapping() {
        assert_eq!(Step::Run.next(), None);
        assert_eq!(Step::Kind.prev(), None);
        let mut wizard = Wizard::new(Vec::new());
        assert!(!wizard.back(), "第一步没有前一步");
        wizard.pick(SourceKind::File);
        wizard.advance("");
        wizard.add_roots(vec!["D:/data".into()]);
        wizard.apply_scan(scanned(1, 0));
        let mut walked = vec![wizard.step.index()];
        while wizard.advance("销售") {
            walked.push(wizard.step.index());
        }
        assert_eq!(walked, vec![2, 3, 4]);
        assert!(wizard.back());
        assert_eq!(wizard.step, Step::Scan);
    }
}
