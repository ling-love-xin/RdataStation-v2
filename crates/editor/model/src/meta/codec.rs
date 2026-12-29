// 责任: 便携层与本机层的 JSON 编解码——两层结构 ↔ `serde_json::Value`，外加结构版本判断。
// 只做形状转换：不决定落哪个文件、不读写、不迁移旧字段（迁移在 services 的存储层做）。
//
// 口径：
// - 便携层进 `file-meta` sidecar 的 `extra`，键 [`EXTRA_DOC`]（`editor.*` 命名空间，与草稿箱
//   的 `scratchpad.*` 并列互不干扰）；
// - 本机层是独立 JSON 文件（裸 `LocalDocState`），键结构由它自己决定，不经 `extra`；
// - 版本超前不报错：读得出多少算多少（与 `file-meta` 对 `schema_version` 超前的宽容一致），
//   由调用方决定是否告警。

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::meta::types::{CURRENT_SCHEMA_VERSION, DocMeta, LocalDocState};

/// 便携层在 sidecar `extra` 里的键
pub const EXTRA_DOC: &str = "editor.doc";

/// 结构版本判断
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionNote {
    Current,
    /// 文件里写的版本比本进程新：字段可能读不全，但不该拒读
    Forward {
        stored: u32,
    },
    /// 比本进程旧：存储层负责迁移
    Legacy {
        stored: u32,
    },
}

pub fn version_of(meta: &DocMeta) -> VersionNote {
    if meta.schema_version > CURRENT_SCHEMA_VERSION {
        VersionNote::Forward {
            stored: meta.schema_version,
        }
    } else if meta.schema_version < CURRENT_SCHEMA_VERSION {
        VersionNote::Legacy {
            stored: meta.schema_version,
        }
    } else {
        VersionNote::Current
    }
}

pub fn doc_meta_to_value(meta: &DocMeta) -> Result<Value, String> {
    to_json(meta)
}

pub fn doc_meta_from_value(value: &Value) -> Result<DocMeta, String> {
    from_json(value)
}

pub fn local_state_to_value(state: &LocalDocState) -> Result<Value, String> {
    to_json(state)
}

pub fn local_state_from_value(value: &Value) -> Result<LocalDocState, String> {
    from_json(value)
}

fn to_json<T: Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn from_json<T: DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|error| error.to_string())
}
