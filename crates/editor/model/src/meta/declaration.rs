// 责任: 文件内元数据声明的解析——只认文件头第一个连续注释块里的 `@rds:` 行。
//
// 为什么要有这一层（而不是全靠 sidecar）：
//   - sidecar 会被复制、归档、进版本库，也可能被 `.gitignore` 掉；
//   - 一份 SQL 想声明"我连的是 pg-prod"，最可靠的写法是写在文件里，跟文件走到哪都成立。
//
// 规则（从严，宁可不认）：
//   - 只看文件头：第一个非空行必须是注释，否则整份文件没有声明（避免把正文里提到的 `@rds:` 当配置）；
//   - 只认连续的注释行，遇到非注释行即结束；最多 [`MAX_HEAD_LINES`] 行；
//   - 声明行形如 `@rds:key=value`（注释符后可带空格），键只认 `connection` / `env`，其余忽略；
//   - 值做 trim，空值视为未声明。

/// 文件头最多看多少行（超过即认为"声明不该这么靠后"）
pub const MAX_HEAD_LINES: usize = 20;

/// 声明行的标记
pub const MARKER: &str = "@rds:";

/// 文件内声明（与 sidecar 的 `BindingIntent.declared` 同义，优先级更高）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declarations {
    /// 连接 id（本机哪条连接；由宿主解析成指纹）
    pub connection: Option<String>,
    /// 环境 id（执行用什么解释器）
    pub env: Option<String>,
}

impl Declarations {
    pub fn is_empty(&self) -> bool {
        self.connection.is_none() && self.env.is_none()
    }
}

/// 解析文件头声明（`text` 是文件全文，允许只是前若干行）
pub fn parse(text: &str) -> Declarations {
    let mut declarations = Declarations::default();
    let mut scanned = 0usize;

    for raw in text.lines() {
        if scanned >= MAX_HEAD_LINES {
            break;
        }
        let line = raw.trim_start_matches('\u{feff}').trim_end();
        if line.trim().is_empty() {
            // 空行不占预算：文件头的空行跳过，注释块里的空行也允许（不终止块）
            continue;
        }
        let Some(body) = strip_comment(line) else {
            // 第一个非空行不是注释 → 没有声明；注释块遇到正文 → 结束
            break;
        };
        scanned += 1;
        let body = body.trim();
        let Some(rest) = body.strip_prefix(MARKER) else {
            continue;
        };
        let Some((key, value)) = rest.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "connection" => {
                if declarations.connection.is_none() {
                    declarations.connection = Some(value.to_string());
                }
            }
            "env" => {
                if declarations.env.is_none() {
                    declarations.env = Some(value.to_string());
                }
            }
            // 未知键忽略（从严：拼错不该悄悄生效）
            _ => {}
        }
    }

    declarations
}

/// 去掉行首注释符（`--` / `#` / `//`），非注释行返回 `None`
fn strip_comment(line: &str) -> Option<&str> {
    let line = line.trim_start();
    for prefix in ["--", "//", "#"] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return Some(rest);
        }
    }
    None
}
