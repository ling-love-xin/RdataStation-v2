// 责任: 逐格输出账（`editor_cell_outputs`）的对外行为——正文指纹、提交时定下的指纹如何
//       挂到卡上、编辑后重扫怎么标陈旧 / 裁掉已删除的格。
//
// 为什么在集成测试里而不是 `src` 的 `#[cfg(test)]`：这几条只用公开面（`fingerprint(s)` /
// `intend` / `started` / `finish` / `rescan`），放在 crates 外面同样能验，而且不占用
// lib test 的编译通道（那条通道曾被并行的半成品改动卡住）。

use editor_model::ids::DocumentId;
use editor_model::result::{Envelope, Outcome, Stream};
use rds_app::editor_cell_outputs::{fingerprint, fingerprints, CellOutputs, CellState, Rescan};

fn doc() -> DocumentId {
    DocumentId::new("note-1")
}

fn message(text: &str) -> Outcome {
    Outcome::Message(text.to_string())
}

fn envelope(handle: &str, outcome: Outcome) -> Envelope {
    Envelope::new(doc().as_str(), handle, None, outcome)
}

/// 同一段正文永远同一个数（不随 Rust 版本变）；只认正文，不认标题 / 语言提示
#[test]
fn fingerprint_is_stable_and_follows_the_body_only() {
    assert_eq!(fingerprint("print(1)\n"), fingerprint("print(1)\n"));
    assert_ne!(fingerprint("print(1)\n"), fingerprint("print(2)\n"));
    assert_eq!(
        fingerprint(""),
        0xcbf2_9ce4_8422_2325,
        "空串是 FNV-1a 的初值（算法写死在纸面上）"
    );

    let a = fingerprints("# %% 标题一 [python]\nx = 1\n# %%\ny = 2\n");
    let b = fingerprints("# %% 改名了 [sql] 说明\nx = 1\n# %%\ny = 2\n");
    assert_eq!(a, b, "标题与语言提示不参与指纹：输出是代码跑出来的");
    assert_eq!(a.len(), 2, "两格两个指纹");
    assert_ne!(a[0], a[1]);
}

/// 提交时定下的指纹，`Started` / `finish` 建卡时取走（不许拿编辑后的正文去盖）
#[test]
fn intend_hands_the_fingerprint_to_the_card_that_started() {
    let mut cells = CellOutputs::new();
    assert!(cells.intend(&doc(), "cell-0-1", 41));
    assert!(!cells.intend(&doc(), "run-3", 7), "不是格句柄不记");
    cells.started(&doc(), "cell-0-1");
    assert_eq!(
        cells.get(&doc(), "cell-0-1").and_then(|c| c.fingerprint()),
        Some(41),
        "受理时取走提交那一刻的指纹"
    );

    // 进程后端可能从不发 `Started`：`finish` 补建卡时同样要取走
    cells.intend(&doc(), "cell-1-2", 42);
    cells.finish(&envelope("cell-1-2", message("ok")));
    assert_eq!(
        cells.get(&doc(), "cell-1-2").and_then(|c| c.fingerprint()),
        Some(42)
    );
}

/// 重扫：正文变了的卡标陈旧（没变的不动）、格没了的卡删掉
#[test]
fn rescan_marks_the_edited_cell_stale_and_prunes_the_gone_one() {
    let text = "# %%\na = 1\n# %%\nb = 2\n";
    let fps = fingerprints(text);
    let mut cells = CellOutputs::new();
    cells.intend(&doc(), "cell-0-1", fps[0]);
    cells.started(&doc(), "cell-0-1");
    cells.finish(&envelope("cell-0-1", message("1")));
    cells.intend(&doc(), "cell-1-1", fps[1]);
    cells.started(&doc(), "cell-1-1");
    cells.finish(&envelope("cell-1-1", message("2")));

    // 正文没动：一张都不标、一张都不删（宿主据此不重绘）
    assert_eq!(cells.rescan(&doc(), text), Rescan::default());
    assert!(!cells.rescan(&doc(), text).touched());

    // 改第 2 格
    let edited = "# %%\na = 1\n# %%\nb = 3\n";
    assert_eq!(
        cells.rescan(&doc(), edited),
        Rescan {
            marked: 1,
            pruned: 0
        },
        "只标被改的那格"
    );
    assert_eq!(
        cells.get(&doc(), "cell-0-1").map(|c| c.state.clone()),
        Some(CellState::Done {
            in_n: None,
            elapsed_ms: None
        }),
        "没改的格保持原状态"
    );
    assert_eq!(
        cells.get(&doc(), "cell-1-1").map(|c| c.state.clone()),
        Some(CellState::Stale)
    );

    // 删掉第 2 格：卡跟着走（删格即删输出，与 Jupyter 同口径）
    assert_eq!(
        cells.rescan(&doc(), "# %%\na = 1\n"),
        Rescan {
            marked: 0,
            pruned: 1
        }
    );
    assert_eq!(cells.len(), 1);
    // 陈旧是黏性的：改回原样也不摘徽标，重跑一次才归位（同 Jupyter 的 outdated 口径）
    assert_eq!(
        cells.rescan(&doc(), text),
        Rescan {
            marked: 0,
            pruned: 0
        },
        "文字改回去也不再动它"
    );
}

/// 正在跑哪一格：只认"已受理、终态没到"的卡
#[test]
fn running_names_the_cell_between_started_and_finished() {
    let mut cells = CellOutputs::new();
    assert_eq!(cells.running(&doc()), None, "没有卡就没有格在跑");

    cells.intend(&doc(), "cell-1-1", 7);
    assert_eq!(cells.running(&doc()), None, "只是提交了、卡还没建：不算在跑");

    cells.started(&doc(), "cell-1-1");
    assert_eq!(cells.running(&doc()), Some(1));

    cells.finish(&envelope("cell-1-1", message("ok")));
    assert_eq!(cells.running(&doc()), None, "终态到了就不在跑");

    // 别的文档的卡不算数
    cells.started(&DocumentId::new("note-2"), "cell-0-1");
    assert_eq!(cells.running(&doc()), None);
}

/// 只认流：`stream` 累积口径没被这次改动碰坏（`Stream` 位仍在终态里）
#[test]
fn a_finished_stream_still_backfills_an_empty_one() {
    let mut cells = CellOutputs::new();
    cells.intend(&doc(), "cell-0-1", 7);
    cells.finish(&envelope(
        "cell-0-1",
        Outcome::Stream(vec![editor_model::result::StreamChunk::new(
            Stream::Stdout,
            "done\n",
        )]),
    ));
    let card = cells.get(&doc(), "cell-0-1").expect("补建");
    assert_eq!(card.stream, "done\n");
    assert_eq!(card.fingerprint(), Some(7), "补建的卡也要带上提交时的指纹");
}
