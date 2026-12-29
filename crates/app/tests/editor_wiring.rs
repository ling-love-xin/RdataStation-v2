// 责任: 注入表与装配自检的 L1 断言——七个端口与三种预设的对应关系、缺项按名报出、
// 每行都有预设需要（防止表里塞没人用的端口）。

use std::sync::Arc;

use editor_model::contract::ContractError;
use editor_model::contract::svc::{
    ColumnInfo, ConnectionInfo, EnvInfo, HistoryEntry, KernelInfo, LoadedText, TableInfo,
};
use editor_model::doc::FileFormat;
use rds_app::editor_wiring::{Builder, Slot, TABLE, assert_table_consistent, describe, plan};

use editor_model::contract::svc::{
    ConnectionPort, EnvPort, FilePort, HistoryPort, KernelPort, MetadataPort, ProjectPort,
};

struct FakeConnection;
impl ConnectionPort for FakeConnection {
    fn list(&self) -> Vec<ConnectionInfo> {
        Vec::new()
    }
    fn is_connected(&self, _id: &str) -> bool {
        false
    }
    fn ensure_connected(&self, _id: &str) -> Result<(), ContractError> {
        Ok(())
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        None
    }
}

struct FakeMetadata;
impl MetadataPort for FakeMetadata {
    fn tables(&self, _conn_id: &str, _schema: Option<&str>) -> Vec<TableInfo> {
        Vec::new()
    }
    fn columns(&self, _conn_id: &str, _table: &TableInfo) -> Vec<ColumnInfo> {
        Vec::new()
    }
}

struct FakeFile;
impl FilePort for FakeFile {
    fn read(&self, _path: &str) -> Result<LoadedText, ContractError> {
        Ok(LoadedText {
            text: String::new(),
            format: FileFormat::default(),
        })
    }
    fn write(&self, _path: &str, _text: &str, _format: FileFormat) -> Result<(), ContractError> {
        Ok(())
    }
    fn size(&self, _path: &str) -> Result<u64, ContractError> {
        Ok(0)
    }
    fn exists(&self, _path: &str) -> bool {
        false
    }
}

struct FakeEnv;
impl EnvPort for FakeEnv {
    fn list(&self) -> Vec<EnvInfo> {
        Vec::new()
    }
}

struct FakeKernel;
impl KernelPort for FakeKernel {
    fn list(&self) -> Vec<KernelInfo> {
        Vec::new()
    }
    fn restart(&self, _kernel_id: &str) -> Result<(), ContractError> {
        Ok(())
    }
}

struct FakeHistory;
impl HistoryPort for FakeHistory {
    fn recent(&self, _limit: usize) -> Vec<HistoryEntry> {
        Vec::new()
    }
    fn record(&self, _entry: HistoryEntry) {}
    fn page(
        &self,
        _query: &editor_model::history::HistoryQuery,
        _limit: usize,
        _offset: usize,
    ) -> Result<Vec<editor_model::history::HistoryItem>, ContractError> {
        Ok(Vec::new())
    }
    fn remove(&self, _id: &str) -> Result<(), ContractError> {
        Ok(())
    }
    fn clear(&self) -> Result<(), ContractError> {
        Ok(())
    }
}

struct FakeProject;
impl ProjectPort for FakeProject {
    fn root(&self) -> Option<String> {
        None
    }
    fn read_only(&self) -> bool {
        false
    }
}

fn builder(
    connection: bool,
    metadata: bool,
    file: bool,
    env: bool,
    kernel: bool,
    history: bool,
    project: bool,
) -> Builder {
    let mut builder = Builder::new();
    if connection {
        builder = builder.connection(Arc::new(FakeConnection));
    }
    if metadata {
        builder = builder.metadata(Arc::new(FakeMetadata));
    }
    if file {
        builder = builder.file(Arc::new(FakeFile));
    }
    if env {
        builder = builder.env(Arc::new(FakeEnv));
    }
    if kernel {
        builder = builder.kernel(Arc::new(FakeKernel));
    }
    if history {
        builder = builder.history(Arc::new(FakeHistory));
    }
    if project {
        builder = builder.project(Arc::new(FakeProject));
    }
    builder
}

#[test]
fn table_covers_every_slot_once() {
    assert_eq!(TABLE.len(), Slot::ALL.len());
    for (index, row) in TABLE.iter().enumerate() {
        assert_eq!(row.slot, Slot::ALL[index], "表序 == 枚举序");
    }
    let mut keys: Vec<&str> = Slot::ALL.iter().map(|slot| slot.key()).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 7, "键不重复");
}

#[test]
fn every_preset_needs_at_least_file_and_project() {
    for preset in editor_model::spec::preset::ALL.iter() {
        let plan = plan(*preset);
        assert!(plan.contains(&Slot::File), "{} 要读文件", preset.key);
        assert!(
            plan.contains(&Slot::Project),
            "{} 要读项目只读锁",
            preset.key
        );
    }
    assert_eq!(
        plan(editor_model::spec::preset::GENERAL),
        vec![Slot::File, Slot::Project]
    );
    assert!(!plan(editor_model::spec::preset::GENERAL).contains(&Slot::Connection));
    assert!(plan(editor_model::spec::preset::SQL).contains(&Slot::Connection));
    assert!(plan(editor_model::spec::preset::ANALYSIS).contains(&Slot::Kernel));
    assert!(!plan(editor_model::spec::preset::SQL).contains(&Slot::Kernel));
}

#[test]
fn table_is_consistent() {
    assert_eq!(assert_table_consistent(), Ok(()));
}

#[test]
fn describe_reads_like_a_table() {
    let lines = describe();
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[0], "connection（连接）：sql, analysis");
    assert_eq!(lines[2], "file（文件）：text, sql, analysis");
}

#[test]
fn missing_ports_are_reported_by_name() {
    let empty = Builder::new().missing();
    assert_eq!(empty, Slot::ALL.to_vec());

    let only_file = builder(false, false, true, false, false, false, false).missing();
    assert_eq!(
        only_file,
        vec![
            Slot::Connection,
            Slot::Metadata,
            Slot::Env,
            Slot::Kernel,
            Slot::History,
            Slot::Project
        ]
    );
    let err = builder(false, false, true, false, false, false, false).build();
    assert_eq!(err.err(), Some(only_file));
}

#[test]
fn complete_builder_yields_ports() {
    let ports = builder(true, true, true, true, true, true, true)
        .build()
        .expect("七项齐全");
    assert!(ports.project.root().is_none());
    assert!(!ports.connection.is_connected("any"));
}
