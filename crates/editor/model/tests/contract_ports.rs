// 责任: editor-model 的 L1 单测（宿主能力端口：DTO 语义与七个 trait 的 trait object 可用性）。

use rds_editor_model::contract::svc::{
    ColumnInfo, ConnectionInfo, ConnectionPort, EnvInfo, EnvPort, FilePort, HistoryEntry,
    HistoryPort, KernelInfo, KernelPort, MetadataPort, ProjectPort, TableInfo,
};
use rds_editor_model::contract::ContractError;

#[test]
fn ports_have_default_behaviour_that_does_not_pretend() {
    struct Stub;
    impl EnvPort for Stub {
        fn list(&self) -> Vec<EnvInfo> {
            vec![EnvInfo {
                id: "py".into(),
                label: "系统 Python".into(),
                kind: "python".into(),
                command: "python".into(),
                installed: true,
            }]
        }
    }
    impl ProjectPort for Stub {
        fn root(&self) -> Option<String> {
            None
        }
        fn read_only(&self) -> bool {
            false
        }
    }

    let env: Box<dyn EnvPort> = Box::new(Stub);
    assert_eq!(env.get("py").map(|e| e.installed), Some(true));
    assert!(env.get("r").is_none(), "找不到就是 None，不兜底");

    let project: Box<dyn ProjectPort> = Box::new(Stub);
    assert!(!project.is_open(), "没有根 = 没打开项目");
}

#[test]
fn table_names_are_qualified_only_when_a_schema_exists() {
    assert_eq!(TableInfo::new(None, "users").qualified(), "users");
    assert_eq!(
        TableInfo::new(Some(String::new()), "users").qualified(),
        "users",
        "空 schema 不拼点"
    );
    assert_eq!(
        TableInfo::new(Some("public".into()), "users").qualified(),
        "public.users"
    );
}

/// 端口的最小伪装实现：证明它们都能当 trait object（M2 装配时就是这个形态）
struct Fake;

impl ConnectionPort for Fake {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![ConnectionInfo {
            id: "pg".into(),
            name: "本地 PG".into(),
            driver: "postgres".into(),
            connected: false,
        }]
    }
    fn is_connected(&self, _id: &str) -> bool {
        false
    }
    fn ensure_connected(&self, id: &str) -> Result<(), ContractError> {
        if id != "pg" {
            return Err(ContractError::new("未知连接"));
        }
        Ok(())
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        Some("postgres".into())
    }
}

impl MetadataPort for Fake {
    fn tables(&self, _conn_id: &str, _schema: Option<&str>) -> Vec<TableInfo> {
        vec![TableInfo::new(Some("public".into()), "orders")]
    }
    fn columns(&self, _conn_id: &str, _table: &TableInfo) -> Vec<ColumnInfo> {
        vec![ColumnInfo {
            name: "id".into(),
            type_name: "int8".into(),
            nullable: false,
            primary_key: true,
        }]
    }
}

impl FilePort for Fake {
    fn read(&self, _path: &str) -> Result<String, ContractError> {
        Ok(String::new())
    }
    fn write(&self, _path: &str, _text: &str) -> Result<(), ContractError> {
        Ok(())
    }
    fn size(&self, _path: &str) -> Result<u64, ContractError> {
        Ok(0)
    }
    fn exists(&self, path: &str) -> bool {
        path.ends_with(".sql")
    }
}

impl KernelPort for Fake {
    fn list(&self) -> Vec<KernelInfo> {
        vec![KernelInfo {
            id: "python3".into(),
            label: "Python 3".into(),
            language: "python".into(),
        }]
    }
    fn restart(&self, kernel_id: &str) -> Result<(), ContractError> {
        if kernel_id == "python3" {
            Ok(())
        } else {
            Err(ContractError::new("没有这个内核"))
        }
    }
}

impl HistoryPort for Fake {
    fn recent(&self, limit: usize) -> Vec<HistoryEntry> {
        (0..limit)
            .map(|index| HistoryEntry {
                title: format!("#{index}"),
                code: "select 1".into(),
                at_ms: index as i64,
            })
            .collect()
    }
    fn record(&self, _entry: HistoryEntry) {}
}

#[test]
fn ports_are_usable_as_trait_objects() {
    let connections: Box<dyn ConnectionPort> = Box::new(Fake);
    let metadata: Box<dyn MetadataPort> = Box::new(Fake);
    let files: Box<dyn FilePort> = Box::new(Fake);
    let kernels: Box<dyn KernelPort> = Box::new(Fake);
    let history: Box<dyn HistoryPort> = Box::new(Fake);

    assert_eq!(connections.list().len(), 1);
    assert!(!connections.is_connected("pg"), "伪装实现没连上");
    assert!(connections.ensure_connected("pg").is_ok());
    assert!(connections.ensure_connected("x").is_err(), "未知连接必须报错");
    assert_eq!(metadata.tables("pg", None)[0].qualified(), "public.orders");
    assert!(metadata.columns("pg", &TableInfo::new(None, "t"))[0].primary_key);
    assert!(files.exists("a.sql"));
    assert!(!files.exists("a.md"));
    assert_eq!(files.size("any").unwrap_or(0), 0);
    assert_eq!(kernels.list()[0].language, "python");
    assert!(kernels.restart("python3").is_ok());
    assert!(kernels.restart("r").is_err());
    assert_eq!(history.recent(3).len(), 3);
}
