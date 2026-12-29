//! S3b：真 SSH 隧道下的共享与引用计数（in-process russh 服务端）。
//!
//! 与 `chain.rs` 单测互补：单测用假守卫验证池语义（同 key 命中 / 引用计数 / 自清），
//! 这里起一个最小 SSH 服务端（密码认证 + `direct-tcpip` 转发到本地 echo 服务），验证真实链路：
//!
//! - 同会话 + 同转发目标 → **一次 SSH 握手 + 一个本地端口**，两个连接共用；
//! - 释放一个持有者，隧道仍可正常取数；全部释放后池自清、本地端口关闭；
//! - 不同转发目标各自新建隧道（不会串到别人的端口）。
//!
//! 隔离原则：全部 127.0.0.1 临时端口 + 随机 host key（内存），不读写用户文件、不触外网。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rds_connection::chain::{TunnelPool, apply_network_method, open_ssh_forward_for};
use rds_connection::config::{ConnectionMethod, SshAuth, SshConfig};
use rds_connection::known_hosts::HostKeyCheck;
use russh::server::{Auth, ChannelOpenHandle, Config as ServerConfig, Handler, Msg, Session};
use russh::{Channel, ChannelMsg};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// 单次往返超时（防止测试挂死）。
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// 本地回环 echo 服务（模拟 SSH 之后的数据库服务端）。
async fn spawn_echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定 echo 服务");
    let port = listener.local_addr().expect("读取 echo 端口").port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 512];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if stream.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    port
}

/// 最小 SSH 服务端：密码认证 + `direct-tcpip` 直连目标（等价跳板机的本地端口转发）。
async fn spawn_ssh_server(password: &str) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定 SSH 服务");
    let port = listener.local_addr().expect("读取 SSH 端口").port();
    let handshakes = Arc::new(AtomicUsize::new(0));

    let config = Arc::new(ServerConfig {
        inactivity_timeout: Some(Duration::from_secs(120)),
        auth_rejection_time: Duration::from_millis(1),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        // 每次测试随机生成 host key：不落盘、不与用户 known_hosts 纠缠
        keys: vec![
            russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
                .expect("生成测试 host key"),
        ],
        ..Default::default()
    });

    let expected = Arc::new(password.to_string());
    let counter = handshakes.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            let handler = TestHandler {
                password: expected.clone(),
            };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = russh::server::run_stream(config, stream, handler).await {
                    let _ = session.await;
                }
            });
        }
    });

    (port, handshakes)
}

struct TestHandler {
    password: Arc<String>,
}

impl Handler for TestHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if *self.password == password {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        let host = host_to_connect.to_string();
        let port = port_to_connect as u16;
        tokio::spawn(async move {
            let Ok(upstream) = TcpStream::connect((host.as_str(), port)).await else {
                return;
            };
            // 与官方 example 同款：手写 wait/data 循环（russh 0.63 的 ChannelStream
            // 在 client 侧 direct-tcpip 读方向拿不到已派发的 Data，实测读不出字节）。
            let (mut upstream_read, mut upstream_write) = tokio::io::split(upstream);
            let mut channel = channel;
            let mut buf = vec![0u8; 4096];
            let mut client_closed = false;
            loop {
                tokio::select! {
                    r = upstream_read.read(&mut buf), if !client_closed => {
                        match r {
                            Ok(0) => { client_closed = true; let _ = channel.eof().await; }
                            Ok(n) => {
                                if channel.data(&buf[..n]).await.is_err() { break; }
                            }
                            Err(_) => break,
                        }
                    }
                    Some(msg) = channel.wait() => {
                        match msg {
                            ChannelMsg::Data { data } => {
                                if upstream_write.write_all(&data).await.is_err() { break; }
                            }
                            ChannelMsg::Eof => { break; }
                            _ => {}
                        }
                    }
                    else => break,
                }
            }
        });
        Ok(())
    }
}

fn ssh_config(ssh_port: u16, remote_port: u16, password: &str) -> SshConfig {
    SshConfig {
        host: "127.0.0.1".to_string(),
        port: ssh_port,
        username: "tester".to_string(),
        auth: SshAuth::Password {
            password: password.to_string(),
        },
        remote_host: "127.0.0.1".to_string(),
        remote_port,
        local_port: 0,
        timeout_secs: 10,
        // 测试用随机 host key，AllowUnknown 放行且不写 known_hosts
        host_key_check: HostKeyCheck::AllowUnknown,
    }
}

/// 经隧道本地端口发一轮数据并读回等长回显。
async fn roundtrip(local_port: u16, payload: &[u8]) -> Vec<u8> {
    let exchange = async {
        let mut stream = TcpStream::connect(("127.0.0.1", local_port))
            .await
            .expect("连接隧道本地端口");
        stream.write_all(payload).await.expect("写入隧道");
        stream
            .write_all(b"\0")
            .await
            .expect("写入结束标记（echo 不区分）");
        let mut echoed = vec![0u8; payload.len() + 1];
        stream.read_exact(&mut echoed).await.expect("读回隧道数据");
        echoed.truncate(payload.len());
        echoed
    };
    tokio::time::timeout(IO_TIMEOUT, exchange)
        .await
        .expect("隧道数据往返超时")
}

/// 轮询等待本地端口不可再连（最后一个租约释放 → listener 关闭）。
async fn assert_port_closed(port: u16) {
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("最后一个租约释放后本地端口 {port} 仍可连接");
}

#[tokio::test]
async fn a_second_connection_shares_the_first_tunnel() {
    let echo_port = spawn_echo_server().await;
    let (ssh_port, handshakes) = spawn_ssh_server("pw-ok").await;

    let pool = TunnelPool::new();
    let method = Some(ConnectionMethod::Ssh(ssh_config(
        ssh_port, echo_port, "pw-ok",
    )));
    let url = "postgres://app@db.internal:5432/app";

    let (_, first) = apply_network_method(url, &method, "G_one", "postgres_native", Some(&pool))
        .await
        .expect("第一条隧道");
    let (_, second) = apply_network_method(url, &method, "G_two", "postgres_native", Some(&pool))
        .await
        .expect("第二条隧道");

    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert!(
        first[0].is_same_tunnel(&second[0]),
        "同会话 + 同目标必须复用同一条隧道"
    );
    assert_eq!(first[0].port(), second[0].port(), "本地端口必须相同");
    assert_eq!(second[0].ref_count(), 2, "两个连接应同时持有这条隧道");
    assert_eq!(
        handshakes.load(Ordering::SeqCst),
        1,
        "共享必须只握手一次 SSH（这才是省下的成本）"
    );

    // 两条连接都能经同一个本地端口取数
    assert_eq!(
        roundtrip(first[0].port(), b"alpha").await,
        b"alpha".to_vec()
    );
    assert_eq!(roundtrip(second[0].port(), b"beta").await, b"beta".to_vec());

    // 释放一个持有者：隧道仍然活着、数据面继续可用
    drop(first);
    assert_eq!(second[0].ref_count(), 1, "释放一个后只剩一个持有者");
    assert_eq!(
        roundtrip(second[0].port(), b"gamma").await,
        b"gamma".to_vec(),
        "引用数 > 0 时隧道不能关"
    );

    // 全部释放：池自清，本地端口关闭
    let port = second[0].port();
    drop(second);
    assert!(pool.is_empty(), "最后一个持有者释放后池必须自清");
    assert_port_closed(port).await;
}

#[tokio::test]
async fn different_remote_targets_do_not_share_a_tunnel() {
    let echo_a = spawn_echo_server().await;
    let echo_b = spawn_echo_server().await;
    assert_ne!(echo_a, echo_b);
    let (ssh_port, handshakes) = spawn_ssh_server("pw-ok").await;

    let pool = TunnelPool::new();
    let url = "mysql://root@db.internal:3306/app";

    let (_, a) = apply_network_method(
        url,
        &Some(ConnectionMethod::Ssh(ssh_config(ssh_port, echo_a, "pw-ok"))),
        "G_a",
        "mysql_native",
        Some(&pool),
    )
    .await
    .expect("目标 A 的隧道");
    let (_, b) = apply_network_method(
        url,
        &Some(ConnectionMethod::Ssh(ssh_config(ssh_port, echo_b, "pw-ok"))),
        "G_b",
        "mysql_native",
        Some(&pool),
    )
    .await
    .expect("目标 B 的隧道");

    assert!(
        !a[0].is_same_tunnel(&b[0]),
        "不同转发目标必须各自新建，不能串到别人的端口"
    );
    assert_ne!(a[0].port(), b[0].port());
    // S3d：转发按目标各一条，但会话按跳板共享 —— 只握手一次
    assert_eq!(
        handshakes.load(Ordering::SeqCst),
        1,
        "同跳板不同目标：转发各一条，但只握手一次"
    );
    assert_eq!(pool.session_count(), 1, "会话池里只有一条会话");
    assert_eq!(pool.len(), 2, "池里应是两条互不相同的隧道");

    // 两条转发都真能取数（会话共享不能牺牲数据面）
    assert_eq!(roundtrip(a[0].port(), b"alpha").await, b"alpha".to_vec());
    assert_eq!(roundtrip(b[0].port(), b"beta").await, b"beta".to_vec());

    // 释放一条：另一条仍可用，会话仍活着
    drop(a);
    assert_eq!(
        roundtrip(b[0].port(), b"gamma").await,
        b"gamma".to_vec(),
        "会话被两条转发共享，释放一条不能影响另一条"
    );

    // 全部释放：转发池与会话池都自清
    drop(b);
    assert!(pool.is_empty(), "转发池自清");
    assert_eq!(pool.session_count(), 0, "最后一个转发释放后会话也必须关闭");
}

#[tokio::test]
async fn a_failed_handshake_never_enters_the_pool() {
    let echo_port = spawn_echo_server().await;
    let (ssh_port, _) = spawn_ssh_server("pw-ok").await;
    let pool = TunnelPool::new();

    // 密码错 → 认证失败，必须报错，且不能留下半条隧道
    let result = apply_network_method(
        "postgres://app@db.internal:5432/app",
        &Some(ConnectionMethod::Ssh(ssh_config(
            ssh_port, echo_port, "bad",
        ))),
        "G_bad",
        "postgres_native",
        Some(&pool),
    )
    .await;
    assert!(result.is_err(), "认证失败必须报错（不允许静默降级）");
    assert!(pool.is_empty(), "失败的连接不能进共享池");
}

#[tokio::test]
async fn without_a_pool_each_connection_gets_its_own_tunnel() {
    let echo_port = spawn_echo_server().await;
    let (ssh_port, handshakes) = spawn_ssh_server("pw-ok").await;

    let url = "postgres://app@db.internal:5432/app";
    let method = Some(ConnectionMethod::Ssh(ssh_config(
        ssh_port, echo_port, "pw-ok",
    )));

    let (_, a) = apply_network_method(url, &method, "G_a", "postgres_native", None)
        .await
        .expect("第一条");
    let (_, b) = apply_network_method(url, &method, "G_b", "postgres_native", None)
        .await
        .expect("第二条");

    assert!(
        !a[0].is_same_tunnel(&b[0]),
        "未传池（探测/独占场景）不应复用"
    );
    assert_eq!(handshakes.load(Ordering::SeqCst), 2);
}

fn now_plus(secs: u64) -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        + secs
}

/// S4：空闲回收只摘池条目 —— 已有连接照旧可用，下一条新连接重新握手。
#[tokio::test]
async fn idle_session_is_reaped_and_next_connection_handshakes_again() {
    let echo_port = spawn_echo_server().await;
    let (ssh_port, handshakes) = spawn_ssh_server("pw-ok").await;
    let pool = TunnelPool::new();
    let method = Some(ConnectionMethod::Ssh(ssh_config(
        ssh_port, echo_port, "pw-ok",
    )));
    let url = "postgres://app@db.internal:5432/app";

    let (_, first) = apply_network_method(url, &method, "G_one", "postgres_native", Some(&pool))
        .await
        .expect("首条连接");
    assert_eq!(handshakes.load(Ordering::SeqCst), 1);
    assert_eq!(
        roundtrip(first[0].port(), b"alpha").await,
        b"alpha".to_vec()
    );

    let stats = pool.reap_idle(now_plus(601), 600);
    assert_eq!(stats.forwards, 1, "转发条目应到期被摘");
    assert_eq!(stats.sessions, 1, "会话条目应到期被摘");
    assert_eq!(pool.session_count(), 0, "会话池应已自清");
    assert_eq!(
        roundtrip(first[0].port(), b"beta").await,
        b"beta".to_vec(),
        "摘池条目不能断掉已有连接"
    );

    drop(first);
    let (_, again) = apply_network_method(url, &method, "G_two", "postgres_native", Some(&pool))
        .await
        .expect("回收后的新连接");
    assert_eq!(
        handshakes.load(Ordering::SeqCst),
        2,
        "空闲回收后新连接必须重新握手"
    );
    assert_eq!(
        roundtrip(again[0].port(), b"gamma").await,
        b"gamma".to_vec()
    );
}

/// S5b：插件视角的「只要一个本地端口」入口（`open_ssh_forward_for`）与数据库连接
/// 走**同一张池**——同一个跳板 + 同一个目标，插件隧道与连接隧道必须复用一条。
///
/// 这条测试守的是"两个入口不能各自为政"：如果哪天给插件单开一套池，插件会额外
/// 多握一次手、多占一个端口，而用户看到的仍是"同一条 SSH"。
#[tokio::test]
async fn open_ssh_forward_for_reuses_the_same_pool() {
    let echo_port = spawn_echo_server().await;
    let (ssh_port, handshakes) = spawn_ssh_server("pw-ok").await;
    let pool = TunnelPool::new();
    let cfg = ssh_config(ssh_port, echo_port, "pw-ok");

    let plugin_tunnel = open_ssh_forward_for(
        &cfg,
        "127.0.0.1",
        echo_port,
        "sht://plugin/a/1",
        Some(&pool),
    )
    .await
    .expect("插件隧道");

    let url = "postgres://app@127.0.0.1:5432/app";
    let (_, mut leases) = apply_network_method(
        url,
        &Some(ConnectionMethod::Ssh(cfg.clone())),
        "G_app",
        "postgres_native",
        Some(&pool),
    )
    .await
    .expect("数据库连接的隧道");
    let app_tunnel = leases.remove(0);

    assert_eq!(
        plugin_tunnel.port(),
        app_tunnel.port(),
        "插件与连接必须落在同一个本地端口"
    );
    assert!(plugin_tunnel.is_same_tunnel(&app_tunnel));
    assert_eq!(
        handshakes.load(Ordering::SeqCst),
        1,
        "两个入口共用一条隧道 ⇒ 只握手一次"
    );
    assert_eq!(
        roundtrip(plugin_tunnel.port(), b"plugin").await,
        b"plugin".to_vec()
    );

    // 插件先还：连接侧的隧道必须继续可用（共享不能互踩）
    drop(plugin_tunnel);
    assert_eq!(
        roundtrip(app_tunnel.port(), b"db").await,
        b"db".to_vec(),
        "插件释放后连接侧仍可用"
    );

    let port = app_tunnel.port();
    drop(app_tunnel);
    assert!(pool.is_empty(), "两侧都释放后池自清");
    assert_port_closed(port).await;
}
