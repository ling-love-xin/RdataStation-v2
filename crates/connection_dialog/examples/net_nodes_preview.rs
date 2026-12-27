//! 网络 Tab「节点编排」版式原型 v3 —— **引用式 + 弹窗编辑**（一次性评审稿，不进产品路径）。
//!
//! v3 相对 v2 的变化（2026-12-03 用户反馈）：
//! 1. 「新增节点 / 引用已有节点」两个入口从列表底部挪到「节点」块头（右侧工具条）。
//! 2. 两个入口都改走**模态弹窗**（`window.open_dialog`），字段填写与测试都在弹窗里。
//! 3. 新增弹窗按 DBeaver SSH 隧道面板分组
//!    （`dbeaver-ref/.../SSHTunnelDefaultConfiguratorUI.java:719-795`、`:286-377`）：
//!    连接（主机/端口、用户名）→ 认证（密码 / 公钥 / Agent 各自的字段）
//!    → 隧道转发（本地主机/端口、远程主机/端口、保活、超时、跳过指纹校验）→ 测试 → 保存。
//!
//! 真交互：入口开弹窗、类型/认证方式切换、测试成功/失败两种结论、保存后接入、引用接入、
//!        行内排序/开关/展开/移除。
//! 假的部分：字段默认值是示意值；「测试」是模拟结果（不拨真实端口）；不落库。
//!
//! 运行：
//! ```powershell
//! cargo run -p rds-connection-dialog --example net-nodes-preview
//! ```

use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::group_box::GroupBox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{
    ActiveTheme as _, Root, Sizable as _, Size, Theme, TitleBar, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// ───────────────────────────── 数据 ─────────────────────────────

/// 新增节点的类型（决定弹窗里显示哪组字段）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum AddKind {
    Ssh,
    Http,
    Socks,
    Chain,
}

impl AddKind {
    const ALL: [AddKind; 4] = [AddKind::Ssh, AddKind::Http, AddKind::Socks, AddKind::Chain];

    fn label(self) -> &'static str {
        match self {
            AddKind::Ssh => "SSH 隧道",
            AddKind::Http => "HTTP 代理",
            AddKind::Socks => "SOCKS 代理",
            AddKind::Chain => "代理链",
        }
    }

    fn index(self) -> usize {
        match self {
            AddKind::Ssh => 0,
            AddKind::Http => 1,
            AddKind::Socks => 2,
            AddKind::Chain => 3,
        }
    }

    fn from_index(ix: usize) -> Self {
        Self::ALL[ix.min(3)]
    }

    fn is_ssh(self) -> bool {
        matches!(self, AddKind::Ssh)
    }

    fn is_proxy(self) -> bool {
        matches!(self, AddKind::Http | AddKind::Socks)
    }
}

/// SSH 认证方式（对齐 DBeaver：Password / Public Key / Agent）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthMode {
    Password,
    Key,
    Agent,
}

impl AuthMode {
    const ALL: [AuthMode; 3] = [AuthMode::Password, AuthMode::Key, AuthMode::Agent];

    fn label(self) -> &'static str {
        match self {
            AuthMode::Password => "密码",
            AuthMode::Key => "公钥",
            AuthMode::Agent => "Agent",
        }
    }

    fn index(self) -> usize {
        match self {
            AuthMode::Password => 0,
            AuthMode::Key => 1,
            AuthMode::Agent => 2,
        }
    }

    fn from_index(ix: usize) -> Self {
        Self::ALL[ix.min(2)]
    }
}

/// 测试结论：未测 / 通过 / 失败。
#[derive(Clone, Copy, PartialEq, Eq)]
enum TestState {
    Untested,
    Passed,
    Failed,
}

/// 链里的一条真实跳（只读展示）。
#[derive(Clone)]
struct HopLine {
    kind: &'static str,
    target: String,
    auth: String,
}

/// 节点列表里的一行 = **对一条已保存档案的引用**。
#[derive(Clone)]
struct RefRow {
    id: u32,
    title: String,
    is_chain: bool,
    hops: Vec<HopLine>,
    enabled: bool,
    expanded: bool,
    /// 节点级测试结论：**只验这一行自己的跳**能不能通（不是整条链）。
    node_test: TestState,
}

impl RefRow {
    fn kind_chip(&self) -> &'static str {
        if self.is_chain {
            "多跳链"
        } else {
            self.hops.first().map(|h| h.kind).unwrap_or("—")
        }
    }
}

fn sample_rows() -> Vec<RefRow> {
    vec![
        RefRow {
            id: 1,
            title: "生产跳板机".into(),
            is_chain: false,
            hops: vec![HopLine {
                kind: "SSH",
                target: "deploy@10.0.0.5:22".into(),
                auth: "私钥 · prod-key".into(),
            }],
            enabled: true,
            expanded: false,
            node_test: TestState::Passed,
        },
        RefRow {
            id: 2,
            title: "办公网代理链".into(),
            is_chain: true,
            hops: vec![
                HopLine {
                    kind: "SSH",
                    target: "ops@10.0.0.9:22".into(),
                    auth: "密码（已保存）".into(),
                },
                HopLine {
                    kind: "SOCKS",
                    target: "127.0.0.1:1080".into(),
                    auth: "无认证".into(),
                },
                HopLine {
                    kind: "HTTP",
                    target: "10.1.1.1:8080".into(),
                    auth: "basic · ops".into(),
                },
            ],
            enabled: true,
            expanded: true,
            node_test: TestState::Untested,
        },
        RefRow {
            id: 3,
            title: "本机代理".into(),
            is_chain: false,
            hops: vec![HopLine {
                kind: "SOCKS",
                target: "127.0.0.1:7890".into(),
                auth: "无认证".into(),
            }],
            enabled: false,
            expanded: false,
            node_test: TestState::Passed,
        },
    ]
}

/// 已保存档案（引用弹窗的候选）。
struct Archive {
    title: &'static str,
    is_chain: bool,
    summary: &'static str,
    hops: Vec<HopLine>,
}

fn saved_archives() -> Vec<Archive> {
    vec![
        Archive {
            title: "测试环境跳板",
            is_chain: false,
            summary: "SSH · qa@10.0.0.7:22 · 公钥",
            hops: vec![HopLine {
                kind: "SSH",
                target: "qa@10.0.0.7:22".into(),
                auth: "私钥 · qa-key".into(),
            }],
        },
        Archive {
            title: "公司出口代理",
            is_chain: false,
            summary: "HTTP · 10.1.1.1:8080 · basic",
            hops: vec![HopLine {
                kind: "HTTP",
                target: "10.1.1.1:8080".into(),
                auth: "basic · ops".into(),
            }],
        },
        Archive {
            title: "双跳审计链",
            is_chain: true,
            summary: "多跳链 · 2 跳（SSH → SOCKS）",
            hops: vec![
                HopLine {
                    kind: "SSH",
                    target: "audit@10.0.0.9:22".into(),
                    auth: "密码（已保存）".into(),
                },
                HopLine {
                    kind: "SOCKS",
                    target: "127.0.0.1:1080".into(),
                    auth: "无认证".into(),
                },
            ],
        },
    ]
}

/// 弹窗里的输入框集合（持久实体：`open_dialog` 的 builder 会重建，实体必须在开窗前创建）。
struct Fields {
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    key_path: Entity<InputState>,
    passphrase: Entity<InputState>,
    agent_sock: Entity<InputState>,
    local_host: Entity<InputState>,
    local_port: Entity<InputState>,
    remote_host: Entity<InputState>,
    remote_port: Entity<InputState>,
    keepalive: Entity<InputState>,
    timeout: Entity<InputState>,
    proxy_user: Entity<InputState>,
    proxy_pass: Entity<InputState>,
    search: Entity<InputState>,
}

// ───────────────────────────── 视图 ─────────────────────────────

struct NetNodesPrototype {
    rows: Vec<RefRow>,
    next_id: u32,
    tls: bool,
    /// 整链测试结论：按顺序把所有启用行串起来跑一遍，验的是「这条连接最终能不能通」。
    chain_test: TestState,
    // 新增弹窗的草稿状态（弹窗重建时从实体读，不放在闭包里）
    draft_kind: AddKind,
    draft_auth: AuthMode,
    draft_test: TestState,
    draft_keep_password: bool,
    draft_skip_hostkey: bool,
    // 引用弹窗的选中项
    pick_title: Option<&'static str>,
    fields: Fields,
}

fn make_input(
    window: &mut Window,
    cx: &mut App,
    placeholder: &'static str,
    value: &'static str,
) -> Entity<InputState> {
    cx.new(move |cx| {
        let mut state = InputState::new(window, cx);
        state.set_placeholder(placeholder, window, cx);
        if !value.is_empty() {
            state.set_value(value, window, cx);
        }
        state
    })
}

impl NetNodesPrototype {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = Fields {
            name: make_input(window, cx, "例如 生产跳板机", ""),
            host: make_input(window, cx, "IP 或域名", "10.0.0.6"),
            port: make_input(window, cx, "22", "22"),
            user: make_input(window, cx, "登录用户", "deploy"),
            password: make_input(window, cx, "SSH 密码", ""),
            key_path: make_input(window, cx, "私钥文件路径", "~/.ssh/id_ed25519"),
            passphrase: make_input(window, cx, "私钥口令（可选）", ""),
            agent_sock: make_input(window, cx, "Agent socket 路径", ""),
            local_host: make_input(window, cx, "默认 127.0.0.1", ""),
            local_port: make_input(window, cx, "0 = 自动分配", "0"),
            remote_host: make_input(window, cx, "数据库主机", "10.0.0.20"),
            remote_port: make_input(window, cx, "5432", "5432"),
            keepalive: make_input(window, cx, "秒，0 = 不保活", "0"),
            timeout: make_input(window, cx, "秒", "30"),
            proxy_user: make_input(window, cx, "代理用户名", ""),
            proxy_pass: make_input(window, cx, "代理密码", ""),
            search: make_input(window, cx, "搜索名称…", ""),
        };

        Self {
            rows: sample_rows(),
            next_id: 4,
            tls: true,
            chain_test: TestState::Untested,
            draft_kind: AddKind::Ssh,
            draft_auth: AuthMode::Key,
            draft_test: TestState::Untested,
            draft_keep_password: false,
            draft_skip_hostkey: false,
            pick_title: None,
            fields,
        }
    }

    fn move_row(&mut self, id: u32, delta: isize) {
        let Some(ix) = self.rows.iter().position(|r| r.id == id) else {
            return;
        };
        let target = ix as isize + delta;
        if target < 0 || target as usize >= self.rows.len() {
            return;
        }
        self.rows.swap(ix, target as usize);
    }

    fn enabled_rows(&self) -> Vec<&RefRow> {
        self.rows.iter().filter(|r| r.enabled).collect()
    }

    fn route_summary(&self) -> String {
        let hops: Vec<&str> = self
            .enabled_rows()
            .iter()
            .flat_map(|r| r.hops.iter())
            .map(|h| h.kind)
            .collect();
        if hops.is_empty() {
            "直连：本机客户端 → 目标数据库".to_string()
        } else {
            format!("经 {} 跳：{}", hops.len(), hops.join(" → "))
        }
    }

    fn push_ref(&mut self, archive: &Archive) {
        let id = self.next_id;
        self.next_id += 1;
        self.rows.push(RefRow {
            id,
            title: archive.title.to_string(),
            is_chain: archive.is_chain,
            hops: archive.hops.clone(),
            enabled: true,
            expanded: false,
            // 档案是别人存好的，不代表这条连接上验过；接入后要自己测。
            node_test: TestState::Untested,
        });
        // 路线一改，整链结论就作废。
        self.chain_test = TestState::Untested;
    }

    /// 把弹窗里的草稿提交成一条新的档案引用（保存成功后才进节点列表）。
    fn commit_draft(&mut self, app: &mut App) {
        let title = {
            let t = self.fields.name.read(app).value().trim().to_string();
            if t.is_empty() {
                "刚保存的节点（原型）".to_string()
            } else {
                t
            }
        };
        let host = self.fields.host.read(app).value().trim().to_string();
        let port = self.fields.port.read(app).value().trim().to_string();
        let target = format!("{host}:{port}");
        let auth = match (self.draft_kind, self.draft_auth) {
            (AddKind::Ssh, AuthMode::Password) => "密码（未保存）".to_string(),
            (AddKind::Ssh, AuthMode::Key) => "私钥".to_string(),
            (AddKind::Ssh, AuthMode::Agent) => "Agent".to_string(),
            _ => "无认证".to_string(),
        };
        let kind = match self.draft_kind {
            AddKind::Ssh => "SSH",
            AddKind::Http => "HTTP",
            AddKind::Socks => "SOCKS",
            AddKind::Chain => "多跳链",
        };
        let id = self.next_id;
        self.next_id += 1;
        self.rows.push(RefRow {
            id,
            title,
            is_chain: self.draft_kind == AddKind::Chain,
            hops: vec![HopLine { kind, target, auth }],
            enabled: true,
            expanded: false,
            // 保存前的「测试连接」验的就是这一跳，结论带进列表。
            node_test: self.draft_test,
        });
        self.chain_test = TestState::Untested;
    }
}

// ───────────────────────────── 表单原语 ─────────────────────────────

fn frow(theme: &Theme, label: &'static str, control: impl IntoElement) -> Field {
    let muted = theme.colors.muted_foreground;
    Field::new()
        .items_center()
        .label_fn(move |_, _| div().text_xs().text_color(muted).child(label))
        .child(control)
}

fn form_base(theme: &Theme) -> Form {
    Form::horizontal()
        .with_size(Size::Small)
        .label_width(theme.font_size * 6.5)
        .columns(1)
}

fn group_title(text: &'static str) -> Div {
    div().text_xs().font_weight(FontWeight::MEDIUM).child(text)
}

// ───────────────────────────── 新增弹窗 ─────────────────────────────

fn add_dialog(
    view: Entity<NetNodesPrototype>,
    dialog: Dialog,
    _window: &mut Window,
    cx: &mut App,
) -> Dialog {
    let v = view.read(cx);
    let theme = cx.theme().clone();
    let kind = v.draft_kind;
    let auth = v.draft_auth;
    let test = v.draft_test;

    // 类型分段控件
    let kind_bar = TabBar::new("draft-kind")
        .segmented()
        .with_size(Size::Small)
        .flex_shrink_0()
        .selected_index(kind.index())
        .children(AddKind::ALL.iter().map(|k| Tab::new().label(k.label())))
        .on_click({
            let view = view.clone();
            move |ix, _w, app| {
                let k = AddKind::from_index(*ix);
                view.update(app, |v, _| {
                    v.draft_kind = k;
                    // 换类型等于换配置：测试结论作废。
                    v.draft_test = TestState::Untested;
                });
                app.refresh_windows();
            }
        });

    let mut body = div().v_flex().gap_3().w_full().child(kind_bar);

    // ── SSH：连接 / 认证 / 隧道转发 ──
    if kind.is_ssh() {
        let conn = form_base(&theme)
            .child(frow(
                &theme,
                "主机 / 端口",
                div()
                    .h_flex()
                    .gap_2()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(Input::new(&v.fields.host)))
                    .child(
                        div()
                            .w(rems(5.))
                            .flex_shrink_0()
                            .child(Input::new(&v.fields.port)),
                    ),
            ))
            .child(frow(&theme, "用户名", Input::new(&v.fields.user)));
        body = body.child(
            GroupBox::new()
                .id("grp-conn")
                .title(group_title("连接"))
                .child(conn),
        );

        let auth_bar = TabBar::new("draft-auth")
            .segmented()
            .with_size(Size::Small)
            .flex_shrink_0()
            .selected_index(auth.index())
            .children(AuthMode::ALL.iter().map(|a| Tab::new().label(a.label())))
            .on_click({
                let view = view.clone();
                move |ix, _w, app| {
                    let a = AuthMode::from_index(*ix);
                    view.update(app, |v, _| {
                        v.draft_auth = a;
                        v.draft_test = TestState::Untested;
                    });
                    app.refresh_windows();
                }
            });

        let mut auth_form =
            form_base(&theme).child(Field::new().label_indent(false).child(auth_bar));
        match auth {
            AuthMode::Password => {
                auth_form = auth_form.child(frow(
                    &theme,
                    "密码",
                    div()
                        .h_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&v.fields.password)),
                        )
                        .child(
                            Checkbox::new("draft-save-pass")
                                .checked(v.draft_keep_password)
                                .label("保存密码")
                                .on_click({
                                    let view = view.clone();
                                    move |checked: &bool, _, app| {
                                        let want = *checked;
                                        view.update(app, |v, _| v.draft_keep_password = want);
                                        app.refresh_windows();
                                    }
                                }),
                        ),
                ));
            }
            AuthMode::Key => {
                auth_form = auth_form
                    .child(frow(
                        &theme,
                        "私钥",
                        div()
                            .h_flex()
                            .gap_2()
                            .w_full()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&v.fields.key_path)),
                            )
                            .child(
                                Button::new("draft-key-browse")
                                    .secondary()
                                    .xsmall()
                                    .label("浏览"),
                            ),
                    ))
                    .child(frow(&theme, "口令", Input::new(&v.fields.passphrase)));
            }
            AuthMode::Agent => {
                auth_form = auth_form.child(frow(
                    &theme,
                    "Agent socket",
                    div()
                        .h_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&v.fields.agent_sock)),
                        )
                        .child(
                            Button::new("draft-agent-browse")
                                .secondary()
                                .xsmall()
                                .label("浏览"),
                        ),
                ));
            }
        }
        body = body.child(
            GroupBox::new()
                .id("grp-auth")
                .title(group_title("认证"))
                .child(auth_form),
        );

        let tunnel = form_base(&theme)
            .child(frow(
                &theme,
                "本地主机 / 端口",
                div()
                    .h_flex()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&v.fields.local_host)),
                    )
                    .child(
                        div()
                            .w(rems(5.))
                            .flex_shrink_0()
                            .child(Input::new(&v.fields.local_port)),
                    ),
            ))
            .child(frow(
                &theme,
                "远程主机 / 端口",
                div()
                    .h_flex()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&v.fields.remote_host)),
                    )
                    .child(
                        div()
                            .w(rems(5.))
                            .flex_shrink_0()
                            .child(Input::new(&v.fields.remote_port)),
                    ),
            ))
            .child(frow(
                &theme,
                "保活 / 超时（秒）",
                div()
                    .h_flex()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .w(rems(5.))
                            .flex_shrink_0()
                            .child(Input::new(&v.fields.keepalive)),
                    )
                    .child(
                        div()
                            .w(rems(5.))
                            .flex_shrink_0()
                            .child(Input::new(&v.fields.timeout)),
                    ),
            ))
            .child(
                Field::new().label_indent(true).child(
                    Checkbox::new("draft-skip-hostkey")
                        .checked(v.draft_skip_hostkey)
                        .label("跳过主机指纹校验（内网退路；默认 TOFU）")
                        .on_click({
                            let view = view.clone();
                            move |checked: &bool, _, app| {
                                let want = *checked;
                                view.update(app, |v, _| v.draft_skip_hostkey = want);
                                app.refresh_windows();
                            }
                        }),
                ),
            );
        body = body.child(
            GroupBox::new()
                .id("grp-tunnel")
                .title(group_title("隧道转发"))
                .child(tunnel),
        );
    }

    // ── 代理类：连接 / 认证 / 超时 ──
    if kind.is_proxy() {
        let proxy = form_base(&theme)
            .child(frow(
                &theme,
                "主机 / 端口",
                div()
                    .h_flex()
                    .gap_2()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(Input::new(&v.fields.host)))
                    .child(
                        div()
                            .w(rems(5.))
                            .flex_shrink_0()
                            .child(Input::new(&v.fields.port)),
                    ),
            ))
            .child(frow(&theme, "用户名", Input::new(&v.fields.proxy_user)))
            .child(frow(&theme, "密码", Input::new(&v.fields.proxy_pass)))
            .child(frow(
                &theme,
                "超时（秒）",
                div().w(rems(5.)).child(Input::new(&v.fields.timeout)),
            ));
        body = body.child(
            GroupBox::new()
                .id("grp-proxy")
                .title(group_title(if kind == AddKind::Http {
                    "HTTP 代理"
                } else {
                    "SOCKS 代理"
                }))
                .child(proxy),
        );
    }

    // ── 代理链：链内跳（按顺序执行） ──
    if kind == AddKind::Chain {
        let mut chain = div().v_flex().gap_1().w_full();
        for (ix, hop) in [("SSH", "10.0.0.9:22"), ("SOCKS", "127.0.0.1:1080")]
            .iter()
            .enumerate()
        {
            chain = chain.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .w(rems(1.5))
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child((ix + 1).to_string()),
                    )
                    .child(
                        div()
                            .px_1()
                            .flex_shrink_0()
                            .rounded(theme.radius)
                            .bg(theme.colors.muted)
                            .text_xs()
                            .child(hop.0),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .child(hop.1),
                    )
                    .child(
                        Button::new(format!("chain-del-{ix}"))
                            .ghost()
                            .xsmall()
                            .label("移除"),
                    ),
            );
        }
        chain = chain.child(
            Button::new("chain-add-hop")
                .secondary()
                .xsmall()
                .label("＋ 添加一跳"),
        );
        body = body.child(
            GroupBox::new()
                .id("grp-chain")
                .title(group_title("链内跳（按顺序执行）· 你新建的链，可增删跳"))
                .child(chain),
        );
    }

    // ── 测试区：必须测通才能保存 ──
    let test_line = match test {
        TestState::Untested => div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child("未测试：必须测试通过才能保存并接入"),
        TestState::Passed => div()
            .text_xs()
            .text_color(theme.colors.success)
            .child("✔ 隧道建立成功：SSH 握手 12 ms（原型：模拟结果，未真拨号）"),
        TestState::Failed => div()
            .text_xs()
            .text_color(theme.colors.danger)
            .child("✘ 连接失败：host 10.0.0.6 port 22 timeout（原型：模拟结果）"),
    };

    body = body
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .w_full()
                .child(
                    Button::new("draft-test")
                        .with_size(Size::XSmall)
                        .label("测试连接")
                        .on_click({
                            let view = view.clone();
                            move |_, _, app| {
                                view.update(app, |v, _| v.draft_test = TestState::Passed);
                                app.refresh_windows();
                            }
                        }),
                )
                .child(
                    Button::new("draft-test-fail")
                        .secondary()
                        .with_size(Size::XSmall)
                        .label("模拟失败")
                        .on_click({
                            let view = view.clone();
                            move |_, _, app| {
                                view.update(app, |v, _| v.draft_test = TestState::Failed);
                                app.refresh_windows();
                            }
                        }),
                )
                .child(test_line),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("测试按整条链一条隧道跑（不是逐跳各测各的）：逐跳可达 ≠ 整链能通。"),
        );

    let save_enabled = test == TestState::Passed;

    dialog
        .title("新增节点")
        .w(px(680.))
        .close_button(true)
        .child(
            div()
                .v_flex()
                .gap_3()
                .w_full()
                .max_h(rems(34.))
                .overflow_y_scrollbar()
                .child(body),
        )
        .footer(
            DialogFooter::new()
                .child(
                    Button::new("draft-cancel")
                        .label("取消")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("draft-save")
                        .label("保存并接入")
                        .disabled(!save_enabled)
                        .on_click({
                            let view = view.clone();
                            move |_, window, cx| {
                                view.update(cx, |v, cx| v.commit_draft(cx));
                                window.close_dialog(cx);
                                cx.refresh_windows();
                            }
                        }),
                ),
        )
}

// ───────────────────────────── 引用弹窗 ─────────────────────────────

fn ref_dialog(
    view: Entity<NetNodesPrototype>,
    dialog: Dialog,
    _window: &mut Window,
    cx: &mut App,
) -> Dialog {
    let v = view.read(cx);
    let theme = cx.theme().clone();
    let picked = v.pick_title;

    let keyword = v.fields.search.read(cx).value().trim().to_lowercase();
    let mut list = div().v_flex().gap_1().w_full();
    let mut list_count = 0usize;
    for archive in saved_archives() {
        if !keyword.is_empty() && !archive.title.to_lowercase().contains(&keyword) {
            continue;
        }
        list_count += 1;
        let title = archive.title;
        let selected = picked == Some(title);
        list = list.child(
            Button::new(format!("pick-{title}"))
                .ghost()
                .w_full()
                .with_size(Size::Small)
                .toggled(selected)
                .label(format!(
                    "{}    {}    {}",
                    title,
                    if archive.is_chain {
                        "多跳链"
                    } else {
                        "单跳"
                    },
                    archive.summary
                ))
                .on_click({
                    let view = view.clone();
                    move |_, _, app| {
                        view.update(app, |v, _| v.pick_title = Some(title));
                        app.refresh_windows();
                    }
                }),
        );
    }
    if list_count == 0 {
        list = list.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("没有匹配的已保存档案。"),
        );
    }

    let body = div()
        .v_flex()
        .gap_3()
        .w_full()
        .child(
            div()
                .h_flex()
                .gap_2()
                .w_full()
                .child(Input::new(&v.fields.search))
                .child(
                    Button::new("pick-new")
                        .secondary()
                        .xsmall()
                        .label("＋ 新建档案"),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("引用已保存档案（含只含一个节点的代理链）；同一条档案可被多条连接引用。"),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("档案里的跳是别人存的，这里不能增删；要改去配置中心编辑那条档案。"),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .max_h(rems(20.))
                .overflow_y_scrollbar()
                .child(list),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("选一条接入末尾；行内开关是连接级，不影响其它引用这条档案的连接。"),
        );

    dialog.title("引用已有节点").w(px(640.)).child(body).footer(
        DialogFooter::new()
            .child(
                Button::new("pick-cancel")
                    .label("取消")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("pick-add")
                    .label("接入")
                    .disabled(picked.is_none())
                    .on_click({
                        let view = view.clone();
                        move |_, window, cx| {
                            let t = view.read(cx).pick_title;
                            if let Some(title) = t {
                                view.update(cx, |v, _| {
                                    if let Some(a) =
                                        saved_archives().into_iter().find(|a| a.title == title)
                                    {
                                        v.push_ref(&a);
                                    }
                                    v.pick_title = None;
                                });
                            }
                            window.close_dialog(cx);
                            cx.refresh_windows();
                        }
                    }),
            ),
    )
}

// ───────────────────────────── 渲染 ─────────────────────────────

impl Render for NetNodesPrototype {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let this = cx.entity();

        let section_header = |title: &'static str, caption: &'static str| -> Div {
            div()
                .v_flex()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.colors.foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(caption),
                )
        };
        let card = || {
            div()
                .v_flex()
                .gap_3()
                .p_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.popover)
        };

        // ---- 出口路径（派生视图） ----
        let chip = |title: String, detail: Option<String>, accent: bool| -> Div {
            div()
                .flex_shrink_0()
                .v_flex()
                .gap_0p5()
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .border_1()
                .border_color(if accent {
                    theme.colors.primary
                } else {
                    theme.colors.border
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(if accent {
                            theme.colors.primary
                        } else {
                            theme.colors.foreground
                        })
                        .child(title),
                )
                .when_some(detail, |d, text| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(text),
                    )
                })
        };
        let arrow = || {
            div()
                .flex_shrink_0()
                .px_1()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("→")
        };

        let mut route = div()
            .h_flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .w_full()
            .child(chip("本机客户端".into(), None, false));
        for row in self.enabled_rows() {
            for hop in &row.hops {
                route = route.child(arrow()).child(chip(
                    hop.kind.to_string(),
                    Some(hop.target.clone()),
                    false,
                ));
            }
        }
        route = route.child(arrow()).child(chip(
            "目标数据库".into(),
            self.tls.then(|| "TLS 已启用".to_string()),
            true,
        ));

        let disabled_count = self.rows.iter().filter(|r| !r.enabled).count();
        let enabled_count = self.rows.iter().filter(|r| r.enabled).count();

        let mut path_body = div()
            .v_flex()
            .gap(rems(0.5))
            .w_full()
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(self.route_summary()),
            )
            .child(route);
        if disabled_count > 0 {
            path_body = path_body.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(format!(
                        "{disabled_count} 行已停用：档案不动，只是这条连接不走它（连接级开关）"
                    )),
            );
        }
        path_body = path_body.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(format!(
                    "路线由 {} 条启用引用按顺序派生（共 {} 行），改引用即改路线；此处只读",
                    enabled_count,
                    self.rows.len()
                )),
        );

        // 整链测试：把启用行按顺序串成一条隧道跑一遍 —— 验「这条连接最终能不能通」。
        // 与节点展开里的单跳测试是两件事：单跳通 ≠ 整链通（中间那跳可能连不上上游）。
        let chain_line = match self.chain_test {
            TestState::Untested => div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("整链未测"),
            TestState::Passed => div()
                .text_xs()
                .text_color(theme.colors.success)
                .child("✔ 整链通：端到端 186 ms（原型：模拟结果，未真拨号）"),
            TestState::Failed => div()
                .text_xs()
                .text_color(theme.colors.danger)
                .child("✘ 整链不通：第 2 跳（办公网代理链 · SOCKS）握手失败（原型：模拟结果）"),
        };
        path_body = path_body
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .mt_1()
                    .child(
                        Button::new("chain-test")
                            .with_size(Size::XSmall)
                            .label("整链测试")
                            .tooltip("按节点顺序把启用的行串成一条隧道跑一遍")
                            .on_click({
                                let this = this.clone();
                                move |_, _, app| {
                                    this.update(app, |v, cx| {
                                        v.chain_test = TestState::Passed;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(
                        Button::new("chain-test-fail")
                            .secondary()
                            .with_size(Size::XSmall)
                            .label("模拟失败")
                            .on_click({
                                let this = this.clone();
                                move |_, _, app| {
                                    this.update(app, |v, cx| {
                                        v.chain_test = TestState::Failed;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(chain_line),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(
                        "整链测试验「这条连接最终通不通」；节点展开里的测试只验那一跳本身，两者都保留。",
                    ),
            );

        // ---- 节点块头：标题 + 两个入口（工具条，不在列表末尾） ----
        let node_tools = Toolbar::new("net-nodes-tools")
            .with_size(Size::XSmall)
            .child(Button::new("node-add").label("＋ 新增节点").on_click({
                let this = this.clone();
                move |_, window, cx| {
                    this.update(cx, |v, _| {
                        v.draft_kind = AddKind::Ssh;
                        v.draft_auth = AuthMode::Key;
                        v.draft_test = TestState::Untested;
                    });
                    let v = this.clone();
                    window.open_dialog(cx, move |dialog, window, cx| {
                        add_dialog(v.clone(), dialog, window, cx)
                    });
                    cx.refresh_windows();
                }
            }))
            .child(Button::new("node-ref").label("＋ 引用已有节点").on_click({
                let this = this.clone();
                move |_, window, cx| {
                    this.update(cx, |v, _| v.pick_title = None);
                    let v = this.clone();
                    window.open_dialog(cx, move |dialog, window, cx| {
                        ref_dialog(v.clone(), dialog, window, cx)
                    });
                    cx.refresh_windows();
                }
            }));

        let node_header = div()
            .h_flex()
            .items_start()
            .gap_3()
            .w_full()
            .child(div().flex_1().min_w_0().child(section_header(
                "节点",
                "一行 = 一跳；行是「对已保存档案的引用」，新增 / 引用都在右上入口走弹窗",
            )))
            .child(node_tools);

        // ---- 节点列表 ----
        let mut rows_ui = div().v_flex().gap_2().w_full();
        let total = self.rows.len();

        for (ix, row) in self.rows.iter().enumerate() {
            let id = row.id;

            let mut actions = div().h_flex().items_center().gap_1().child(
                Button::new(format!("row-up-{id}"))
                    .ghost()
                    .with_size(Size::XSmall)
                    .label("↑")
                    .tooltip("上移一位")
                    .disabled(ix == 0)
                    .on_click({
                        let this = this.clone();
                        move |_, _, app| {
                            this.update(app, |view, cx| {
                                view.move_row(id, -1);
                                cx.notify();
                            });
                        }
                    }),
            );
            actions = actions
                .child(
                    Button::new(format!("row-down-{id}"))
                        .ghost()
                        .with_size(Size::XSmall)
                        .label("↓")
                        .disabled(ix + 1 >= total)
                        .on_click({
                            let this = this.clone();
                            move |_, _, app| {
                                this.update(app, |view, cx| {
                                    view.move_row(id, 1);
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(
                    Button::new(format!("row-swap-{id}"))
                        .ghost()
                        .with_size(Size::XSmall)
                        .label("更换")
                        .tooltip("换成另一条已保存档案")
                        .on_click({
                            let this = this.clone();
                            move |_, window, cx| {
                                this.update(cx, |v, _| v.pick_title = None);
                                let v = this.clone();
                                window.open_dialog(cx, move |dialog, window, cx| {
                                    ref_dialog(v.clone(), dialog, window, cx)
                                });
                                cx.refresh_windows();
                            }
                        }),
                )
                .child(
                    Button::new(format!("row-del-{id}"))
                        .ghost()
                        .with_size(Size::XSmall)
                        .label("移除")
                        .tooltip("从这条连接移除引用（不删档案）")
                        .on_click({
                            let this = this.clone();
                            move |_, _, app| {
                                this.update(app, |view, cx| {
                                    view.rows.retain(|r| r.id != id);
                                    cx.notify();
                                });
                            }
                        }),
                );

            // 单跳行没有子行可展开；只有多跳链组行才有折叠。
            if row.is_chain {
                actions = actions.child(
                    Button::new(format!("row-fold-{id}"))
                        .ghost()
                        .with_size(Size::XSmall)
                        .label(if row.expanded { "收起" } else { "展开" })
                        .on_click({
                            let this = this.clone();
                            move |_, _, app| {
                                this.update(app, |view, cx| {
                                    if let Some(r) = view.rows.iter_mut().find(|r| r.id == id) {
                                        r.expanded = !r.expanded;
                                    }
                                    cx.notify();
                                });
                            }
                        }),
                );
            }

            let hop_summary = if row.is_chain {
                let kinds: Vec<&str> = row.hops.iter().map(|h| h.kind).collect();
                format!("{} 跳 · {}", row.hops.len(), kinds.join(" → "))
            } else {
                row.hops
                    .first()
                    .map(|h| h.target.clone())
                    .unwrap_or_default()
            };

            let mut head = div()
                .h_flex()
                .items_center()
                .gap_2()
                .w_full()
                .child(
                    div()
                        .flex_shrink_0()
                        .w(rems(1.5))
                        .h(rems(1.5))
                        .rounded(theme.radius)
                        .bg(theme.colors.muted)
                        .text_xs()
                        .text_color(theme.colors.foreground)
                        .text_center()
                        .child((ix + 1).to_string()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px_1()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.colors.border)
                        .text_xs()
                        .text_color(theme.colors.foreground)
                        .child(row.kind_chip()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(rems(9.))
                        .text_ellipsis()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(row.title.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .text_ellipsis()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(hop_summary),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child("连接级"),
                )
                .child(
                    Switch::new(format!("row-on-{id}"))
                        .checked(row.enabled)
                        .with_size(Size::Small)
                        .accessibility_label(if row.enabled {
                            "停用这一行"
                        } else {
                            "启用这一行"
                        })
                        .on_change({
                            let this = this.clone();
                            move |checked: &bool, _, app| {
                                let want = *checked;
                                this.update(app, |view, cx| {
                                    if let Some(r) = view.rows.iter_mut().find(|r| r.id == id) {
                                        r.enabled = want;
                                    }
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(actions);

            if !row.enabled {
                head = head.opacity(0.55);
            }

            let mut body = div()
                .v_flex()
                .gap_2()
                .w_full()
                .p_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.background)
                .child(head);

            if row.expanded {
                let mut hops_ui = div().v_flex().gap_1().w_full().pl(rems(3.5));
                for (hi, hop) in row.hops.iter().enumerate() {
                    hops_ui = hops_ui.child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(rems(2.5))
                                    .text_xs()
                                    .text_color(theme.colors.muted_foreground)
                                    .child(format!("{}.{}", ix + 1, hi + 1)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1()
                                    .rounded(theme.radius)
                                    .bg(theme.colors.muted)
                                    .text_xs()
                                    .child(hop.kind),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(rems(0.))
                                    .text_ellipsis()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .child(hop.target.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(theme.colors.info)
                                    .child(hop.auth.clone()),
                            ),
                    );
                }
                // 节点级测试：只验这一行自己的跳（不是整条链）。
                let node_test_line = match row.node_test {
                    TestState::Untested => div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child("本节点未测"),
                    TestState::Passed => div()
                        .text_xs()
                        .text_color(theme.colors.success)
                        .child("✔ 本节点通（原型：模拟结果）"),
                    TestState::Failed => div()
                        .text_xs()
                        .text_color(theme.colors.danger)
                        .child("✘ 本节点不通：握手超时（原型：模拟结果）"),
                };

                body = body
                    .child(hops_ui)
                    .child(
                        div()
                            .pl(rems(3.5))
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .child(
                                Button::new(format!("row-test-{id}"))
                                    .secondary()
                                    .with_size(Size::XSmall)
                                    .label("测试此节点")
                                    .tooltip("只测这一行自己的跳能不能通")
                                    .on_click({
                                        let this = this.clone();
                                        move |_, _, app| {
                                            this.update(app, |view, cx| {
                                                if let Some(r) =
                                                    view.rows.iter_mut().find(|r| r.id == id)
                                                {
                                                    r.node_test = TestState::Passed;
                                                }
                                                // 单跳一变，整链结论作废。
                                                view.chain_test = TestState::Untested;
                                                cx.notify();
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Button::new(format!("row-test-fail-{id}"))
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .label("模拟失败")
                                    .on_click({
                                        let this = this.clone();
                                        move |_, _, app| {
                                            this.update(app, |view, cx| {
                                                if let Some(r) =
                                                    view.rows.iter_mut().find(|r| r.id == id)
                                                {
                                                    r.node_test = TestState::Failed;
                                                }
                                                view.chain_test = TestState::Untested;
                                                cx.notify();
                                            });
                                        }
                                    }),
                            )
                            .child(node_test_line),
                    )
                    .child(
                        div()
                            .pl(rems(3.5))
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child("来自档案，只读；要改连接信息进配置中心编辑那条档案"),
                    );
            }

            rows_ui = rows_ui.child(body);
        }

        // TLS 跳：不改路由，固定在末尾。
        rows_ui = rows_ui.child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .w_full()
                .p_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.background)
                .child(
                    div()
                        .flex_shrink_0()
                        .w(rems(1.5))
                        .h(rems(1.5))
                        .rounded(theme.radius)
                        .bg(theme.colors.muted)
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .text_center()
                        .child("—"),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px_1()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.colors.border)
                        .text_xs()
                        .child("TLS"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child("端点加密（不改路由）· 固定在末尾 · 连接级"),
                )
                .child(
                    Switch::new("row-on-tls")
                        .checked(self.tls)
                        .with_size(Size::Small)
                        .on_change({
                            let this = this.clone();
                            move |checked: &bool, _, app| {
                                let want = *checked;
                                this.update(app, |view, cx| {
                                    view.tls = want;
                                    cx.notify();
                                });
                            }
                        }),
                ),
        );

        div()
            .v_flex()
            .gap_4()
            .w_full()
            .p_4()
            .bg(theme.colors.background)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.colors.warning)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.warning)
                            .child(
                                "原型稿 v3（引用式 + 弹窗）：入口 / 排序 / 开关 / 测试流程是真交互；字段与测试结果是示意",
                            ),
                    ),
            )
            .child(
                card()
                    .child(section_header("出口路径", "派生视图 · 只读"))
                    .child(path_body),
            )
            .child(card().child(node_header).child(rows_ui))
    }
}

// ───────────────────────────── 启动 ─────────────────────────────

fn main() {
    let stack_mb = std::env::var("RDS_UI_STACK_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb >= 16)
        .unwrap_or(64);
    let handle = std::thread::Builder::new()
        .name("rds-net-nodes-preview".to_string())
        .stack_size(stack_mb * 1024 * 1024)
        .spawn(run_preview)
        .expect("failed to spawn preview main thread");
    if let Err(e) = handle.join() {
        eprintln!("[net-nodes] 主线程异常退出: {e:?}");
        std::process::exit(1);
    }
}

fn run_preview() {
    let _ = paths::install_process_temp_dir();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            shared::i18n::set_locale(shared::i18n::Locale::Zh);
            gpui_kit::component::set_locale(shared::i18n::Locale::Zh.component_code());

            let mut options = TitleBar::window_options();
            options.window_bounds = Some(WindowBounds::Windowed(Bounds {
                origin: point(px(80.), px(48.)),
                size: size(px(1120.), px(980.)),
            }));
            if let Some(titlebar) = options.titlebar.as_mut() {
                titlebar.title = Some("RdataStation · 网络 Tab 节点编排（原型 v3 · 弹窗）".into());
            }
            // 0.13：`open_window` 返回 `Task<Result<WindowHandle>>`，原型窗不持句柄，
            // detach 即可；失败记日志（原先 `expect` 会 panic）。
            let opened = cx.open_window(options, |window, cx| {
                let view = cx.new(|cx| NetNodesPrototype::new(window, cx));
                // 截图辅助：无鼠标注入时也能把弹窗摆出来评审（不影响正常交互路径）。
                match std::env::var("RDS_PROTO_DIALOG")
                    .unwrap_or_default()
                    .as_str()
                {
                    "add" => {
                        let v = view.clone();
                        window.open_dialog(cx, move |dialog, window, cx| {
                            add_dialog(v.clone(), dialog, window, cx)
                        });
                    }
                    "add-passed" => {
                        view.update(cx, |v, _| v.draft_test = TestState::Passed);
                        let v = view.clone();
                        window.open_dialog(cx, move |dialog, window, cx| {
                            add_dialog(v.clone(), dialog, window, cx)
                        });
                    }
                    "ref" => {
                        let v = view.clone();
                        window.open_dialog(cx, move |dialog, window, cx| {
                            ref_dialog(v.clone(), dialog, window, cx)
                        });
                    }
                    _ => {}
                }
                let host = cx.new(|_cx| RootHost { view });
                cx.new(|cx| Root::new(host, window, cx))
            });
            cx.spawn(async move |_cx| {
                if let Err(err) = opened.await {
                    eprintln!("[preview] 原型窗口创建失败: {err}");
                }
            })
            .detach();
        });
}

struct RootHost {
    view: Entity<NetNodesPrototype>,
}

impl Render for RootHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .child(
                TitleBar::new().child(
                    div()
                        .flex_1()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.colors.foreground)
                        .child("网络 Tab · 节点编排（原型 v3 · 弹窗）"),
                ),
            )
            .child(self.view.clone())
    }
}
