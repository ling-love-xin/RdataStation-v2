// ==================== 出口/辅助方法 ====================

use super::*;
use crate::mock_view::job::{ExportItem, ScratchpadItem};

/// 工作集直接落库时的目标 schema（分析库里的一切 mock 表默认进这里）。
///
/// 由分析库初始化时建好（`crates/store/migrations/project_analysis/003_mock_schema.sql`），
/// 所以落库不必自己 `CREATE SCHEMA`；场景落库才按场景名另建 schema。
pub(crate) const LAND_SCHEMA: &str = "mock";

impl MockPanel {
    /// 出口：落库到分析库 **`mock` schema** 的新表（后台任务：大行数落库同样会阻塞界面）。
    ///
    /// 撞名时不替用户决定：返回 [`LandPick`] 交给调用方开确认框，
    /// 由用户选「覆盖」或自己填新表名（**没有追加**——行数由参数决定，追加没有语义）。
    pub(crate) fn persist_table(&mut self, cx: &mut Context<Self>) -> Option<LandPick> {
        let Some(info) = self.gen_info().cloned() else {
            self.fail("请先生成（预览确认后再落库）", cx);
            return None;
        };
        self.land_batch(
            vec![LandItem {
                schema: LAND_SCHEMA.to_string(),
                info,
                mode: LandMode::Create,
            }],
            cx,
        )
    }

    /// 落库的统一入口：先查撞名，干净就直接起任务，撞名就把现场交回调用方。
    ///
    /// 三条前置判据（只读 / 有项目 / 有结果）分别由各入口先挡住；
    /// 这里只兜「只读 + 没有分析库」这两条项目级条件。
    pub(crate) fn land_batch(
        &mut self,
        items: Vec<LandItem>,
        cx: &mut Context<Self>,
    ) -> Option<LandPick> {
        if self.host.read_only() {
            self.fail("只读模式：不允许写入项目分析库", cx);
            return None;
        }
        if self.host.project_root().is_none() {
            self.fail("没打开项目：分析库不在，落库无处可落", cx);
            return None;
        }
        let conflicts = self.land_conflicts(&items);
        if !conflicts.is_empty() {
            return Some(LandPick::new(items, conflicts));
        }
        self.start_job(MockJobKind::PersistBatch(items), cx);
        None
    }

    /// 撞名探测：把整批按 schema 分组，一个 schema 问一次宿主（每问一次都开一次分析库）。
    fn land_conflicts(&self, items: &[LandItem]) -> Vec<LandConflict> {
        let mut by_schema: HashMap<&str, Vec<String>> = HashMap::new();
        for item in items {
            by_schema
                .entry(item.schema.as_str())
                .or_default()
                .push(item.info.table_name.clone());
        }
        let existing: HashMap<&str, Vec<String>> = by_schema
            .iter()
            .map(|(schema, names)| (*schema, self.host.conflicting_tables(schema, names)))
            .collect();
        items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                existing
                    .get(item.schema.as_str())
                    .is_some_and(|hit| hit.iter().any(|name| name == &item.info.table_name))
            })
            .map(|(index, item)| LandConflict {
                index,
                schema: item.schema.clone(),
                original: item.info.table_name.clone(),
            })
            .collect()
    }

    /// 确认框点「确定」：把用户的选择落回 `items`（改名 / 覆盖），再走同一条起任务路径。
    ///
    /// 名字在这里**再校验一次**：输入框允许中途清空，空名与批内重名都不能提交，
    /// 被挡下时把原因写进 `LandPick::error` 让对话框显示红字（返回 `false`，对话框不关）。
    pub(crate) fn confirm_land(&mut self, cx: &mut Context<Self>) -> bool {
        let slot = self.land_pick.clone();
        let borrow = slot.borrow();
        let Some(land) = borrow.as_ref() else {
            return true;
        };
        let replace = land.replace.borrow().clone();
        let mut items = land.items.clone();
        for (slot, conflict) in land.conflicts.iter().enumerate() {
            let index = conflict.index;
            if replace.get(slot).copied().unwrap_or(false) {
                items[index].mode = LandMode::Replace;
                continue;
            }
            let typed = land
                .inputs
                .borrow()
                .get(slot)
                .and_then(|input| input.as_ref())
                .map(|input| input.read(cx).value().to_string())
                .unwrap_or_default();
            let name = match validate_table_name(&typed) {
                Ok(name) => name,
                Err(reason) => {
                    *land.error.borrow_mut() = Some(format!("{}：{reason}", conflict.original));
                    cx.notify();
                    return false;
                }
            };
            // 批内重名同样要挡：两张表落到同一个 schema 的同一个名字会互相覆盖
            let schema = items[index].schema.clone();
            if items.iter().enumerate().any(|(other_index, other)| {
                other_index != index && other.schema == schema && other.info.table_name == name
            }) {
                *land.error.borrow_mut() =
                    Some(format!("{}：批里已有同名表 {name}", conflict.original));
                cx.notify();
                return false;
            }
            items[index].info.table_name = name;
        }
        *land.error.borrow_mut() = None;
        drop(borrow);
        *slot.borrow_mut() = None;
        self.start_job(MockJobKind::PersistBatch(items), cx);
        true
    }

    /// 出口：导出文件（调用方已选好路径；后台任务）。
    pub fn export_file(&mut self, format: &MockExportFormat, path: String, cx: &mut Context<Self>) {
        let Some(info) = self.gen_info().cloned() else {
            self.fail("请先生成（预览确认后再导出）", cx);
            return;
        };
        if self.host.read_only() {
            self.fail("只读模式：不允许写出文件", cx);
            return;
        }
        self.start_job(
            MockJobKind::Export {
                info,
                format: format.clone(),
                path,
            },
            cx,
        );
    }

    /// 出口：保存到草稿箱（`{项目}/mock/`；后台任务）。
    pub fn save_scratchpad(&mut self, format: &MockExportFormat, cx: &mut Context<Self>) {
        let Some(info) = self.gen_info().cloned() else {
            self.fail("请先生成（预览确认后再保存）", cx);
            return;
        };
        if self.host.read_only() {
            self.fail("只读模式：不允许写出文件", cx);
            return;
        }
        self.start_job(
            MockJobKind::Scratchpad {
                info,
                format: format.clone(),
            },
            cx,
        );
    }

    /// 从输入框同步目标表名 / 行数 / 种子（生成与出口前调用）。
    pub(crate) fn sync_inputs(&mut self, cx: &App) -> Result<(), String> {
        let Some(id) = self.config_id() else {
            return Ok(());
        };
        let inputs = self.config_inputs.get(&id);
        let name = inputs.map(|inputs| inputs.table.read(cx).value().to_string());
        let rows = inputs.map(|inputs| inputs.rows.read(cx).value().to_string());
        let seed = inputs.map(|inputs| inputs.seed.read(cx).value().to_string());
        match name {
            Some(value) => {
                let new = validate_table_name(&value)?;
                let old = self.draft().table_name.clone();
                self.draft_mut().table_name = new.clone();
                // 引用按表名存：改名要跟着改，否则关系静默断掉
                self.retarget_references(&old, &new);
            }
            None => {
                let current = self.draft().table_name.clone();
                self.draft_mut().table_name = validate_table_name(&current)?;
            }
        }
        if let Some(value) = rows {
            self.draft_mut().options.rows = parse_rows(&value)?;
        }
        if let Some(value) = seed {
            self.draft_mut().options.seed = parse_seed(&value)?;
        }
        Ok(())
    }

    pub(crate) fn succeed(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = None;
        self.outcome = Some(message);
        self.host.notify(cx);
        cx.notify();
    }

    /// 落库 / 草稿箱能不能用：**有结果 + 非只读 + 已打开项目**。
    ///
    /// 这两类出口都要写进项目（分析库 / `{项目}/mock/`），没项目就无处可写，
    /// 所以未打开项目时按钮直接不可点，而不是点了再弹一句拒绝。
    pub fn sinks_ready(&self) -> bool {
        self.has_result() && !self.host.read_only() && self.host.project_root().is_some()
    }

    /// 导出（另存为）能不能用：**有结果 + 非只读**。
    ///
    /// 与 [`MockPanel::sinks_ready`] 分开的唯一原因：导出选的是用户磁盘上的任意路径，
    /// 跟项目开没开没有关系——绑在 `project_root` 上会让「没开项目就导不出」。
    pub fn export_ready(&self) -> bool {
        self.has_result() && !self.host.read_only()
    }

    pub(crate) fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.outcome = None;
        self.error = Some(message.into());
        cx.notify();
    }

    /// 生成结果是否就绪（出口按钮是否可用）
    pub(crate) fn has_result(&self) -> bool {
        self.gen_info().is_some()
    }

    /// 「另存为」的默认文件名：取**当前结果表**的名字（场景模板下与表配置无关）。
    ///
    /// 没结果时回退到表配置的目标表名：按钮在无结果时本来就点不开（`has_result` 拦着），
    /// 这里只保证函数本身不会给出空名字。
    pub(crate) fn export_file_name(&self, format: &MockExportFormat) -> String {
        let table = self
            .gen_info()
            .map(|info| info.table_name.clone())
            .unwrap_or_else(|| self.draft().table_name.clone());
        mock_file_name(&table, format)
    }

    /// 测试用：直接写行数输入框（校验失败路径：非法行数止于视图，不触宿主）。
    #[cfg(test)]
    pub(crate) fn set_rows_input(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = self.rows_input().cloned() {
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
    }

    // ==================== 渲染：配置面板 ====================

    /// 目标表名 + 行数 / 种子 / 语言。
    /// 进行中任务的进度归属（`None` = 空闲）。
    pub fn job_row_scope(&self) -> Option<JobRowScope> {
        let job = self.job.as_ref()?;
        Some(if job.kind.by_table() {
            JobRowScope::Collection
        } else {
            JobRowScope::Single
        })
    }

    /// 这张表引用的**出边关系**（清单里挂在它那一行下面的 `↳` 子行）。
    ///
    /// 真身在列上的 `dependency`；这里用生成时的关系快照（`last_relations`）——
    /// 用户可能已经退出场景态，也可能改过工作副本。
    pub fn outgoing_relations(&self, table: &str) -> Vec<ScenarioRelation> {
        self.last_relations
            .iter()
            .filter(|relation| relation.child_table == table)
            .cloned()
            .collect()
    }

    /// 清单行的状态点（生成状态优先，其次是落库状态）：
    /// 生成的是临时的，落库的才是项目库里的——两者不是一回事。
    pub fn table_status(&self, table: &str) -> TableStatus {
        let has_run = self
            .table_by_name(table)
            .map(|entry| entry.run.is_some())
            .unwrap_or(false);
        if let Some(job) = self.job.as_ref() {
            // 只有生成类才叫「生成中」：出口类（写入 / 导出）只动已有结果，不改生成状态
            if !job.kind.by_table() && job.progress.phase.is_quantified() {
                let target = self
                    .gen_info()
                    .map(|info| info.table_name.as_str())
                    .unwrap_or(self.draft().table_name.as_str());
                if target == table {
                    return TableStatus::Generating;
                }
            }
        }
        if has_run {
            // 悬空引用优先于「落了没」：它指的是可行动的事实（父表还没落，值会悬空），
            // 而「已落库」只说明本表自己落了——落没落都不影响那句⚠还成不成立
            if self.table_references_unlanded(table) {
                return TableStatus::DanglingParent;
            }
            if self.landed_tables.iter().any(|landed| landed == table) {
                return TableStatus::Persisted;
            }
            return TableStatus::NotPersisted;
        }
        if self.error.is_some() && self.draft().table_name == table {
            return TableStatus::Failed;
        }
        TableStatus::Idle
    }

    /// 本会话落过库的表名（清单状态点 / 引用缺口提示 / 测试读它）。
    pub fn landed_tables(&self) -> &[String] {
        &self.landed_tables
    }

    /// 这张表引用的父表里，还有没落库的吗（`⚠ 引用的表未落库` 的数据来源）。
    ///
    /// 只看**本会话的**落库记录（`landed_tables`）：项目库里本来就有同名表不算它落过。
    pub fn table_references_unlanded(&self, table: &str) -> bool {
        self.outgoing_relations(table).iter().any(|relation| {
            !self
                .landed_tables
                .iter()
                .any(|landed| landed == &relation.parent_table)
        })
    }
}

impl MockPanel {
    /// 集合出口：把**多选的表**里已经生成的结果依次落进 `mock` schema（`PersistBatch`）。
    ///
    /// 只收已生成的那些：没生成的表没有结果，硬凑一个空表落库比跳过更糟。
    /// 撞名处理同单表：整批摊开给用户裁决（返回 [`LandPick`]）。
    pub(crate) fn persist_picked(&mut self, cx: &mut Context<Self>) -> Option<LandPick> {
        if self.picked_tables.is_empty() {
            self.fail("没有选中任何表：先在工作集里勾选，再批量落库", cx);
            return None;
        }
        let items: Vec<LandItem> = self
            .picked_tables
            .iter()
            .filter_map(|id| self.table(*id).and_then(|t| t.run.clone()))
            .map(|info| LandItem {
                schema: LAND_SCHEMA.to_string(),
                info,
                mode: LandMode::Create,
            })
            .collect();
        if items.is_empty() {
            self.fail("选中的表都还没生成：先逐张生成，再批量落库", cx);
            return None;
        }
        self.land_batch(items, cx)
    }

    /// 场景集合出口：每个选中的场景落进**以场景名命名的 schema**，再在里头建它自己的表。
    ///
    /// 场景名就是 schema 名（一对一，不允许另填）：这样「资产库里的场景」与「工作集里的场景」
    /// 永远同一个名字，不会出现两个场景争一个 schema。
    pub(crate) fn persist_picked_scenes(&mut self, cx: &mut Context<Self>) -> Option<LandPick> {
        if self.picked_scenes.is_empty() {
            self.fail("没有选中任何场景：先勾选场景，再批量落库", cx);
            return None;
        }
        let mut items: Vec<LandItem> = Vec::new();
        let mut empty: Vec<String> = Vec::new();
        for scene_id in self.picked_scenes.clone() {
            let Some((scene_name, scene_tables)) = self
                .scene(scene_id)
                .map(|scene| (scene.name.clone(), scene.tables.clone()))
            else {
                continue;
            };
            let mut landed = 0;
            for table_id in &scene_tables {
                let Some(info) = self.table(*table_id).and_then(|t| t.run.clone()) else {
                    continue;
                };
                items.push(LandItem {
                    schema: scene_name.clone(),
                    info,
                    mode: LandMode::Create,
                });
                landed += 1;
            }
            if landed == 0 {
                empty.push(scene_name);
            }
        }
        if items.is_empty() {
            self.fail("选中的场景里没有已生成的表：先生成再落库", cx);
            return None;
        }
        // 空场景不拦整批（其余场景照落），但「选了却没落」必须在回执里说清楚：
        // 攒到 `scene_skip_note`，由落库完成那一拍拼进文案（这里写 outcome 会被进行中文案盖掉）。
        self.scene_skip_note = if empty.is_empty() {
            None
        } else {
            Some(format!("{} 里没有已生成的表，已跳过", empty.join("、")))
        };
        let pick = self.land_batch(items, cx);
        if let Some(pick) = &pick {
            // 撞名弹框时说明也要出现在框里（红字位），否则用户只知道少落了几张
            if let Some(note) = self.scene_skip_note.take() {
                *pick.error.borrow_mut() = Some(note);
            }
        }
        pick
    }

    /// 集合出口：把多选的表的结果依次存草稿箱（CSV）。
    pub fn scratchpad_picked(&mut self, cx: &mut Context<Self>) {
        if self.picked_tables.is_empty() {
            self.fail("没有选中任何表：先在工作集里勾选，再批量存草稿箱", cx);
            return;
        }
        let infos: Vec<MockGenInfo> = self
            .picked_tables
            .iter()
            .filter_map(|id| self.table(*id).and_then(|t| t.run.clone()))
            .collect();
        if infos.is_empty() {
            self.fail("选中的表都还没生成：先逐张生成，再批量存草稿箱", cx);
            return;
        }
        if self.host.read_only() {
            self.fail("只读模式：不允许写出文件", cx);
            return;
        }
        self.start_job(
            MockJobKind::ScratchpadAll {
                items: infos
                    .into_iter()
                    .map(|info| ScratchpadItem {
                        info,
                        subdir: None,
                    })
                    .collect(),
                format: MockExportFormat::Csv,
            },
            cx,
        );
    }

    /// 集合出口：把**多选的场景**的结果存草稿箱（每个场景一个子目录：`mock/<场景名>/`）。
    ///
    /// 场景是容器，草稿箱里也照它分目录——否则一次存十张表，用户分不清哪几张是一套。
    pub fn scratchpad_picked_scenes(&mut self, cx: &mut Context<Self>) {
        if self.picked_scenes.is_empty() {
            self.fail("没有选中任何场景：先勾选场景，再批量存草稿箱", cx);
            return;
        }
        if self.host.read_only() {
            self.fail("只读模式：不允许写出文件", cx);
            return;
        }
        let mut items: Vec<ScratchpadItem> = Vec::new();
        for scene_id in self.picked_scenes.clone() {
            let Some(scene) = self.scene(scene_id) else {
                continue;
            };
            for table_id in &scene.tables {
                let Some(info) = self.table(*table_id).and_then(|t| t.run.clone()) else {
                    continue;
                };
                items.push(ScratchpadItem {
                    info,
                    subdir: Some(scene.name.clone()),
                });
            }
        }
        if items.is_empty() {
            self.fail("选中的场景里没有已生成的表：先生成再存草稿箱", cx);
            return;
        }
        self.start_job(
            MockJobKind::ScratchpadAll {
                items,
                format: MockExportFormat::Csv,
            },
            cx,
        );
    }

    /// 集合出口：工作集勾选的表 → **一次选目录**，每张一个文件（文件名 = 表名，不加前后缀）。
    pub fn export_picked_tables(&mut self, cx: &mut Context<Self>) {
        if self.picked_tables.is_empty() {
            self.fail("没有选中任何表：先在工作集里勾选，再批量导出", cx);
            return;
        }
        let infos: Vec<MockGenInfo> = self
            .picked_tables
            .iter()
            .filter_map(|id| self.table(*id).and_then(|t| t.run.clone()))
            .collect();
        if infos.is_empty() {
            self.fail("选中的表都还没生成：先逐张生成，再批量导出", cx);
            return;
        }
        self.export_groups(vec![(None, infos)], cx);
    }

    /// 集合出口：场景勾选 → 一次选目录，**每个场景一个子目录**（目录名 = 场景名）。
    pub fn export_picked_scenes(&mut self, cx: &mut Context<Self>) {
        if self.picked_scenes.is_empty() {
            self.fail("没有选中任何场景：先勾选场景，再批量导出", cx);
            return;
        }
        let mut groups: Vec<(Option<String>, Vec<MockGenInfo>)> = Vec::new();
        for scene_id in self.picked_scenes.clone() {
            let Some(scene) = self.scene(scene_id) else {
                continue;
            };
            let infos: Vec<MockGenInfo> = scene
                .tables
                .iter()
                .filter_map(|id| self.table(*id).and_then(|t| t.run.clone()))
                .collect();
            if !infos.is_empty() {
                groups.push((Some(scene.name.clone()), infos));
            }
        }
        if groups.is_empty() {
            self.fail("选中的场景里没有已生成的表：先生成再导出", cx);
            return;
        }
        self.export_groups(groups, cx);
    }

    /// 批量导出的共用装配：选一次目录 → 按组（工作集一组 / 每场景一组）拼路径 → 起任务。
    ///
    /// 目录里已有同名文件时**不覆盖**：落盘层（`export_file`）自己会追加 ` (2)`，
    /// 这里只负责给「目录 + 表名」这个基准路径。
    fn export_groups(
        &mut self,
        groups: Vec<(Option<String>, Vec<MockGenInfo>)>,
        cx: &mut Context<Self>,
    ) {
        if self.host.read_only() {
            self.fail("只读模式：不允许写出文件", cx);
            return;
        }
        if self.is_running() {
            self.fail("已有任务在进行中（请等它结束或先取消）", cx);
            return;
        }
        let Some(root) = self.host.pick_export_dir(&self.host.export_dir()) else {
            // 用户取消 & 宿主不支持，两者都给一句中性回执（不当错误）
            self.succeed("已取消导出（未选择目录）".to_string(), cx);
            return;
        };
        let format = MockExportFormat::Csv;
        let mut items: Vec<ExportItem> = Vec::new();
        for (subdir, infos) in groups {
            let dir = match &subdir {
                Some(name) => root.join(name),
                None => root.clone(),
            };
            if let Err(e) = std::fs::create_dir_all(&dir) {
                self.fail(format!("创建目录 {} 失败：{e}", dir.display()), cx);
                return;
            }
            for info in infos {
                let file = mock_file_name(&info.table_name, &format);
                items.push(ExportItem {
                    path: dir.join(file).to_string_lossy().to_string(),
                    info,
                });
            }
        }
        if items.is_empty() {
            self.fail("没有可导出的已生成结果", cx);
            return;
        }
        self.start_job(MockJobKind::ExportAll { items, format }, cx);
    }

    /// 集合出口：把**多选的场景**合成一次场景生成（`Scenario`）。
    ///
    /// 多个场景要先归一成一份模板：场景之间同名的表只生成一次（后者覆盖前者），
    /// 否则同一张临时表会被两个批次各建一次。场景为空就跳过并说明。
    pub fn generate_picked_scenes(&mut self, cx: &mut Context<Self>) {
        let scene_ids: Vec<u64> = self.picked_scenes.clone();
        let Some(template) = self.scene_template_of(&scene_ids) else {
            self.fail("选中的场景里没有表：先给场景加表再生成", cx);
            return;
        };
        self.start_job(MockJobKind::Scenario(Box::new(template)), cx);
    }

    /// 集合出口：把**工作集勾选的表**按「一套表」一次生成（与场景生成同一条任务路径）。
    ///
    /// 为什么要复用场景生成：多表之间可能挂着引用关系，逐张生成时父表可能还没数据；
    /// 场景模板那条路径本来就是「一次建多张临时表、按依赖顺序填」，勾几张表就是
    /// 一个临时场景（不落盘、不进场景集）。
    pub fn generate_picked_tables(&mut self, cx: &mut Context<Self>) {
        if self.picked_tables.is_empty() {
            self.fail("没有选中任何表：先在工作集里勾选，再批量生成", cx);
            return;
        }
        let picked = self.picked_tables.clone();
        let Some(template) = self.template_of_tables(&picked) else {
            self.fail("选中的表里没有可生成的配置", cx);
            return;
        };
        self.start_job(MockJobKind::Scenario(Box::new(template)), cx);
    }

    /// 由一组表 id 装配场景模板（工作集批量生成用；表本身不改动）。
    pub(crate) fn template_of_tables(&self, table_ids: &[u64]) -> Option<ScenarioTemplate> {
        let tables: Vec<&MockTable> = table_ids.iter().filter_map(|id| self.table(*id)).collect();
        let first = *tables.first()?;
        if tables.is_empty() {
            return None;
        }
        let tables: Vec<TemplateTable> = tables
            .iter()
            .map(|table| TemplateTable {
                name: table.config.table_name.clone(),
                row_count: table.config.options.rows,
                columns: table
                    .config
                    .columns
                    .iter()
                    .map(|column| column.def.clone())
                    .collect(),
                seed: table.config.options.seed,
                locale: Some(table.config.options.locale.clone()),
            })
            .collect();
        let locale = serde_json::to_value(&first.config.options.locale)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "ZH_CN".to_string());
        Some(ScenarioTemplate {
            id: "workset:picked".to_string(),
            name: tr("工作集").to_string(),
            description: String::new(),
            category: String::new(),
            locale,
            tables,
            seed: first.config.options.seed,
        })
    }

    /// 把若干场景归一成一份 `ScenarioTemplate`（同名表去重，后者覆盖前者）。
    ///
    /// `id` 只是任务显示用的名字，不指向任何持久化模板。
    pub(crate) fn scene_template_of(&self, scene_ids: &[u64]) -> Option<ScenarioTemplate> {
        let mut tables: Vec<u64> = Vec::new();
        for scene_id in scene_ids {
            let Some(scene) = self.scene(*scene_id) else {
                continue;
            };
            for id in &scene.tables {
                if !tables.contains(id) {
                    tables.push(*id);
                }
            }
        }
        if tables.is_empty() {
            return None;
        }
        let name = self
            .scene(scene_ids[0])
            .map(|scene| scene.name.clone())
            .unwrap_or_else(|| tr("场景").to_string());
        let locale = self
            .scene(scene_ids[0])
            .map(|scene| scene.locale.clone())
            .unwrap_or_default();
        let seed = self.scene(scene_ids[0]).and_then(|scene| scene.seed);
        let tables: Vec<TemplateTable> = tables
            .iter()
            .filter_map(|id| self.table(*id))
            .map(|table| TemplateTable {
                name: table.config.table_name.clone(),
                row_count: table.config.options.rows,
                columns: table
                    .config
                    .columns
                    .iter()
                    .map(|column| column.def.clone())
                    .collect(),
                seed: table.config.options.seed,
                locale: Some(table.config.options.locale.clone()),
            })
            .collect();
        Some(ScenarioTemplate {
            id: format!("workset:{}", name),
            name,
            description: String::new(),
            category: String::new(),
            // 与 ScenarioTemplate.locale 的既有读法一致（serde 名 ZH_CN…；rom_tag 也认小写）
            locale: serde_json::to_value(&locale)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_else(|| "ZH_CN".to_string()),
            tables,
            seed,
        })
    }
}