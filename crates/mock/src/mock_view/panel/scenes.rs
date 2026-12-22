//! 工作集与场景集的**状态**操作（表与场景的生命周期）。
//!
//! 边界：本文件只管「状态怎么变」。怎么画在 `panel/view/`，怎么生成在 `panel/jobs.rs`，
//! 怎么出口在 `panel/sinks.rs`。三层模型在这里落地：
//!
//! - **表**是最小单元，活在工作集里，不隶属任何场景；
//! - **场景**是容器（类比 schema），只持有「引用哪些表」；
//! - **关系**是子表列 `dependency` 上的派生视图，只在生成时算取值范围，落库不建外键。

use shared::i18n::tr;
use super::*;

impl MockPanel {
    // ==================== 工作集：表 ====================

    /// 保证场景集里有且只有一个默认场景（构造时调一次）。
    ///
    /// 「没有空场景」这个口径的落地：默认场景永远在，新设计的表默认就归它——
    /// 用户不必先想分组，等想分了再新建场景把表装进去。
    pub(crate) fn ensure_default_scene(&mut self) {
        if self.scenes.iter().any(|scene| scene.is_default) {
            return;
        }
        let id = self.next_scene_id;
        self.next_scene_id += 1;
        self.scenes.insert(
            0,
            MockScene {
                id,
                name: tr("默认").to_string(),
                tables: Vec::new(),
                is_default: true,
                seed: None,
                locale: Locale::default(),
                comment: String::new(),
            },
        );
    }

    /// 保证「当前表」有效：工作集空着就先建一张空表。
    pub(crate) fn ensure_current_table(&mut self) -> u64 {
        if let Some(id) = self.current {
            if self.table(id).is_some() {
                return id;
            }
        }
        if let Some(first) = self.tables.first().map(|t| t.id) {
            self.current = Some(first);
            return first;
        }
        let id = self.push_table(MockTableConfig::default());
        self.current = Some(id);
        id
    }

    /// 往工作集里放一张表（不切当前，调用方自己决定）。返回新表 id。
    fn push_table(&mut self, config: MockTableConfig) -> u64 {
        let id = self.next_table_id;
        self.next_table_id += 1;
        self.tables.push(MockTable {
            id,
            config,
            run: None,
            error: None,
        });
        id
    }

    /// 「＋ 表」：新建一张空表并切到它（表名 `mock_table_N`，序号递增不重名）。
    ///
    /// 加载完成前不受理：那一刻的 `tables` 还是空内存态，建出来的表会随全量对账把
    /// 库里的真数据删掉（见 `store` 模块文档）。
    pub(crate) fn new_table(&mut self, cx: &mut Context<Self>) -> u64 {
        if !self.workset_loaded {
            return self.current.unwrap_or_default();
        }
        let mut config = MockTableConfig::default();
        self.draft_seq += 1;
        config.table_name = self.free_table_name(&format!("mock_table_{}", self.draft_seq));
        let id = self.push_table(config);
        self.current = Some(id);
        self.outcome = None;
        self.error = None;
        cx.notify();
        id
    }

    /// 表改名后把**指向它的引用**改到新名字（`ColumnDef.dependency.ref_table` 存的是表名）。
    ///
    /// 不做这一步，改个名就把关系全部打断，用户要到生成前才看到「引用指向表 X（不在场景里）」，
    /// 而 X 其实就是他自己刚改过名的那张表。返回改了几条。
    pub(crate) fn retarget_references(&mut self, old: &str, new: &str) -> usize {
        if old == new || old.is_empty() {
            return 0;
        }
        let mut changed = 0;
        for table in &mut self.tables {
            for column in &mut table.config.columns {
                if let Some(dep) = column.def.dependency.as_mut() {
                    if dep.ref_table == old {
                        dep.ref_table = new.to_string();
                        changed += 1;
                    }
                }
            }
        }
        changed
    }

    /// 给一个表名找一个不撞的（`name`、`name_2`、`name_3`…）。
    pub(crate) fn free_table_name(&self, name: &str) -> String {
        let base = if name.trim().is_empty() {
            "table"
        } else {
            name.trim()
        };
        if self.table_by_name(base).is_none() {
            return base.to_string();
        }
        let mut n = 2;
        loop {
            let candidate = format!("{base}_{n}");
            if self.table_by_name(&candidate).is_none() {
                return candidate;
            }
            n += 1;
        }
    }

    /// 列 / 表名 / 行数变了：**这张表**上一次的生成结果失效。
    ///
    /// 临时表可能还在内存库里，但内容已经对不上这张表的定义了——留着它，
    /// 用户点「导出 / 落库」拿到的是一份与他眼前设计不一致的数据。
    pub(crate) fn invalidate_run(&mut self) {
        let Some(id) = self.current else {
            return;
        };
        self.invalidate_run_of(id);
    }

    /// 指定表的生成结果失效（表级；改语言这类不经输入框的改动直接点它）。
    pub(crate) fn invalidate_run_of(&mut self, id: u64) {
        if let Some(table) = self.table_mut(id) {
            table.run = None;
            table.error = None;
        }
    }

    /// 把一批生成结果按**表名**分派到工作集里对应的表上。
    ///
    /// 集合任务（场景 / 批量）回来的是「一堆表的结果」，每张表的结果归它自己——
    /// 表已经不在工作集里的结果直接丢弃（模板载入后又删掉了那张表）。
    pub(crate) fn apply_runs(&mut self, runs: Vec<MockGenInfo>) {
        for info in runs {
            let Some(id) = self.table_by_name(&info.table_name).map(|t| t.id) else {
                continue;
            };
            if let Some(table) = self.table_mut(id) {
                table.run = Some(info);
                table.error = None;
            }
        }
    }

    /// 单选一个场景作为**工作集作用域**（再点一次取消，回到「全部表」）。
    ///
    /// 只管「工作集现在看谁的表」，与批量出口的对象（[`Self::picked_scenes`]）无关：
    /// 想看 A 的表、同时把 B 落库，是合法组合。
    pub(crate) fn focus_scene(&mut self, id: u64) {
        if self.focused_scene == Some(id) {
            self.focused_scene = None;
        } else if self.scene(id).is_some() {
            self.focused_scene = Some(id);
        }
    }

    /// 勾选 / 取消勾选一个场景（段头批量出口的作用对象）。
    pub(crate) fn toggle_pick_scene(&mut self, id: u64) {
        if let Some(pos) = self.picked_scenes.iter().position(|s| *s == id) {
            self.picked_scenes.remove(pos);
        } else if self.scene(id).is_some() {
            self.picked_scenes.push(id);
        }
    }

    /// 勾选 / 取消勾选一张表（集合出口的数据来源）。
    pub(crate) fn toggle_pick_table(&mut self, id: u64) {
        if let Some(pos) = self.picked_tables.iter().position(|t| *t == id) {
            self.picked_tables.remove(pos);
        } else if self.table(id).is_some() {
            self.picked_tables.push(id);
        }
    }

    /// 删一张表：同时从**所有场景**的引用里摘掉（场景是容器，表没了那条引用也就没了），
    /// 并清掉**别的表上指向它**的列引用——表都没了，留着引用只会变成生成前的报错。
    pub(crate) fn delete_table(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(pos) = self.tables.iter().position(|t| t.id == id) else {
            return;
        };
        let removed_name = self.tables[pos].config.table_name.clone();
        self.tables.remove(pos);
        for scene in self.scenes.iter_mut() {
            scene.tables.retain(|t| *t != id);
        }
        self.picked_tables.retain(|t| *t != id);
        self.config_inputs.remove(&id);
        self.column_filters.remove(&id);
        // 入边：别的表上 `ref_table` 指向被删表的列，引用整条去掉（不是改名，那头已经没有表了）
        for table in &mut self.tables {
            for column in &mut table.config.columns {
                if column
                    .def
                    .dependency
                    .as_ref()
                    .is_some_and(|dep| dep.ref_table == removed_name)
                {
                    column.def.dependency = None;
                }
            }
        }
        if self.current == Some(id) {
            self.current = self.tables.first().map(|t| t.id);
        }
        self.outcome = None;
        self.error = None;
        cx.notify();
    }

    /// 工作集里**可见**的表：聚焦了某个场景就只显示它的表，没聚焦 = 全部。
    pub(crate) fn visible_tables(&self) -> Vec<u64> {
        let Some(id) = self.focused_scene else {
            return self.tables.iter().map(|t| t.id).collect();
        };
        self.scene(id)
            .map(|scene| scene.tables.clone())
            .unwrap_or_else(|| self.tables.iter().map(|t| t.id).collect())
    }

    // ==================== 场景集：场景 ====================

    pub(crate) fn scene(&self, id: u64) -> Option<&MockScene> {
        self.scenes.iter().find(|s| s.id == id)
    }

    pub(crate) fn scene_mut(&mut self, id: u64) -> Option<&mut MockScene> {
        self.scenes.iter_mut().find(|s| s.id == id)
    }

    /// 新建场景（`tables` = 要放进来的表 id，可以为空）。返回场景 id。
    ///
    /// 名字**由调用方给定**（不自动补序号）：名字同时是落库时的 schema 名，
    /// 「自动改名叫 场景_2」会让用户以为建的是自己想的那一个，落库时才看出不对。
    pub(crate) fn create_scene(
        &mut self,
        name: &str,
        tables: Vec<u64>,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let name = self.validate_scene_name(name, None)?;
        let id = self.next_scene_id;
        self.next_scene_id += 1;
        let kept: Vec<u64> = tables
            .into_iter()
            .filter(|t| self.table(*t).is_some())
            .collect();
        self.scenes.push(MockScene {
            id,
            name,
            tables: kept,
            is_default: false,
            seed: None,
            locale: Locale::default(),
            comment: String::new(),
        });
        cx.notify();
        Ok(id)
    }

    /// 场景名校验：非空 + 不与别的场景重名（`except` = 改名时排除自己）。
    ///
    /// 为什么这么严：场景名**就是**落库时的 schema 名（一对一），
    /// 允许空名或重名等于允许两个场景争同一个 schema。
    pub(crate) fn validate_scene_name(
        &self,
        name: &str,
        except: Option<u64>,
    ) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("场景名不能为空：它就是落库时的 schema 名".to_string());
        }
        if self
            .scenes
            .iter()
            .any(|scene| Some(scene.id) != except && scene.name == name)
        {
            return Err(format!("已经有叫「{name}」的场景：场景名同时是 schema 名，不能重名"));
        }
        Ok(name.to_string())
    }

    /// 改场景名 + 场景注释（默认场景也能改名）。空名 / 撞名返回原因，由对话框显示。
    ///
    /// 注释只存设计态：DuckDB 2.0.1 的 `COMMENT ON SCHEMA` 未实现，落库时不写，
    /// 它的用处在项目库与面板里说明「这个容器装什么业务」。
    pub(crate) fn rename_scene(
        &mut self,
        id: u64,
        name: &str,
        comment: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let name = self.validate_scene_name(name, Some(id))?;
        if let Some(scene) = self.scene_mut(id) {
            scene.name = name;
            scene.comment = comment.trim().to_string();
            cx.notify();
        }
        Ok(())
    }

    /// 删场景：**只删这个容器**，表留在工作集里。
    pub(crate) fn delete_scene(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(pos) = self.scenes.iter().position(|s| s.id == id) else {
            return;
        };
        if self.scenes[pos].is_default {
            return; // 默认场景不可删
        }
        self.scenes.remove(pos);
        if self.focused_scene == Some(id) {
            self.focused_scene = None;
        }
        self.picked_scenes.retain(|s| *s != id);
        self.scene_seed_inputs.remove(&id);
        cx.notify();
    }

    /// 把表加进场景（已在里面的跳过）。
    pub(crate) fn add_tables_to_scene(
        &mut self,
        scene_id: u64,
        tables: &[u64],
        cx: &mut Context<Self>,
    ) {
        if self.scene(scene_id).is_none() {
            return;
        }
        let valid: Vec<u64> = tables
            .iter()
            .copied()
            .filter(|id| self.table(*id).is_some())
            .collect();
        if let Some(scene) = self.scene_mut(scene_id) {
            for id in valid {
                if !scene.tables.contains(&id) {
                    scene.tables.push(id);
                }
            }
        }
        cx.notify();
    }

    /// 把一张表从场景里摘掉（表本身不动）。
    pub(crate) fn remove_table_from_scene(
        &mut self,
        scene_id: u64,
        table_id: u64,
        cx: &mut Context<Self>,
    ) {
        if let Some(scene) = self.scene_mut(scene_id) {
            scene.tables.retain(|t| *t != table_id);
            cx.notify();
        }
    }

    /// 场景里有哪些表（名字，按加入顺序）。测试断言场景归属用。
    #[cfg(test)]
    pub(crate) fn scene_table_names(&self, scene_id: u64) -> Vec<String> {
        let Some(scene) = self.scene(scene_id) else {
            return Vec::new();
        };
        scene
            .tables
            .iter()
            .filter_map(|id| self.table(*id))
            .map(|t| t.config.table_name.clone())
            .collect()
    }

    // ==================== 关系（逻辑派生，不落 FK） ====================

    /// 给定一组表，扫出它们**之间**的引用关系。
    ///
    /// 真身在子表列的 `dependency` 上（单一权威）。父表不在这批里就不算——
    /// 它在这批表上是无从生效的（生成时会退化成普通列）。
    pub(crate) fn relations_among(&self, table_ids: &[u64]) -> Vec<ScenarioRelation> {
        let mut out = Vec::new();
        for id in table_ids {
            let Some(table) = self.table(*id) else {
                continue;
            };
            for column in &table.config.columns {
                let Some(dep) = column.def.dependency.as_ref() else {
                    continue;
                };
                let parent_in = self
                    .table_by_name(&dep.ref_table)
                    .map(|parent| table_ids.contains(&parent.id))
                    .unwrap_or(false);
                if !parent_in {
                    continue;
                }
                out.push(ScenarioRelation {
                    child_table: table.config.table_name.clone(),
                    child_column: column.def.name.clone(),
                    parent_table: dep.ref_table.clone(),
                    parent_column: dep.ref_column.clone(),
                });
            }
        }
        out
    }

    /// 把一套场景模板装进工作集，并新建一个场景把它们串起来。
    ///
    /// 撞名口径：**同名表复用**（不新建），模板里的列整体覆盖那张表的列——
    /// 模板是权威写法，想要旧定义的用户可以在另一个场景里保留它。
    ///
    /// 返回 `(场景 id, 新增表数)`；场景级 seed / locale 落到场景上，表级若有则落表上。
    ///
    /// 入口是工具栏「＋ 场景 ▾ → 从模板新建」（[`Self::new_scene_from_template`]）；
    /// 窗口测试直接调它，省掉菜单那一跳。
    pub(crate) fn apply_scene_template(
        &mut self,
        template: ScenarioTemplate,
        cx: &mut Context<Self>,
    ) -> (u64, usize) {
        let scene_seed = template.seed;
        let scene_locale = Locale::from_tag(&template.locale);
        let mut ids: Vec<u64> = Vec::new();
        let mut added = 0usize;

        for table in &template.tables {
            let columns: Vec<MockColumnSpec> = table
                .columns
                .iter()
                .enumerate()
                .map(|(ix, def)| MockColumnSpec {
                    id: ix as u64 + 1,
                    def: def.clone(),
                    confidence: "high".to_string(),
                    sample_value: String::new(),
                    user_generator: None,
                    // 模板只给结构，注释留给用户按自己的业务写
                    comment: String::new(),
                })
                .collect();
            let options = MockRunOptions {
                rows: table.row_count,
                seed: table.seed,
                locale: table.locale.clone().unwrap_or_else(|| scene_locale.clone()),
            };
            match self
                .table_by_name(&table.name)
                .map(|existing| existing.id)
            {
                // 复用同名表：列与选项整体覆盖，结果作废（临时表还是上一套的）
                Some(id) => {
                    if let Some(entry) = self.table_mut(id) {
                        entry.config.columns = columns;
                        entry.config.options = options;
                        entry.run = None;
                        entry.error = None;
                    }
                    ids.push(id);
                }
                None => {
                    let config = MockTableConfig {
                        table_name: self.free_table_name(&table.name),
                        // 模板没有表注释这一层（注释是设计态资产，模板只描述结构）
                        table_comment: String::new(),
                        columns,
                        options,
                    };
                    ids.push(self.push_table(config));
                    added += 1;
                }
            }
        }

        // 模板自带的场景名可能与已有场景撞名：撞了就按「场景_2」递补一个可用名字，
        // 不打断「应用模板」（用户没在命名，只是套一个内置模板）。
        let scene_name = match self.validate_scene_name(&template.name, None) {
            Ok(name) => name,
            Err(_) => {
                let mut n = 2;
                loop {
                    let candidate = format!("{}_{n}", template.name);
                    if self.validate_scene_name(&candidate, None).is_ok() {
                        break candidate;
                    }
                    n += 1;
                }
            }
        };
        // 名字上一步已确认可用，这里不会再被校验挡下
        let scene_id = self
            .create_scene(&scene_name, ids.clone(), cx)
            .unwrap_or_default();
        if let Some(scene) = self.scene_mut(scene_id) {
            scene.seed = scene_seed;
            scene.locale = scene_locale.clone();
        }
        self.current = ids.first().copied().or(self.current);
        // 应用模板只往工作集里放表，不生成：回执要说清放了几张、下一步是生成
        self.outcome = Some(format!(
            "已按「{}」加入 {} 张表：确认后再点生成",
            template.name,
            ids.len()
        ));
        self.error = None;
        (scene_id, added)
    }

    /// 从内置模板新建一个场景（工具栏「＋ 场景 ▾ → 从模板新建」的落点）。
    ///
    /// 模板 id 来自 [`Self::scenario_templates`] 的清单；模板本体按 id 重取
    /// （清单只缓存名字与规模，避免每帧构造数百个列定义）。
    pub(crate) fn new_scene_from_template(
        &mut self,
        template_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let template = crate::templates::get_builtin_templates()
            .into_iter()
            .find(|template| template.id == template_id)?;
        Some(self.apply_scene_template(template, cx).0)
    }

    /// 场景里「引用指向场景外」的关系说明（加表 / 生成前的提醒用）。
    pub(crate) fn scene_dangling(&self, scene_id: u64) -> Vec<String> {
        let Some(scene) = self.scene(scene_id) else {
            return Vec::new();
        };
        let names: Vec<String> = scene
            .tables
            .iter()
            .filter_map(|id| self.table(*id))
            .map(|t| t.config.table_name.clone())
            .collect();
        let mut out = Vec::new();
        for id in &scene.tables {
            let Some(table) = self.table(*id) else {
                continue;
            };
            for column in &table.config.columns {
                let Some(dep) = column.def.dependency.as_ref() else {
                    continue;
                };
                if !names.contains(&dep.ref_table) {
                    out.push(format!(
                        "{}.{} → {}（不在本场景）",
                        table.config.table_name, column.def.name, dep.ref_table
                    ));
                }
            }
        }
        out
    }
}
