//! 加源「两 tab 登记表」的界面模型（纯逻辑，不碰 GPUI）
//!
//! 口径：`docs/architecture/layout/add-source-registry.md` §9 + 用户 2026-12-20 拍板：
//!
//! - 上面两个 tab：**源登记** / **凭据**；
//! - 每行就是库里的一行，格子直接改（表单只用于"新增"，不做长表单页）；
//! - 行状态由 [`engine::duckdb::federation::replay::judge`] 一次判完，界面只渲染
//!   `RowState::label()`（八种：就绪 / 已停用 / 需重挂 / 缺别名 / 别名非法 / 别名重复 /
//!   缺类型 / 缺文件 / 缺凭据 / 缺连接参数）；
//! - 删除被引用的数据库凭据**被拒**并给引用数；云凭据不进入引用关系（会话常驻靠 scope）。
//!
//! 存储由调用方给（`load` 灌数据、`take_dirty` 交回要落库的行），本模块只保证
//! "界面能看见的状态"和"库里能落的行"是同一套判定。

use std::collections::{BTreeMap, HashMap};

use engine::duckdb::federation::registry::validate_alias;
use engine::duckdb::federation::replay::{RowState, judge};
use engine::persistence::analysis_file_sources::FileSourceRow;
use engine::persistence::analysis_table_sources::TableSourceRow;
use engine::persistence::attach_sources::{AttachSourceRow, CONN_KINDS, DATA_TYPES};
use engine::persistence::credentials::CredentialRow;
use engine::persistence::mount_state::MountStateRow;
use engine::persistence::secret_profile;

/// 登记页的五个 tab（用户 2026-12-21 / 2026-12-23 拍板）。
///
/// - 源 → `analysis_attach_sources`（一行 = 一条 ATTACH）
/// - 表 → `analysis_table_sources`（一行 = 一张表层临时表的配方）
/// - 文件 → `analysis_file_sources`（一行 = 一个 `src_<slug>` schema 的来源）
/// - 云 → 暂无表（会话里存在的云凭据按 scope 自动命中），占位
/// - 秘密 → `analysis_credentials`（`keys_enc` 是唯一密文处）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegTab {
    Sources,
    Tables,
    Files,
    Cloud,
    Creds,
}

impl RegTab {
    pub fn index(self) -> usize {
        match self {
            Self::Sources => 0,
            Self::Tables => 1,
            Self::Files => 2,
            Self::Cloud => 3,
            Self::Creds => 4,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Tables,
            2 => Self::Files,
            3 => Self::Cloud,
            4 => Self::Creds,
            _ => Self::Sources,
        }
    }
}

/// 源的一行 + 它的显示状态（渲染层只读这个）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRowView {
    pub row: AttachSourceRow,
    pub state: RowState,
    /// 现状表里这一行当前是不是挂着（`false` = 没挂 / 从没挂过）。
    pub mounted: bool,
    /// 引用的凭据显示名（`None` = 不挂凭据）。
    pub cred_label: Option<String>,
}

/// 凭据的一行 + 引用数（= 有多少条源挂在它上面）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredRowView {
    pub cred: CredentialRow,
    pub refs: usize,
    /// 缺哪些必填身份键（未知类型 `None`）。
    pub missing: Option<Vec<String>>,
}

/// 表源的一行 + "此刻在不在库里"。
///
/// 在不在只由 DuckDB 判（`duckdb_tables()` 里 `memory.rds_tmp` 有没有这个名字），
/// 不看记录自己的字段——实例重启后记录还在、表没了，就是这一行的常态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRowView {
    pub row: TableSourceRow,
    pub mounted: bool,
}

/// 两 tab 的界面状态。
#[derive(Debug, Clone)]
pub struct RegistryModel {
    pub tab: RegTab,
    rows: Vec<AttachSourceRow>,
    files: Vec<FileSourceRow>,
    creds: Vec<CredentialRow>,
    /// 表源登记（`analysis_table_sources` 一行一条），按库里的顺序
    tables: Vec<TableSourceRow>,
    /// 此刻 `memory.rds_tmp` 里真有这些名字（宿主导入，模型不自查 DuckDB）
    table_present: std::collections::HashSet<String>,
    states: HashMap<String, MountStateRow>,
    /// 消息区（下面的"消息显示区"不是一条小横条：保留最近 200 条，倒序显示）。
    pub messages: Vec<String>,
    /// 落库失败 / 校验失败时给界面的一次性提示（渲染后由调用方清）。
    pub notice: Option<String>,
}

impl Default for RegistryModel {
    fn default() -> Self {
        Self::new()
    }
}

impl RegistryModel {
    pub fn new() -> Self {
        Self {
            tab: RegTab::Sources,
            rows: Vec::new(),
            files: Vec::new(),
            creds: Vec::new(),
            tables: Vec::new(),
            table_present: std::collections::HashSet::new(),
            states: HashMap::new(),
            messages: Vec::new(),
            notice: None,
        }
    }

    pub fn load(
        &mut self,
        rows: Vec<AttachSourceRow>,
        files: Vec<FileSourceRow>,
        creds: Vec<CredentialRow>,
        states: Vec<MountStateRow>,
    ) {
        self.rows = rows;
        self.files = files;
        self.creds = creds;
        self.states = states
            .into_iter()
            .map(|state| (state.owner_id.clone(), state))
            .collect();
    }

    pub fn set_tab(&mut self, tab: RegTab) {
        self.tab = tab;
    }

    pub fn note(&mut self, message: impl Into<String>) {
        self.messages.push(message.into());
        if self.messages.len() > 200 {
            self.messages.remove(0);
        }
    }

    pub fn rows(&self) -> &[AttachSourceRow] {
        &self.rows
    }

    /// 表源登记（宿主 `load` 时灌进来，模型不碰 DuckDB）。
    pub fn set_tables(
        &mut self,
        tables: Vec<TableSourceRow>,
        present: std::collections::HashSet<String>,
    ) {
        self.tables = tables;
        self.table_present = present;
    }

    pub fn tables(&self) -> &[TableSourceRow] {
        &self.tables
    }

    /// 表 tab 的渲染数据。
    pub fn table_views(&self) -> Vec<TableRowView> {
        self.tables
            .iter()
            .map(|row| TableRowView {
                row: row.clone(),
                mounted: self.table_present.contains(&row.table_name),
            })
            .collect()
    }

    pub fn creds(&self) -> &[CredentialRow] {
        &self.creds
    }

    pub fn cred(&self, id: &str) -> Option<&CredentialRow> {
        self.creds.iter().find(|cred| cred.id == id)
    }

    /// 源 tab 的渲染数据（顺序 = 库里的顺序）。
    pub fn source_views(&self) -> Vec<SourceRowView> {
        self.rows
            .iter()
            .map(|row| {
                let cred = row.cred_id.as_deref().and_then(|id| self.cred(id));
                let taken: Vec<String> = self
                    .rows
                    .iter()
                    .filter(|other| other.id != row.id)
                    .map(|other| other.alias.clone())
                    .collect();
                SourceRowView {
                    row: row.clone(),
                    state: judge(row, cred, self.states.get(&row.id), &taken),
                    mounted: self
                        .states
                        .get(&row.id)
                        .map(|state| state.mounted)
                        .unwrap_or(false),
                    cred_label: cred.map(|cred| cred.display_name.clone()),
                }
            })
            .collect()
    }

    /// 凭据 tab 的渲染数据。
    pub fn cred_views(&self) -> Vec<CredRowView> {
        self.creds
            .iter()
            .map(|cred| {
                let refs = self.cred_refs(&cred.id);
                let missing = secret_profile::missing_required(&cred.secret_type, &BTreeMap::new());
                CredRowView {
                    cred: cred.clone(),
                    refs,
                    missing,
                }
            })
            .collect()
    }

    /// 多少条源挂着这个凭据（云凭据恒 0：不进引用关系）。
    pub fn cred_refs(&self, cred_id: &str) -> usize {
        self.rows
            .iter()
            .filter(|row| row.cred_id.as_deref() == Some(cred_id))
            .count()
    }

    /// 新增 / 修改一条源（`row.id` 已存在 = 改）。返回给界面的一句话。
    pub fn put_source(&mut self, mut row: AttachSourceRow) -> Result<&'static str, String> {
        let alias = row.alias.trim().to_string();
        validate_alias(&alias)?;
        if !DATA_TYPES.contains(&row.data_type.as_str()) {
            return Err(format!("类型只能是 {}", DATA_TYPES.join(" / ")));
        }
        if !CONN_KINDS.contains(&row.conn_kind.as_str()) {
            return Err(format!("接入形态只能是 {}", CONN_KINDS.join(" / ")));
        }
        if self
            .rows
            .iter()
            .any(|other| other.id != row.id && other.alias == alias)
        {
            return Err(format!("别名 {alias} 已被别的源占用"));
        }
        if let Some(cred_id) = row.cred_id.as_deref() {
            if self.cred(cred_id).is_none() {
                return Err("选中的凭据不存在（可能刚被删）".to_string());
            }
            if row.conn_kind == "dbfile" {
                return Err("库文件源不用凭据".to_string());
            }
        }
        row.alias = alias;
        match self.rows.iter_mut().find(|other| other.id == row.id) {
            Some(existing) => {
                *existing = row;
                Ok("源已更新（改动会标「需重挂」）")
            }
            None => {
                self.rows.push(row);
                Ok("源已登记")
            }
        }
    }

    pub fn delete_source(&mut self, id: &str) {
        self.rows.retain(|row| row.id != id);
        self.states.remove(id);
    }

    // ───────────────────────── 文件源（`analysis_file_sources`） ─────────────────────────

    pub fn files(&self) -> &[FileSourceRow] {
        &self.files
    }

    pub fn file(&self, id: &str) -> Option<&FileSourceRow> {
        self.files.iter().find(|row| row.id == id)
    }

    /// 新增 / 修改一条文件源登记。`row.id` 已存在 = 改（改的是同一行，schema 不允许换）。
    pub fn put_file(&mut self, row: FileSourceRow) -> Result<&'static str, String> {
        let name = row.display_name.trim().to_string();
        if name.is_empty() {
            return Err("源名不能为空".to_string());
        }
        let schema = row.schema_name.trim().to_ascii_lowercase();
        if schema.is_empty() {
            return Err("schema 不能为空".to_string());
        }
        // schema 是 SQL 标识符：与 ATTACH 别名同一套规则（ASCII + 下划线，非保留字）
        validate_alias(&schema)?;
        if engine::persistence::analysis_file_sources::is_builtin_schema(&schema) {
            // 内置源（project / global）不走这里：它们由会话自带，不能新建
            return Err(format!("{schema} 是内置 schema，不能新建文件源"));
        }
        if self
            .files
            .iter()
            .any(|other| other.id != row.id && other.display_name == name)
        {
            return Err(format!("源名 {name} 已被别的文件源占用"));
        }
        if self
            .files
            .iter()
            .any(|other| other.id != row.id && other.schema_name.eq_ignore_ascii_case(&schema))
        {
            return Err(format!("schema {schema} 已被占用"));
        }
        let mut row = row;
        row.display_name = name;
        row.schema_name = schema;
        match self.files.iter_mut().find(|other| other.id == row.id) {
            Some(existing) => {
                *existing = row;
                Ok("文件源已更新（改动要重挂/重建才生效）")
            }
            None => {
                self.files.push(row);
                Ok("文件源已登记")
            }
        }
    }

    pub fn delete_file(&mut self, id: &str) {
        self.files.retain(|row| row.id != id);
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            row.enabled = enabled;
        }
    }

    /// 新增 / 修改一条凭据。`fields` 是解好的身份键（口令等），校验后由调用方加密落库。
    pub fn put_cred(
        &mut self,
        cred: CredentialRow,
        fields: &BTreeMap<String, String>,
    ) -> Result<&'static str, String> {
        let name = cred.display_name.trim().to_string();
        if name.is_empty() {
            return Err("凭据名不能为空".to_string());
        }
        if self
            .creds
            .iter()
            .any(|other| other.id != cred.id && other.display_name.eq_ignore_ascii_case(&name))
        {
            return Err(format!("凭据名 {name} 已有，换一个"));
        }
        if cred.secret_type.trim().is_empty() {
            return Err("请选择凭据类型".to_string());
        }
        let is_cloud = secret_profile::is_cloud(&cred.secret_type);
        let scope = cred.scope.as_deref().unwrap_or("").trim().to_string();
        if is_cloud && scope.is_empty() {
            return Err("云凭据必须写生效范围（scope，例如 s3://lake/）".to_string());
        }
        if fields.values().all(|value| value.trim().is_empty()) {
            return Err("凭据内容不能全空".to_string());
        }
        secret_profile::validate_fields(&cred.secret_type, fields)?;
        let mut cred = cred;
        cred.display_name = name.to_string();
        if !is_cloud && scope.is_empty() {
            // 数据库凭据的 scope 由引擎按 secret 名命中，不写前缀
            cred.scope = None;
        }
        match self.creds.iter_mut().find(|other| other.id == cred.id) {
            Some(existing) => {
                *existing = cred;
                Ok("凭据已更新（引用它的源会标「需重挂」）")
            }
            None => {
                self.creds.push(cred);
                Ok("凭据已保存")
            }
        }
    }

    /// 删凭据：被引用则拒（给引用数）；云凭据没有引用，直接删。
    pub fn delete_cred(&mut self, id: &str) -> Result<(), String> {
        let refs = self.cred_refs(id);
        if refs > 0 {
            return Err(format!("被 {refs} 个源引用，先改那些源或换凭据"));
        }
        let Some(cred) = self.cred(id) else {
            return Err("凭据不存在".to_string());
        };
        // 云凭据删掉后，后续云路径读取会"缺云凭据"——这里只提示，不拦
        if cred.is_cloud() {
            self.note(format!(
                "已删云凭据「{}」：后续 {} 路径读取会报缺云凭据",
                cred.display_name,
                cred.scope.clone().unwrap_or_default()
            ));
        }
        self.creds.retain(|other| other.id != id);
        Ok(())
    }

    /// 渲染层用的掩码键值（口令 / secret / token 一律 `***`）。
    pub fn masked_pairs(&self, cred_id: &str) -> Vec<(String, String)> {
        // 只有在"编辑"弹窗里才解密码文；列表页只显示键名 + 掩码，
        // 由调用方把解好的键名塞进来（这里默认只列类型档案的必填项）。
        let Some(cred) = self.cred(cred_id) else {
            return Vec::new();
        };
        let Some(profile) = secret_profile::profile(&cred.secret_type) else {
            return Vec::new();
        };
        profile
            .required
            .iter()
            .map(|key| {
                let shown = if secret_profile::mask_key(key) {
                    "***".to_string()
                } else {
                    String::new()
                };
                ((*key).to_string(), shown)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::persistence::analysis_table_sources::TableSourceKind;
    use engine::persistence::mount_state::OwnerKind;

    fn cred(id: &str, name: &str, kind: &str, scope: Option<&str>) -> CredentialRow {
        CredentialRow {
            id: id.to_string(),
            display_name: name.to_string(),
            secret_type: kind.to_string(),
            scope: scope.map(str::to_string),
            keys_enc: String::new(),
            note: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            last_used_at: None,
        }
    }

    fn source(id: &str, alias: &str) -> AttachSourceRow {
        let mut row = AttachSourceRow::draft(id, alias);
        row.data_type = "postgres".to_string();
        row.conn_kind = "conn".to_string();
        row.attach_before = "host=h dbname=ops".to_string();
        row
    }

    fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    /// postgres 档案的完整必填项（host / port / user / password / database）。
    fn pg_fields() -> BTreeMap<String, String> {
        fields(&[
            ("host", "h"),
            ("port", "5432"),
            ("user", "u"),
            ("password", "p"),
            ("database", "ops"),
        ])
    }

    /// s3 档案的完整必填项（key_id / secret / region）。
    fn s3_fields() -> BTreeMap<String, String> {
        fields(&[("key_id", "k"), ("secret", "s"), ("region", "us-east-1")])
    }

    #[test]
    fn two_tabs_hold_their_own_rows() {
        let mut model = RegistryModel::new();
        model.load(
            vec![source("src_1", "shop")],
            Vec::new(),
            vec![cred("cred_1", "商城", "postgres", None)],
            vec![],
        );
        assert_eq!(model.tab, RegTab::Sources);
        assert_eq!(model.source_views().len(), 1);
        assert_eq!(model.cred_views().len(), 1);
        model.set_tab(RegTab::Creds);
        assert_eq!(model.tab.index(), 4);
        assert_eq!(RegTab::from_index(1), RegTab::Tables);
        assert_eq!(RegTab::from_index(2), RegTab::Files);
        assert_eq!(RegTab::from_index(3), RegTab::Cloud);
        assert_eq!(RegTab::from_index(4), RegTab::Creds);
    }

    /// 表 tab：一条记录一行，"在不在"只由宿主灌进来的 `present` 判（模型不碰 DuckDB）。
    #[test]
    fn table_tab_marks_present_only_what_the_host_saw() {
        let mut model = RegistryModel::new();
        model.set_tab(RegTab::Tables);
        let loaded =
            TableSourceRow::new("tmp_q_在", "订单明细", TableSourceKind::Result, "SELECT 1");
        let mut missing = TableSourceRow::new(
            "tmp_l_orders",
            "",
            TableSourceKind::Load,
            "SELECT * FROM shop.orders",
        );
        missing.last_error = Some("源没挂上".to_string());
        let present: std::collections::HashSet<String> =
            ["tmp_q_在".to_string()].into_iter().collect();
        model.set_tables(vec![loaded, missing], present);

        let views = model.table_views();
        assert_eq!(views.len(), 2);
        assert!(views[0].mounted, "库里有的那张是亮的");
        assert_eq!(views[0].row.comment, "订单明细");
        assert!(!views[1].mounted, "库表不在就是未加载，不管记录写过什么");
        assert_eq!(views[1].row.last_error.as_deref(), Some("源没挂上"));
    }

    #[test]
    fn source_cells_are_validated_once_and_reported() {
        let mut model = RegistryModel::new();
        assert!(model.put_source(source("src_1", "shop")).is_ok());
        // 撞名
        let mut dup = source("src_2", "shop");
        dup.id = "src_2".to_string();
        assert!(model.put_source(dup).is_err(), "别名重复要拦");
        // 保留字
        assert!(model.put_source(source("src_3", "order")).is_err());
        // 缺类型
        let mut bad = source("src_4", "other");
        bad.data_type = "mssql".to_string();
        assert!(model.put_source(bad).is_err());
        // 库文件挂凭据
        model
            .put_cred(cred("cred_1", "商城", "postgres", None), &pg_fields())
            .unwrap();
        let mut file = source("src_5", "lake");
        file.data_type = "duckdb".to_string();
        file.conn_kind = "dbfile".to_string();
        file.attach_before = "D:/lake.duckdb".to_string();
        file.cred_id = Some("cred_1".to_string());
        assert!(model.put_source(file).is_err(), "库文件挂凭据要被拒");
    }

    #[test]
    fn editing_a_row_keeps_count_and_marks_need_remark() {
        let mut model = RegistryModel::new();
        model.put_source(source("src_1", "shop")).unwrap();
        let mut state = MountStateRow::empty(OwnerKind::Attach, "src_1");
        state.mounted = true;
        state.fingerprint = Some("old".to_string());
        model.load(
            model.rows().to_vec(),
            Vec::new(),
            model.creds().to_vec(),
            vec![state],
        );
        let view = &model.source_views()[0];
        assert_eq!(view.state, RowState::NeedRemark, "指纹对不上 = 需重挂");

        let mut edited = source("src_1", "shop2");
        edited.attach_before = "host=h2 dbname=ops".to_string();
        model.put_source(edited).unwrap();
        assert_eq!(model.rows().len(), 1, "改的是同一行");
        assert_eq!(model.source_views()[0].row.alias, "shop2");
    }

    #[test]
    fn disabling_is_a_state_not_a_delete() {
        let mut model = RegistryModel::new();
        model.put_source(source("src_1", "shop")).unwrap();
        model.set_enabled("src_1", false);
        assert_eq!(model.source_views()[0].state, RowState::Disabled);
        assert_eq!(model.rows().len(), 1, "停用不等于删除");
    }

    /// 文件源 tab：一行 = `analysis_file_sources` 一行；schema 是 SQL 标识符，
    /// 内置 `project` / `global` 不许新建，重名按各自唯一键拦。
    #[test]
    fn file_rows_validate_schema_and_name() {
        let mut model = RegistryModel::new();
        let mut row = FileSourceRow::new("销售 2024", "src_sales", vec![r"D:\data".into()], "{}");
        assert!(model.put_file(row.clone()).is_ok());
        assert_eq!(model.files().len(), 1);

        // 重名 / 重 schema
        let mut dup_name = FileSourceRow::new("销售 2024", "src_other", Vec::new(), "{}");
        dup_name.id = "f2".to_string();
        assert!(model.put_file(dup_name).is_err());
        let mut dup_schema = FileSourceRow::new("别的名字", "src_sales", Vec::new(), "{}");
        dup_schema.id = "f3".to_string();
        assert!(model.put_file(dup_schema).is_err());

        // 内置 schema 不走这张表的新建
        let builtin = FileSourceRow::new("项目文件", "project", Vec::new(), "{}");
        assert!(model.put_file(builtin).is_err());

        // 非法标识符
        let bad = FileSourceRow::new("坏 schema", "src sales", Vec::new(), "{}");
        assert!(model.put_file(bad).is_err());

        // 改的是同一行
        row.display_name = "销售 2024（新）".to_string();
        model.put_file(row).unwrap();
        assert_eq!(model.files().len(), 1);
        assert_eq!(model.files()[0].display_name, "销售 2024（新）");

        model.delete_file(&model.files()[0].id.clone());
        assert!(model.files().is_empty());
    }

    #[test]
    fn credential_delete_is_refused_while_referenced() {
        let mut model = RegistryModel::new();
        model
            .put_cred(cred("cred_1", "商城", "postgres", None), &pg_fields())
            .unwrap();
        let mut row = source("src_1", "shop");
        row.cred_id = Some("cred_1".to_string());
        model.put_source(row).unwrap();
        let err = model.delete_cred("cred_1").unwrap_err();
        assert!(err.contains("被 1 个源引用"), "错误里要有引用数：{err}");
        // 解除引用后可删
        let mut row = model.rows()[0].clone();
        row.cred_id = None;
        model.put_source(row).unwrap();
        model.delete_cred("cred_1").unwrap();
        assert!(model.creds().is_empty());
    }

    #[test]
    fn cloud_credential_needs_scope_and_never_gets_referenced() {
        let mut model = RegistryModel::new();
        assert!(
            model
                .put_cred(cred("cred_s3", "S3", "s3", None), &s3_fields())
                .is_err(),
            "云凭据缺 scope 要拦"
        );
        model
            .put_cred(
                cred("cred_s3", "S3", "s3", Some("s3://lake/")),
                &s3_fields(),
            )
            .unwrap();
        assert_eq!(model.cred_refs("cred_s3"), 0, "云凭据不进引用关系");
        model.delete_cred("cred_s3").unwrap();
        // 删除后留一条提示（消息区不是小横条，能看见这句）
        assert!(model.messages.iter().any(|m| m.contains("缺云凭据")));
    }

    #[test]
    fn credential_fields_follow_the_profile() {
        let mut model = RegistryModel::new();
        let err = model
            .put_cred(
                cred("cred_1", "商城", "postgres", None),
                &fields(&[("host", "h")]),
            )
            .unwrap_err();
        assert!(err.contains("缺"), "缺 user / password 要说清：{err}");
        // 全空一律拒（未知档案也兜得住）
        assert!(
            model
                .put_cred(
                    cred("cred_x", "自定", "mycorp", Some("https://x/")),
                    &fields(&[])
                )
                .is_err()
        );
        // 未知类型没有必填项：给一点内容就过（未知类型按云类处理，scope 必填）
        model
            .put_cred(
                cred("cred_x", "自定", "mycorp", Some("https://x/")),
                &fields(&[("k", "v")]),
            )
            .unwrap();
    }

    #[test]
    fn duplicate_credential_name_is_refused_case_insensitively() {
        let mut model = RegistryModel::new();
        model
            .put_cred(cred("cred_1", "Shop", "postgres", None), &pg_fields())
            .unwrap();
        assert!(
            model
                .put_cred(cred("cred_2", "shop", "postgres", None), &pg_fields())
                .is_err()
        );
    }

    #[test]
    fn messages_keep_the_latest_two_hundred() {
        let mut model = RegistryModel::new();
        for index in 0..250 {
            model.note(format!("第 {index} 条"));
        }
        assert_eq!(model.messages.len(), 200);
        assert!(model.messages.last().unwrap().contains("249"));
    }
}
