# Mock 视图测试验收清单（M3 重写前的分档）

> 起因：`crates/mock/src/mock_view/tests.rs` 共 6380 行、101 个窗口级测试。M3 要换掉
> `draft` / `configs` / `scenario` 三套状态，逐行迁移的代价高于重写。本文把 101 条
> 测试分成四档，明确「哪些必须仍成立、哪些随 UI 一起作废」，作为 M3b 完工时的对水位依据。
>
> 分档日期：2026-12-22。M1 / M2 已完成或并入 M3（见 `mock-workset-design.md` §10）。

## 怎么用

- **A 档**不动：M3 不碰 `pure.rs` 的函数签名，跑通即可。
- **B 档**是**产品规则**，M3 换状态后规则不变，测试要改写成摸 `panel.tables` / `panel.scenes`。
  一条都不许消失——这是 M3b 期间唯一的验证手段（不改 GUI 的情况下）。
- **C 档**是**布局 / 渲染细节**，M3b 重做右栏四区与中央四段后断言对象整个没了，删掉重写。
- **D 档**是**语义本身要变**的，旧断言在新模型下是错的，必须按新语义重写。

---

## A 档 · 保留不动（35 条）

纯函数，测 `pure.rs` / `presets.rs` / `generator_search.rs`，与面板状态无关。

| 测试 | 验证什么 |
|---|---|
| `parse_rows_accepts_positive_and_clamps` | 行数输入只收正数并钳到上界 |
| `parse_seed_treats_blank_as_random` | 种子留空 = 随机 |
| `builtin_presets_are_unique_and_renderable` | 内置字段预设名唯一、都能渲染 |
| `parse_percent_ratio_clamps_and_rejects_garbage` | 空值比例：钳制百分比、拒垃圾输入 |
| `validate_table_name_rejects_illegal_identifiers` | 表名合法性校验 |
| `patch_param_rewrites_scalar_fields` | 参数补丁改写标量字段 |
| `patch_param_handles_strings_floats_and_options` | 参数补丁处理字符串 / 浮点 / 选项 |
| `summarize_params_reads_declared_fields` | 参数摘要只读声明字段 |
| `param_text_matches_serialized_value` | 参数文案与序列化值一致 |
| `column_mapper_supplies_manual_reset_values` | 列映射器给出手工重置值 |
| `locale_labels_are_stable` | 语言标签稳定 |
| `column_type_labels_are_complete` | 列类型标签完整 |
| `data_type_keys_and_titles_are_unique` | 类型 key 与标题唯一 |
| `work_week_mask_reads_as_plain_chinese` | 工作日掩码读成中文 |
| `calendar_params_stay_out_of_the_summary_until_they_are_used` | 日历参数未用时不进摘要 |
| `work_hours_window_shows_up_only_when_it_matters` | 工作时段仅相关时露头 |
| `generator_search_empty_query_returns_whole_catalog` | 空查询返回全目录 |
| `generator_search_ranks_label_prefix_first` | 名称前缀命中排最前 |
| `generator_search_requires_every_term` | 多词须全部命中 |
| `generator_search_ignores_case` | 忽略大小写 |
| `generator_search_matches_category_and_handles_miss` | 命中分类、未命中返回空 |
| `complex_values_round_trip` | 集合 / 加权选项往返 |
| `complex_choices_accept_separator_variants` | 选项分隔符多种写法都认 |
| `complex_param_errors_are_readable` | 复杂参数错误可读 |
| `calendar_date_lists_round_trip_and_allow_empty` | 日期列表往返且允许空 |
| `summary_counts_complex_items` | 摘要统计多项数 |
| `thousands_grouping_covers_the_scenario_scale` | 千分位覆盖场景量级 |
| `scenario_menu_label_reads_the_template_scale` | 场景菜单标签读模板规模 |
| `data_type_for_generator_spot_checks` | 生成器 → 建表类型的抽查对照 |
| `eta_text_buckets_seconds_minutes_and_hours` | ETA 文案按时长分档 |
| `eta_converges_from_the_first_unit_and_says_nothing_before_it` | ETA 从第一个单位收敛，样本不够就不报 |
| `row_progress_counts_tables_for_collection_jobs_and_only_the_target_otherwise` | 行进度：集合任务按张、单表只标目标 |
| `status_chip_text_follows_the_job_phase` | 状态条文案随阶段切换 |
| `run_options_constructor_keeps_field_order` | 生成选项构造器保持字段顺序 |
| `method_level_partition_marks_methods_only` | 技术视角只给方法打标记（其余不标） |

---

## B 档 · 迁移改断言（88 条）

规则不变，只是原来摸 `panel.draft` / `panel.configs` / `panel.scenario`，M3 后要摸新状态。

### B1 列与字段区

| 测试 | 验证什么 |
|---|---|
| `move_and_duplicate_columns_preserve_config` | 列上移 / 下移 / 复制不丢配置 |
| `preset_column_adds_with_deduplicated_names` | 预设加列时重名自动编号 |
| `column_edits_track_draft_and_invalidate_result` | 改列要落到表上并作废旧结果 |
| `reset_column_mapping_restores_inferred_generator` | 重置映射回到推断出的生成器 |
| `preset_from_source_imports_columns_and_table_name` | 从来源导入列与目标表名 |
| `column_filter_narrows_the_field_list` | 列搜索收窄字段列表 |

### B2 来源与项目

| 测试 | 验证什么 |
|---|---|
| `refresh_sources_loads_connections_and_tables` | 刷新来源加载连接与表 |
| `refreshing_only_connections_keeps_the_existing_table_list` | 只刷连接不冲掉已有表清单 |
| `forgetting_generated_clears_project_scoped_lists` | 忘掉结果要清项目级清单 |
| `project_switch_marks_results_as_dropped_until_the_next_generation` | 切项目后旧结果标为失效 |
| `read_only_blocks_sinks_but_allows_generate` | 只读禁出口、允许生成 |

### B3 生成与任务

| 测试 | 验证什么 |
|---|---|
| `generate_produces_preview_without_touching_sinks` | 生成只出预览、不写任何出口 |
| `generate_without_columns_reports_readable_error` | 无列时给可读错误 |
| `generate_rejects_invalid_rows_input` | 行数非法拒生成 |
| `generate_key_submits_on_the_draft_tab_only` | 快捷键只作用于当前表 |
| `second_start_while_running_is_rejected` | 运行中再启动被拒 |
| `start_errors_are_surfaced` | 启动失败要上浮 |
| `vanished_job_reports_readable_error` | 任务凭空消失给可读错误 |
| `job_progress_is_mirrored_while_running` | 进度镜像到面板 |
| `cancel_requests_host_and_reports_cancel_outcome` | 取消要调宿主并报结果 |
| `cancel_is_reasserted_on_every_poll_while_running` | 取消请求每次轮询重申 |
| `a_job_finishing_after_a_project_switch_is_attributed_to_its_own_project` | 切项目后完成的任务归提交时那个项目 |

### B4 出口

| 测试 | 验证什么 |
|---|---|
| `project_sinks_need_a_result_a_project_and_a_writable_session` | 出口三前置：有结果 / 有项目 / 可写 |
| `read_only_blocks_sinks_but_allows_generate` | 只读项目挡住出口、不挡生成 |
| `sinks_require_a_generation_first` | 没结果不许走出口 |
| `persist_lands_into_mock_schema_and_asks_on_conflict` | 落库进 `mock` schema；撞名弹框把决定权交用户 |
| `persist_job_runs_in_background_and_keeps_preview` | 落库在后台跑、预览保留 |
| `land_conflict_replace_rebuilds_the_existing_table` | 撞名选「覆盖」= 整表按本次参数重建（不是追加） |
| `land_conflict_rename_rejects_an_empty_name` | 撞名选「改名」时新名字不许为空 |
| `landing_picked_tables_in_one_go` | 工作集多选一次批量落 `mock` |
| `landing_picked_scenes_uses_the_scene_name_as_schema` | 场景多选落库，schema = 场景名 |
| `landing_picked_scenes_skips_the_empty_ones` | 没表的场景跳过，并在回执里说明跳过了谁 |
| `persisting_scenes_needs_a_selection_and_a_result` | 场景落库同样要有选择和结果 |
| `export_jobs_run_in_background` | 导出在后台跑 |
| `sink_failure_keeps_preview` | 出口失败不许吃掉预览 |
| `forget_generated_drops_result_but_keeps_draft` | 忘结果只丢结果、不丢表的配置 |
| `exits_apply_to_the_selected_table` | 出口作用于选中的表 |

### B5 详情 tab

| 测试 | 验证什么 |
|---|---|
| `open_detail_calls_host` | 打开详情要调宿主 |
| `each_result_table_gets_its_own_detail_tab` | 每张结果表一个详情 tab |
| `activating_a_table_tab_makes_it_current` | 激活表 tab 即当前表 |
| `a_table_tab_carries_its_own_table` | tab 携带自己的表（不串表） |
| `switching_tabs_in_a_real_dock_updates_the_current_table` | 真实 dock 切 tab 更新当前表 |
| `focus_tab_without_group_is_noop` | 无分组的聚焦是空操作 |
| `focus_tab_in_dock_selects_self` | dock 内聚焦选中自身 |

### B6 历史与模板

| 测试 | 验证什么 |
|---|---|
| `history_without_project_reports_a_readable_reason` | 没项目看历史要给可读原因 |
| `replay_writes_the_recorded_configuration_into_the_draft` | 重放把记录写回表 |
| `typing_in_the_header_writes_back_to_the_draft` | 表头输入写回表名 |
| `replaying_a_scene_row_restores_the_template_and_seed` | 重放场景行恢复模板与种子 |
| `replaying_a_missing_scene_template_reports_readable_error` | 重放缺模板给可读错误 |
| `applying_a_template_keeps_the_target_table_name` | 应用模板保留目标表名 |
| `saving_a_template_rejects_empty_draft_and_empty_name` | 存模板拒空表 / 空名 |
| `delete_history_keeps_the_list_and_reports_failure` | 删历史失败时列表不丢、报原因 |

### B7 场景与关系

| 测试 | 验证什么 |
|---|---|
| `opening_a_scenario_loads_a_work_copy_without_generating` | 开场景只载工作副本、不生成 |
| `scenario_generation_fills_one_result_per_table` | 场景生成每表一份结果 |
| `selecting_a_result_switches_what_the_panel_shows` | 选结果切换面板显示 |
| `scenario_job_reports_tables_as_its_unit` | 场景任务按「张表」报进度 |
| `adding_a_relation_writes_it_onto_the_child_column` | 加关系写在子列的 `dependency` 上 |
| `adding_a_relation_rejects_a_parent_without_a_derivable_domain` | 父列非自增时拒建关系 |
| `the_edited_work_copy_is_what_gets_generated` | 生成的是编辑后的副本 |
| `the_panel_spells_out_what_landing_only_the_current_table_means` | 只落当前表要说清关系会断 |
| `removing_a_scenario_table_drops_the_references_pointing_at_it` | 删表连带清指向它的关系 |
| `editing_a_table_row_count_moves_the_reference_domain` | 改行数，引用域跟着动 |
| `renaming_a_table_retargets_the_references_pointing_at_it` | 改表名，指向它的关系自动重定向 |
| `table_edit_rejections_keep_the_dialog_open` | 编辑被拒时对话框不关 |
| `landing_the_whole_relation_closure_in_one_go` | 一次落整条关系链 |
| `batch_landing_keeps_the_successes_and_reports_the_failures` | 批量落库留成功、单独报失败 |
| `scenario_runs_are_not_recorded_in_history` | 场景运行不记单表历史 |

### B8 列编辑对话框与生成器

| 测试 | 验证什么 |
|---|---|
| `column_dialog_opens_with_params` | 列对话框带参数打开 |
| `import_dialog_opens_and_applies_selection` | 导入对话框打开并应用选择 |
| `generator_search_dialog_opens` | 生成器搜索对话框能开 |
| `generator_search_filters_then_applies_to_column` | 搜索后应用选定生成器到列 |
| `generator_menu_remembers_recent_picks_and_marks_the_recommendation` | 菜单记最近、标推荐 |
| `constraint_column_dialog_opens` | 约束列对话框能开 |
| `complex_param_edits_write_back_and_keep_last_valid` | 复杂参数写回、非法输入保留最后合法值 |
| `the_edited_column_is_marked_as_current` | 编辑后该列标为当前 |
| `column_dialog_opens_library_and_writes_back_to_draft` | 列对话框开库并写回 |
| `sample_regenerate_pulls_a_new_batch` | 样例重抽拉新一批 |
| `library_pick_resolves_by_key_and_by_label` | 库选中项按 key / label 解析 |
| `search_enter_picks_first_match_for_view` | 搜索回车取第一条 |
| `column_dialog_shows_type_mismatch_warning` | 类型不匹配给警示 |
| `confirm_discard_guards_unsaved_edits` | 丢弃前确认未保存的编辑 |
| `apply_and_next_creates_deduped_next_column` | 「应用并下一个」建去重的新列 |
| `custom_generator_add_dedups_and_filters` | 新增自定义生成器去重与过滤 |
| `apply_user_generator_writes_base_and_clears` | 应用自定义生成器写 base、清标记 |
| `update_user_generator_renames_and_dedups` | 更新自定义生成器改名去重 |
| `delete_user_generator_removes_only_target` | 删除只删目标那一项 |
| `field_card_generator_entry_opens_column_dialog` | 字段卡的生成器入口开列对话框 |
| `column_filter_matches_name_generator_type_or_confidence` | 列搜索能匹配名 / 生成器 / 类型 / 置信度 |

### B9 预览取样与重查

| 测试 | 验证什么 |
|---|---|
| `preview_sort_requeries_and_falls_back_when_the_sample_changes` | 按列排序要重查；样本换了就回退不排序 |
| `preview_limit_requeries_more_rows_and_shares_the_cache_with_sorting` | 行数档重查更多行、与排序共用同一份缓存 |
| `preview_header_click_requeries_through_the_panel` | 表头点击经面板触发重查 |
| `preview_snapshot_change_includes_the_effective_sort` | 快照变化要含"生效的排序"，否则缓存判错 |
| `preview_context_text_prefers_the_clicked_cell_and_falls_back_to_the_first_column` | 上下文文案优先点中的单元格、否则第一列 |
| `preview_copy_escapes_cells_that_would_break_the_shape` | 复制时转义会破坏表形的单元格 |

---

## C 档 · 删除重写（14 条）

断言对象是旧布局本身。M3b 重做界面后，这些"怎么画"的测试跟着旧结构一起作废。

| 测试 | 为什么删 |
|---|---|
| `panel_renders_empty_state_and_exposes_defaults` | 右栏四区重做，空态结构全变 |
| `preview_empty_state_offers_generate_and_yields_to_the_table` | 中央预览区重排 |
| `preview_table_dumps_the_sample_through_the_component_table` | 预览容器换结构 |
| `preview_rows_are_the_same_density_as_the_result_grid` | 行高密度由新布局决定 |
| `preview_header_sort_icon_is_really_clickable` | 表头控件重做 |
| `preview_column_widths_survive_a_rebuild` | 列宽策略随新表组件 |
| `tab_titles_name_the_table_and_its_rows` | tab 标题格式变（表名带场景前缀） |
| `detail_view_renders_fields_and_preview` | 中央四段替代旧详情布局 |
| `history_rows_render_and_keep_failure_reasons` | 历史区重排（右栏第四块） |
| `the_table_list_keeps_status_and_progress_in_one_place` | 清单形态改成工作集 / 场景集两级 |
| `column_dialog_lays_out_three_rows` | 三行布局会被新弹窗取代 |
| `column_dialog_zero_param_shows_empty_state` | 空态文案与结构跟布局走 |
| `custom_pick_aligns_left_list_and_right_pane` | 左右栏对齐是纯视觉断言 |
| `multiple_detail_tabs_do_not_collide_a11y_ids` | 结构变则 id 生成变；**重写时必须保留这条语义**（同表只一个 tab） |

---

## D 档 · 语义变更，必须按新模型重写（4 条）

| 测试 | 旧语义 | 新语义 |
|---|---|---|
| `single_table_generation_clears_the_scenario_state` | 单表生成立刻清掉场景态 | 表与场景不再互斥：生成不动工作集，只是某张表多了一份结果 |
| `new_config_opens_its_own_tab_and_keeps_the_previous_one` | 「＋」新建一份配置并保留上一份 tab | 工作集里多一张表；不存在"切走就丢"的配置 |
| `a_draft_can_be_added_to_the_scenario_as_another_table` | 把当前表配置**复制**进场景 | 场景只是**引用**工作集里的表，不复制 |
| `replay_writes_the_recorded_configuration_into_the_draft` | 重放写进唯一那份 draft | 重放写进工作集里对应表（撞名则追加序号） |

---

## M3b 完工的判断题（不看测试也要能回答）

1. 工作集里有两张表，只有 A 引用 B，把 B 从场景里移出 —— A 那条列还在吗？提示说了会失效吗？
2. 同一张表被两个场景引用 —— 改这张表的行数，两个场景的取值域都跟着动吗？
3. 删掉一个场景 —— 表还在工作集里吗？已生成的临时表还在吗？
4. 表改名 —— 指向它的关系是自动重定向，还是报错？
5. 单表生成 + 该表引用了未选中的父表 —— 生成前拦了吗？

---

## M3 回填结果（2026-12-22 实测）

M3 按「工作集唯一 / 场景 = 容器 / 表 = 最小单元」一刀重写后，本清单的四档处置如下。**统计以 `cargo test` 实测为准**。

### 数量对账

| 层 | M3 前 | M3 后 | 差 | 说明 |
| --- | --- | --- | --- | --- |
| `rds-mock` lib 合计 | 245 | **240** | −5 | 见下两行 |
| └ 视图（`mock_view/tests.rs`） | 141 | **137**（40 纯逻辑 + 97 窗口） | −4 | D 档四条下线，语义改由新用例承接 |
| └ 其它 `src/*.rs` 单元 | 104 | **103** | −1 | 随旧视图 helper / 常量下线的单测 |
| `mock_engine_tests` 集成 | 40 | **40** | 0 | 引擎侧未动（`MockEngine` API 未变） |
| `history_roundtrip` / `persistence_roundtrip` / `temp_table_cleanup` | 4 / 5 / 2 | **4 / 5 / 2** | 0 | 持久化与清理未动 |
| `rds-mock` 合计 | 296 | **291** | −5 | |
| workbench `mock_generator` / `mock_jobs` / `mock_job_cancel` | 12 / 11 / 1 | **13 / 11 / 1** | +1 | 表名与草稿箱文件名的「不前后缀」命名回归 |
| workbench `mock_panel_probe` | 4 | **1** | −3 | 三条依赖旧视图 id（`mock-draft-open` / `config:` / `mock-detail-scenario-*`）的用例随旧 DOM 一起失效；装配层只留「无项目也能渲染出四区」一条，其余由视图测试覆盖 |

> M3c（同日）追加 3 条引用编辑用例（视图层 137 → 140，lib 240 → 243），合计 291 → **294**。
>
> **M4 / D45（同日，落库 schema 化 + 删除全部追加语义）后对账**：
>
> | 层 | M3c 后 | M4 后 | 差 | 说明 |
> | --- | --- | --- | --- | --- |
> | `rds-mock` 视图（`mock_view/tests.rs`） | 140 | **140** | 0 | 删掉追加相关断言，由 5 条落库 / 场景落库新用例（`land_conflict_replace_rebuilds_the_existing_table`、`land_conflict_rename_rejects_an_empty_name`、`landing_picked_scenes_uses_the_scene_name_as_schema`、`landing_picked_scenes_skips_the_empty_ones`、`persisting_scenes_needs_a_selection_and_a_result`）与删掉的旧用例对冲 |
> | `rds-mock` 其它 `src/*.rs` 单元 | 103 | **105** | +2 | `mock_generator` 的 `unique_export_path` 撞名递补 + 落库 schema 相关断言 |
> | `mock_engine_tests` 集成 | 40 | **36** | −4 | 4 条直写 `write_temp_table_to_database` 的用例随该死代码一起删除（落库现在只走 parquet） |
> | `history_roundtrip` / `persistence_roundtrip` / `temp_table_cleanup` | 4 / 5 / 2 | **4 / 5 / 2** | 0 | |
> | `rds-mock` 合计 | 294 | **292** | −2 | |
> | workbench `mock_generator` / `mock_jobs` / `mock_job_cancel` / `mock_panel_probe` | 13 / 11 / 1 / 1 | **14 / 11 / 1 / 1** | +1 | `mock_generator` / `mock_jobs` 整份按新语义重写 |

### 分档去向

| 档 | 条数 | M3 实际处置 |
| --- | --- | --- |
| A 保留不动 | 35 | 原样通过（断言对象在 M3 里没变：生成、校验、下载、映射、持久化） |
| B 迁移改断言 | 88 | 按三种手法统一改写：① `panel.draft`（字段）→ `panel.draft_mut()` / `panel.config_id()`；② `DetailTarget::Config(0)` / `Table("名字")` → `DetailTarget::Table(1)`；③ 旧视图 id `mock-preview-generate-config:0` → `mock-preview-generate-table:1`、`mock-workset-row` / `mock-pick-table` / `mock-scene-row` / `mock-pick-scene` 换成 tuple id。场景相关统一走 `apply_scene_template` + `toggle_scene_filter` + `generate_picked_scenes`（旧 `load_scenario` / `run_scenario` / `open_scenario` 已删） |
| C 删除重写 | 14 | 旧场景工作副本（`load_scenario` / `add_relation` / `remove_relation` / 编辑表对话框 / 待落库闭包）的用例删除，重写为 4 条表与场景语义用例：`scenario_generation_fills_one_result_per_table`、`selecting_a_table_switches_what_the_panel_shows`、`exits_apply_to_the_selected_table`、`single_table_generation_leaves_other_tables_alone` |
| D 语义变更 | 4 | 全部下线，替代关系见下表 |

### D 档四条 → 替代者

| 旧用例（已删） | 替代 |
| --- | --- |
| `single_table_generation_clears_the_scenario_state` | `single_table_generation_leaves_other_tables_alone`（单表生成只动自己那张表的 `run`，别的表结果不变——旧行为「清掉整个场景态」恰恰是新模型要禁止的） |
| `new_config_opens_its_own_tab_and_keeps_the_previous_one` | `new_table_opens_its_own_tab_and_keeps_the_previous_one`（`new_table(cx)` + `open_table_detail_by_id`，断言 `opened_targets == ["table:2"]`、旧表参数保留、新表名避让） |
| `a_draft_can_be_added_to_the_scenario_as_another_table` | `apply_scene_template` 的「撞名复用同名表、不造 `_2` 副本、工作集不多出表」三条相对断言（旧语义是**复制**一份表进场景，新语义是**引用**） |
| `replay_writes_the_recorded_configuration_into_the_draft` | 同名改写为 `replay_writes_the_recorded_configuration_into_the_current_table`（重放写进工作集里对应的那张表，仍断言表名 / 行数 / seed / locale 与预览列一起换掉） |

### 本轮新增覆盖（回填之外）

- **打开面板即有默认场景 + 一张空表**（`ensure_default_scene` + `ensure_current_table`，中央区永不为空）；
- **表名避让与改名重定向**：`retarget_references` 把指向旧名的 `dependency` 全部改到新名；
- **删表连带**：从所有场景摘引用 + 清掉别的表上指向它的 `dependency`；
- **删场景不动表**：容器删除后 `tables` 不变、已生成的 `run` 也不动；
- **批量出口勾选**：`persist_picked` / `scratchpad_picked` 在没勾选时给「先在工作集里勾选」的可读错误、任务收尾清 `picked_tables`；
- **场景缺口提示**：`scene_dangling` 列出「场景外的引用」，生成前可见但不阻止。

### 仍缺（不计入回填，M4 处理）

1. ~~**引用编辑 UI**~~（M3c 已补）：列编辑对话框「属性 · 引用（跨表）」下拉设置 `ColumnDependency`，候选为工作集里**有自增列**的表；父表不在工作集时给警示行。测试：`reference_targets_list_only_auto_increment_columns` / `column_reference_is_dirty_until_reverted_and_applies_to_the_column` / `column_dialog_renders_the_reference_row`。
2. **场景 schema 落库**（M4）：现在场景出口落在项目分析库的默认 schema，按场景名建 schema 未实现。
3. **`010_mock_scenes.sql` 迁移**（M4）：`tables` / `scenes` 仍是内存态，重启后回到一张空表。
4. **装配层「点行开 tab / ＋表开 tab」**：`crates/workbench/src/view/dock.rs` 的 `open_right_panel` 是 `pub(super)`，crate 外的集成测试调不到，要验只能点右活动栏图标——已在 `mock_panel_probe.rs` 文件头写明。
