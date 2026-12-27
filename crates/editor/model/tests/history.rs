// 责任: 历史域判据的行为合同——预览折叠与截断、耗时与行数口径、来源两维度、参与源只在联邦档、元信息拼装。

use rds_editor_model::history::{
    HistoryItem, HistoryQuery, driver_text, duration_text, preview_text, rows_text, source_text,
    sources_text, thousands,
};

/// 一条最小的列表项（只关心 meta 的那几条字段）
fn item() -> HistoryItem {
    HistoryItem {
        id: "rec-1".to_string(),
        sql: "select 1".to_string(),
        preview: "select 1".to_string(),
        time_text: "刚刚".to_string(),
        duration_text: "12 ms".to_string(),
        rows_text: Some("返回 1,204 行".to_string()),
        source_text: Some("MYSQL".to_string()),
        driver_text: None,
        sources_text: None,
        lineage_text: None,
        db_type: Some("mysql".to_string()),
        driver_id: None,
        error: None,
        conn_id: Some("conn-1".to_string()),
        is_favorite: false,
    }
}

#[test]
fn preview_folds_whitespace_and_truncates() {
    assert_eq!(
        preview_text("SELECT *\n  FROM orders\n WHERE id = 1"),
        "SELECT * FROM orders WHERE id = 1",
        "换行与连续空白折叠成一个空格（列表是单行）"
    );
    let long = format!("SELECT {}", "x".repeat(200));
    let preview = preview_text(&long);
    assert_eq!(preview.chars().count(), 73, "截断到 72 字符 + 省略号");
    assert!(preview.ends_with('…'), "{preview}");
    assert_eq!(preview_text("   "), "", "纯空白给空串（调用方据此不画）");
}

#[test]
fn duration_and_rows_text_are_the_real_numbers() {
    assert_eq!(duration_text(0), "0 ms");
    assert_eq!(duration_text(999), "999 ms");
    assert_eq!(duration_text(1_200), "1.2 s");
    assert_eq!(
        rows_text(Some(1204), None).as_deref(),
        Some("返回 1,204 行")
    );
    assert_eq!(rows_text(None, Some(3)).as_deref(), Some("影响 3 行"));
    assert_eq!(
        rows_text(Some(1), Some(3)).as_deref(),
        Some("返回 1 行"),
        "两者都有时优先返回行数（写语句不会同时有两个）"
    );
    assert_eq!(rows_text(None, None), None, "都没有就不显示这一项");
}

#[test]
fn source_text_is_the_database_kind_plus_the_channel() {
    assert_eq!(source_text(Some("mysql"), None).as_deref(), Some("MYSQL"));
    assert_eq!(source_text(Some("  "), None).as_deref(), None);
    assert_eq!(source_text(None, None).as_deref(), None);
    // 通道是第二个维度：源库档不缀（默认档缀上去只是噪音）
    assert_eq!(
        source_text(Some("mysql"), Some("source")).as_deref(),
        Some("MYSQL")
    );
    assert_eq!(
        source_text(Some("mysql"), Some("accelerated")).as_deref(),
        Some("MYSQL·加速")
    );
    assert_eq!(
        source_text(Some("postgres"), Some("federated")).as_deref(),
        Some("POSTGRES·联邦")
    );
    // 认不出的通道码不缀（老记录里也没有这一项）
    assert_eq!(
        source_text(Some("mysql"), Some("notebook-v9")).as_deref(),
        Some("MYSQL")
    );
}

#[test]
fn sources_text_only_speaks_for_the_federated_channel() {
    let aliases = Some("mysql_src, pg_warehouse");
    assert_eq!(
        sources_text(Some("federated"), aliases).as_deref(),
        Some("源 mysql_src, pg_warehouse")
    );
    assert_eq!(
        sources_text(Some("accelerated"), aliases),
        None,
        "加速只有一条源"
    );
    assert_eq!(sources_text(Some("source"), aliases), None);
    assert_eq!(
        sources_text(Some("federated"), None),
        None,
        "老记录不编一个"
    );
    assert_eq!(sources_text(Some("federated"), Some("   ")), None);
    assert_eq!(sources_text(None, aliases), None);
}

#[test]
fn driver_text_trims_and_skips_blank() {
    assert_eq!(driver_text(Some(" mysql ")), Some("驱动 mysql".to_string()));
    assert_eq!(driver_text(Some("  ")), None);
    assert_eq!(driver_text(None), None);
}

#[test]
fn thousands_group_digits() {
    assert_eq!(thousands(0), "0");
    assert_eq!(thousands(3), "3");
    assert_eq!(thousands(1204), "1,204");
    assert_eq!(thousands(1_234_567), "1,234,567");
}

#[test]
fn meta_is_time_duration_then_the_present_parts() {
    let plain = item();
    assert_eq!(plain.meta(), "刚刚 · 12 ms · 返回 1,204 行 · MYSQL");

    // 缺哪段就少哪段（不是打一堆空占位）
    let bare = HistoryItem {
        rows_text: None,
        source_text: None,
        ..item()
    };
    assert_eq!(bare.meta(), "刚刚 · 12 ms");

    // 全都有时顺序固定：行数 → 来源 → 驱动 → 参与源 → 血缘
    let full = HistoryItem {
        driver_text: Some("驱动 mysql_native".to_string()),
        sources_text: Some("源 mysql_src".to_string()),
        lineage_text: Some("下载筛选".to_string()),
        ..item()
    };
    assert_eq!(
        full.meta(),
        "刚刚 · 12 ms · 返回 1,204 行 · MYSQL · 驱动 mysql_native · 源 mysql_src · 下载筛选"
    );
}

#[test]
fn failed_items_carry_the_reason() {
    let failed = HistoryItem {
        error: Some("no such column: nope".to_string()),
        ..item()
    };
    assert!(failed.failed(), "失败要能被列表标出来");
    assert!(
        failed.to_string().contains("no such column: nope"),
        "失败原因不能丢：{failed}"
    );
    // 列表第二行也要带原因（旧 `history_meta` 就是这个口径：预览变红不解释，原因在 meta 末尾）
    assert_eq!(
        failed.meta(),
        "刚刚 · 12 ms · 返回 1,204 行 · MYSQL · no such column: nope"
    );
    assert!(!item().failed());
}

#[test]
fn query_treats_blank_keywords_as_absent() {
    assert!(HistoryQuery::default().is_empty());
    assert_eq!(HistoryQuery::default().with_keyword("   ").keyword, None);
    assert_eq!(
        HistoryQuery::default()
            .with_keyword("  select  ")
            .keyword
            .as_deref(),
        Some("select"),
        "两侧空白去掉：拿带空白的串去匹配一条都查不出来"
    );
    assert!(
        !HistoryQuery {
            success: Some(false),
            ..HistoryQuery::default()
        }
        .is_empty(),
        "只看失败也是有效条件"
    );
    assert!(
        !HistoryQuery {
            favorites_only: true,
            ..HistoryQuery::default()
        }
        .is_empty(),
        "只看收藏也是有效条件"
    );
}
