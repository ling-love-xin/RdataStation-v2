// 责任: 语言服务指示器的内容模型——把 `LspStatus` 四态翻译成"圆点色调 + 一句人话 + 能力清单"，
// 供状态栏与工具栏右下角的小指示器直接取用。不发起启动/停止（那是 services / 宿主的事）。
//
// 边界：`Ready` 只报**握手握到的**能力（`ServerCaps`），不按语言档案承诺；`Degraded` 必须带原因
// （契约保证原因非空，本层只在为空白时兜底），避免"已降级：<空>"这种半个句子。

use editor_model::contract::lsp::{LspStatus, ServerCaps};

use super::status_bar::Tone;

/// 指示器快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indicator {
    /// 圆点颜色（渲染侧映射：Success → success，Warning → warning，Danger → danger，Muted → muted_foreground）
    pub tone: Tone,
    /// 一句人话（状态栏中段直接用）
    pub text: String,
    /// 能力清单（`Ready` 才有；其余为 `None`）
    pub caps: Option<CapsSummary>,
}

/// 能力清单的展示形（顺序固定：补全 / 悬停 / 签名 / 跳转 / 重命名）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapsSummary {
    pub completion: bool,
    pub hover: bool,
    pub signature: bool,
    pub definition: bool,
    pub rename: bool,
}

impl CapsSummary {
    pub fn from_caps(caps: ServerCaps) -> Self {
        Self {
            completion: caps.completion,
            hover: caps.hover,
            signature: caps.signature,
            definition: caps.definition,
            rename: caps.rename,
        }
    }

    /// "补全 / 悬停 / 签名 / 跳转 / 重命名" 里支持的那几项；一项都不支持时给"无语义能力"
    pub fn label(&self) -> String {
        let supported: Vec<&str> = [
            (self.completion, "补全"),
            (self.hover, "悬停"),
            (self.signature, "签名"),
            (self.definition, "跳转"),
            (self.rename, "重命名"),
        ]
        .into_iter()
        .filter_map(|(on, name)| if on { Some(name) } else { None })
        .collect();
        if supported.is_empty() {
            "无语义能力".to_string()
        } else {
            supported.join(" / ")
        }
    }

    pub fn any(&self) -> bool {
        self.completion || self.hover || self.signature || self.definition || self.rename
    }
}

/// 状态 → 指示器
pub fn describe(status: &LspStatus) -> Indicator {
    match status {
        LspStatus::Off => Indicator {
            tone: Tone::Muted,
            text: "语言服务未启用".to_string(),
            caps: None,
        },
        LspStatus::Starting => Indicator {
            tone: Tone::Warning,
            text: "语言服务启动中".to_string(),
            caps: None,
        },
        LspStatus::Ready(caps) => Indicator {
            tone: Tone::Success,
            text: format!("语言服务就绪：{}", CapsSummary::from_caps(*caps).label()),
            caps: Some(CapsSummary::from_caps(*caps)),
        },
        LspStatus::Degraded(reason) => {
            let reason = reason.trim();
            Indicator {
                tone: Tone::Danger,
                text: if reason.is_empty() {
                    "语言服务已降级".to_string()
                } else {
                    format!("语言服务已降级：{reason}")
                },
                caps: None,
            }
        }
    }
}
