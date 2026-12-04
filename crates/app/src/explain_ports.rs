// 责任: 「解释查询」窗口的数据通道——把 engine 的 async 计划服务桥成同步调用。
//
// 与 `editor_ports/sql.rs` 同一手法（专用 runtime + `std::sync::mpsc` + `spawn` 后阻塞收）：
// 窗口的 `render` / `on_click` 都在主线程上同步跑，不能在这里 `block_on`（会把 UI 冻住，
// 而且 GPUI 的 `App` 不是 `Send`）。
//
// 边界：
//   - 只搬运 `rds_sql::explain` 的中性模型（`PlanSet` / `ProfileRun`），不在这里解析任何计划文本；
//   - 不判断能不能出真实计划——那是 engine 的 `as_duckdb` 说了算，失败原因原样带回给窗口显示。

use std::future::Future;
use std::sync::mpsc;

use engine::services::explain_service::ExplainService;
use rds_sql::explain::{PlanSet, ProfileRun};
use shared::error::CoreError;

/// 计划 / 剖析的同步入口（每个窗口一份，窗口关掉即释放 runtime）
pub struct ExplainGateway {
    runtime: tokio::runtime::Runtime,
}

impl ExplainGateway {
    pub fn new() -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("rds-explain-rt")
            .build()
            .map_err(|error| format!("解释查询通道建不起来：{error}"))?;
        Ok(Self { runtime })
    }

    /// 三层计划（物理 / 优化后 / 优化前）
    pub fn plan(&self, conn_id: Option<String>, sql: String) -> Result<PlanSet, String> {
        self.call(async move { ExplainService::plan(conn_id, &sql).await })
    }

    /// 剖析：**会真执行**这条语句（窗口侧必须先确认是只读语句）
    pub fn profile(&self, conn_id: Option<String>, sql: String) -> Result<ProfileRun, String> {
        self.call(async move { ExplainService::profile(conn_id, &sql).await })
    }

    fn call<T, F>(&self, job: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, CoreError>> + Send + 'static,
    {
        let (sender, receiver) = mpsc::channel();
        self.runtime.spawn(async move {
            let outcome = job.await.map_err(|error| error.to_string());
            let _ = sender.send(outcome);
        });
        match receiver.recv() {
            Ok(outcome) => outcome,
            Err(_) => Err("解释查询通道没有返回（后台任务被丢弃）".to_string()),
        }
    }
}
