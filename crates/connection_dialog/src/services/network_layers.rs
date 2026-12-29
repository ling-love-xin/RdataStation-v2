//! 网络档案的**层序校验**（C5e：把 `connection::layer` 的正交约束下沉到保存前）。
//!
//! 背景：表单按 `network_type` 单选（ssh / proxy / ssl / chain），而运行时层序是
//! "代理在隧道外 → TLS 在最内"的正交结构。此前保存只校验**字段**（必填、端口、
//! 布尔），层序写反的档案能一路存进库，直到建连时才失败——失败点离用户操作太远。
//!
//! 这一层只做一件事：保存前用 [`LayerPlan::validate`] 跑一遍硬约束，把
//! `LayerError` 的面向用户文案直接返回给表单。
//!
//! 校验范围（与运行时一致，不扩大）：
//! - 同类转发层至多一个（两个隧道 / 两个代理都拒）；
//! - 转发层必须在注入层之前（`ssl` 跳之后再出现 ssh/proxy 即拒）；
//! - host 不能为空。
//!
//! 不校验 TLS 意图（`SslMode` / 证书）——那属于连接表单，档案里没有这个位置。

use connection::layer::{ForwardKind, ForwardLayer, Layer, LayerPlan, PlanError};
use serde_json::Value;

/// 校验一个网络档案节点。`Ok(())` = 可以入库；`Err(msg)` = 直接展示给用户。
///
/// `type_key` 取表单的类型键（`ssh` / `proxy` / `ssl` / `chain` / …），
/// `config` 是该档案已序列化的 JSON（链是数组，单跳是对象）。
pub fn validate_network_node_layers(type_key: &str, config: &str) -> Result<(), String> {
    let t = type_key.trim().to_ascii_lowercase();
    match t.as_str() {
        "chain" => validate_chain(config),
        "ssh" | "ssh_tunnel" => {
            let (host, port) = host_port_of(config)?;
            validate_one(ForwardLayer::ssh(host, port))
        }
        "proxy" | "http" | "http_proxy" | "https" => {
            let (host, port) = host_port_of(config)?;
            validate_one(ForwardLayer::proxy(ForwardKind::HttpProxy, host, port))
        }
        "socks" | "socks_proxy" | "socks5" => {
            let (host, port) = host_port_of(config)?;
            validate_one(ForwardLayer::proxy(ForwardKind::SocksProxy, host, port))
        }
        // TLS 档案只有注入层语义，没有转发层可校验。
        "ssl" | "tls" => Ok(()),
        // 未知类型不在这里拦（字段层已经拒过一次，重复报错只会盖住真正的原因）。
        _ => Ok(()),
    }
}

fn validate_one(layer: ForwardLayer) -> Result<(), String> {
    let mut plan = LayerPlan::empty();
    plan.push(Layer::Forward(layer));
    plan.validate().map_err(layer_error_text)
}

fn validate_chain(config: &str) -> Result<(), String> {
    let hops: Vec<Value> =
        serde_json::from_str(config).map_err(|e| format!("链配置不是 JSON 数组: {e}"))?;
    let mut plan = LayerPlan::empty();
    let mut seen_inject = false;
    for (idx, hop) in hops.iter().enumerate() {
        let n = idx + 1;
        let tag = hop
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match tag.as_str() {
            "ssl" | "tls" => seen_inject = true,
            "ssh" | "ssh_tunnel" => {
                if seen_inject {
                    return Err(format!(
                        "第 {n} 跳：TLS/SSL 之后不能再有隧道（注入层必须是最后一层）"
                    ));
                }
                let (host, port) = hop_host_port(hop, n)?;
                plan.push(Layer::Forward(ForwardLayer::ssh(host, port)));
            }
            "proxy" | "http" | "http_proxy" | "https" => {
                if seen_inject {
                    return Err(format!(
                        "第 {n} 跳：TLS/SSL 之后不能再有代理（注入层必须是最后一层）"
                    ));
                }
                let (host, port) = hop_host_port(hop, n)?;
                plan.push(Layer::Forward(ForwardLayer::proxy(
                    ForwardKind::HttpProxy,
                    host,
                    port,
                )));
            }
            "socks" | "socks_proxy" | "socks5" => {
                if seen_inject {
                    return Err(format!(
                        "第 {n} 跳：TLS/SSL 之后不能再有代理（注入层必须是最后一层）"
                    ));
                }
                let (host, port) = hop_host_port(hop, n)?;
                plan.push(Layer::Forward(ForwardLayer::proxy(
                    ForwardKind::SocksProxy,
                    host,
                    port,
                )));
            }
            // 未知跳类型由 `upsert_chain_from_config` 报（它才是认类型的那一方）。
            _ => {}
        }
    }
    plan.validate().map_err(layer_error_text)
}

fn layer_error_text(e: connection::layer::LayerError) -> String {
    e.to_string()
}

fn host_port_of(config: &str) -> Result<(String, u16), String> {
    let v: Value = serde_json::from_str(config).map_err(|e| format!("配置不是 JSON 对象: {e}"))?;
    hop_host_port(&v, 1)
}

fn hop_host_port(v: &Value, n: usize) -> Result<(String, u16), String> {
    let host = v
        .get("host")
        .and_then(|h| h.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if host.is_empty() {
        return Err(format!("第 {n} 跳：主机地址不能为空"));
    }
    let port = v.get("port").and_then(|p| p.as_u64()).unwrap_or(0);
    let port = u16::try_from(port).map_err(|_| format!("第 {n} 跳：端口需要 1-65535"))?;
    if port == 0 {
        return Err(format!("第 {n} 跳：端口需要 1-65535"));
    }
    Ok((host, port))
}

/// `PlanError` 的文案（严格版建连前置校验的报错，档案保存时不用，但保留给调用方）。
pub fn plan_error_text(e: &PlanError) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(hops: &[(&str, &str, u16)]) -> String {
        let arr: Vec<Value> = hops
            .iter()
            .map(|(t, h, p)| serde_json::json!({"type": t, "host": h, "port": p}))
            .collect();
        Value::Array(arr).to_string()
    }

    #[test]
    fn single_hop_accepts_a_valid_forward() {
        assert!(
            validate_network_node_layers("ssh", r#"{"host":"jump.example.com","port":22}"#).is_ok()
        );
        assert!(
            validate_network_node_layers("proxy", r#"{"host":"proxy.example.com","port":8080}"#)
                .is_ok()
        );
        // TLS 档案没有转发层，恒通过
        assert!(validate_network_node_layers("ssl", r#"{"mode":"verify-full"}"#).is_ok());
    }

    #[test]
    fn single_hop_rejects_empty_host_and_bad_port() {
        let e = validate_network_node_layers("ssh", r#"{"host":"  ","port":22}"#)
            .expect_err("空 host 必须拒");
        assert!(e.contains("主机地址不能为空"), "{e}");

        let e = validate_network_node_layers("proxy", r#"{"host":"p","port":0}"#)
            .expect_err("0 端口必须拒");
        assert!(e.contains("1-65535"), "{e}");

        let e = validate_network_node_layers("ssh", r#"{"host":"p","port":70000}"#)
            .expect_err("越界端口必须拒");
        assert!(e.contains("1-65535"), "{e}");
    }

    #[test]
    fn chain_rejects_two_tunnels() {
        let cfg = chain(&[("ssh", "a", 22), ("ssh", "b", 22)]);
        let e = validate_network_node_layers("chain", &cfg).expect_err("两个隧道必须拒");
        assert!(e.contains("SSH"), "文案应指出来的是 SSH 层: {e}");
    }

    #[test]
    fn chain_rejects_two_proxies_even_of_different_kinds() {
        let cfg = chain(&[("http", "p1", 8080), ("socks", "p2", 1080)]);
        let e = validate_network_node_layers("chain", &cfg).expect_err("两个代理必须拒");
        assert!(e.contains("代理"), "{e}");
    }

    #[test]
    fn chain_accepts_proxy_outside_tunnel() {
        // 正交结构的正常形态：先代理、后隧道
        let cfg = chain(&[("http", "p", 8080), ("ssh", "jump", 22)]);
        assert!(validate_network_node_layers("chain", &cfg).is_ok());
    }

    #[test]
    fn chain_rejects_forward_after_tls() {
        let cfg = chain(&[("ssl", "db", 5432), ("ssh", "jump", 22)]);
        let e = validate_network_node_layers("chain", &cfg).expect_err("TLS 之后还有隧道必须拒");
        assert!(e.contains("注入层必须是最后一层"), "{e}");
    }

    #[test]
    fn chain_rejects_empty_host_inside_a_hop() {
        let cfg = chain(&[("ssh", "", 22)]);
        let e = validate_network_node_layers("chain", &cfg).expect_err("空 host 必须拒");
        assert!(e.contains("主机地址不能为空"), "{e}");
    }

    #[test]
    fn chain_rejects_malformed_json() {
        let e = validate_network_node_layers("chain", "{not json}").expect_err("坏 JSON 必须拒");
        assert!(e.contains("JSON"), "{e}");
    }
}
