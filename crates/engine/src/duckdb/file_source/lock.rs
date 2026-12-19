//! 按 schema 的**源级锁**（v4 第 5 条）。
//!
//! 为什么需要：文件源 / 内置源的每一次挂载都是「`DROP SCHEMA …` + 重建」。
//! `accel::mount_lock` 是**全局一把**，它保证的是扩展安装与 ATTACH 不互相撞，
//! 但挡不住「同一个 schema 的两次操作互相把对方的结果覆盖」——A 正在建表，
//! B 的 `DROP SCHEMA` 插进来，A 提交时看到的是别人的 schema 或直接报对象已存在。
//!
//! 这里按 schema 各给一把：**同一个源串行，不同的源照旧并行**。
//! 加锁顺序固定为「先 schema 锁、后 `mount_lock`」（`install_with` 里才拿全局锁），
//! 所以不会与全局锁形成环。
//!
//! 不覆盖的部分：UI 上「操作中按钮禁用」是另一半（避免用户连点产生两次排队），
//! 这里只保证排队的两次不会互相破坏。

use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

static SCHEMA_LOCKS: Lazy<Mutex<HashMap<String, Arc<Mutex<()>>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// 取这个 schema 的独占权，拿到后执行 `f`。
///
/// 同一 schema 串行、不同 schema 并行。锁是 `Arc<Mutex<()>>` 而不是直接持有 guard：
/// 登记表那把大锁只在这一小段里拿着，不与真正的建表过程重叠。
pub fn with_schema<T>(schema: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let slot = {
        let mut locks = SCHEMA_LOCKS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(schema.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// 同一 schema：第二个人必须等第一个人出来（重叠计数永远不会到 2）。
    #[test]
    fn same_schema_runs_one_at_a_time() {
        let overlap = std::sync::Arc::new(AtomicUsize::new(0));
        let peak = std::sync::Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let overlap = overlap.clone();
            let peak = peak.clone();
            handles.push(std::thread::spawn(move || {
                super::with_schema("src_serial", || {
                    let now = overlap.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(10));
                    overlap.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
                .expect("锁内不该失败");
            }));
        }
        for handle in handles {
            handle.join().expect("线程");
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1, "同一 schema 不该并行");
    }

    /// 不同 schema：互不等待（并行跑到 2 以上才算真并行）。
    #[test]
    fn different_schemas_do_not_block_each_other() {
        let overlap = std::sync::Arc::new(AtomicUsize::new(0));
        let peak = std::sync::Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for schema in ["src_a", "src_b"] {
            let overlap = overlap.clone();
            let peak = peak.clone();
            handles.push(std::thread::spawn(move || {
                super::with_schema(schema, || {
                    let now = overlap.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(50));
                    overlap.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
                .expect("锁内不该失败");
            }));
        }
        for handle in handles {
            handle.join().expect("线程");
        }
        assert!(peak.load(Ordering::SeqCst) >= 2, "不同 schema 应当能并行");
    }
}
