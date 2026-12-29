// 责任: 元数据模块的单测——绑定解析七档、书签四态、锚点稳定性、编解码往返与版本判断、
// 文件内声明的从严解析。

use crate::meta::codec::{self, VersionNote};
use crate::meta::declaration;
use crate::meta::resolve::{self, BookmarkState, Resolution};
use crate::meta::types::{
    BindingIntent, Bookmark, ConnFingerprint, ConnIdentity, DocMeta, LocalDocState, Pinned,
};

fn identity(id: &str, dialect: &str, digest: &str, database: Option<&str>) -> ConnIdentity {
    ConnIdentity {
        id: id.to_string(),
        label: format!("{id}-label"),
        dialect: dialect.to_string(),
        endpoint_digest: digest.to_string(),
        database: database.map(str::to_string),
    }
}

fn fingerprint(dialect: &str, digest: &str, database: Option<&str>) -> ConnFingerprint {
    ConnFingerprint {
        dialect: dialect.to_string(),
        endpoint_digest: digest.to_string(),
        database: database.map(str::to_string),
        label: "pg-prod".to_string(),
    }
}

#[test]
fn pinned_wins_and_is_never_downgraded() {
    let candidates = vec![
        identity("G_pg", "postgres", "d1", Some("app")),
        identity("G_pg2", "postgres", "d2", Some("app")),
    ];
    let intent = BindingIntent {
        declared: Some(fingerprint("postgres", "d2", Some("app"))),
        pinned: Some(Pinned {
            id: "G_pg".to_string(),
            fingerprint: None,
        }),
    };
    assert_eq!(
        resolve::resolve_binding(Some(&intent), None, &candidates),
        Resolution::Pinned {
            id: "G_pg".to_string()
        }
    );

    // 钉住的连接不在了：不自动换到指纹命中的那条
    let intent = BindingIntent {
        declared: Some(fingerprint("postgres", "d2", Some("app"))),
        pinned: Some(Pinned {
            id: "G_gone".to_string(),
            fingerprint: None,
        }),
    };
    assert_eq!(
        resolve::resolve_binding(Some(&intent), None, &candidates),
        Resolution::PinnedMissing {
            id: "G_gone".to_string()
        }
    );
}

#[test]
fn exact_weak_memory_unbound_are_ordered() {
    let candidates = vec![
        identity("G_a", "postgres", "same", Some("app")),
        identity("G_b", "postgres", "other", Some("legacy")),
        identity("G_c", "mysql", "same", Some("app")),
    ];

    let intent = BindingIntent {
        declared: Some(fingerprint("postgres", "same", Some("app"))),
        pinned: None,
    };
    assert_eq!(
        resolve::resolve_binding(Some(&intent), Some("G_b"), &candidates),
        Resolution::Exact {
            id: "G_a".to_string()
        }
    );

    // 端点摘要对不上，只剩方言 + 库名唯一 → 弱匹配
    let intent = BindingIntent {
        declared: Some(fingerprint("postgres", "unknown", Some("legacy"))),
        pinned: None,
    };
    assert_eq!(
        resolve::resolve_binding(Some(&intent), Some("G_a"), &candidates),
        Resolution::Weak {
            id: "G_b".to_string()
        }
    );

    // 指纹落空、记忆命中
    let intent = BindingIntent {
        declared: Some(fingerprint("sqlite", "unknown", Some("x.db"))),
        pinned: None,
    };
    assert_eq!(
        resolve::resolve_binding(Some(&intent), Some("G_c"), &candidates),
        Resolution::Memory {
            id: "G_c".to_string()
        }
    );

    // 什么都没有
    assert_eq!(
        resolve::resolve_binding(None, Some("G_missing"), &candidates),
        Resolution::Unbound
    );
}

#[test]
fn ambiguous_lists_candidates_sorted() {
    let candidates = vec![
        identity("G_z", "postgres", "d", Some("app")),
        identity("G_x", "postgres", "d", Some("app")),
    ];
    let intent = BindingIntent {
        declared: Some(fingerprint("postgres", "d", Some("app"))),
        pinned: None,
    };
    assert_eq!(
        resolve::resolve_binding(Some(&intent), None, &candidates),
        Resolution::Ambiguous {
            ids: vec!["G_x".to_string(), "G_z".to_string()]
        }
    );
}

#[test]
fn anchor_is_trim_normalized_and_stable() {
    assert_eq!(
        resolve::anchor_of("  select 1  "),
        resolve::anchor_of("select 1")
    );
    assert_eq!(resolve::anchor_of(""), "");
    assert_eq!(resolve::anchor_of("   "), "");
    assert_ne!(
        resolve::anchor_of("select 1"),
        resolve::anchor_of("select 2")
    );
    // 同一文本重复求值必须一致（不含随机种子）
    assert_eq!(
        resolve::anchor_of("select 1"),
        resolve::anchor_of("select 1")
    );
}

#[test]
fn bookmarks_keep_drift_or_lost() {
    let lines = ["// new", "// new", "fn a() {", "    run();", "}"];
    let kept = Bookmark {
        line: 4,
        label: "run".to_string(),
        anchor: resolve::anchor_of("    run();"),
    };
    let drift = Bookmark {
        line: 1,
        label: "run-again".to_string(),
        anchor: resolve::anchor_of("    run();"),
    };
    let lost = Bookmark {
        line: 2,
        label: "gone".to_string(),
        anchor: resolve::anchor_of("never in this file"),
    };

    let placed = resolve::place_bookmarks(&[kept, drift, lost], &lines);
    assert_eq!(placed.len(), 3);

    // 第一个占到第 4 行（Kept）
    assert_eq!(placed[0].line, 4);
    assert_eq!(placed[0].state, BookmarkState::Kept);
    // 第二个同锚点只能落到别的行：锚点全被占用 → 判丢失（不抢同一行）
    assert_eq!(placed[1].state, BookmarkState::Lost);
    assert_eq!(placed[2].state, BookmarkState::Lost);
}

#[test]
fn drifted_bookmark_finds_nearest_line() {
    let lines = [
        "// new",
        "// new",
        "fn a() {",
        "    run();",
        "}",
        "    run();",
    ];
    let drift = Bookmark {
        line: 1,
        label: "run".to_string(),
        anchor: resolve::anchor_of("    run();"),
    };
    let placed = resolve::place_bookmarks(&[drift], &lines);
    assert_eq!(placed[0].line, 4);
    assert_eq!(placed[0].state, BookmarkState::Drifted);
    assert_eq!(placed[0].anchor, resolve::anchor_of("    run();"));
}

#[test]
fn blank_line_bookmark_falls_back_to_line_number() {
    let lines = ["a", "   ", "c"];
    let bookmark = Bookmark {
        line: 2,
        label: "blank".to_string(),
        anchor: String::new(),
    };
    let placed = resolve::place_bookmarks(&[bookmark], &lines);
    assert_eq!(placed[0].line, 2);
    assert_eq!(placed[0].state, BookmarkState::Kept);
}

#[test]
fn doc_meta_round_trips_and_empty_stays_minimal() {
    let empty = DocMeta::default();
    assert!(empty.is_empty());
    let value = codec::doc_meta_to_value(&empty).expect("serialize");
    assert_eq!(value, serde_json::json!({ "schema_version": 2 }));

    let mut meta = DocMeta {
        language: Some("sql".to_string()),
        mode: Some("analysis".to_string()),
        tab_size: Some(4),
        ..Default::default()
    };
    meta.bookmarks.push(Bookmark {
        line: 3,
        label: "here".to_string(),
        anchor: resolve::anchor_of("select 1"),
    });
    meta.binding = Some(BindingIntent {
        declared: Some(fingerprint("postgres", "d", Some("app"))),
        pinned: None,
    });
    assert!(!meta.is_empty());

    let value = codec::doc_meta_to_value(&meta).expect("serialize");
    let back = codec::doc_meta_from_value(&value).expect("deserialize");
    assert_eq!(meta, back);
}

#[test]
fn mode_alone_makes_meta_worth_saving() {
    let meta = DocMeta {
        mode: Some("sql".to_string()),
        ..Default::default()
    };
    assert!(!meta.is_empty(), "只切模式也必须建 sidecar，否则重开记不住");

    let value = codec::doc_meta_to_value(&meta).expect("serialize");
    assert_eq!(value["mode"], serde_json::json!("sql"));
    // 未写的字段照旧不落（不因新增 mode 就把整份结构铺出来）
    assert!(value.get("language").is_none());
    let back = codec::doc_meta_from_value(&value).expect("deserialize");
    assert_eq!(back.mode.as_deref(), Some("sql"));
}

#[test]
fn version_notes_are_reported_without_refusing() {
    let mut meta = DocMeta::default();
    assert_eq!(codec::version_of(&meta), VersionNote::Current);
    meta.schema_version = 1;
    assert_eq!(codec::version_of(&meta), VersionNote::Legacy { stored: 1 });
    meta.schema_version = 9;
    assert_eq!(codec::version_of(&meta), VersionNote::Forward { stored: 9 });

    // 超前版本读得出多少算多少
    let mut value = codec::doc_meta_to_value(&DocMeta::default()).expect("serialize");
    value["schema_version"] = serde_json::json!(9);
    let back = codec::doc_meta_from_value(&value).expect("deserialize");
    assert_eq!(back.schema_version, 9);
}

#[test]
fn local_state_round_trips_and_empty_stays_minimal() {
    let empty = LocalDocState::default();
    assert!(empty.is_empty());
    let value = codec::local_state_to_value(&empty).expect("serialize");
    assert_eq!(value, serde_json::json!({}));

    let mut state = LocalDocState {
        execution_mode: Some("all".to_string()),
        ..Default::default()
    };
    state.view.folds.push(crate::meta::types::FoldSpan {
        start_line: 0,
        end_line: 3,
    });
    state.result.column_widths.push(("id".to_string(), 120.0));
    assert!(!state.is_empty());

    let value = codec::local_state_to_value(&state).expect("serialize");
    let back = codec::local_state_from_value(&value).expect("deserialize");
    assert_eq!(state, back);
}

#[test]
fn declarations_come_from_the_first_comment_block_only() {
    let text = "-- @rds:connection=pg-prod\n-- @rds:env=dev\nselect 1;\n-- @rds:connection=other\n";
    let decl = declaration::parse(text);
    assert_eq!(decl.connection.as_deref(), Some("pg-prod"));
    assert_eq!(decl.env.as_deref(), Some("dev"));

    // 正文之后才出现的声明不算
    let decl = declaration::parse("select 1;\n-- @rds:connection=late\n");
    assert!(decl.is_empty());

    // 第一个非空行不是注释 → 整份文件不认
    let decl = declaration::parse("\n\nselect 1; -- @rds:connection=x\n");
    assert!(decl.is_empty());
}

#[test]
fn declarations_accept_hash_comments_and_reject_unknown_keys() {
    let decl = declaration::parse("#    @rds:connection =  duck \n# @rds:unknown=1\n");
    assert_eq!(decl.connection.as_deref(), Some("duck"));
    assert_eq!(decl.env, None, "未知键忽略");

    // 空值 = 未声明
    let decl = declaration::parse("-- @rds:connection=\n");
    assert!(decl.is_empty());
}

#[test]
fn declarations_must_sit_within_the_head_budget() {
    let mut text = String::new();
    for _ in 0..21 {
        text.push_str("-- filler\n");
    }
    text.push_str("-- @rds:connection=too-late\n");
    assert!(
        declaration::parse(&text).is_empty(),
        "声明必须在文件头 20 行注释内"
    );

    // 空行不占预算
    let mut text = String::new();
    for index in 0..19 {
        text.push_str(&format!("-- filler{index}\n"));
    }
    text.push('\n');
    text.push_str("-- @rds:connection=ok\n");
    assert_eq!(declaration::parse(&text).connection.as_deref(), Some("ok"));
}
