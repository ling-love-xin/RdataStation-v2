//! DuckDB secrets manager 实测（离线，不连真库）
//!
//! 回答两个问题：
//!
//! 1. 本地这套 DLL 认不认 `CREATE SECRET ... IN connection`（文档称 2.0 新增的连接作用域），
//!    它是不是真的"按连接隔离"，三种存储各自的 `storage` 值是什么，持久化到底落不落明文；
//! 2. `postgres` / `mysql` 扫描器 `ATTACH` 时会不会**从 Secret 取口令**——用本地假服务端
//!    在认证阶段截获客户端发来的口令（postgres 明文口令 / mysql 固定盐下的 20 字节响应），
//!    与"In URL 里直接给口令"的对照组比对。
//!
//! 全程隔离：`secret_directory` 指向临时目录，不碰 `~/.duckdb`，也不写产品目录。
//!
//! ```text
//! cargo test -p rds-connection --test duckdb_secret_probe -- --nocapture --test-threads=1
//! ```

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use duckdb::types::ValueRef;

/// Secret 里的口令（故意与内联口令区分，便于分辨来源）
const PW_SECRET: &str = "Zr7Qx-probe-2026";
/// 持久化探针用的口令（要在落盘字节里找它）
const PW_PERSIST: &str = "Persist-probe-2026";
/// 探针用户名
const PG_USER: &str = "probe_user";

/// 临时目录（每次运行隔离，不碰产品的 `{system}/secrets`）
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rds_secret_probe_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

/// 探针的 Secret 目录（隔离在临时根下，不用 `~/.duckdb`）
fn secrets_dir(root: &Path) -> PathBuf {
    let dir = root.join("secrets");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 探针的扩展目录（同样隔离：`~/.duckdb` 只当只读来源）
fn extensions_dir(root: &Path) -> PathBuf {
    let dir = root.join("extensions");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 把本机已缓存的扩展**拷**到探针自己的扩展目录。
///
/// 为什么必须拷：DuckDB 默认去 `~/.duckdb/extensions` 找，直接 `LOAD` 就等于依赖
/// 本机那份目录；一旦没装，`INSTALL` 又会往那儿写。约定是「全局信息只落在数据根」，
/// 所以这里把 `~/.duckdb` 当**只读来源**，写入目标永远是临时目录。
fn seed_extensions(conn: &duckdb::Connection, target_root: &Path) {
    let Ok(version) = conn.query_row("SELECT version()", [], |row| row.get::<_, String>(0)) else {
        return;
    };
    let Some(profile) = std::env::var_os("USERPROFILE") else {
        return;
    };
    let source_root = PathBuf::from(profile)
        .join(".duckdb")
        .join("extensions")
        .join(&version);
    let Ok(platforms) = std::fs::read_dir(&source_root) else {
        return;
    };
    let mut copied = 0usize;
    for platform in platforms.flatten() {
        let target = target_root.join(&version).join(platform.file_name());
        let _ = std::fs::create_dir_all(&target);
        let Ok(files) = std::fs::read_dir(platform.path()) else {
            continue;
        };
        for file in files.flatten() {
            if std::fs::copy(file.path(), target.join(file.file_name())).is_ok() {
                copied += 1;
            }
        }
    }
    eprintln!(
        "· 扩展缓存拷贝：{copied} 个文件 → {}",
        target_root.display()
    );
}

/// 把连接的两个目录都钉到探针自己的根下（扩展目录 + Secret 目录）
fn configure_dirs(conn: &duckdb::Connection, root: &Path) {
    let extensions = extensions_dir(root);
    seed_extensions(conn, &extensions);
    conn.execute_batch(&format!(
        "SET extension_directory = '{}';",
        slash(&extensions)
    ))
    .expect("指扩展目录");
    // 绝不允许探针自己偷偷下载：缓存缺失就**失败**，让结论停在"这台机器没有缓存扩展"上，
    // 而不是用一次联网把用例伪装成通过（2026-12-05 踩过：空目录 `LOAD` 照样"成功"，
    // 实际是 autoinstall 下了一份 50 MB 到临时目录）。
    conn.execute_batch("SET autoinstall_known_extensions = false;")
        .expect("关掉静默安装");
    conn.execute_batch(&format!(
        "SET secret_directory = '{}';",
        slash(&secrets_dir(root))
    ))
    .expect("指 Secret 目录");
}

/// 开内存库 + 把两个目录都钉到探针的隔离根下
fn open_conn(root: &Path) -> duckdb::Connection {
    let conn = duckdb::Connection::open_in_memory().expect("开内存库");
    configure_dirs(&conn, root);
    conn
}

/// DuckDB 只认正斜杠
fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// 一行摘要
fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or(text).trim().to_string()
}

/// 装扩展：先试 `LOAD`（探针已把缓存拷到本地目录，不联网），失败再 `INSTALL`
fn ensure_extension(conn: &duckdb::Connection, ext: &str) -> bool {
    if conn.execute_batch(&format!("LOAD {ext}")).is_ok() {
        return true;
    }
    let installed = conn
        .execute_batch(&format!("INSTALL {ext}"))
        .and_then(|()| conn.execute_batch(&format!("LOAD {ext}")));
    match installed {
        Ok(()) => true,
        Err(error) => {
            eprintln!("⚠️ 扩展 {ext} 不可用：{}", first_line(&error.to_string()));
            false
        }
    }
}

/// 打印 `duckdb_secrets()`（列名从 DESCRIBE 拿，避免版本间改名）
fn dump_secrets(conn: &duckdb::Connection, tag: &str) {
    let mut columns: Vec<String> = Vec::new();
    if let Ok(mut describe) = conn.prepare("DESCRIBE SELECT * FROM duckdb_secrets()")
        && let Ok(mut rows) = describe.query([])
    {
        while let Some(row) = rows.next().unwrap_or(None) {
            if let Ok(name) = row.get::<_, String>(0) {
                columns.push(name);
            }
        }
    }
    if columns.is_empty() {
        columns = (0..8).map(|i| format!("col{i}")).collect();
    }

    let mut stmt = match conn.prepare("SELECT * FROM duckdb_secrets()") {
        Ok(stmt) => stmt,
        Err(error) => {
            eprintln!(
                "⚠️ {tag}：查不了 duckdb_secrets()：{}",
                first_line(&error.to_string())
            );
            return;
        }
    };
    let mut rows = match stmt.query([]) {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!("⚠️ {tag}：执行失败：{}", first_line(&error.to_string()));
            return;
        }
    };
    let mut count = 0usize;
    while let Some(row) = rows.next().expect("取行") {
        let cells: Vec<String> = (0..columns.len())
            .map(|i| match row.get_ref(i) {
                Ok(ValueRef::Text(bytes)) | Ok(ValueRef::Blob(bytes)) => {
                    String::from_utf8_lossy(bytes).to_string()
                }
                Ok(ValueRef::Boolean(value)) => value.to_string(),
                Ok(other) => format!("{other:?}"),
                Err(error) => format!("<{error}>"),
            })
            .collect();
        eprintln!("   {tag}·{} = {}", columns.join("|"), cells.join(" ¦ "));
        count += 1;
    }
    if count == 0 {
        eprintln!("   {tag}·（无密钥）");
    }
}

/// 打印一段 SQL 能不能执行（结果本身就是结论）
fn try_sql(conn: &duckdb::Connection, tag: &str, sql: &str) {
    match conn.execute_batch(sql) {
        Ok(()) => eprintln!("✅ {tag}：接受"),
        Err(error) => eprintln!("❌ {tag}：拒绝 → {}", first_line(&error.to_string())),
    }
}

// ---------------------------------------------------------------- 探针 1：语法与存储

/// `IN connection` 认不认；三种存储各自的 storage 值；持久化到底落不落明文
#[test]
fn probe_secret_scope_and_storage() {
    let dir = temp_dir("scope");
    let conn = open_conn(&dir);

    let version: String = conn
        .query_row("SELECT version()", [], |row| row.get(0))
        .expect("查版本");
    eprintln!("· DuckDB version = {version}");

    let has_mysql = ensure_extension(&conn, "mysql");
    ensure_extension(&conn, "postgres");

    if has_mysql {
        try_sql(
            &conn,
            "临时 SECRET（默认）",
            "CREATE SECRET s_tmp (TYPE MYSQL, HOST 'h', PORT 3306, USER 'u', PASSWORD 'p1', DATABASE 'd')",
        );
        try_sql(
            &conn,
            "CREATE SECRET ... IN connection",
            "CREATE SECRET s_conn IN connection (TYPE MYSQL, HOST 'h', PORT 3306, USER 'u', PASSWORD 'p2', DATABASE 'd')",
        );
        try_sql(
            &conn,
            "CREATE PERSISTENT SECRET",
            &format!(
                "CREATE PERSISTENT SECRET s_persist (TYPE MYSQL, HOST 'h', PORT 3306, USER 'u', PASSWORD '{PW_PERSIST}', DATABASE 'd')"
            ),
        );
        dump_secrets(&conn, "本连接");
    } else {
        eprintln!("⚠️ 没有 mysql 扩展，跳过 TYPE MYSQL 的三条");
    }

    // 持久化到底写了什么：目录里有没有文件、文件里有没有明文口令
    let persisted_dir = secrets_dir(&dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&persisted_dir)
        .expect("列目录")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    eprintln!("· Secret 目录落了 {} 个文件", files.len());
    for path in &files {
        let bytes = std::fs::read(path).expect("读文件");
        let printable = bytes
            .iter()
            .filter(|b| b.is_ascii_graphic() || **b == b' ')
            .count();
        let ratio = printable as f64 / bytes.len().max(1) as f64;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let has_plain = bytes
            .windows(PW_PERSIST.len())
            .any(|window| window == PW_PERSIST.as_bytes());
        eprintln!(
            "   ·{name}：{} B，可打印占比 {:.3}，含明文口令 {}",
            bytes.len(),
            ratio,
            if has_plain { "是" } else { "否" }
        );
        if has_plain {
            eprintln!("   ⚠️ 持久化密钥是**明文落盘**：口令原样可读");
        }
    }

    // 落盘密钥在别的实例里会不会被自动加载
    let other_dir = temp_dir("scope_other");
    let other = open_conn(&other_dir);
    if ensure_extension(&other, "mysql") {
        eprintln!("· 新实例（另一个 secret_directory，同一个落盘目录才有意义）：");
        dump_secrets(&other, "新实例");
    }
    drop(other);

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other_dir);
}

// ------------------------------------------------- 探针 2：连接作用域到底是不是"按连接隔离"

/// 同一个数据库实例开两条连接：一条建 `IN connection` 的密钥，另一条该看不见
#[test]
fn probe_connection_scope_isolation() {
    use std::ffi::CString;

    let dir = temp_dir("isolation");
    let path = CString::new(":memory:").unwrap();

    let mut raw: duckdb::ffi::duckdb_database = std::ptr::null_mut();
    let state = unsafe { duckdb::ffi::duckdb_open(path.as_ptr(), &mut raw) };
    assert!(
        state == duckdb::ffi::DuckDBSuccess && !raw.is_null(),
        "开共享实例失败"
    );

    // 两条连接共享同一个数据库实例（close_on_drop=false，实例由本函数负责关）
    let conn_a = unsafe { duckdb::Connection::open_from_raw(raw) }.expect("连接 A");
    let conn_b = unsafe { duckdb::Connection::open_from_raw(raw) }.expect("连接 B");
    // 两条连接都钉到同一个探针根（扩展目录 + Secret 目录），不碰 `~/.duckdb`
    configure_dirs(&conn_a, &dir);
    configure_dirs(&conn_b, &dir);
    if !ensure_extension(&conn_a, "mysql") {
        eprintln!("⚠️ 没有 mysql 扩展，跳过隔离探针");
        drop(conn_a);
        drop(conn_b);
        unsafe { duckdb::ffi::duckdb_close(&mut raw) };
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    try_sql(
        &conn_a,
        "A 建 IN connection 密钥",
        "CREATE SECRET iso_a IN connection (TYPE MYSQL, HOST 'h', PORT 3306, USER 'u', PASSWORD 'pa', DATABASE 'd')",
    );
    eprintln!("· A 自己看到的：");
    dump_secrets(&conn_a, "A");
    eprintln!("· B 看到的：");
    dump_secrets(&conn_b, "B");

    // 同名密钥在 B 上能不能另建（真隔离才可以）
    try_sql(
        &conn_b,
        "B 建同名密钥（隔离则可以）",
        "CREATE SECRET iso_a IN connection (TYPE MYSQL, HOST 'h2', PORT 3307, USER 'u2', PASSWORD 'pb', DATABASE 'd2')",
    );

    drop(conn_a);
    drop(conn_b);
    unsafe { duckdb::ffi::duckdb_close(&mut raw) };
    let _ = std::fs::remove_dir_all(&dir);
}

// --------------------------------------- 探针 3：postgres 扫描器会不会从 Secret 取口令

/// 本地假 Postgres：只做到"要求明文口令"这一步，把客户端发来的口令交回来
///
/// 客户端可能先发 SSLRequest（长度 8 + 码 80877103），回 `N` 拒绝，再收真正的
/// StartupMessage；然后发 `R` + 认证码 3（明文口令），等 `p` 消息。
fn pg_stub() -> (u16, mpsc::Receiver<Option<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("绑本地端口");
    let port = listener.local_addr().expect("取端口").port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let send_none = |tx: &mpsc::Sender<Option<String>>| {
            let _ = tx.send(None);
        };
        let Ok((mut stream, _)) = listener.accept() else {
            send_none(&tx);
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));

        // 读一条"长度 + 内容"的消息（长度含自身 4 字节）
        let read_message = |stream: &mut std::net::TcpStream| -> Option<Vec<u8>> {
            let mut len_buf = [0u8; 4];
            stream.read_exact(&mut len_buf).ok()?;
            let len = i32::from_be_bytes(len_buf);
            if !(4..1_000_000).contains(&len) {
                return None;
            }
            let mut body = vec![0u8; (len - 4) as usize];
            stream.read_exact(&mut body).ok()?;
            Some(body)
        };

        let Some(mut body) = read_message(&mut stream) else {
            send_none(&tx);
            return;
        };
        let version_of = |body: &Vec<u8>| -> i32 {
            body.get(0..4)
                .map(|slot| i32::from_be_bytes([slot[0], slot[1], slot[2], slot[3]]))
                .unwrap_or(0)
        };
        // SSLRequest：版本字段其实是 80877103
        if version_of(&body) == 80877103 {
            if stream.write_all(b"N").is_err() {
                send_none(&tx);
                return;
            }
            let _ = stream.flush();
            let Some(next) = read_message(&mut stream) else {
                send_none(&tx);
                return;
            };
            body = next;
        }
        if version_of(&body) != 196608 {
            eprintln!(
                "⚠️ 假服务端：不像 Postgres 启动包（版本码 {}）",
                version_of(&body)
            );
            send_none(&tx);
            return;
        }

        // 要求明文口令：'R' + 长度 8 + 认证码 3
        if stream.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 3]).is_err() {
            send_none(&tx);
            return;
        }
        let _ = stream.flush();

        // 等口令消息：'p' + 长度 + 口令\0
        let mut tag = [0u8; 1];
        if stream.read_exact(&mut tag).is_err() || tag[0] != b'p' {
            eprintln!("⚠️ 假服务端：客户端没发口令就退出了");
            send_none(&tx);
            return;
        }
        let Some(body) = read_message(&mut stream) else {
            send_none(&tx);
            return;
        };
        let password = String::from_utf8_lossy(&body)
            .trim_end_matches('\0')
            .to_string();
        let _ = tx.send(Some(password));

        // 回一个 FATAL，避免客户端干等
        let payload = b"SFATAL\0C28P01\0Mstub-rejected\0\0";
        let mut out = vec![b'E'];
        out.extend_from_slice(&((payload.len() + 4) as i32).to_be_bytes());
        out.extend_from_slice(payload);
        let _ = stream.write_all(&out);
        let _ = stream.flush();
    });
    (port, rx)
}

/// `home_directory` 能不能设：决定「数据根之外一律不落东西」能否靠一条设置兜住
#[test]
fn probe_home_directory_setting() {
    let dir = temp_dir("home");
    let conn = duckdb::Connection::open_in_memory().expect("开内存库");
    let read = |conn: &duckdb::Connection| -> String {
        conn.query_row("SELECT current_setting('home_directory')", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap_or_else(|_| "<读不到>".to_string())
    };
    let before = read(&conn);
    let target = dir.join("duck-home");
    let _ = std::fs::create_dir_all(&target);
    let outcome = conn
        .execute_batch(&format!("SET home_directory = '{}'", slash(&target)))
        .map_err(|error| first_line(&error.to_string()));
    let after = read(&conn);
    eprintln!("· 默认 home_directory = {before}");
    match &outcome {
        Ok(()) => eprintln!("· SET home_directory 成功 → {after}"),
        Err(error) => eprintln!("· SET home_directory 失败 → {error}"),
    }
    assert_eq!(
        after,
        slash(&target),
        "设置没生效（前 {before}，后 {after}）"
    );
}

/// `extension_directory` 到底管不管 `LOAD` 的查找，版本层是不是它自己追加的
#[test]
fn probe_extension_lookup_layout() {
    let dir = temp_dir("extlayout");
    let empty_ext = extensions_dir(&dir); // 故意保持空目录
    let fake_home = dir.join("duck-home");
    std::fs::create_dir_all(&fake_home).expect("建假 home");

    // ① home + extension 目录都指向空目录 → 若仍能 LOAD，说明扩展是**静态编进来的**
    let conn = duckdb::Connection::open_in_memory().expect("开内存库");
    conn.execute_batch(&format!(
        "SET home_directory = '{}';
         SET extension_directory = '{}';
         SET autoinstall_known_extensions = false;",
        slash(&fake_home),
        slash(&empty_ext)
    ))
    .expect("指目录");
    let before = conn
        .execute_batch("LOAD postgres")
        .map_err(|error| first_line(&error.to_string()));
    eprintln!("· 空 home + 空扩展目录下 LOAD postgres → {before:?}");
    let ext_dir_now: String = conn
        .query_row("SELECT current_setting('extension_directory')", [], |row| {
            row.get(0)
        })
        .unwrap_or_default();
    eprintln!("· 回读 extension_directory = {ext_dir_now}");

    // 扩展清单：列名从 DESCRIBE 拿，整行打印
    let mut columns: Vec<String> = Vec::new();
    if let Ok(mut describe) = conn.prepare("DESCRIBE SELECT * FROM duckdb_extensions()")
        && let Ok(mut rows) = describe.query([])
    {
        while let Some(row) = rows.next().unwrap_or(None) {
            if let Ok(name) = row.get::<_, String>(0) {
                columns.push(name);
            }
        }
    }
    eprintln!("· duckdb_extensions() 列：{columns:?}");

    let select = format!(
        "SELECT {} FROM duckdb_extensions() WHERE extension_name LIKE '%postgres%' \
         OR extension_name LIKE '%mysql%' OR extension_name LIKE '%sqlite%'",
        columns
            .iter()
            .map(|c| format!("CAST({c} AS VARCHAR)"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if !columns.is_empty()
        && let Ok(mut stmt) = conn.prepare(&select)
        && let Ok(mut rows) = stmt.query([])
    {
        while let Some(row) = rows.next().unwrap_or(None) {
            let mut cells: Vec<String> = Vec::new();
            for index in 0..columns.len() {
                cells.push(
                    row.get::<_, Option<String>>(index)
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                );
            }
            eprintln!("· {}", cells.join(" | "));
        }
    }

    // 空目录仍能 LOAD，说明扩展不是从我们的目录加载的——把这件事明确记下来
    assert!(
        before.is_err(),
        "空 home + 空扩展目录仍能 LOAD postgres：扩展不是从 extension_directory 加载的"
    );
}

/// 核心问题：postgres ATTACH 时口令从哪儿来
#[test]
fn probe_postgres_scanner_consumes_secret() {
    let dir = temp_dir("pg");
    let version: String = open_conn(&dir)
        .query_row("SELECT version()", [], |row| row.get(0))
        .expect("查版本");
    eprintln!("· DuckDB version = {version}");

    // (标签, Secret 里的口令, URL 里的口令, URL 里带不带用户名)
    let cases: Vec<(&str, Option<&str>, Option<&str>, bool)> = vec![
        ("无 Secret、URL 无口令", None, None, true),
        ("有 Secret、URL 无口令", Some(PW_SECRET), None, true),
        ("有 Secret、URL 无用户无口令", Some(PW_SECRET), None, false),
        ("无 Secret、URL 带口令（对照）", None, Some(PW_SECRET), true),
    ];

    let mut captured: Vec<Option<String>> = Vec::new();
    for (tag, secret_password, url_password, user_in_url) in cases {
        let (port, rx) = pg_stub();
        let conn = open_conn(&dir);
        if !ensure_extension(&conn, "postgres") {
            eprintln!("⚠️ postgres 扩展不可用，跳过扫描器探针");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        if let Some(password) = secret_password {
            let _ = conn.execute_batch(&format!(
                "CREATE OR REPLACE SECRET pg_case (TYPE POSTGRES, HOST '127.0.0.1', PORT {port}, USER '{PG_USER}', PASSWORD '{password}')"
            ));
        }
        let url = match (user_in_url, url_password) {
            (true, Some(password)) => {
                format!("postgres://{PG_USER}:{password}@127.0.0.1:{port}/probe_db")
            }
            (true, None) => format!("postgres://{PG_USER}@127.0.0.1:{port}/probe_db"),
            (false, _) => format!("postgres://127.0.0.1:{port}/probe_db"),
        };
        let outcome = conn
            .execute_batch(&format!(
                "ATTACH '{url}' AS pg_probe (TYPE postgres, READ_ONLY)"
            ))
            .map_err(|error| first_line(&error.to_string()));
        let password = rx.recv_timeout(Duration::from_secs(10)).ok().flatten();
        eprintln!(
            "· {tag} → {}；截获口令 {:?}",
            match &outcome {
                Ok(()) => "挂上了".to_string(),
                Err(error) => error.clone(),
            },
            password
        );
        captured.push(password);
        drop(conn);
    }

    // 对照组必须成立，否则探针本身失效
    assert_eq!(
        captured[3].as_deref(),
        Some(PW_SECRET),
        "URL 带口令时假服务端没截到，说明探针失效"
    );

    // 附加：ATTACH 里**显式**点名 Secret（若扫描器支持，这是唯一可能生效的形态）
    for option in ["SECRET", "SECRET_NAME"] {
        let (port, rx) = pg_stub();
        let conn = open_conn(&dir);
        ensure_extension(&conn, "postgres");
        let _ = conn.execute_batch(&format!(
            "CREATE OR REPLACE SECRET pg_explicit (TYPE POSTGRES, HOST '127.0.0.1', PORT {port}, USER '{PG_USER}', PASSWORD '{PW_SECRET}')"
        ));
        let outcome = conn
            .execute_batch(&format!(
                "ATTACH 'postgres://{PG_USER}@127.0.0.1:{port}/probe_db' AS pg_x \
                 (TYPE postgres, READ_ONLY, {option} pg_explicit)"
            ))
            .map_err(|error| first_line(&error.to_string()));
        let password = rx.recv_timeout(Duration::from_secs(10)).ok().flatten();
        eprintln!(
            "· 显式 {option} 选项 → {}；截获口令 {:?}",
            match &outcome {
                Ok(()) => "挂上了".to_string(),
                Err(error) => error.clone(),
            },
            password
        );
    }

    // 附加：URI 形式拼 SECRET 会报 invalid connection option，换成 conninfo 形式再试一次
    {
        let (port, rx) = pg_stub();
        let conn = open_conn(&dir);
        ensure_extension(&conn, "postgres");
        let _ = conn.execute_batch(&format!(
            "CREATE OR REPLACE SECRET pg_conninfo (TYPE POSTGRES, HOST '127.0.0.1', PORT {port}, USER '{PG_USER}', PASSWORD '{PW_SECRET}')"
        ));
        let conninfo = format!("host=127.0.0.1 port={port} dbname=probe_db user={PG_USER}");
        let outcome = conn
            .execute_batch(&format!(
                "ATTACH '{conninfo}' AS pg_c (TYPE postgres, READ_ONLY, SECRET pg_conninfo)"
            ))
            .map_err(|error| first_line(&error.to_string()));
        let password = rx.recv_timeout(Duration::from_secs(10)).ok().flatten();
        eprintln!(
            "· conninfo 形式 + SECRET → {}；截获口令 {:?}",
            match &outcome {
                Ok(()) => "挂上了".to_string(),
                Err(error) => error.clone(),
            },
            password
        );
        if password.as_deref() == Some(PW_SECRET) {
            eprintln!("   ✅ conninfo 形式下 SECRET 生效");
        }
    }

    // 结论只看"有 Secret 的那两条"
    if captured[1].as_deref() == Some(PW_SECRET) || captured[2].as_deref() == Some(PW_SECRET) {
        eprintln!("✅ 结论：postgres 扫描器**确实**从 Secret 取了口令");
    } else {
        eprintln!("❌ 结论：postgres 扫描器**没有**从 Secret 取口令（要求口令时客户端直接放弃）");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------ 探针 4：mysql 扫描器会不会从 Secret 取口令

/// 固定的 20 字节盐：所有用例共用，这样"同一口令 → 同一 20 字节响应"才可比
const MYSQL_SALT: [u8; 20] = [
    0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x30, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66,
    0x67, 0x68, 0x69, 0x6a,
];

/// 发一个 MySQL 包：3 字节小端长度 + 1 字节序号 + 负载
fn mysql_send(stream: &mut std::net::TcpStream, seq: u8, payload: &[u8]) -> std::io::Result<()> {
    let len = payload.len();
    let mut packet = vec![
        (len & 0xff) as u8,
        ((len >> 8) & 0xff) as u8,
        ((len >> 16) & 0xff) as u8,
        seq,
    ];
    packet.extend_from_slice(payload);
    stream.write_all(&packet)?;
    stream.flush()
}

/// 收一个 MySQL 包，返回负载
fn mysql_recv(stream: &mut std::net::TcpStream) -> Option<Vec<u8>> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).ok()?;
    let len = header[0] as usize | ((header[1] as usize) << 8) | ((header[2] as usize) << 16);
    if len > 1_000_000 {
        return None;
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).ok()?;
    Some(payload)
}

/// 本地假 MySQL：发 greeting（固定盐）→ 读握手指包 → 交出 20 字节认证响应
fn mysql_stub() -> (u16, mpsc::Receiver<Option<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("绑本地端口");
    let port = listener.local_addr().expect("取端口").port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let send_none = |tx: &mpsc::Sender<Option<Vec<u8>>>| {
            let _ = tx.send(None);
        };
        let Ok((mut stream, _)) = listener.accept() else {
            send_none(&tx);
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));

        // 服务端能力位：协议 41 + secure connection + plugin auth（不含 SSL、不含 CONNECT_WITH_DB）
        const CAP_LOWER: u16 = 0x0200 | 0x8000;
        const CAP_UPPER: u16 = 0x0008; // CLIENT_PLUGIN_AUTH 在 bit 19

        let mut greeting = vec![0x0a];
        greeting.extend_from_slice(b"8.0.0-stub\0");
        greeting.extend_from_slice(&1u32.to_le_bytes()); // 连接 id
        greeting.extend_from_slice(&MYSQL_SALT[0..8]);
        greeting.push(0);
        greeting.extend_from_slice(&CAP_LOWER.to_le_bytes());
        greeting.push(33); // charset utf8_general_ci
        greeting.extend_from_slice(&2u16.to_le_bytes()); // status
        greeting.extend_from_slice(&CAP_UPPER.to_le_bytes());
        greeting.push(21); // auth plugin data 长度
        greeting.extend_from_slice(&[0u8; 10]);
        greeting.extend_from_slice(&MYSQL_SALT[8..20]);
        greeting.push(0);
        greeting.extend_from_slice(b"mysql_native_password\0");
        if mysql_send(&mut stream, 0, &greeting).is_err() {
            send_none(&tx);
            return;
        }

        let Some(packet) = mysql_recv(&mut stream) else {
            send_none(&tx);
            return;
        };
        if packet.len() < 32 {
            eprintln!("⚠️ 假 MySQL：握手指包太短（{} B）", packet.len());
            send_none(&tx);
            return;
        }
        let caps = u32::from_le_bytes([packet[0], packet[1], packet[2], packet[3]]);
        if caps & 0x0800 != 0 && packet.len() == 32 {
            eprintln!("⚠️ 假 MySQL：客户端要求 TLS（SSLRequest），探针截不到口令");
            send_none(&tx);
            return;
        }
        // 4 能力位 + 4 最大包 + 1 字符集 + 23 保留 = 32，随后是 用户名\0
        let mut cursor = 32usize;
        while cursor < packet.len() && packet[cursor] != 0 {
            cursor += 1;
        }
        let user = String::from_utf8_lossy(&packet[32..cursor]).to_string();
        cursor += 1;
        if cursor >= packet.len() {
            eprintln!("⚠️ 假 MySQL：握手指包里没有认证响应长度");
            send_none(&tx);
            return;
        }
        let auth_len = packet[cursor] as usize;
        cursor += 1;
        if cursor + auth_len > packet.len() {
            eprintln!("⚠️ 假 MySQL：认证响应越界（声明 {auth_len} B）");
            send_none(&tx);
            return;
        }
        let auth = packet[cursor..cursor + auth_len].to_vec();
        eprintln!(
            "   假 MySQL：用户 {user:?}，认证响应 {} B = {}",
            auth.len(),
            auth.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let _ = tx.send(Some(auth));

        // 回 ERR（访问被拒），让客户端别干等
        let mut err = vec![0xff];
        err.extend_from_slice(&1045u16.to_le_bytes());
        err.push(b'#');
        err.extend_from_slice(b"28000");
        err.extend_from_slice(b"stub-rejected");
        let _ = mysql_send(&mut stream, 2, &err);
    });
    (port, rx)
}

/// 核心问题：mysql ATTACH 时口令从哪儿来
#[test]
fn probe_mysql_scanner_consumes_secret() {
    let dir = temp_dir("mysql");
    if !ensure_extension(&open_conn(&dir), "mysql") {
        eprintln!("⚠️ mysql 扩展不可用，跳过扫描器探针");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    let cases: Vec<(&str, Option<&str>, Option<&str>)> = vec![
        ("无 Secret、URL 无口令", None, None),
        ("有 Secret、URL 无口令", Some(PW_SECRET), None),
        ("无 Secret、URL 带口令（对照）", None, Some(PW_SECRET)),
    ];

    let mut captured: Vec<Option<Vec<u8>>> = Vec::new();
    for (tag, secret_password, url_password) in cases {
        let (port, rx) = mysql_stub();
        let conn = open_conn(&dir);
        ensure_extension(&conn, "mysql");
        if let Some(password) = secret_password {
            let _ = conn.execute_batch(&format!(
                "CREATE OR REPLACE SECRET my_case (TYPE MYSQL, HOST '127.0.0.1', PORT {port}, USER '{PG_USER}', PASSWORD '{password}', DATABASE 'probe_db')"
            ));
        }
        let url = match url_password {
            Some(password) => {
                format!("mysql://{PG_USER}:{password}@127.0.0.1:{port}/probe_db")
            }
            None => format!("mysql://{PG_USER}@127.0.0.1:{port}/probe_db"),
        };
        let outcome = conn
            .execute_batch(&format!(
                "ATTACH '{url}' AS my_probe (TYPE mysql, READ_ONLY)"
            ))
            .map_err(|error| first_line(&error.to_string()));
        let auth = rx.recv_timeout(Duration::from_secs(10)).ok().flatten();
        eprintln!(
            "· {tag} → {}；认证响应 {}",
            match &outcome {
                Ok(()) => "挂上了".to_string(),
                Err(error) => error.clone(),
            },
            match &auth {
                Some(bytes) => format!(
                    "{} B {}",
                    bytes.len(),
                    bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
                ),
                None => "（没有拿到）".to_string(),
            }
        );
        captured.push(auth);
        drop(conn);
    }

    let control = captured[2]
        .clone()
        .expect("对照组必须拿到认证响应，否则探针失效");

    // 附加：ATTACH 里显式点名 Secret
    for option in ["SECRET", "SECRET_NAME"] {
        let (port, rx) = mysql_stub();
        let conn = open_conn(&dir);
        ensure_extension(&conn, "mysql");
        let _ = conn.execute_batch(&format!(
            "CREATE OR REPLACE SECRET my_explicit (TYPE MYSQL, HOST '127.0.0.1', PORT {port}, USER '{PG_USER}', PASSWORD '{PW_SECRET}', DATABASE 'probe_db')"
        ));
        let outcome = conn
            .execute_batch(&format!(
                "ATTACH 'mysql://{PG_USER}@127.0.0.1:{port}/probe_db' AS my_x \
                 (TYPE mysql, READ_ONLY, {option} my_explicit)"
            ))
            .map_err(|error| first_line(&error.to_string()));
        let auth = rx.recv_timeout(Duration::from_secs(10)).ok().flatten();
        eprintln!(
            "· 显式 {option} 选项 → {}；认证响应 {}",
            match &outcome {
                Ok(()) => "挂上了".to_string(),
                Err(error) => error.clone(),
            },
            match &auth {
                Some(bytes) => format!("{} B", bytes.len()),
                None => "（没有拿到）".to_string(),
            }
        );
        if auth.as_ref() == Some(&control) {
            eprintln!("   ✅ 显式 {option} 生效：认证响应与 URL 带口令一致");
        }
    }

    // 附加：`IN connection` 作用域的密钥能不能被显式引用（这是我们真正想用的形态：不落盘）
    {
        let (port, rx) = mysql_stub();
        let conn = open_conn(&dir);
        ensure_extension(&conn, "mysql");
        let _ = conn.execute_batch(&format!(
            "CREATE OR REPLACE SECRET my_conn IN connection (TYPE MYSQL, HOST '127.0.0.1', PORT {port}, USER '{PG_USER}', PASSWORD '{PW_SECRET}', DATABASE 'probe_db')"
        ));
        let outcome = conn
            .execute_batch(&format!(
                "ATTACH 'mysql://{PG_USER}@127.0.0.1:{port}/probe_db' AS my_c \
                 (TYPE mysql, READ_ONLY, SECRET my_conn)"
            ))
            .map_err(|error| first_line(&error.to_string()));
        let auth = rx.recv_timeout(Duration::from_secs(10)).ok().flatten();
        eprintln!(
            "· IN connection 作用域 + 显式 SECRET → {}；认证响应 {}",
            match &outcome {
                Ok(()) => "挂上了".to_string(),
                Err(error) => error.clone(),
            },
            match &auth {
                Some(bytes) => format!("{} B", bytes.len()),
                None => "（没有拿到）".to_string(),
            }
        );
        if auth.as_ref() == Some(&control) {
            eprintln!("   ✅ 连接作用域密钥 + 显式引用：生效，且不落盘");
        }
    }

    match &captured[1] {
        Some(with_secret) if with_secret == &control => {
            eprintln!("✅ 结论：Secret 生效——认证响应与 URL 带口令时**完全一致**");
        }
        Some(with_secret) => {
            eprintln!("❌ 结论：Secret 未生效——认证响应与 URL 带口令时不同");
            eprintln!("   带 Secret：{} B", with_secret.len());
        }
        None => {
            eprintln!("❌ 结论：Secret 未生效——客户端根本没走到认证响应");
        }
    }
    // "无 Secret" 那一组是空口令的形状，与对照组不同才说明比对有意义
    if captured[0].as_ref() == Some(&control) {
        eprintln!("⚠️ 无口令与有口令的认证响应相同，比对不可靠");
    }

    let _ = std::fs::remove_dir_all(&dir);
}
