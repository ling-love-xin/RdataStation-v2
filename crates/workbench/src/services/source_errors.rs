//! 加源 / 挂载失败的**归类**（v2-3）。
//!
//! 底层回来的是一串 DuckDB / 文件系统的原文（中英混杂、带绝对路径、有时还带一整段
//! `LINE 3: …`），直接丢给用户等于没解释。这里只做一件事：**把原因归到八类**，
//! 在原文前面加一个短标签 + 一句该怎么办，原文原样保留在冒号后面（排查要靠它）。
//!
//! 为什么是关键字而不是错误码：DuckDB 的报错没有稳定错误码，跨 driver 也不统一；
//! 归类只影响那句"该怎么办"，判错顶多提示不准，不会让用户丢东西——所以宁可粗。

/// 失败原因的分类（顺序即展示优先级：越具体越靠前）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFailure {
    /// 认证没过 / 口令错 / 用户名不存在
    Credentials,
    /// 引擎扩展没装或没启（`mysql_scanner` / `postgres_scanner` / `excel` …）
    Extension,
    /// 文件不存在、目录不可达、glob 没命中
    Path,
    /// 资产 CAS / 快照 / manifest 取不回来
    Asset,
    /// 权限被拒、目标只读
    Permission,
    /// SQL 写错（Parser / Binder / Catalog）
    Syntax,
    /// catalog 别名被占、对象已存在
    Alias,
    /// 都不是：原文照出，不给猜测性建议
    Unknown,
}

impl SourceFailure {
    /// 短标签（跟在「加源失败（文件 CSV）·」后面那一格）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Credentials => "凭据",
            Self::Extension => "扩展",
            Self::Path => "路径",
            Self::Asset => "资产",
            Self::Permission => "权限",
            Self::Syntax => "语法",
            Self::Alias => "别名",
            Self::Unknown => "未知",
        }
    }

    /// 一句「接下来怎么办」。没把握的一律让用户看原文，不编。
    pub fn hint(self) -> &'static str {
        match self {
            Self::Credentials => "检查连接里的用户名 / 口令，或重新填写凭据后再挂",
            Self::Extension => "到扩展管理里确认这类数据库的扩展已安装并在本项目启用",
            Self::Path => "确认文件还在原位置；移动过就重新选一次路径",
            Self::Asset => "到资产页确认这个版本还在；不行就重建一次视图",
            Self::Permission => "目标被别的进程占着或只读；关掉占用方，或换成只读挂载",
            Self::Syntax => "这段 SQL 没通过解析，按原文的行号改；不清楚就点「重置为预览」",
            Self::Alias => "换个 catalog 名，或先把占着这个名字的源卸掉",
            Self::Unknown => "看原文；原文没线索时把这段贴给支持",
        }
    }

    /// 归类：关键字命中第一条即返回（顺序就是优先级）。
    pub fn of(reason: &str) -> Self {
        let text = reason.to_ascii_lowercase();
        let has = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));

        if has(&[
            "password",
            "authentication",
            "auth failed",
            "access denied for user",
            "login failed",
            "口令",
            "密码",
            "认证",
            "凭据",
            "role does not exist",
        ]) {
            return Self::Credentials;
        }
        if has(&[
            "extension",
            "install ",
            "load ",
            "httpfs",
            "mysql_scanner",
            "postgres_scanner",
            "sqlite_scanner",
            "excel",
            "扩展",
        ]) {
            return Self::Extension;
        }
        if has(&[
            "no such file",
            "does not exist",
            "cannot open file",
            "not found",
            "路径",
            "找不到",
        ]) {
            return Self::Path;
        }
        if has(&["sha256", "manifest", "cas ", "快照", "资产", "snapshot"]) {
            return Self::Asset;
        }
        if has(&[
            "permission denied",
            "access is denied",
            "read-only",
            "read_only",
            "拒绝访问",
            "只读",
        ]) {
            return Self::Permission;
        }
        if has(&["already attached", "already exists", "别名", "已存在"]) {
            return Self::Alias;
        }
        if has(&[
            "parser error",
            "binder error",
            "catalog error",
            "syntax",
            "语法",
        ]) {
            return Self::Syntax;
        }
        Self::Unknown
    }

    /// 给用户看的一行：`· 路径（确认文件还在原位置…）：<原文>`
    pub fn annotate(self, reason: &str) -> String {
        format!("{}（{}）：{reason}", self.label(), self.hint())
    }
}

/// 失败消息的统一出口：`<前半句> · <归类>（<建议>）：<原文>`。
///
/// `head` 是调用方自己的话（「加源失败（文件 CSV）」「挂载失败」），保持原样不重写。
pub fn explain(head: &str, reason: &str) -> String {
    format!("{head} · {}", SourceFailure::of(reason).annotate(reason))
}

#[cfg(test)]
mod tests {
    use super::SourceFailure;

    #[test]
    fn credentials_beat_everything_else() {
        assert_eq!(
            SourceFailure::of("IO Error: wrong password for user 'rds'"),
            SourceFailure::Credentials
        );
        assert_eq!(
            SourceFailure::of("错误：口令不正确"),
            SourceFailure::Credentials
        );
    }

    #[test]
    fn extension_and_path_are_told_apart() {
        assert_eq!(
            SourceFailure::of("Extension \"mysql_scanner\" not loaded"),
            SourceFailure::Extension
        );
        assert_eq!(
            SourceFailure::of("IO Error: No such file or directory: D:/data/a.csv"),
            SourceFailure::Path
        );
        assert_eq!(
            SourceFailure::of("路径不存在：D:/data/a.csv"),
            SourceFailure::Path
        );
    }

    #[test]
    fn asset_permission_syntax_alias_unknown() {
        assert_eq!(
            SourceFailure::of("manifest 里没有这次版本"),
            SourceFailure::Asset
        );
        assert_eq!(
            SourceFailure::of("Permission denied (os error 5)"),
            SourceFailure::Permission
        );
        assert_eq!(
            SourceFailure::of("Parser Error: syntax error at or near \"FORM\""),
            SourceFailure::Syntax
        );
        assert_eq!(
            SourceFailure::of("Catalog Error: database \"shop\" already attached"),
            SourceFailure::Alias
        );
        assert_eq!(SourceFailure::of("查询被取消"), SourceFailure::Unknown);
    }

    #[test]
    fn explain_keeps_the_original_text_after_the_hint() {
        let line = super::explain(
            "加源失败（文件 CSV）",
            "IO Error: No such file or directory",
        );
        assert!(line.starts_with("加源失败（文件 CSV） · 路径（"), "{line}");
        assert!(
            line.ends_with("IO Error: No such file or directory"),
            "{line}"
        );
    }
}
