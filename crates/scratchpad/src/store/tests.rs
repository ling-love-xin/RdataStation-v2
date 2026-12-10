//! Unit tests for `ScratchpadStore` (previously inline in `store.rs`).

use std::path::PathBuf;


use crate::models::{
    BookmarkScope, DiffLineKind, ReplaceRequest, REPLACE_PLAN_HUNKS_PER_FILE,
};


use super::replace::*;
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// 创建独立临时项目目录（避免测试间干扰）。
    fn temp_project(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rds_scratchpad_{}_{}_{}",
            tag,
            std::process::id(),
            n
        ));
        std::fs::create_dir_all(&dir).expect("create temp project");
        dir
    }

    #[tokio::test]
    async fn module_root_and_meta_isolated() {
        let project = temp_project("root");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        store.create_entry("a.sql", None, false).await.unwrap();
        store.create_entry("sub", None, true).await.unwrap();

        // 模块根 = 项目根下可见的 `scratchpad/`；内部元数据在 `.RSmeta/scratchpad`。
        assert!(project.join(MODULE_DIR_NAME).join("a.sql").is_file());
        assert!(paths::ProjectPaths::new(&project).scratchpad_meta_dir().is_dir());

        let entries = store.list_local_entries(2).await.unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.name.clone()).collect();
        assert!(names.contains(&"a.sql".to_string()));
        assert!(names.contains(&"sub".to_string()));
        assert!(
            !names.iter().any(|n| n.starts_with('.')),
            "隐藏/内部目录不应出现在树中: {names:?}"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn internal_paths_are_blocked() {
        let project = temp_project("guard");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        assert!(
            store
                .read_file(".RSmeta/scratchpad/config.json")
                .await
                .is_err()
        );
        assert!(store.read_file("../outside.txt").await.is_err());
        assert!(
            store
                .create_entry("x.sql", Some(".RSmeta"), false)
                .await
                .is_err()
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn trash_is_project_level_with_origin() {
        let project = temp_project("trash");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store.create_entry("doomed.sql", None, false).await.unwrap();

        store.delete_entry("doomed.sql").await.unwrap();
        assert!(!project.join(MODULE_DIR_NAME).join("doomed.sql").exists());

        let entries = store.list_trash().await.unwrap();
        let entry = entries
            .iter()
            .find(|e| e.manifest.name == "doomed.sql")
            .expect("回收站应含 doomed.sql");
        assert_eq!(entry.manifest.origin, ORIGIN_SCRATCHPAD);
        assert_eq!(entry.manifest.original_rel_path, "doomed.sql");
        assert!(
            paths::ProjectPaths::new(&project)
                .trash_dir()
                .join(&entry.manifest.id)
                .join("payload")
                .exists()
        );

        let id = entry.manifest.id.clone();
        store.restore_from_trash(&id).await.unwrap();
        assert!(project.join(MODULE_DIR_NAME).join("doomed.sql").is_file());
        assert!(store.list_trash().await.unwrap().is_empty());

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn restore_refuses_other_module_entries() {
        let project = temp_project("other_origin");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        // 模拟资源模块删除的文件（由同一项目级回收站收录）。
        let resources = project.join("resources");
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::write(resources.join("keep.sql"), "select 1").unwrap();
        let entry = store
            .trash()
            .move_to_trash(&resources.join("keep.sql"), "resources", "keep.sql")
            .await
            .unwrap();

        assert!(store.restore_from_trash(&entry.manifest.id).await.is_err());

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn external_reference_persists_and_reports_status() {
        let project = temp_project("ref");
        let existing = project.join("linked");
        std::fs::create_dir_all(&existing).unwrap();

        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store
            .add_external_reference("已存在".into(), existing.clone())
            .await
            .unwrap();
        store
            .add_external_reference("已丢失".into(), project.join("nope"))
            .await
            .unwrap();

        assert!(
            paths::ProjectPaths::new(&project)
                .scratchpad_meta_dir()
                .join(CONFIG_FILE)
                .is_file()
        );

        let statuses = store.external_reference_status().await.unwrap();
        assert_eq!(statuses.len(), 2);
        assert!(statuses.iter().any(|s| s.alias == "已存在" && s.exists));
        assert!(statuses.iter().any(|s| s.alias == "已存在" && s.is_dir));
        assert!(statuses.iter().any(|s| s.alias == "已丢失" && !s.exists));

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn bound_connections_roundtrip() {
        let project = temp_project("bind");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        store
            .bind_connections("q.sql", vec!["P_1".to_string(), "G_2".to_string()])
            .await
            .unwrap();

        let reloaded = ScratchpadStore::new(project.clone());
        // file_meta 已迁 per-file sidecar（第③步迁移后 config.json 不再存绑定）：
        // 读侧走 `file_meta()`（读 sidecar），`load_config()` 只读 config.json。
        let meta = reloaded.file_meta("q.sql").await.unwrap();
        assert_eq!(
            meta.bound_connections,
            vec!["P_1".to_string(), "G_2".to_string()]
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn file_meta_roundtrip_covers_binding_and_last_execution() {
        let project = temp_project("meta");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        // 没绑定、没执行过的草稿是常态：返回默认值，不报错。
        let fresh = store.file_meta("q.sql").await.unwrap();
        assert!(fresh.bound_connections.is_empty());
        assert_eq!(fresh.preferred_connection(), None);

        store
            .bind_connections("q.sql", vec!["P_1".to_string()])
            .await
            .unwrap();
        assert_eq!(
            store
                .file_meta("q.sql")
                .await
                .unwrap()
                .preferred_connection(),
            Some("P_1")
        );

        // 执行回存：显式绑定保留，最近执行补齐；换实例读回，确认已落盘。
        store
            .update_file_meta("q.sql", Some("G_9".to_string()))
            .await
            .unwrap();
        let reloaded = ScratchpadStore::new(project.clone());
        let meta = reloaded.file_meta("q.sql").await.unwrap();
        assert_eq!(meta.bound_connections, vec!["P_1".to_string()]);
        assert_eq!(meta.last_connection_id.as_deref(), Some("G_9"));
        assert!(meta.last_executed_at.is_some(), "执行时间应被记下");
        assert_eq!(
            meta.preferred_connection(),
            Some("P_1"),
            "预选看显式绑定，执行记录只做回退"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn diff_with_content_classifies_lines_and_numbers_sides() {
        let project = temp_project("diff");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store.create_entry("q.sql", None, false).await.unwrap();
        store
            .save_file("q.sql", "select 1\nselect 2\n")
            .await
            .unwrap();

        let result = store
            .diff_with_content("q.sql", "select 1\nselect 3\n", "磁盘", "编辑器")
            .await
            .unwrap();

        assert_eq!(result.left_label, "磁盘");
        assert_eq!(result.right_label, "编辑器");
        assert!(
            result.lines.iter().any(|l| {
                l.kind == DiffLineKind::Unchanged && l.content.trim_end() == "select 1"
            })
        );
        assert!(
            result
                .lines
                .iter()
                .any(|l| l.kind == DiffLineKind::Removed && l.content.contains("select 2"))
        );
        assert!(
            result
                .lines
                .iter()
                .any(|l| l.kind == DiffLineKind::Added && l.content.contains("select 3"))
        );

        // 两侧行号各自编号：新增行没有左侧行号，删除行没有右侧行号。
        let added = result
            .lines
            .iter()
            .find(|l| l.kind == DiffLineKind::Added)
            .unwrap();
        assert!(added.line_number_left.is_none());
        assert!(added.line_number_right.is_some());
        let removed = result
            .lines
            .iter()
            .find(|l| l.kind == DiffLineKind::Removed)
            .unwrap();
        assert!(removed.line_number_left.is_some());
        assert!(removed.line_number_right.is_none());

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn relative_path_of_maps_editor_paths_back_into_the_module() {
        let project = temp_project("relpath");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store.create_entry("q.sql", None, false).await.unwrap();
        store.create_entry("sub", None, true).await.unwrap();
        store
            .create_entry("deep.sql", Some("sub"), false)
            .await
            .unwrap();

        let root = store.scratchpad_dir();
        assert_eq!(
            store.relative_path_of(&root.join("q.sql")),
            Some("q.sql".to_string())
        );
        assert_eq!(
            store.relative_path_of(&root.join("sub").join("deep.sql")),
            Some("sub/deep.sql".to_string()),
            "子目录用 `/` 连接（与条目相对路径同一口径）"
        );
        assert_eq!(store.relative_path_of(root), None, "模块根自身不是草稿");
        assert_eq!(
            store.relative_path_of(&project.join("other.sql")),
            None,
            "模块外的文件不是草稿"
        );
        assert_eq!(
            store.relative_path_of(&root.join(".tmp").join("x.sql")),
            None,
            "内部/隐藏路径不经 API 读写"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn draft_targets_only_keeps_files_inside_the_module() {
        let project = temp_project("targets");
        let store = ScratchpadStore::new(project.clone());
        let module = store.scratchpad_dir().to_path_buf();

        let targets = store.draft_targets([
            (module.join("q.sql"), Some("P_1".to_string())),
            (
                project.join("resources").join("r.sql"),
                Some("P_9".to_string()),
            ),
            (module.join("sub").join("a.sql"), None),
        ]);

        assert_eq!(
            targets,
            vec![
                ("q.sql".to_string(), Some("P_1".to_string())),
                ("sub/a.sql".to_string(), None),
            ],
            "只回写模块内的草稿；子目录用 `/` 连接"
        );
        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn draft_targets_let_the_last_receipt_win() {
        let project = temp_project("targets_last");
        let store = ScratchpadStore::new(project.clone());
        let draft = store.scratchpad_dir().join("q.sql");

        let targets = store.draft_targets([
            (draft.clone(), Some("P_1".to_string())),
            (draft, Some("G_2".to_string())),
        ]);

        assert_eq!(
            targets,
            vec![("q.sql".to_string(), Some("G_2".to_string()))],
            "同一份草稿多条回执：最后一次执行的那个连接生效"
        );
        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn copy_entry_recurses_and_avoids_name_collisions() {
        let project = temp_project("copy");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store.create_entry("dir", None, true).await.unwrap();
        store
            .create_entry("a.sql", Some("dir"), false)
            .await
            .unwrap();
        store.save_file("dir/a.sql", "select 1").await.unwrap();
        store.create_entry("sub", Some("dir"), true).await.unwrap();
        store
            .create_entry("b.txt", Some("dir/sub"), false)
            .await
            .unwrap();
        store.save_file("dir/sub/b.txt", "hi").await.unwrap();

        // 复制到模块根：同名再复制一次 → `dir_copy` → `dir_copy_1`。
        store.copy_entry("dir", "").await.unwrap();
        store.copy_entry("dir", "").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join(MODULE_DIR_NAME).join("dir_copy/a.sql")).unwrap(),
            "select 1",
            "文件夹递归复制应带上内容"
        );
        assert_eq!(
            std::fs::read_to_string(project.join(MODULE_DIR_NAME).join("dir_copy/sub/b.txt"))
                .unwrap(),
            "hi",
            "子目录也应递归复制"
        );
        assert!(project.join(MODULE_DIR_NAME).join("dir_copy_1").is_dir());

        // 复制到自身内部 → 拒绝（防递归无界）。
        assert!(store.copy_entry("dir", "dir").await.is_err());
        assert!(store.copy_entry("dir", "dir/sub").await.is_err());

        // 单文件跨目录复制：目标目录没有同名 → **保留原名**（2026-12-10 修：
        // 之前一律加 `_copy`，`root.sql` 复制进 `dir_copy` 会变成 `root_copy.sql`）。
        store.create_entry("root.sql", None, false).await.unwrap();
        store.save_file("root.sql", "select 2").await.unwrap();
        store.copy_entry("root.sql", "dir_copy").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join(MODULE_DIR_NAME).join("dir_copy/root.sql")).unwrap(),
            "select 2",
            "跨目录复制应保留原名"
        );

        // 再复制一次同一文件到同一目录：这次撞名 → 退回 `_copy` 避让。
        store.copy_entry("root.sql", "dir_copy").await.unwrap();
        assert!(
            project
                .join(MODULE_DIR_NAME)
                .join("dir_copy/root_copy.sql")
                .is_file(),
            "跨目录撞名才加 `_copy`"
        );

        // 同目录复制（目标是源文件所在目录）→ 必须 `_copy`，否则会撞上源文件自己。
        store.copy_entry("root.sql", "").await.unwrap();
        assert!(
            project
                .join(MODULE_DIR_NAME)
                .join("root_copy.sql")
                .is_file(),
            "同目录复制用 `_copy`"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    /// 回归：复制曾经卡 4 层，第 5 层起**静默丢弃**（复制出来的目录是半截的）。
    #[tokio::test]
    async fn copy_entry_keeps_content_below_four_levels() {
        let project = temp_project("copy_deep");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        // 手写 7 层嵌套（不走 create_entry，避免一路建到根下面多套一层语义）。
        let mut rel = String::new();
        for i in 0..7 {
            rel = if rel.is_empty() {
                format!("d{i}")
            } else {
                format!("{rel}/d{i}")
            };
        }
        let src = project.join(MODULE_DIR_NAME).join(&rel);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("deep.sql"), "select 7").unwrap();

        store.copy_entry("d0", "").await.unwrap();

        // 复制体在 `d0_copy`，内容相对路径是 `d1/…/d6/deep.sql`（`rel` 去掉首段 `d0`）。
        let tail = rel.strip_prefix("d0/").unwrap().to_string();
        assert_eq!(
            std::fs::read_to_string(
                project
                    .join(MODULE_DIR_NAME)
                    .join("d0_copy")
                    .join(&tail)
                    .join("deep.sql")
            )
            .unwrap(),
            "select 7",
            "整棵树都要复制，不能在中间某一层截断"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn replace_in_file_handles_case_regex_and_literal_dollar() {
        let project = temp_project("replace");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store.create_entry("a.sql", None, false).await.unwrap();
        store
            .save_file("a.sql", "select ID from t\nselect id from t\n")
            .await
            .unwrap();

        // 字面量 + 不区分大小写：两行都替掉，且替换串里的 `$` 不当作分组引用。
        let r = store
            .replace_in_file("a.sql", "id", "$key", false, false, false, false)
            .await
            .unwrap();
        assert_eq!(r.replaced, 2);
        let content = store.read_file("a.sql").await.unwrap();
        assert!(
            content.contains("select $key"),
            "字面量替换不解析 `$`：{content}"
        );

        // 区分大小写：仅匹配大写。
        let r = store
            .replace_in_file("a.sql", "KEY", "id", false, true, false, false)
            .await
            .unwrap();
        assert_eq!(r.replaced, 0, "区分大小写时不应命中 `$key`");

        // 正则分组引用。
        store
            .save_file("a.sql", "select a1, a2 from t\n")
            .await
            .unwrap();
        let r = store
            .replace_in_file("a.sql", "a([0-9])", "col_$1", true, true, false, false)
            .await
            .unwrap();
        assert_eq!(r.replaced, 2);
        assert!(
            store
                .read_file("a.sql")
                .await
                .unwrap()
                .contains("col_1, col_2")
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn replace_plan_is_read_only_and_execute_skips_stale_files() {
        let project = temp_project("replace_plan");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store.create_entry("a.sql", None, false).await.unwrap();
        store
            .save_file("a.sql", "select id from t\nselect id2 from t\n")
            .await
            .unwrap();
        let request = ReplaceRequest {
            query: "id".to_string(),
            replacement: "key".to_string(),
            case_sensitive: true,
            is_regex: false,
            whole_word: false,
            preserve_case: false,
            include: None,
            exclude: None,
        };

        // 计划：算出 2 处，给出行级对照与指纹，但盘上内容一字不改。
        let plan = store
            .plan_replace_in_file("a.sql", &request)
            .await
            .unwrap()
            .expect("有命中");
        assert_eq!(plan.hits, 2);
        assert_eq!(
            store.read_file("a.sql").await.unwrap(),
            "select id from t\nselect id2 from t\n",
            "计划阶段必须零写盘"
        );
        assert_eq!(plan.hunks.len(), 2);
        assert_eq!(plan.hunks[0].before, "select id from t");
        assert_eq!(plan.hunks[0].after, "select key from t");
        assert!(!plan.truncated);

        // 计划之后文件被改（模拟编辑器里又存了一次）→ 执行必须跳过，不覆盖。
        store
            .save_file("a.sql", "select id from t -- edited\n")
            .await
            .unwrap();
        let outcome = store
            .replace_in_file_if_unchanged("a.sql", &request, plan.fingerprint)
            .await
            .unwrap();
        assert!(outcome.stale, "指纹对不上要标 stale");
        assert_eq!(outcome.replaced, 0);
        assert_eq!(
            store.read_file("a.sql").await.unwrap(),
            "select id from t -- edited\n",
            "被改过的文件不得被覆盖"
        );

        // 重新出计划再执行：正常写回。
        let plan = store
            .plan_replace_in_file("a.sql", &request)
            .await
            .unwrap()
            .expect("有命中");
        let outcome = store
            .replace_in_file_if_unchanged("a.sql", &request, plan.fingerprint)
            .await
            .unwrap();
        assert!(!outcome.stale);
        assert_eq!(outcome.replaced, 1);
        assert_eq!(
            store.read_file("a.sql").await.unwrap(),
            "select key from t -- edited\n"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn replace_plan_hunks_are_capped() {
        // 一个文件 20 行命中，预览只给前 `REPLACE_PLAN_HUNKS_PER_FILE` 条并标截断。
        let before = (0..20)
            .map(|i| format!("select id{i} from t\n"))
            .collect::<String>();
        let after = before.replace("id", "key");
        let (hunks, truncated) = plan_hunks(&before, &after, REPLACE_PLAN_HUNKS_PER_FILE);
        assert_eq!(hunks.len(), REPLACE_PLAN_HUNKS_PER_FILE);
        assert!(truncated, "超过上限要标截断");
        assert_eq!(hunks[0].line, 1);
        assert_eq!(hunks[0].before, "select id0 from t");
        assert_eq!(hunks[0].after, "select key0 from t");
    }

    #[test]
    fn content_fingerprint_changes_with_content() {
        assert_eq!(content_fingerprint("abc"), content_fingerprint("abc"));
        assert_ne!(content_fingerprint("abc"), content_fingerprint("abd"));
        assert_ne!(content_fingerprint(""), content_fingerprint(" "));
    }

    #[tokio::test]
    async fn replace_in_file_preserves_case_like_vscode() {
        let project = temp_project("replace_pc");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store.create_entry("a.sql", None, false).await.unwrap();

        // 命中全大写（SELECT）→ 替换文本全大写；首字母大写（From）→ 首字母大写；
        // 小写（where）→ 原样。
        store
            .save_file("a.sql", "SELECT id FROM t\nselect id from t\nSelect x\n")
            .await
            .unwrap();
        let r = store
            .replace_in_file("a.sql", "(select|from)", "into", true, false, false, true)
            .await
            .unwrap();
        assert_eq!(r.replaced, 5, "SELECT/FROM/select/from/Select 共 5 处命中");
        let content = store.read_file("a.sql").await.unwrap();
        assert!(
            content.contains("INTO id INTO t"),
            "全大写命中应全大写：{content}"
        );
        assert!(
            content.contains("into id into t"),
            "小写命中应原样：{content}"
        );
        assert!(
            content.contains("Into x"),
            "首字母大写命中应首字母大写：{content}"
        );

        // 混合形态（SeLeCt）保持原样。
        store.save_file("a.sql", "SeLeCt 1\n").await.unwrap();
        let r = store
            .replace_in_file("a.sql", "select", "into", false, false, false, true)
            .await
            .unwrap();
        assert_eq!(r.replaced, 1);
        assert!(
            store.read_file("a.sql").await.unwrap().contains("into 1"),
            "混合大小写命中应原样替换：{}",
            store.read_file("a.sql").await.unwrap()
        );

        // 正则分组 + 保留大小写：展开捕获组后再按命中形态转换。
        // 注：regex crate 的 `$1` 后紧跟字母/下划线会当作命名组（`$1_y` → 组名 `1_y`，
        // 不存在则展开为空），故分组引用后接普通字符需用 `${1}` 花括号形式。
        store.save_file("a.sql", "col_A1\n").await.unwrap();
        let r = store
            .replace_in_file(
                "a.sql",
                "col_([A-Z])[0-9]",
                "x_${1}_y",
                true,
                true,
                false,
                true,
            )
            .await
            .unwrap();
        assert_eq!(r.replaced, 1);
        let content = store.read_file("a.sql").await.unwrap();
        assert!(
            content.contains("x_A_y"),
            "正则捕获组展开后再转换，实际内容：{content:?}"
        );

        // 未开保留大小写：原语义不变（全大写命中也按字面替换）。
        store.save_file("a.sql", "ABC\n").await.unwrap();
        let r = store
            .replace_in_file("a.sql", "abc", "def", false, false, false, false)
            .await
            .unwrap();
        assert_eq!(r.replaced, 1);
        assert!(
            store.read_file("a.sql").await.unwrap().contains("def"),
            "未开保留大小写按字面替换"
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn external_reference_relink_updates_path_only() {
        let project = temp_project("ref_relink");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store
            .add_external_reference("数据".into(), project.join("gone"))
            .await
            .unwrap();
        assert!(
            !store.external_reference_status().await.unwrap()[0].exists,
            "路径不存在时应报告失效"
        );

        let new_path = project.join("moved");
        store
            .update_external_reference_path("数据", new_path.clone())
            .await
            .unwrap();
        let status = &store.external_reference_status().await.unwrap()[0];
        assert_eq!(status.alias, "数据", "重新引用只改路径，不改别名");
        assert_eq!(status.path, new_path);
        // 旧路径变成“已存在”（仅路径替换，未知足切换）
        assert!(
            store
                .update_external_reference_path("不存在", new_path)
                .await
                .is_err()
        );

        std::fs::remove_dir_all(&project).ok();
    }

    #[tokio::test]
    async fn external_reference_rename_and_validation() {
        let project = temp_project("ref_rename");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        store
            .add_external_reference("旧名".into(), project.join("linked"))
            .await
            .unwrap();

        // 改名成功。
        store
            .rename_external_reference("旧名", "新名")
            .await
            .unwrap();
        let statuses = store.external_reference_status().await.unwrap();
        assert!(statuses.iter().any(|s| s.alias == "新名"));

        // 空别名 / 含分隔符 → 拒绍。
        assert!(store.rename_external_reference("新名", "  ").await.is_err());
        assert!(
            store
                .rename_external_reference("新名", "a/b")
                .await
                .is_err()
        );

        // 目标别名不存在 → 拒绝。
        assert!(
            store
                .rename_external_reference("不存在", "x")
                .await
                .is_err()
        );

        std::fs::remove_dir_all(&project).ok();
    }

    /// 测试里建 `scratchpad_tags` 表（迁移 025 的等价 DDL；生产由迁移系统建）。
    fn ensure_scratchpad_tags_table(store: &ScratchpadStore) {
        let table = store.project_tags().expect("open project tags");
        table
            .conn()
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS scratchpad_tags (
                    entry_id TEXT NOT NULL,
                    tag_id   TEXT NOT NULL,
                    PRIMARY KEY (entry_id, tag_id)
                );
                CREATE INDEX IF NOT EXISTS idx_scratchpad_tags_tag ON scratchpad_tags(tag_id);",
            )
            .expect("create scratchpad_tags");
    }

    /// 书签管理面扫描（2026-11-25）：读**集中 sidecar**（`.RSmeta/scratchpad/meta/`，
    /// 与编辑器书签、草稿箱自己的连接/标签同一份文件）；按（路径, 行号）升序，含便签
    /// label；无书签的文件不产生行。
    ///
    /// 只认集中 sidecar：文件旁旧位置 `.{name}.meta.json` 里的书签不再回退读取。
    #[tokio::test]
    async fn scan_bookmarks_reads_central_sidecars_only() {
        let project = temp_project("bookmarks");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        // a.sql：两个书签写在集中 sidecar；c.sql：只有文件旁旧位置的一份（不再回退，扫不到）。
        // sub/b.md 无书签；点前缀 sidecar 不进树、也不该出现在扫描里。
        let a = store.scratchpad_dir.join("a.sql");
        std::fs::write(&a, "select 1\nselect 2\n").unwrap();
        let central = sidecar_path_for(&project, "a.sql");
        std::fs::create_dir_all(central.parent().unwrap()).unwrap();
        let fm = file_meta::FileMeta {
            bookmarks: vec![
                file_meta::Bookmark { line: 1, label: "开头".into() },
                file_meta::Bookmark { line: 2, label: "第二段".into() },
            ],
            ..Default::default()
        };
        file_meta::write_meta_at(&central, &fm).unwrap();

        let c = store.scratchpad_dir.join("c.sql");
        std::fs::write(&c, "select 3\n").unwrap();
        file_meta::add_bookmark(&c, 1, "旧位置").unwrap();

        let sub = store.scratchpad_dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("b.md"), "note").unwrap();

        let rows = store.scan_bookmarks().await.unwrap();
        assert_eq!(rows.len(), 2, "只有 a.sql 的两条；文件旁旧落点不再回退");
        assert!(
            rows.iter().all(|row| row.scope == BookmarkScope::Scratchpad),
            "草稿箱行一律 Scratchpad 作用域"
        );
        assert_eq!(rows[0].relative_path, "a.sql");
        assert_eq!(rows[0].name, "a.sql");
        assert_eq!(rows[0].line, 1, "按行号升序");
        assert_eq!(rows[0].label, "开头");
        assert_eq!(rows[1].line, 2);
        assert_eq!(rows[1].label, "第二段");
    }

    /// 书签管理面第二段（2026-12-05）：项目内**非草稿箱**文件的书签在项目库
    /// `file_bookmarks` 表（编辑器侧写的），同一分组也要列——否则那些书签在 UI 上没有
    /// 管理入口，只有编辑器自己知道。作用域标的 Project，相对路径基准是项目根。
    #[tokio::test]
    async fn scan_bookmarks_also_lists_project_files_from_the_bookmark_table() {
        let project = temp_project("bookmarks_project");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();

        // 草稿箱一条（集中 sidecar）
        let a = store.scratchpad_dir.join("a.sql");
        std::fs::write(&a, "select 1\n").unwrap();
        let central = sidecar_path_for(&project, "a.sql");
        std::fs::create_dir_all(central.parent().unwrap()).unwrap();
        file_meta::write_meta_at(
            &central,
            &file_meta::FileMeta {
                bookmarks: vec![file_meta::Bookmark { line: 1, label: "草稿".into() }],
                ..Default::default()
            },
        )
        .unwrap();

        // 项目普通文件两条（编辑器侧落项目库）
        let queries = project.join("queries");
        std::fs::create_dir_all(&queries).unwrap();
        std::fs::write(queries.join("q.sql"), "select 1\nselect 2\n").unwrap();
        {
            use engine::persistence::file_bookmark_store::{BookmarkRow, FileBookmarkStore};
            let db = FileBookmarkStore::open_project(&project).unwrap();
            db.save(
                "queries/q.sql",
                &[
                    BookmarkRow { line: 2, label: "复核".into(), anchor: "b".into() },
                    BookmarkRow { line: 1, label: "开头".into(), anchor: "a".into() },
                ],
                1000,
            )
            .unwrap();
        }

        let rows = store.scan_bookmarks().await.unwrap();
        assert_eq!(rows.len(), 3, "草稿一条 + 项目两条");
        assert_eq!(rows[0].scope, BookmarkScope::Scratchpad, "草稿箱行在前");
        assert_eq!(rows[0].relative_path, "a.sql");
        assert_eq!(rows[1].scope, BookmarkScope::Project);
        assert_eq!(rows[1].relative_path, "queries/q.sql", "项目行的相对路径从项目根算");
        assert_eq!(
            rows[1].name, "queries/q.sql",
            "展示主文本用相对路径：项目里同名文件要分得清"
        );
        assert_eq!(rows[1].line, 1);
        assert_eq!(rows[2].line, 2);
        assert_eq!(rows[2].label, "复核");
    }

    #[tokio::test]
    async fn tag_attach_detach_and_read_back() {
        let project = temp_project("tags");
        let store = ScratchpadStore::new(project.clone());
        store.ensure_dir().await.unwrap();
        ensure_scratchpad_tags_table(&store);

        // 新建项目标签（scope=project）。
        let a = store.create_project_tag("报表").unwrap();
        let b = store.create_project_tag("重要").unwrap();
        assert_eq!(a.scope, tag::SCOPE_PROJECT, "草稿箱标签作用域 = project");
        // 同名活跃拒绝（部分唯一索引）。
        assert!(store.create_project_tag("报表").is_err());

        // 打标 + 读取（幂等：重复关联忽略）。
        store.attach_tag("drafts/a.sql", &a.id).unwrap();
        store.attach_tag("drafts/a.sql", &b.id).unwrap();
        store.attach_tag("drafts/a.sql", &a.id).unwrap();
        store.attach_tag("drafts/b.sql", &a.id).unwrap();
        let tags_a = store.tags_of_entry("drafts/a.sql").unwrap();
        assert_eq!(tags_a.len(), 2, "两条标签，重复打标不叠加");
        assert_eq!(tags_a[0].name, "报表", "按名称升序：报表在前");
        assert_eq!(tags_a[1].name, "重要");

        // 一次查全（列表筛选数据源）。
        let by_entry = store.tags_by_entry().unwrap();
        assert_eq!(by_entry.len(), 2, "两个条目各带标签");
        assert_eq!(by_entry["drafts/b.sql"][0].id, a.id);

        // 去标（不存在则无操作）。
        store.detach_tag("drafts/a.sql", &a.id).unwrap();
        store.detach_tag("drafts/a.sql", &a.id).unwrap();
        let tags_a = store.tags_of_entry("drafts/a.sql").unwrap();
        assert_eq!(tags_a.len(), 1);
        assert_eq!(tags_a[0].id, b.id);

        // 软删定义后读取侧过滤（规格 §5 D2：删除不清关联）。
        use ::tag::TagDefinitions as _;
        let table = store.project_tags().unwrap();
        table.delete_tag(&b.id).unwrap();
        let tags_a = store.tags_of_entry("drafts/a.sql").unwrap();
        assert!(tags_a.is_empty(), "定义软删后关联读取侧过滤掉");

        std::fs::remove_dir_all(&project).ok();
    }
