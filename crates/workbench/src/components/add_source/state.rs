//! 加源向导的**选择状态**（纯数据：不读盘、不查库）。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md`：两种源（数据库源 / 文件源），
//! 四步（类型 → 配置 → 预检 → 执行）。这里只放"用户选了哪一项、走到第几步、每组什么形态"，
//! 扫描由调用方在后台线程跑（`scan`），落库在 `services::file_source_jobs`。

use engine::duckdb::file_source::{
    self, DataForm, Draft, GroupDraft, GroupKind, PoolMode, ScanReport, Shape, Unit,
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
    /// 挂载后的 catalog 名（SQL 里写的名字，`alias.schema.table`）
    pub alias: String,
    /// schema 白名单（逗号 / 空白分隔；空 = 不裁剪，全部可见）
    pub schemas: String,
}

impl DbPick {
    pub fn new(conn_id: &str, conn_label: String, driver: String, default_alias: String) -> Self {
        Self {
            conn_id: conn_id.to_string(),
            conn_label,
            driver,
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
    /// 「自定义编排」弹窗是否开着 / 停在哪页（`None` = 没开）
    pub compose: Option<Compose>,
    /// 数据库源第 2 步的选择（`None` = 还没选连接）
    pub db: Option<DbPick>,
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
            compose: None,
            db: None,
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
            // 预检 / 执行两步的必填项随后续刀接入
            Step::Scan | Step::Run => true,
        }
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
        match self.step.next() {
            Some(next) => {
                self.step = next;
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
        default_alias: String,
    ) -> bool {
        let same = self
            .db
            .as_ref()
            .is_some_and(|db| db.conn_id == conn_id);
        if same {
            return false;
        }
        self.db = Some(DbPick::new(conn_id, conn_label, driver, default_alias));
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

    pub fn back(&mut self) -> bool {
        match self.step.prev() {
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
            if let Some(first) = group.files.first() {
                let name = file_source::table_name_for(&first.path, &[]);
                let files = group
                    .files
                    .iter()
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
        self.compose.as_ref().and_then(|compose| self.draft.group(compose.kind))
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
        if group.units.get(index).is_some_and(|unit| unit.files.is_empty()) {
            group.units.remove(index);
        }
        self.compose_fix_tab();
    }

    pub fn compose_delete_unit(&mut self, index: usize) {
        if let Some(group) = self.compose_group_mut() {
            if index < group.units.len() {
                group.units.remove(index);
            }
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
        group.units.push(Unit { name, files: compose.picked.clone() });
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

#[cfg(test)]
mod tests {
    use super::{ComposeTab, SourceKind, Step, Wizard};
    use engine::duckdb::file_source::{
        DataForm, GroupDraft, GroupKind, PoolMode, ScanReport, Shape, SourceFile,
    };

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
        assert_eq!(wizard.step, Step::Scan);
        assert_eq!(wizard.draft.schema, "src", "中文名不硬翻，落 src_ 的基名兜底");
    }

    #[test]
    fn database_step_needs_a_connection_and_an_ascii_alias() {
        let mut wizard = Wizard::new(Vec::new());
        wizard.pick(SourceKind::Database);
        assert!(wizard.advance("", ""));
        assert!(!wizard.can_advance("", ""), "没选连接不放行");
        assert!(wizard.pick_db("G_shop", "店铺库 · mysql".to_string(), "mysql".to_string(), "shop".to_string()));
        assert!(wizard.can_advance("", "shop"), "选了连接 + 别名可当标识符 → 放行");
        assert!(!wizard.can_advance("", ""), "别名空不放行");
        assert!(!wizard.can_advance("", "店铺"), "中文别名折不出 ascii，不能当 catalog 名");
        wizard.set_db_schemas("ods, dwd  dws");
        wizard.advance("", " shop ");
        assert_eq!(wizard.db().unwrap().alias, "shop", "别名在这一步收口（去空白）");
        assert_eq!(
            wizard.db().unwrap().schema_list(),
            vec!["ods".to_string(), "dwd".to_string(), "dws".to_string()],
            "白名单按逗号 / 空白切"
        );
        assert_eq!(wizard.step, Step::Scan);
    }

    #[test]
    fn picking_the_same_connection_keeps_the_edits() {
        let mut wizard = Wizard::new(Vec::new());
        assert!(wizard.pick_db("G_shop", "店铺库".to_string(), "mysql".to_string(), "shop".to_string()));
        wizard.set_db_schemas("ods");
        assert!(
            !wizard.pick_db("G_shop", "店铺库".to_string(), "mysql".to_string(), "shop_2".to_string()),
            "同一条连接 = 没变"
        );
        let db = wizard.db().unwrap();
        assert_eq!(db.alias, "shop", "同一条连接重复点不改已敲的别名");
        assert_eq!(db.schemas, "ods");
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
        while wizard.advance("销售", "") {
            walked.push(wizard.step.index());
        }
        assert_eq!(walked, vec![2, 3, 4]);
        assert!(wizard.back());
        assert_eq!(wizard.step, Step::Scan);
    }
}
