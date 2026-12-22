// ==================== 动作方法 ====================

use super::*;

impl MockPanel {
    /// 表配置（目标表名 / 列 / 行数种子）**保留**：那是用户的配置，跨项目可以继续用。
    pub fn forget_generated(&mut self, cleared: usize, cx: &mut Context<Self>) {
        self.invalidate_run();
        // 排序是按临时表重查来的：临时表都没了，那份取样也就没意义了
        // 排序 / 重查取样是按临时表重查来的：临时表都没了，那份取样也就没意义了
        // （行数档是用户的偏好，跨项目留着）
        self.preview_cache = None;
        self.scenario_source = None;
        self.last_relations.clear();
        self.landed = None;
        // 另一个项目 = 另一个分析库：上一项目的落库记录在这里不成立
        self.landed_tables.clear();
        // 连接清册也随作用域变（全局 + 该项目的 `P_`）：宿主在切项目后会重读，
        // 真没重读也不打紧——导入对话框在清册为空时会自己拉一次
        self.sources.clear();
        self.error = None;
        // 旧表 tab 不自动关（D35：关不关 tab 是用户的窗口布局）：它们得能说清自己为什么没结果，
        // 而「这一轮没有它的结果」在切项目后是假话（不是这一轮的事，是另一个项目的事）。
        self.project_switched = true;
        // 设计态也随项目：旧内存态必须清掉再读新项目的——全量对账是「快照里没有就删」，
        // 把上一个项目的表留在内存里，下一拍就会把它们写进新项目库。
        self.tables.clear();
        self.scenes.clear();
        self.user_generators.clear();
        self.runs.clear();
        self.current = None;
        self.config_inputs.clear();
        self.column_filters.clear();
        self.scene_seed_inputs.clear();
        self.preview_cache = None;
        self.history_loaded = false;
        self.workset_loaded = false;
        self.saved_fingerprint = None;
        self.save_inflight = false;
        self.spawn_workset_load(cx);
        // 没清到东西就不打扰用户（切项目很常见，每次都报一句是噪声）
        self.outcome = (cleared > 0).then(|| {
            format!("已切换项目：清掉 {cleared} 张 mock 临时表，生成结果已作废（请重新生成）")
        });
        cx.notify();
    }

    /// 上一次清空结果是不是切项目造成的（旧 tab 的文案据此区分「另一个项目」与「这一轮」）。
    ///
    /// 什么时候落下：`forget_generated`（只由切项目触发）置位；下一次生成成功后清掉。
    pub fn results_dropped_by_project_switch(&self) -> bool {
        self.project_switched
    }

    /// 打开中央详情 tab（当前表）。
    pub fn open_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.current {
            self.open_detail_for(DetailTarget::Table(id), window, cx);
        }
    }

    /// 打开（或聚焦）某个详情 tab。
    pub fn open_detail_for(
        &mut self,
        target: DetailTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.host.open_detail(target, window, cx);
    }

    /// 打开某张表的详情 tab（工作集点一行走这条）。
    pub fn open_table_detail_by_id(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table(id).is_some() {
            self.open_detail_for(DetailTarget::Table(id), window, cx);
        }
    }

    /// 「查看详情」看谁：当前表（中央 tab 就是那张表）。
    pub fn current_detail_target(&self) -> Option<DetailTarget> {
        self.current.map(DetailTarget::Table)
    }

    // ==================== 生成历史（后台读写；渲染只读状态） ====================

    /// 导航右键「生成 Mock 数据」：按**源库表**预填目标表名并导入其结构。
    ///
    /// 这正是 v1 的主路径（源库结构 → 造新数据），不再依赖「分析库已有同名表」。
    pub fn preset_from_source(&mut self, request: SchemaRequest, cx: &mut Context<Self>) {
        match self.host.import_columns(&request) {
            Ok(columns) => {
                let origin = format!(
                    "{}.{}.{}",
                    request.catalog, request.schema, request.table
                );
                self.preset_from_columns(request.table, columns, &origin, cx);
            }
            Err(e) => {
                let id = self.ensure_current_table();
                self.config_mut(id).table_name = request.table.clone();
                self.set_table_pending(id, request.table.clone());
                self.outcome = None;
                self.landed = None;
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    /// 用**一份现成的列结构**预填草稿（数据对象面板「作为 Mock 结构来源」）。
    ///
    /// 与 [`Self::preset_from_source`] 的分工：那条走 `host.import_columns`（源库内省）；
    /// 这条的列已经由调用方读好——项目分析库里的表没有"连接"可填，
    /// 只能就地读 `information_schema`（见 `workbench::services::mock_generator`）。
    /// 预填动作本体（目标表名 / 列 / 结果清空 / 提示语）只此一处，两条入口不各写一遍。
    pub fn preset_from_columns(
        &mut self,
        table: String,
        columns: Vec<MockColumnSpec>,
        origin: &str,
        cx: &mut Context<Self>,
    ) {
        let count = columns.len();
        // 表名撞了追加序号：从源库导入两次同一张表，工作集里应该是两张表而不是一张互相覆盖
        let id = self.ensure_current_table();
        let name = self.free_table_name(&table);
        {
            let config = self.config_mut(id);
            config.table_name = name.clone();
            config.columns = columns;
        }
        let max_id = self.config_for(id).columns.iter().map(|c| c.id).max().unwrap_or(0);
        if max_id >= self.next_id {
            self.next_id = max_id + 1;
        }
        self.set_table_pending(id, name);
        self.invalidate_run();
        self.landed = None;
        self.error = None;
        self.outcome = Some(format!("已从 {origin} 导入 {count} 列"));
        cx.notify();
    }

    /// 生成到内存临时表（**后台任务**：立即返回，进度与结果由轮询回填）。
    ///
    /// 不在事件路径里写库：真正落库是出口的事（不变式 I5）。
    pub fn run_generate(&mut self, cx: &mut Context<Self>) {
        let table = self.draft().table_name.clone();
        let rows = self.draft().options.rows;
        tracing::info!(
            table = %table,
            rows = rows,
            "【探针】Mock「生成」on_click 触发（生成到内存临时表）"
        );
        self.start_job(MockJobKind::Generate, cx);
    }
}
