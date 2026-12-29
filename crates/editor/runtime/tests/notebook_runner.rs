// 责任: 断言"全部运行"的三条路径——默认遇错继续、遇错即停策略真的停、用户中断立刻停；
//       外加单飞与执行序号记账。纯判据驱动，不起执行器。

use editor_model::lang::registry;
use editor_model::result::ResultKind;

use rds_editor_runtime::exec::policy::{BatchAction, BatchPolicy};
use rds_editor_runtime::notebook::{NotebookRunner, RunCell, Stop};

fn cells() -> Vec<RunCell> {
    vec![
        RunCell::new("c1", registry::PYTHON),
        RunCell::new("c2", registry::PYTHON),
        RunCell::new("c3", registry::PYTHON),
    ]
}

#[test]
fn run_all_continues_after_a_failure_and_numbers_every_execution() {
    let mut runner = NotebookRunner::new(BatchPolicy::ContinueOnError, cells());

    let first = runner.next().expect("第一格").id().to_string();
    assert_eq!(first, "c1");
    assert_eq!(runner.next(), None, "单飞：没回喂结果就不给第二格");

    assert_eq!(
        runner.finished(ResultKind::Error, "boom"),
        BatchAction::RunNext
    );
    assert_eq!(runner.executed("c1"), 1, "失败也占了 In[1]");
    assert_eq!(
        runner.next().map(|cell| cell.id().to_string()),
        Some("c2".to_string())
    );

    assert_eq!(runner.finished(ResultKind::Table, ""), BatchAction::RunNext);
    assert_eq!(
        runner.next().map(|cell| cell.id().to_string()),
        Some("c3".to_string())
    );
    assert_eq!(
        runner.finished(ResultKind::Stream, ""),
        BatchAction::RunNext
    );

    assert_eq!(runner.next(), None, "跑完就没了");
    assert_eq!(runner.remaining(), 0);
    assert_eq!(runner.stop(), None, "默认遇错继续：没有任何停止原因");
    assert_eq!(runner.executed("c3"), 3);
}

#[test]
fn stop_on_error_really_stops_and_keeps_the_reason() {
    let mut runner = NotebookRunner::new(BatchPolicy::StopOnError, cells());
    assert!(runner.next().is_some());
    assert_eq!(runner.finished(ResultKind::Table, ""), BatchAction::RunNext);
    assert!(runner.next().is_some());
    assert_eq!(
        runner.finished(ResultKind::Error, "SyntaxError"),
        BatchAction::Stop
    );

    assert_eq!(runner.next(), None);
    assert_eq!(runner.remaining(), 0);
    match runner.stop() {
        Some(Stop::Failed { cell, reason }) => {
            assert_eq!(cell, "c2");
            assert_eq!(reason, "SyntaxError");
        }
        other => panic!("应是遇错即停: {other:?}"),
    }
    assert!(runner.stop().unwrap().label().contains("c2"));
}

#[test]
fn user_cancel_stops_whatever_the_policy_is() {
    for policy in [BatchPolicy::ContinueOnError, BatchPolicy::StopOnError] {
        let mut runner = NotebookRunner::new(policy, cells());
        assert!(runner.next().is_some());
        runner.cancel();
        assert_eq!(runner.next(), None, "中断之后不许再给下一格（{policy:?}）");
        assert_eq!(runner.stop(), Some(&Stop::Cancelled));
        assert_eq!(runner.stop().unwrap().label(), "已中断");
    }
}

#[test]
fn a_cancelled_result_stops_even_in_continue_mode() {
    let mut runner = NotebookRunner::new(BatchPolicy::ContinueOnError, cells());
    assert!(runner.next().is_some());
    assert_eq!(
        runner.finished(ResultKind::Cancelled, ""),
        BatchAction::Stop
    );
    assert_eq!(runner.next(), None);
    assert_eq!(runner.stop(), Some(&Stop::Cancelled));
    assert_eq!(runner.executed("c1"), 0, "取消那格不占执行序号");
}

#[test]
fn a_result_without_an_in_flight_cell_is_not_accepted() {
    // 迟到 / 抄错句柄的 Finished 不许把序号记歪
    let mut runner = NotebookRunner::new(BatchPolicy::ContinueOnError, cells());
    assert_eq!(runner.finished(ResultKind::Table, ""), BatchAction::Stop);
    assert_eq!(runner.executed("c1"), 0);
    assert!(runner.next().is_some(), "误报一次不该把队列卡死");
}
