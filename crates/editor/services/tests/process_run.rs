// 责任: 断言进程执行的数据面——解码/切块（跨平台纯函数）+ 真起进程的退出码、stdin、流分离、
//       超时与取消、以及「子进程树被杀」（Windows 专用，其它平台自动跳过）。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use editor_model::session::RunSpec;
use rds_editor_services::process::{self, CancelProbe, ProcessOutcome};

// ---- 纯函数：解码与切块（两个平台都跑）----

#[test]
fn decode_utf8_text_is_marked_clean() {
    let (text, non_utf8) = process::decode("退出码 0\n".as_bytes());
    assert_eq!(text, "退出码 0\n");
    assert!(!non_utf8);
}

#[test]
fn decode_non_utf8_bytes_are_lossy_but_flagged() {
    // 单个 0xFF 不是合法 UTF-8 任何前缀 → 替换字符，且必须如实标记
    let (text, non_utf8) = process::decode(&[b'o', b'k', 0xFF]);
    assert!(non_utf8, "非 UTF-8 字节必须被标出来");
    assert!(text.starts_with("ok"), "actual: {text}");
}

#[test]
fn split_chunks_never_breaks_a_character() {
    let text = "a汉b汉c";
    let chunks = process::split_chunks(text, 4);
    assert_eq!(chunks.concat(), text);
    for chunk in &chunks {
        assert!(
            chunk.len() <= 4 || chunk.chars().count() == 1,
            "块: {chunk}"
        );
    }
}

#[test]
fn split_chunks_with_zero_limit_still_one_char_per_chunk() {
    let chunks = process::split_chunks("汉字", 0);
    assert_eq!(chunks, vec!["汉", "字"]);
}

#[test]
fn split_chunks_returns_nothing_for_empty_text() {
    assert!(process::split_chunks("", 10).is_empty());
}

// ---- 真起进程（Windows）----

#[cfg(windows)]
fn cmd(script: &str) -> RunSpec {
    RunSpec::new("cmd").with_args(["/C", script])
}

#[cfg(windows)]
#[tokio::test]
async fn code_goes_through_stdin_and_comes_back_on_stdout() {
    let outcome = process::run(&cmd("more"), "hello-m27\r\n", 5_000, None)
        .await
        .expect("spawn more");
    assert_eq!(outcome.exit_code, Some(0));
    assert!(
        outcome.stdout.contains("hello-m27"),
        "stdout 没有回显: {:?}",
        outcome.stdout
    );
    assert!(outcome.stderr.is_empty());
    assert!(!outcome.timed_out && !outcome.cancelled);
}

#[cfg(windows)]
#[tokio::test]
async fn exit_code_is_reported_as_is() {
    let outcome = process::run(&cmd("exit 3"), "", 5_000, None)
        .await
        .expect("spawn cmd");
    assert_eq!(outcome.exit_code, Some(3));
    assert!(!outcome.succeeded());
    assert!(
        outcome.summary().contains("退出码 3"),
        "{}",
        outcome.summary()
    );
}

#[cfg(windows)]
#[tokio::test]
async fn stderr_is_kept_apart_from_stdout() {
    let outcome = process::run(&cmd("echo oops 1>&2"), "", 5_000, None)
        .await
        .expect("spawn cmd");
    assert!(
        outcome.stderr.contains("oops"),
        "stderr: {:?}",
        outcome.stderr
    );
    assert!(
        !outcome.stdout.contains("oops"),
        "stdout: {:?}",
        outcome.stdout
    );
}

#[cfg(windows)]
#[tokio::test]
async fn timeout_kills_and_reports_it() {
    let started = Instant::now();
    let outcome = process::run(&cmd("ping -n 30 127.0.0.1"), "", 800, None)
        .await
        .expect("spawn ping");
    assert!(outcome.timed_out, "{}", outcome.summary());
    assert!(!outcome.cancelled);
    assert_eq!(outcome.exit_code, None, "被杀出来的码不能当脚本结论");
    let kill = outcome.kill.expect("超时必须留下终止结论");
    assert!(kill.succeeded, "kill: {kill:?}");
    assert!(started.elapsed() < Duration::from_secs(6), "退出太慢");
}

#[cfg(windows)]
#[tokio::test]
async fn cancel_probe_stops_the_child() {
    let flag = Arc::new(AtomicBool::new(false));
    let setter = {
        let flag = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, Ordering::SeqCst);
        })
    };
    let probe: CancelProbe = {
        let flag = flag.clone();
        Arc::new(move || flag.load(Ordering::SeqCst))
    };
    let outcome = process::run(&cmd("ping -n 30 127.0.0.1"), "", 30_000, Some(probe))
        .await
        .expect("spawn ping");
    setter.join().expect("setter");
    assert!(outcome.cancelled, "{}", outcome.summary());
    assert!(!outcome.timed_out);
    assert!(
        outcome.duration_ms < 5_000,
        "取消太慢: {} ms",
        outcome.duration_ms
    );
    assert!(outcome.kill.expect("取消必须留下终止结论").succeeded);
}

/// 树的证据：外层 `cmd` 起一个**孙进程** `cmd`（循环往 beat.txt 追加 tick），
/// 到点杀树后孙进程必须死 —— 判据不是"外层退出码"，而是 beat.txt 不再增长。
#[cfg(windows)]
#[tokio::test]
async fn tree_kill_leaves_no_grandchild_writing() {
    let dir = probe_dir("tree-kill");
    let beat = dir.join("beat.txt");
    let batch = dir.join("loop.cmd");
    std::fs::write(
        &batch,
        "@echo off\r\n:again\r\necho tick>>\"%~dp0beat.txt\"\r\nping -n 2 127.0.0.1 >nul\r\ngoto again\r\n",
    )
    .expect("write batch");

    let script = format!("start /b /wait cmd /C {}", batch.display());
    let outer = RunSpec::new("cmd")
        .with_args(["/C", script.as_str()])
        .with_cwd(dir.clone());
    let outcome: ProcessOutcome = process::run(&outer, "", 2_500, None)
        .await
        .expect("spawn outer cmd");
    assert!(outcome.timed_out, "{}", outcome.summary());
    assert!(outcome.kill.as_ref().expect("kill report").succeeded);

    let size_after_kill = beat_size(&beat);
    assert!(
        size_after_kill > 0,
        "孙进程在杀之前没写过任何 tick → 这次断言不成立"
    );
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let size_later = beat_size(&beat);
    assert_eq!(
        size_after_kill, size_later,
        "树没杀干净：孙进程还在写 beat.txt（{} → {} 字节）",
        size_after_kill, size_later
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[tokio::test]
async fn missing_program_is_an_error_not_a_fake_success() {
    let spec = RunSpec::new("definitely-not-a-program-m27");
    let error = match process::run(&spec, "", 2_000, None).await {
        Ok(outcome) => panic!("不存在的程序不该成功: {}", outcome.summary()),
        Err(error) => error,
    };
    assert!(error.message().contains("启动失败"), "{}", error.message());
}

#[cfg(windows)]
fn probe_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rds-editor-m27-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("create probe dir");
    dir
}

#[cfg(windows)]
fn beat_size(path: &PathBuf) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}
