// 责任: 编辑器会话注册表（方案 K1）——记录「哪条连接、被谁在用」。
//
// 边界：
//   - **不管事务本身**。事务是 `ConnectionManager.transactions` 里的活动句柄（按连接唯一），
//     本模块只回答"这条连接上还有几个引用者""能不能安全摘掉"。两者分工的理由：事务对象
//     持有物理连接、生命周期由驱动决定；引用者集合是纯内存记账，混在一起会让事务路径多一次锁。
//   - **会话键就是连接 id**。不对齐"一 tab 一会话"：DBeaver 的语义是两个 tab 连同一个库时
//     共用同一份事务（同一物理连接），另造 SessionId 只会多一层映射，且会让"共享事务"要靠
//     映射去猜。所以这里的"会话"= 一条连接 + 一组使用者。
//   - **摘除要经过调用方**。最后一个引用者离开但连接上仍有活动事务时，[`SessionRegistry::release`]
//     回 [`ReleaseOutcome::HasTransaction`] 并**保留**会话——关 tab 弹确认的落点由此而来；
//     调用方确认（或回滚）后再调 [`SessionRegistry::forget`]。
//   - 锁用 `std::sync::Mutex`：临界区只有几次集合操作、不含 `await`，短到不会阻塞执行器。
//
// 测试：本文件的单测全是同步纯逻辑，不碰驱动、不建 runtime。

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::time::Instant;

/// 同步桥：给**非 tokio 上下文**（GPUI 主线程）调用引擎 async 口用。
///
/// 为什么需要它：`release_session` / `has_transaction` 要读 `transactions` 的异步锁，
/// 而"关 tab 前有没有欠事务"的判定发生在 GPUI 主线程（同步），那里借不到 tokio。
///
/// 为什么不在调用方各自建 runtime、也不往接缝加方法：`EditorGateway` 此刻正被别人改
/// （同工作树常驻修改），改接缝会撞车；而会话与事务本来就是引擎事实，由引擎给一个窄口更稳。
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
        handle
            .join()
            .map_err(|_| "同步桥线程 panic".to_string())?
    } else {
        run(future)
    }
}

/// 一条连接上的会话（谁在用 + 从什么时候开始）
#[derive(Debug, Clone)]
pub struct Session {
    conn_id: String,
    /// 引用者标识（编辑器文档 key / tab id）。顺序稳定，便于日志与测试断言。
    owners: BTreeSet<String>,
    opened_at: Instant,
}

impl Session {
    pub fn conn_id(&self) -> &str {
        &self.conn_id
    }

    /// 引用者数量（>= 1）
    pub fn owner_count(&self) -> usize {
        self.owners.len()
    }

    /// 引用者快照（字典序）
    pub fn owners(&self) -> Vec<String> {
        self.owners.iter().cloned().collect()
    }

    pub fn opened_at(&self) -> Instant {
        self.opened_at
    }

    pub fn is_used_by(&self, owner: &str) -> bool {
        self.owners.contains(owner)
    }
}

/// 一次释放的结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseOutcome {
    /// 还有别的引用者，会话继续
    StillReferenced { remaining: usize },
    /// 这是最后一个引用者，但连接上还有活动事务 —— 会话保留，由调用方确认后再摘
    HasTransaction,
    /// 没人用了且无事务，会话已摘除
    Closed,
    /// 这条连接根本没有会话（重复释放 / 从未登记）
    Unknown,
}

/// 会话注册表（挂在 `ConnectionManager` 上，与连接同生命周期）
#[derive(Debug, Default)]
pub struct SessionRegistry {
    inner: std::sync::Mutex<BTreeMap<String, Session>>,
}

impl SessionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个引用者；同一 (连接, 引用者) 幂等。返回登记后的引用者数量。
    ///
    /// 同一连接第二次、第三次 acquire 的是**同一份会话**（`opened_at` 不变）——这正是
    /// "两个 tab 连同一个库共享事务"的落点。
    pub fn acquire(&self, conn_id: &str, owner: &str) -> usize {
        let mut map = self.lock();
        let session = map
            .entry(conn_id.to_string())
            .or_insert_with(|| Session {
                conn_id: conn_id.to_string(),
                owners: BTreeSet::new(),
                opened_at: Instant::now(),
            });
        session.owners.insert(owner.to_string());
        session.owners.len()
    }

    /// 注销一个引用者。
    ///
    /// `has_transaction` 由调用方从 `ConnectionManager::has_transaction` 取来传进——
    /// 本模块不持有事务，也就不去锁事务表。
    pub fn release(&self, conn_id: &str, owner: &str, has_transaction: bool) -> ReleaseOutcome {
        let mut map = self.lock();
        let Some(session) = map.get_mut(conn_id) else {
            return ReleaseOutcome::Unknown;
        };
        // 最后一个引用者 + 还有事务：**状态一点都不动**——界面随后要拿名字去问用户，
        // 先摘掉再补回来会让这段时间里"谁欠着事务"没法回答
        if session.owners.len() == 1 && session.owners.contains(owner) && has_transaction {
            return ReleaseOutcome::HasTransaction;
        }
        // 没登记过的引用者释放：不动别人的引用，如实说还剩下谁
        if !session.owners.remove(owner) {
            return ReleaseOutcome::StillReferenced {
                remaining: session.owners.len(),
            };
        }
        if !session.owners.is_empty() {
            return ReleaseOutcome::StillReferenced {
                remaining: session.owners.len(),
            };
        }
        map.remove(conn_id);
        ReleaseOutcome::Closed
    }

    /// 无条件摘除会话（连接断开、用户确认关 tab 后调用）
    pub fn forget(&self, conn_id: &str) -> bool {
        self.lock().remove(conn_id).is_some()
    }

    pub fn get(&self, conn_id: &str) -> Option<Session> {
        self.lock().get(conn_id).cloned()
    }

    pub fn owners(&self, conn_id: &str) -> Vec<String> {
        self.lock()
            .get(conn_id)
            .map(Session::owners)
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// 锁中毒不该拖垮调用方：注册表只是记账，拿到上一份状态比 panic 好
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Session>> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两个 tab 连同一个库 → 同一份会话（共享事务的前提）
    #[test]
    fn two_owners_share_one_session() {
        let registry = SessionRegistry::new();
        assert_eq!(registry.acquire("conn-1", "doc:a"), 1);
        assert_eq!(registry.acquire("conn-1", "doc:b"), 2);

        let session = registry.get("conn-1").expect("会话必须在");
        assert_eq!(session.owner_count(), 2);
        assert_eq!(session.owners(), vec!["doc:a".to_string(), "doc:b".to_string()]);
        assert!(session.is_used_by("doc:b"));
        assert_eq!(registry.len(), 1, "两个 tab 只该有一条会话");
    }

    /// 同一引用者重复登记幂等，不会把计数虚增成 2
    #[test]
    fn acquire_is_idempotent_per_owner() {
        let registry = SessionRegistry::new();
        assert_eq!(registry.acquire("conn-1", "doc:a"), 1);
        assert_eq!(registry.acquire("conn-1", "doc:a"), 1);
        assert_eq!(registry.owners("conn-1").len(), 1);
    }

    /// 走掉一个还有别人 → 会话留着
    #[test]
    fn releasing_one_of_two_keeps_the_session() {
        let registry = SessionRegistry::new();
        registry.acquire("conn-1", "doc:a");
        registry.acquire("conn-1", "doc:b");

        assert_eq!(
            registry.release("conn-1", "doc:a", false),
            ReleaseOutcome::StillReferenced { remaining: 1 }
        );
        assert!(registry.get("conn-1").is_some());
    }

    /// 最后一个引用者走、且无事务 → 会话关掉
    #[test]
    fn releasing_the_last_owner_closes_without_transaction() {
        let registry = SessionRegistry::new();
        registry.acquire("conn-1", "doc:a");
        registry.acquire("conn-1", "doc:b");

        registry.release("conn-1", "doc:a", false);
        assert_eq!(
            registry.release("conn-1", "doc:b", false),
            ReleaseOutcome::Closed
        );
        assert!(registry.is_empty(), "关了就该摘干净");
        assert_eq!(
            registry.release("conn-1", "doc:b", false),
            ReleaseOutcome::Unknown,
            "再释放一次如实说不知道，不装作又关了一次"
        );
    }

    /// 最后一个引用者走、但事务还开着 → 不许静默关，会话留着等确认
    #[test]
    fn releasing_the_last_owner_with_a_transaction_is_refused() {
        let registry = SessionRegistry::new();
        registry.acquire("conn-1", "doc:a");

        assert_eq!(
            registry.release("conn-1", "doc:a", true),
            ReleaseOutcome::HasTransaction
        );
        assert_eq!(
            registry.owners("conn-1"),
            vec!["doc:a".to_string()],
            "拒绝时要留着原引用者，界面才知道是哪个文档欠着事务"
        );

        // 用户确认关掉 → 调用方显式摘
        assert!(registry.forget("conn-1"));
        assert!(registry.is_empty());
    }

    /// 未登记的释放不误伤别人的引用
    #[test]
    fn unknown_owner_does_not_steal_the_session() {
        let registry = SessionRegistry::new();
        registry.acquire("conn-1", "doc:a");

        assert_eq!(
            registry.release("conn-1", "doc:x", false),
            ReleaseOutcome::StillReferenced { remaining: 1 }
        );
        assert_eq!(registry.owners("conn-1"), vec!["doc:a".to_string()]);
    }

    /// 连接断开时无条件摘除（事务由断连本身结束，不再走确认）
    #[test]
    fn forget_drops_everything_for_that_connection() {
        let registry = SessionRegistry::new();
        registry.acquire("conn-1", "doc:a");
        registry.acquire("conn-2", "doc:b");

        assert!(registry.forget("conn-1"));
        assert!(!registry.forget("conn-1"), "第二次没有可摘的");
        assert_eq!(registry.len(), 1);
        assert!(registry.get("conn-2").is_some());
    }
}
