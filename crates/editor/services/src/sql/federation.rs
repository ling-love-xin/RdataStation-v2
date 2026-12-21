// 责任: 联邦档的执行期解释——把「DuckDB 说 catalog 不存在」翻成「哪个源没挂上、为什么」。
//
// 组装（源清单 / 别名 / 主源）已不在本层：源由数据面板 / 项目打开重放按登记行挂到分析实例上
// （`engine::duckdb::federation::attach_mount::mount_row`），编辑器只取实例会话。所以这里只剩
// 一条纯函数：会话快照 + 报错原文 → 带归属的报错原文。
//
// 口径：只认两种提法（引号里的 catalog 名 / `别名.` 限定引用）。纯子串匹配会在 `odbc` 里
// 匹到别名 `db`——错误归属宁可少说也不能说错。

use engine::duckdb::federation::registry::{MountState, SessionSnapshot};

/// 联邦档的失败原因：点得到源就点名源（错误归属）
///
/// 典型场景：写了 `mysql_src.…` 而它没挂上，DuckDB 只会说
/// “Catalog \"mysql_src\" does not exist”；把挂载失败的原因缀在后面，用户才知道去哪儿修。
pub fn explain_federation_error(snapshot: &SessionSnapshot, error: String) -> String {
    for entry in &snapshot.sources {
        if let MountState::Failed(reason) = &entry.state {
            let quoted = format!("\"{}\"", entry.alias());
            let qualified = format!("{}.", entry.alias());
            if error.contains(&quoted) || error.contains(&qualified) {
                return format!("{error}（源 {} 未挂上：{reason}）", entry.alias());
            }
        }
    }
    error
}
