// 责任: 钉住"进程目标的空代码不该被当成错误"——程序与参数在 `RunSpec` 里，代码走 stdin 可留空；
//       连接 / 内核目标仍然拒绝空语句。用手动 spawner，无真 runtime。

use std::sync::Arc;

use editor_model::contract::exec::{ExecRequest, ExecService};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry;
use editor_model::result::Outcome;
use editor_model::session::{BackendKind, ExecTarget, RunSpec};

use rds_editor_runtime::exec::{ExecRuntime, Spawner};
use rds_editor_runtime::testing::FakeBackend;

fn noop_spawner() -> Arc<Spawner> {
    Arc::new(|_future: editor_model::contract::BoxFuture<'static, ()>| {})
}

fn process_request(handle: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new("doc-1"),
        handle,
        ExecTarget::Process(RunSpec::new("cmd").with_args(["/C", "echo hi"])),
        registry::PLAIN,
        "",
    )
}

#[test]
fn process_target_with_empty_code_is_accepted() {
    let runtime = ExecRuntime::new(noop_spawner()).with_backend(Arc::new(FakeBackend::new(
        BackendKind::Process,
        Outcome::Message("完成".to_string()),
    )));
    runtime
        .submit(process_request("p1"))
        .expect("进程目标不该因为空代码被拒");
}

#[test]
fn connection_target_with_empty_code_is_still_rejected() {
    let runtime = ExecRuntime::new(noop_spawner()).with_backend(Arc::new(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Message(String::new()),
    )));
    let request = ExecRequest::new(
        DocumentId::new("doc-1"),
        "c1",
        ExecTarget::Connection(ConnRef::new("pg")),
        registry::SQL,
        "   ",
    );
    let error = runtime.submit(request).expect_err("空语句必须拒绝");
    assert!(
        error.message().contains("没有可执行内容"),
        "{}",
        error.message()
    );
}
