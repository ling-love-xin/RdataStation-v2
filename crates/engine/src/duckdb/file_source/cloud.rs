//! 云根（对象存储 / HTTP 根）的识别与「缺凭据」文案。
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §2.4 / §3.2：
//! - 文件源**不持有**凭据引用，云根能不能读，取决于会话里有没有 scope 命中的云秘密；
//! - 所以这里只做两件事：认出根属于哪条协议、在凭据缺位时把话说清楚（指名协议与
//!   「增加秘密」里应该选哪一类），**不判断凭据在不在**（那是会话的事）。

/// 一条云根的静态归属。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloudRoot {
    /// URI 协议（`s3` / `gs` / `az` / `r2` / `http` …）——报错文案里直接说这个。
    pub scheme: &'static str,
    /// DuckDB 秘密类型（= 「增加秘密」里的类型下拉值）。
    pub secret_type: &'static str,
    /// scope 应该写成什么形状（给用户抄）。
    pub scope_hint: &'static str,
}

/// 认出云根；本地路径返回 `None`。
///
/// 只在**协议头**上做判断，不做 URI 解析：`D:\data\s3\...` 这种本地路径不该被误判，
/// 所以先挡掉盘符（`X:` 且长度 2）与 UNC（`\\`）。
pub fn classify_root(root: &str) -> Option<CloudRoot> {
    let trimmed = root.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    // Windows 盘符 / UNC 先排除
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    if trimmed.starts_with("\\\\") {
        return None;
    }
    let (scheme, _) = trimmed.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let root = match scheme.as_str() {
        "s3" => CloudRoot {
            scheme: "s3",
            secret_type: "s3",
            scope_hint: "s3://bucket/",
        },
        "gs" | "gcs" => CloudRoot {
            scheme: "gs",
            secret_type: "gcs",
            scope_hint: "gcs://bucket/",
        },
        "az" | "abfs" | "abfss" => CloudRoot {
            scheme: "az",
            secret_type: "azure",
            scope_hint: "az://container/",
        },
        "r2" => CloudRoot {
            scheme: "r2",
            secret_type: "r2",
            scope_hint: "r2://bucket/",
        },
        "http" | "https" => CloudRoot {
            scheme: "http",
            secret_type: "http",
            scope_hint: "https://host/",
        },
        _ => return None,
    };
    Some(root)
}

/// 根是不是云根（扫描/挂载前的分流用）。
pub fn is_cloud(root: &str) -> bool {
    classify_root(root).is_some()
}

/// 「云根读不了」的报错正文：指名协议 + 该建哪一类秘密 + scope 形状。
///
/// `reason` 留给调用方塞底层错误（没有就传 `None`）。
pub fn missing_credential_message(root: &str, reason: Option<&str>) -> String {
    let Some(cloud) = classify_root(root) else {
        return match reason {
            Some(reason) => format!("源路径不可达：{root}（{reason}）"),
            None => format!("源路径不可达：{root}"),
        };
    };
    let mut text = format!(
        "云根需要凭据：{root} 走 {} 协议，请先在「增加秘密」里建一条 {} 类型的秘密（scope 形如 {}），会话建立时会自动生效",
        cloud.scheme, cloud.secret_type, cloud.scope_hint
    );
    if let Some(reason) = reason {
        text.push_str(&format!("；底层报错：{reason}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_known_schemes() {
        assert_eq!(
            classify_root("s3://lake/a.parquet").unwrap().secret_type,
            "s3"
        );
        assert_eq!(classify_root("gs://b/x").unwrap().secret_type, "gcs");
        assert_eq!(classify_root("gcs://b/x").unwrap().secret_type, "gcs");
        assert_eq!(classify_root("az://c/x").unwrap().secret_type, "azure");
        assert_eq!(classify_root("abfss://c/x").unwrap().secret_type, "azure");
        assert_eq!(classify_root("r2://b/x").unwrap().secret_type, "r2");
        assert_eq!(
            classify_root("https://h/x.csv").unwrap().secret_type,
            "http"
        );
        assert_eq!(
            classify_root("S3://lake").unwrap().scheme,
            "s3",
            "协议大小写不敏感"
        );
    }

    #[test]
    fn local_paths_are_not_cloud() {
        for path in [
            r"D:\data\s3\lake.parquet",
            r"\\nas\share\a.csv",
            r"\\?\D:\x",
            "/home/u/data",
            "relative/x",
            "",
        ] {
            assert!(classify_root(path).is_none(), "不该判成云根：{path}");
        }
    }

    #[test]
    fn message_names_protocol_and_secret_type() {
        let text = missing_credential_message("s3://lake/2024/", Some("403 Forbidden"));
        assert!(text.contains("s3 协议"), "{text}");
        assert!(text.contains("s3 类型的秘密"), "{text}");
        assert!(text.contains("s3://bucket/"), "{text}");
        assert!(text.contains("403 Forbidden"), "{text}");
    }

    #[test]
    fn local_message_keeps_plain_wording() {
        let text = missing_credential_message(r"Z:\nope", Some("not found"));
        assert!(text.starts_with("源路径不可达"), "{text}");
        assert!(!text.contains("凭据"), "{text}");
    }
}
