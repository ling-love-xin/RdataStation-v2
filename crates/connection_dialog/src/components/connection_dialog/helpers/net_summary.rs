//! 网络页「出口路径」与档案摘要的纯函数层。
//!
//! 约束：JSON 解析只在这里（以及状态刷新时调用它）发生，`render` 只读
//! `state.network_route` 的缓存——render 是纯读路径，不解析配置。
//! 数据来源与运行时一致：`network_type` 归一化后按 `parse_network_config_json` 的同一套
//! 分组（ssh / proxy / socks / chain / ssl）解析 `config`。
use super::*;
use connection::config::{ChainHop, ProxyConfig, SshConfig};

/// 路径中的一跳。两端点（本机 / 目标数据库）由渲染层补，不在此列。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NetHopView {
    /// 类型短名（SSH / HTTP / SOCKS / TLS）。
    pub kind: &'static str,
    /// 目标地址（`user@host:port` / `host:port`；TLS 跳为端点说明）。
    pub target: String,
    /// 认证来源（引用的认证档案名 / 档案内嵌）。
    pub auth: String,
}

/// 某个网络档案的路径视图（缓存在 state，render 只读）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NetRouteView {
    /// 档案类型中文短名。
    pub kind_label: &'static str,
    pub hops: Vec<NetHopView>,
    /// 本档案是否带来 TLS（ssl 档案 / chain 里的 ssl 跳）。
    pub tls: bool,
    /// 隧道出口（SSH `remote_host:remote_port` / 代理 `host:port` / chain「N 跳」）。
    pub exit_text: String,
    /// 档案更新时间（摘要里只显示日期）。
    pub updated_at: String,
    /// 配置无法解析时的原因（此时 `hops` 为空，界面按失败态展示）。
    pub error: Option<String>,
}

/// 档案类型键 → 中文短名（与引用器条目里的类型徽标同源）。
pub(crate) fn network_kind_text(kind: &str) -> &'static str {
    match kind.trim().to_ascii_lowercase().as_str() {
        "ssh" | "ssh_tunnel" => "SSH 隧道",
        "proxy" | "http" | "http_proxy" => "HTTP 代理",
        "socks" | "socks5" | "socks_proxy" => "SOCKS 代理",
        "chain" => "多跳链",
        "ssl" | "tls" => "SSL 证书",
        _ => "未知类型",
    }
}

fn failed(kind: &'static str, err: impl std::fmt::Display) -> NetRouteView {
    NetRouteView {
        kind_label: kind,
        hops: Vec::new(),
        tls: false,
        exit_text: tr("（无法解析）").to_string(),
        updated_at: String::new(),
        error: Some(err.to_string()),
    }
}

/// 网络档案 → 路径视图。
///
/// `auth_name`：`auth_config_id` 反查到的认证档案名；没有则显示「档案内嵌」。
pub(crate) fn network_route_view(cfg: &NetworkConfig, auth_name: Option<&str>) -> NetRouteView {
    let kind = network_kind_text(&cfg.network_type);
    let auth = auth_name
        .map(|s| s.to_string())
        .unwrap_or_else(|| tr("档案内嵌").to_string());
    let exit_text = network_exit_text(cfg);
    let updated_at = cfg.updated_at.get(0..10).unwrap_or_default().to_string();
    let lower = cfg.network_type.trim().to_ascii_lowercase();
    match lower.as_str() {
        "ssh" | "ssh_tunnel" => match serde_json::from_str::<SshConfig>(&cfg.config) {
            Ok(s) => NetRouteView {
                kind_label: kind,
                hops: vec![NetHopView {
                    kind: "SSH",
                    target: format!("{}@{}:{}", s.username, s.host, s.port),
                    auth: auth.clone(),
                }],
                tls: false,
                exit_text,
                updated_at,
                error: None,
            },
            Err(e) => failed(kind, e),
        },
        "proxy" | "http" | "http_proxy" | "socks" | "socks5" | "socks_proxy" => {
            let socks = lower.starts_with("socks");
            match serde_json::from_str::<ProxyConfig>(&cfg.config) {
                Ok(p) => NetRouteView {
                    kind_label: kind,
                    hops: vec![NetHopView {
                        kind: if socks { "SOCKS" } else { "HTTP" },
                        target: format!("{}:{}", p.host, p.port),
                        auth: auth.clone(),
                    }],
                    tls: false,
                    exit_text,
                    updated_at,
                    error: None,
                },
                Err(e) => failed(kind, e),
            }
        }
        "chain" => match serde_json::from_str::<Vec<ChainHop>>(&cfg.config) {
            Ok(hops) => {
                let mut tls = false;
                let views: Vec<NetHopView> = hops
                    .into_iter()
                    .map(|hop| match hop {
                        ChainHop::Ssh(s) => NetHopView {
                            kind: "SSH",
                            target: format!("{}@{}:{}", s.username, s.host, s.port),
                            auth: auth.clone(),
                        },
                        ChainHop::HttpProxy(p) => NetHopView {
                            kind: "HTTP",
                            target: format!("{}:{}", p.host, p.port),
                            auth: auth.clone(),
                        },
                        ChainHop::SocksProxy(p) => NetHopView {
                            kind: "SOCKS",
                            target: format!("{}:{}", p.host, p.port),
                            auth: auth.clone(),
                        },
                        ChainHop::Ssl(_) => {
                            tls = true;
                            NetHopView {
                                kind: "TLS",
                                target: tr("端点加密（不改路由）").to_string(),
                                auth: String::new(),
                            }
                        }
                    })
                    .collect();
                NetRouteView {
                    kind_label: kind,
                    hops: views,
                    tls,
                    exit_text,
                    updated_at,
                    error: None,
                }
            }
            Err(e) => failed(kind, e),
        },
        "ssl" | "tls" => NetRouteView {
            kind_label: kind,
            hops: Vec::new(),
            tls: true,
            exit_text,
            updated_at,
            error: None,
        },
        other => NetRouteView {
            kind_label: kind,
            hops: Vec::new(),
            tls: false,
            exit_text,
            updated_at,
            // 后端对未知类型只 warn 不报错（`parse_network_config_json` 的 `other` 分支），
            // 界面要如实说明「档案在，但不会生效」，不能装作它生效了。
            error: Some(tr_dyn(&format!("未知档案类型「{}」：连接时不会生效", other)).to_string()),
        },
    }
}

/// 资源 `kind`（ssh / http / socks / ssl）→ 引用器条目用的旧 `network_type` 键。
pub(crate) fn resource_kind_type(kind: &str) -> &'static str {
    match kind.trim().to_ascii_lowercase().as_str() {
        "ssh" => "ssh",
        "http" => "http_proxy",
        "socks" => "socks_proxy",
        "ssl" => "ssl",
        _ => "",
    }
}

/// 一条引用行的视图：`network_refs` 里一行 = 一个档案展开后的跳序列。
///
/// `route = None` 表示目录里查不到这个 `node_id`（档案已删 / 尚未加载），
/// 界面必须画成断链，不能当直连。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NetRowView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub route: Option<NetRouteView>,
    /// 档案是「引用 / 快照」来的（有 `source_id` / `snapshot_at`）：只读，不许增删跳。
    pub imported: bool,
    /// 多跳链的**有序跳 id**（原地增删 / 改序写回用；非链为空）。
    pub hop_ids: Vec<String>,
}

impl NetRowView {
    /// 本行是否为多跳链（决定能不能展开子行）。
    pub(crate) fn is_chain(&self) -> bool {
        self.route.as_ref().is_some_and(|r| r.hops.len() > 1)
    }
}

/// 启用行按顺序拼出的整条链：`(hops, 是否带 TLS, 断链原因)`。
///
/// 断链（缺档案 / 配置解析失败）不吞掉：返回第一条原因，路径区画断点。
pub(crate) fn net_rows_chain(rows: &[NetRowView]) -> (Vec<NetHopView>, bool, Option<String>) {
    let mut hops = Vec::new();
    let mut tls = false;
    let mut error: Option<String> = None;
    for row in rows.iter().filter(|r| r.enabled) {
        match row.route.as_ref() {
            None => {
                error.get_or_insert_with(|| {
                    tr_dyn(&format!("引用的节点「{}」已不存在", row.name)).to_string()
                });
            }
            Some(r) => {
                if let Some(e) = r.error.as_ref() {
                    error.get_or_insert_with(|| {
                        tr_dyn(&format!("节点「{}」无法解析：{}", row.name, e)).to_string()
                    });
                    continue;
                }
                tls |= r.tls;
                hops.extend(r.hops.iter().cloned());
            }
        }
    }
    (hops, tls, error)
}

/// 档案的「隧道出口」摘要（长什么样由类型决定，不是档案名）。
pub(crate) fn network_exit_text(cfg: &NetworkConfig) -> String {
    let lower = cfg.network_type.trim().to_ascii_lowercase();
    match lower.as_str() {
        "ssh" | "ssh_tunnel" => serde_json::from_str::<SshConfig>(&cfg.config)
            .map(|s| format!("{}:{}", s.remote_host, s.remote_port))
            .unwrap_or_else(|_| tr("（无法解析）").to_string()),
        "proxy" | "http" | "http_proxy" | "socks" | "socks5" | "socks_proxy" => {
            serde_json::from_str::<ProxyConfig>(&cfg.config)
                .map(|p| format!("{}:{}", p.host, p.port))
                .unwrap_or_else(|_| tr("（无法解析）").to_string())
        }
        "chain" => serde_json::from_str::<Vec<ChainHop>>(&cfg.config)
            .map(|hops| format!("{} 跳", hops.len()))
            .unwrap_or_else(|_| tr("（无法解析）").to_string()),
        "ssl" | "tls" => serde_json::from_str::<serde_json::Value>(&cfg.config)
            .map(|v| {
                if v.get("verify_server_cert")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false)
                {
                    tr("校验服务器证书").to_string()
                } else {
                    tr("不校验服务器证书").to_string()
                }
            })
            .unwrap_or_else(|_| tr("（无法解析）").to_string()),
        _ => tr("—").to_string(),
    }
}
