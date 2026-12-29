// 责任: L4 契约一致性——同一 DTO 只允许一份定义（services 不得自造），且实现方的签名与冻结端口对齐。

use std::path::{Path, PathBuf};

use editor_model::contract::svc::{
    ColumnInfo, ConnectionInfo, ConnectionPort, EnvInfo, EnvPort, FilePort, HistoryEntry,
    HistoryPort, KernelInfo, KernelPort, MetadataPort, ProjectPort, TableInfo,
};
use rds_editor_services::process::env::{EnvCatalog, EnvRecord};

/// 冻结面上会跨模型/实现两层的类型名：实现侧再定义一份就是第二份口径
const FROZEN_TYPES: &[&str] = &[
    "EnvInfo",
    "EnvPort",
    "ConnectionInfo",
    "ConnectionPort",
    "TableInfo",
    "ColumnInfo",
    "MetadataPort",
    "FilePort",
    "KernelInfo",
    "KernelPort",
    "HistoryEntry",
    "HistoryPort",
    "ProjectPort",
    "ExecRequest",
    "ExecHandle",
    "ExecBackend",
    "ExecEvent",
    "ExecPlan",
    "Outcome",
    "TableData",
    "CellValue",
    "ContractError",
    "BindError",
    "DocumentId",
];

fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_sources(&path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// 词法判据：一行以 `[pub] struct|enum|trait|type <name>` 起头即为"这里定义了一份"
fn defines_line(line: &str, keyword: &str, name: &str) -> bool {
    let mut rest = line.trim_start();
    if let Some(stripped) = rest.strip_prefix("pub ") {
        rest = stripped.trim_start();
    }
    let Some(body) = rest.strip_prefix(keyword) else {
        return false;
    };
    let Some(body) = body.trim_start().strip_prefix(name) else {
        return false;
    };
    // 名字后面必须是类型名边界（`EnvInfoX` 不算）
    !body
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

#[test]
fn services_does_not_redefine_frozen_types() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_sources(&src, &mut files).expect("遍历 services/src");
    assert!(!files.is_empty(), "没扫到源文件，路径判据失效");

    let mut hits = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("读源文件");
        for (index, line) in text.lines().enumerate() {
            for name in FROZEN_TYPES {
                for keyword in ["struct", "enum", "trait", "type"] {
                    if defines_line(line, keyword, name) {
                        hits.push(format!(
                            "{}:{} 重复定义 `{keyword} {name}`",
                            file.display(),
                            index + 1
                        ));
                    }
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "冻结类型在 services 侧出现第二份定义：{hits:#?}"
    );
}

#[test]
fn env_catalog_implements_the_frozen_env_port() {
    fn assert_port<T: EnvPort>() {}
    assert_port::<EnvCatalog>();

    // 同一 DTO：`info()` 的返回类型与契约类型必须字面相同（不同定义会在这里编不过）
    let record = EnvRecord {
        id: "python".to_string(),
        label: "Python".to_string(),
        kind: rds_editor_services::process::env::EnvKind::Python,
        command: "python".to_string(),
        args: vec!["-u".to_string()],
        version: Some("3.12.1".to_string()),
        readonly: true,
    };
    let info: EnvInfo = record.info();
    assert_eq!(info.kind, "python");

    // 端口方法签名对齐：`list` 返回契约的 `Vec<EnvInfo>`，`get` 走默认实现
    let catalog = EnvCatalog::discover(&[], &[], &|_| None);
    let listed: Vec<EnvInfo> = EnvPort::list(&catalog);
    assert_eq!(listed.len(), 3, "内置三档必须都在");
    let found: Option<EnvInfo> = EnvPort::get(&catalog, "python");
    assert_eq!(found.map(|env| env.id), Some("python".to_string()));
    let missing: Option<EnvInfo> = EnvPort::get(&catalog, "definitely-not-here");
    assert_eq!(missing, None, "get 不能兜底到第一条");
}

#[test]
fn frozen_ports_stay_object_safe_and_shared() {
    // 实现点只有一个：model 端只吃 `&dyn`/`Arc<dyn>`，所以七个端口都必须 object-safe + Send + Sync
    fn takes_object(_: &dyn ConnectionPort, _: &dyn MetadataPort, _: &dyn FilePort) {}
    fn takes_object2(_: &dyn KernelPort, _: &dyn HistoryPort, _: &dyn ProjectPort) {}
    let _ = takes_object;
    let _ = takes_object2;

    fn shared<T: Send + Sync + 'static>() {}
    shared::<ConnectionInfo>();
    shared::<TableInfo>();
    shared::<ColumnInfo>();
    shared::<KernelInfo>();
    shared::<HistoryEntry>();
    shared::<EnvInfo>();
}

#[test]
fn duplicate_detector_only_matches_real_declarations() {
    assert!(defines_line("pub struct EnvInfo {", "struct", "EnvInfo"));
    assert!(defines_line("    enum Outcome {", "enum", "Outcome"));
    assert!(defines_line(
        "pub trait FilePort: Send + Sync {",
        "trait",
        "FilePort"
    ));
    assert!(
        !defines_line("pub struct EnvInfoX {", "struct", "EnvInfo"),
        "前缀命中不算"
    );
    assert!(
        !defines_line(
            "use editor_model::contract::svc::{EnvInfo, EnvPort};",
            "struct",
            "EnvInfo"
        ),
        "引用不算定义"
    );
    assert!(!defines_line(
        "// struct EnvInfo 只是注释",
        "struct",
        "EnvInfo"
    ));
}

#[test]
fn env_records_carry_installed_truth_through_the_port() {
    // 端口交付的 installed 必须来自版本探测，而不是"有这一行就是装了"
    let probe = |command: &str| (command == "py").then(|| "3.11.9".to_string());
    let catalog = EnvCatalog::discover(&[], &[], &probe);
    let by_port: Vec<EnvInfo> = EnvPort::list(&catalog);
    let python = by_port
        .iter()
        .find(|env| env.id == "python")
        .expect("python 一行");
    assert!(python.installed);
    assert_eq!(python.command, "py", "展示命令就是能跑的那个");
    let rustc = by_port
        .iter()
        .find(|env| env.id == "rustc")
        .expect("rustc 一行");
    assert!(!rustc.installed);
}
