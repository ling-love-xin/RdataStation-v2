// 责任: 编辑器会话注册表（K1 / K11a / K11b）——记录「哪个编辑器会话挂在哪条连接上」，
//       并**代持有会话独占的那条物理连接**（K11b-1 起）。
//
// 边界：
//   - **不管事务本身**。事务是 `ConnectionManager.transactions` 里的活动句柄，本模块只回答
//     "这个会话还在吗""这条连接上还有几个会话"。两者分工的理由：事务对象持有物理连接、
//     生命周期由驱动决定；会话归属是纯内存记账，混在一起会让事务路径多一次锁。
//   - **独占连接的句柄只放在这里，不在这里建、不在这里关**：建连与初始化在
//     `ConnectionManager::ensure_session_connection` 里做（要读连接配置、要走驱动注册表），
//     关闭就是**丢掉这个句柄**——驱动 `Drop` 自己收尾（tokio-postgres 的 Client 一丢就断）。
//     会话摘除时句柄随 `Session` 一起析构，因此本模块不需要（也不提供）"关连接"动作。
//   - **会话键 = 编辑器文档 id**（K11a 起）。初版键是**连接 id**，依据是
//     "DBeaver 两 tab 相连同一个库时共享同一份事务"——那句是错引：DBeaver 默认给每个
//     SQL 编辑器单独申请一条物理连接（`SQLEditorUtils.isOpenSeparateConnection` 的
//     `DEFAULT` 分支 = `!forceUseSingleConnection && !driver.isEmbedded()`），
//     上下文与连接一对一（`JDBCExecutionContext:114`），只有嵌入式驱动才回落共享。
//     所以「一编辑器一会话、一个会话一条连接」才是要对齐的形态。
//   - **保留 `连接 → 会话集` 反查**。断开 / 移除一条连接时要把名下的会话整组摘掉，
//     否则会留下指向死连接的记账。
//   - **摘除要经过调用方**。会话所属连接上仍有活动事务时，[`SessionRegistry::release`]
//     回 [`ReleaseOutcome::HasTransaction`] 并**保留**会话——关 tab 弹确认的落点由此而来；
//     调用方裁决（提交 / 回滚）后再调 [`SessionRegistry::forget`]。
//   - 锁用 `std::sync::Mutex`：临界区只有几次集合操作、不含 `await`，短到不会阻塞执行器。
//
// 测试：本文件的单测全是同步纯逻辑，不碰驱动、不建 runtime。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::time::Instant;

use crate::driver::traits::DynDatabase;

/// 同步桥：给**非 tokio 上下文**（GPUI 主线程）调用引擎 async 口用。
///
/// 为什么需要它：`release_session` / `has_transaction` 要读 `transactions` 的异步锁，
/// 而"关 tab 前有没有欠事务"的判定发生在 GPUI 主线程（同步），那里借不到 tokio。
///
/// **不能在 tokio 上下文里直接 block_on**（会 panic：cannot start a runtime from within
/// a runtime）。检测到已在 runtime 内时，把 future 挪到独立线程上跑。
pub fn blocking<F, T>(future: F) -> Result<T, String>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    fn run<F: Future>(future: F) -> Result<F::Output, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("同步桥建不起 runtime：{error}"))?;
        Ok(runtime.block_on(future))
    }

    if tokio::runtime::Handle::try_current().is_ok() {
        let handle = std::thread::Builder::new()
            .name("rds-engine-bridge".to_string())
            .spawn(move || run(future))
            .map_err(|error| format!("同步桥起不了线程：{error}"))?;
        handle.join().map_err(|_| "同步桥线程 panic".to_string())?
    } else {
        run(future)
    }
}

/// 一个编辑器会话：哪个文档、挂在哪条连接上、什么时候开的、有没有独占连接
#[derive(Clone)]
pub struct Session {
    /// 会话键 = 编辑器文档 id
    id: String,
    /// 归属的连接（一个会话只挂一条）
    conn_id: String,
    opened_at: Instant,
    /// 会话独占的物理连接（K11b-1）
    ///
    /// `None` = 还没执行过（惰性开，见 `ConnectionManager::ensure_session_connection`），
    /// 或该驱动是嵌入式（SQLite / DuckDB 不独占，直接用数据源那条共享连接）。
    conn: Option<DynDatabase>,
}

impl Session {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn conn_id(&self) -> &str {
        &self.conn_id
    }

    pub fn opened_at(&self) -> Instant {
        self.opened_at
    }

    /// 会话自己那条物理连接（`None` = 还没建，或嵌入式驱动共享）
    pub fn conn(&self) -> Option<&DynDatabase> {
        self.conn.as_ref()
    }
}

/// 手写 `Debug`：物理连接是 trait object，本身不实现 `Debug`；
/// 这里只报"有没有、是不是同一条"，够日志用，也避免把连接内部细节打出来。
impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("conn_id", &self.conn_id)
            .field("opened_at", &self.opened_at)
            .field("exclusive_conn", &self.conn.is_some())
            .finish()
    }
}

/// 一次释放的结果
///
/// 编辑器会话只有**一个**使用者（它自己），所以初版的 `StillReferenced { remaining }`
/// 分支在这里不存在了——那是"多个 tab 共用一份会话"的产物。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseOutcome {
    /// 会话所属连接上还有活动事务 —— 会话保留，由调用方确认后再摘
    HasTransaction,
    /// 无事务，会话已摘除
    Closed,
    /// 这个会话根本没登记过（重复释放 / 从未登记）
    Unknown,
}

/// 注册表内部：主表 + 连接反查
#[derive(Debug, Default)]
struct Inner {
    /// 会话 id → 会话
    by_id: BTreeMap<String, Session>,
    /// 连接 id → 会话 id 集合（整组摘除用；`BTreeSet` 保证顺序稳定，便于日志与断言）
    by_conn: BTreeMap<String, BTreeSet<String>>,
}

/// 会话注册表（挂在 `ConnectionManager` 上，与连接同生命周期）
#[derive(Debug, Default)]
pub struct SessionRegistry {
    inner: std::sync::Mutex<Inner>,
}

impl SessionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个编辑器会话，返回登记后的会话。同一 (会话, 连接) 幂等，`opened_at` 不变。
    ///
    /// 同一个文档换了连接：**归属转移**（旧连接的集合里摘掉、挂到新连接），`opened_at`
    /// 保留第一次打开的时刻——它记的是"这个编辑器开了多久"，不是"当前连接活了多久"。
    pub fn open(&self, conn_id: &str, session_id: &str) -> Session {
        let mut inner = self.lock();
        if let Some(existing) = inner.by_id.get(session_id).cloned() {
            if existing.conn_id == conn_id {
                return existing;
            }
            detach(&mut inner, session_id, &existing.conn_id);
            let moved = Session {
                id: existing.id,
                conn_id: conn_id.to_string(),
                opened_at: existing.opened_at,
                // 换了连接，旧库那条独占连接就作废了：句柄随 `existing` 一起析构（驱动 Drop 收尾），
                // 新连接上等下一次执行再惰性开——不在这里开，开连接要走配置与驱动注册表。
                conn: None,
            };
            inner
                .by_conn
                .entry(conn_id.to_string())
                .or_default()
                .insert(session_id.to_string());
            inner.by_id.insert(session_id.to_string(), moved.clone());
            return moved;
        }

        let session = Session {
            id: session_id.to_string(),
            conn_id: conn_id.to_string(),
            opened_at: Instant::now(),
            // 惰性：登记时不开连接（打开编辑器不等于立刻执行一句 SQL）
            conn: None,
        };
        inner
            .by_conn
            .entry(conn_id.to_string())
            .or_default()
            .insert(session_id.to_string());
        inner.by_id.insert(session_id.to_string(), session.clone());
        session
    }

    /// 注销一个会话。
    ///
    /// `has_transaction` 由调用方从 `ConnectionManager::has_transaction` 取来传进——
    /// 本模块不持有事务，也就不去锁事务表。
    pub fn release(&self, session_id: &str, has_transaction: bool) -> ReleaseOutcome {
        let mut inner = self.lock();
        let Some(session) = inner.by_id.get(session_id).cloned() else {
            return ReleaseOutcome::Unknown;
        };
        // 还有事务：**状态一点都不动**——界面随后要拿名字去问用户，
        // 先摘掉再补回来会让这段时间里"谁欠着事务"没法回答
        if has_transaction {
            return ReleaseOutcome::HasTransaction;
        }
        inner.by_id.remove(session_id);
        detach(&mut inner, session_id, session.conn_id());
        ReleaseOutcome::Closed
    }

    /// 无条件摘除会话（用户确认关 tab 之后、连接断开时调用）
    pub fn forget(&self, session_id: &str) -> bool {
        let mut inner = self.lock();
        let Some(session) = inner.by_id.remove(session_id) else {
            return false;
        };
        detach(&mut inner, session_id, session.conn_id());
        true
    }

    /// 一条连接没了：把它名下的会话整组摘掉，返回摘掉的个数
    pub fn forget_conn(&self, conn_id: &str) -> usize {
        let mut inner = self.lock();
        let Some(ids) = inner.by_conn.remove(conn_id) else {
            return 0;
        };
        for id in &ids {
            inner.by_id.remove(id);
        }
        ids.len()
    }

    /// 一条连接掉了：把它名下会话**独占的句柄**全部摘掉（会话本身保留），返回摘掉几个。
    ///
    /// 为什么保留会话：连接断了 / 重连了，不代表编辑器关了——tab 还在，重连后还得继续用。
    /// 为什么必须摘句柄：旧句柄指向的那条物理连接可能已经断了，留着它只会在下一次执行时
    /// 换来一句"连接已关闭"。摘掉之后下一次执行会在新连接上惰性重建（`ensure_session_connection`）。
    pub fn drop_conns_on(&self, conn_id: &str) -> usize {
        let mut inner = self.lock();
        let Some(ids) = inner.by_conn.get(conn_id).cloned() else {
            return 0;
        };
        let mut dropped = 0;
        for id in ids {
            if let Some(session) = inner.by_id.get_mut(&id)
                && session.conn.take().is_some()
            {
                dropped += 1;
            }
        }
        dropped
    }

    pub fn get(&self, session_id: &str) -> Option<Session> {
        self.lock().by_id.get(session_id).cloned()
    }

    /// 会话那把独占连接的句柄（克隆 Arc，不转移所有权；`None` = 没建 / 嵌入式共享）
    pub fn conn_of(&self, session_id: &str) -> Option<DynDatabase> {
        self.lock()
            .by_id
            .get(session_id)
            .and_then(|session| session.conn.clone())
    }

    /// 给会话挂上独占连接。
    ///
    /// **只挂第一次**：已经挂过就保留原来那条并返回 `false`——同一会话并发两条执行
    /// 各自去开连接时，第二个到的会看到第一个已挂上（调用方在锁外双检，这里兜第二道）。
    /// 会话不存在（已被摘掉）时不挂、返回 `false`：不给死会话留一条没人管的连接。
    pub fn attach_conn(&self, session_id: &str, conn: DynDatabase) -> bool {
        let mut inner = self.lock();
        let Some(session) = inner.by_id.get_mut(session_id) else {
            return false;
        };
        if session.conn.is_some() {
            return false;
        }
        session.conn = Some(conn);
        true
    }

    /// 这条连接上的会话（字典序）
    pub fn sessions_on(&self, conn_id: &str) -> Vec<String> {
        self.lock()
            .by_conn
            .get(conn_id)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().by_id.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lock().by_id.len()
    }

    /// 锁中毒不该拖垮调用方：注册表只是记账，拿到上一份状态比 panic 好
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 从连接反查表里摘掉一条会话 id；集合空了就把连接键也删掉
fn detach(inner: &mut Inner, session_id: &str, conn_id: &str) {
    let empty = match inner.by_conn.get_mut(conn_id) {
        Some(ids) => {
            ids.remove(session_id);
            ids.is_empty()
        }
        None => false,
    };
    if empty {
        inner.by_conn.remove(conn_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两个文档连同一个库 → **两个**会话（K11a 起不再共用一份）
    #[test]
    fn two_documents_on_one_conn_are_two_sessions() {
        let registry = SessionRegistry::new();
        registry.open("conn-1", "doc:a");
        registry.open("conn-1", "doc:b");

        assert_eq!(registry.len(), 2);
        assert_eq!(
            registry.sessions_on("conn-1"),
            vec!["doc:a".to_string(), "doc:b".to_string()]
        );
        assert_eq!(
            registry.get("doc:a").map(|s| s.conn_id().to_string()),
            Some("conn-1".to_string())
        );
    }

    /// 同一会话重复登记幂等，`opened_at` 不变（记的是编辑器开了多久）
    #[test]
    fn open_is_idempotent_per_session() {
        let registry = SessionRegistry::new();
        let first = registry.open("conn-1", "doc:a");
        let second = registry.open("conn-1", "doc:a");

        assert_eq!(registry.len(), 1);
        assert_eq!(first.opened_at(), second.opened_at());
        assert_eq!(registry.sessions_on("conn-1").len(), 1);
    }

    /// 同一文档换连接 = 归属转移：旧连接不再认它
    #[test]
    fn reopening_on_another_conn_moves_the_session() {
        let registry = SessionRegistry::new();
        let first = registry.open("conn-1", "doc:a");
        let moved = registry.open("conn-2", "doc:a");

        assert_eq!(registry.len(), 1, "换连接不该多出一条会话");
        assert!(
            registry.sessions_on("conn-1").is_empty(),
            "旧连接的集合要清干净"
        );
        assert_eq!(registry.sessions_on("conn-2"), vec!["doc:a".to_string()]);
        assert_eq!(moved.conn_id(), "conn-2");
        assert_eq!(
            moved.opened_at(),
            first.opened_at(),
            "打开时刻跟着编辑器，不跟着连接"
        );
    }

    /// 无事务释放 → 摘掉，并从反查里清掉
    #[test]
    fn releasing_without_transaction_closes() {
        let registry = SessionRegistry::new();
        registry.open("conn-1", "doc:a");

        assert_eq!(registry.release("doc:a", false), ReleaseOutcome::Closed);
        assert!(registry.is_empty());
        assert!(registry.sessions_on("conn-1").is_empty());
        assert_eq!(
            registry.release("doc:a", false),
            ReleaseOutcome::Unknown,
            "再释放一次如实说不知道，不装作又关了一次"
        );
    }

    /// 有事务释放 → 拒绝，会话原样留着等用户裁决
    #[test]
    fn releasing_with_a_transaction_is_refused() {
        let registry = SessionRegistry::new();
        registry.open("conn-1", "doc:a");

        assert_eq!(
            registry.release("doc:a", true),
            ReleaseOutcome::HasTransaction
        );
        assert_eq!(
            registry.sessions_on("conn-1"),
            vec!["doc:a".to_string()],
            "拒绝时要留着会话，界面才知道是哪个文档欠着事务"
        );

        // 用户确认关掉 → 调用方显式摘
        assert!(registry.forget("doc:a"));
        assert!(registry.is_empty());
    }

    /// 未登记过的会话释放不误伤别人
    #[test]
    fn unknown_session_release_does_not_touch_others() {
        let registry = SessionRegistry::new();
        registry.open("conn-1", "doc:a");

        assert_eq!(registry.release("doc:x", false), ReleaseOutcome::Unknown);
        assert_eq!(registry.sessions_on("conn-1"), vec!["doc:a".to_string()]);
    }

    /// 连接没了：名下会话整组摘掉，别的连接不受影响
    #[test]
    fn forget_conn_drops_its_sessions_only() {
        let registry = SessionRegistry::new();
        registry.open("conn-1", "doc:a");
        registry.open("conn-1", "doc:b");
        registry.open("conn-2", "doc:c");

        assert_eq!(registry.forget_conn("conn-1"), 2);
        assert_eq!(registry.len(), 1);
        assert!(registry.get("doc:c").is_some());
        assert_eq!(registry.forget_conn("conn-1"), 0, "第二次没有可摘的");
    }
}
