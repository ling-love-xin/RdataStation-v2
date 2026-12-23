//! 数据对象的「属性」窗口（右键 → 属性…）。
//!
//! 为什么单独开窗而不是塞进行里（铁律 E 组第 20 条：跨模块交互走右键）：
//! 行只有两行文字，装不下"身份键 / 通道 / 寿命 / 状态 / 列结构"这些**判断依据**；
//! 而用户要回答的问题恰恰是"这一行到底是哪个东西"——尤其是同名不同来源时。
//!
//! 字段口径：
//! - 名称 / 身份键 / 段 / 小标 / 通道 / 寿命 / 可用性 / 关联版本 → 全来自 [`Object`]，
//!   渲染期不再查库（面板纪律：渲染零 I/O）；
//! - 列结构 → **打开窗口时读一次**（项目分析库里的表才有），读不到就说原因；
//! - 引用名 → `sql_ref` 有才给（源库表 / 文件库行本来就抄不出去，见铁律 G 第 30 条）。
//!
//! 「复制引用名」在这里也有一个：右键菜单点一下就走，但属性窗口开着时手已经在窗口里了。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, ClipboardItem, ParentElement as _, Styled as _, Window, div, px};

use crate::components::data_objects::{self, Object, ObjectFacts};
use crate::components::dialog_helpers::{standard_dialog_body, standard_dialog_footer};
use crate::components::file_actions::{bare_table_name, sql_ref_is_expression};
use crate::panels::Shared;

/// 打开属性窗口（内容在**打开这一次**算好，窗口内渲染纯静态）。
///
/// `facts` 是这一行在 DuckDB 元数据里的原值（注释 / 估算行数 / 列数 / 定义 SQL），
/// 由面板装配时挂到节点上——属性窗只抄，不查库。
pub fn open_object_props(
    shared: Shared,
    object: Object,
    facts: ObjectFacts,
    window: &mut Window,
    cx: &mut App,
) {
    let mut rows: Vec<(String, String)> = vec![
        ("名称".to_string(), object.name.clone()),
        ("身份键".to_string(), object.key.clone()),
        ("所在段".to_string(), object.group.title().to_string()),
        (
            "身份小标".to_string(),
            if object.pill.is_empty() {
                "—".to_string()
            } else {
                object.pill_text()
            },
        ),
        (
            "挂载状态".to_string(),
            if object.mounted { "已挂载".to_string() } else { "未挂载".to_string() },
        ),
    ];
    if let Some(reference) = object.sql_ref.as_ref().filter(|r| !r.trim().is_empty()) {
        rows.push(("SQL 引用名".to_string(), reference.clone()));
    }
    // 元数据原值（DuckDB 里有什么写什么；没有就不出这一行）
    if let Some(comment) = facts.comment.clone() {
        rows.push(("注释".to_string(), comment));
    }
    if let Some(rows_estimate) = facts.estimated_rows {
        rows.push(("估算行数".to_string(), format!("约 {rows_estimate} 行")));
    }
    if let Some(columns) = facts.column_count {
        rows.push(("列数".to_string(), columns.to_string()));
    }
    // 行内那句说明（资产版本 / 物化表语义之类）：与注释重复时不重复贴第二条
    if let Some(note) = Some(object.note.as_str())
        .filter(|note| !note.trim().is_empty())
        .filter(|note| facts.comment.as_deref() != Some(*note))
    {
        rows.push(("行内说明".to_string(), note.to_string()));
    }
    // 文件型（`f_*` 视图）：把本体路径从文件索引里取出来一次性写进来
    if let Some(alias) = data_objects::fileview_alias(&object.key) {
        let path = engine::duckdb::file_view::file_entries()
            .into_iter()
            .find(|(seen, _)| seen == alias)
            .map(|(_, path)| path);
        rows.push((
            "本体文件".to_string(),
            path.unwrap_or_else(|| format!("{alias}（会话清单里已没有它）")),
        ));
    }

    // 定义 SQL（视图 / 表）：有些定义很长，属性窗里给全量，行内不放
    if let Some(sql) = facts.definition_sql.clone() {
        rows.push(("定义".to_string(), sql));
    }
    // 配方依赖（表段临时表独有）：重载要靠它把源挂回去，用户也得知道这张表"还欠谁"
    if !facts.requires.is_empty() {
        rows.push((
            "配方依赖".to_string(),
            facts
                .requires
                .iter()
                .map(|dep| dep.to_string())
                .collect::<Vec<_>>()
                .join("、"),
        ));
    }

    // 列结构：只读「项目分析库里的表」（`analytics.main` / `rds_archive` 的资产本体）。
    //
    // 表层临时表（`memory.rds_tmp`）活在当前会话进程里，项目库连接看不到它——它的列
    // 就在面板行里展开（已加载的表都有列叶子），不需要也不该再开一条查询。
    let in_project_analytics = matches!(
        object.key.split(':').next(),
        Some("project" | "asset")
    );
    let columns: Result<Vec<(String, String, bool)>, String> = match object
        .sql_ref
        .as_ref()
        .filter(|_| in_project_analytics)
    {
        // parquet 快照：分析库里没有这张表，列结构只在 blob 自己的元数据里（`DESCRIBE`）
        Some(reference) if sql_ref_is_expression(reference) => {
            crate::services::mock_generator::columns_of_from_expr(reference)
        }
        Some(reference) => crate::services::mock_generator::table_columns_in_analytics(
            shared.project_root().as_deref(),
            &bare_table_name(reference),
        ),
        None => Err(match object.group {
            data_objects::Group::Source => {
                "源行 / schema 行不是表：展开到这个对象本身才有列".to_string()
            }
            data_objects::Group::Table => {
                "临时表活在当前会话的 memory.rds_tmp 里，项目库连接看不到它；\
                 它的列就在面板行里展开（已加载的表都有字段层）"
                    .to_string()
            }
            _ => "这一行不是项目分析库里的表：列结构看面板行里展开的字段层".to_string(),
        }),
    };

    let title = format!("{} · 属性", object.name);
    let copy_text = object.sql_ref.clone();
    let label = object.name.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let mut list = DescriptionList::new().label_width(px(96.0)).columns(1);
        for (key, value) in rows.clone() {
            list = list.item(key, value, 1);
        }
        // 列结构区：「读到了就列表，读不到就说原因」——不假装这张表没有列
        let columns_block: gpui_kit::Div = match columns.clone() {
            Ok(columns) => {
                let mut block = div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(format!("列结构 · {} 列", columns.len())),
                    );
                for (name, data_type, nullable) in columns {
                    block = block.child(
                        div()
                            .h_flex()
                            .items_baseline()
                            .gap_2()
                            .text_xs()
                            .child(div().child(name))
                            .child(
                                div()
                                    .text_color(theme.colors.muted_foreground)
                                    .child(data_type),
                            )
                            .when(nullable, |this| {
                                this.child(
                                    div()
                                        .text_color(theme.colors.muted_foreground)
                                        .child("可空"),
                                )
                            }),
                    );
                }
                block
            }
            Err(why) => div()
                .v_flex()
                .w_full()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child("列结构"),
                )
                .child(div().text_xs().child(why)),
        };

        dialog
            .title(title.clone())
            .w(px(560.0))
            .child(standard_dialog_body(
                div()
                    .v_flex()
                    .w_full()
                    .gap_3()
                    .child(div().w_full().child(list))
                    .child(div().h(px(1.0)).w_full().bg(theme.colors.border))
                    .child(columns_block),
            ))
            .footer(standard_dialog_footer(
                {
                    let shared = shared.clone();
                    let copy_text = copy_text.clone();
                    let label = label.clone();
                    Button::new("object-props-copy")
                        .label("复制引用名")
                        .on_click(move |_, _window, cx| match copy_text.clone() {
                            Some(reference) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    reference.clone(),
                                ));
                                shared.say(format!("已复制引用名：{reference}"), cx);
                            }
                            None => shared.say_error(
                                format!("{label}：这一行没有可抄的引用名（源库表要带连接上下文）"),
                                cx,
                            ),
                        })
                },
                Some(
                    Button::new("object-props-close")
                        .label("关闭")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            ))
            .on_cancel(|_, _, _| true)
    });
}
