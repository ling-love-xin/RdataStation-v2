use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::traits::{ColumnDetail, DataSourceMeta, Database, NodeInfo, Transaction};
use shared::error::{CommonError, CoreError};
use shared::models::QueryResult;

pub struct JdbcDriver {
    meta: DataSourceMeta,
}

impl JdbcDriver {
    pub fn new(_url: &str) -> Result<Self, CoreError> {
        Ok(Self {
            meta: DataSourceMeta {
                server_version: None,
                supports_transaction: true,
                supports_streaming: true,
                supports_arrow: false,
                supports_federated: false,
                supports_concurrent_write: true,
                is_in_memory: false,
            },
        })
    }
}

#[async_trait]
impl Database for JdbcDriver {
    async fn query(&self, _sql: &str) -> Result<QueryResult, CoreError> {
        Err(CoreError::common(CommonError::NotSupported(
            "JDBC driver query not implemented yet".to_string(),
        )))
    }

    async fn query_with_cancel(
        &self,
        _sql: &str,
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, CoreError> {
        Err(CoreError::common(CommonError::NotSupported(
            "JDBC driver query_with_cancel not implemented yet".to_string(),
        )))
    }

    fn meta(&self) -> DataSourceMeta {
        self.meta.clone()
    }

    /// JDBC 面按「未知方言」处理：这条通道保底要接 SQL Server / Oracle 这类
    /// **不认 `LIMIT/OFFSET`** 的库，引擎的窗口包装会直接语法错误。
    /// 退回客户端跳行（取 `offset+page` 再切行）比拼错 SQL 强。
    fn supports_offset_fetch(&self) -> bool {
        false
    }

    async fn list_catalogs(&self) -> Result<Vec<String>, CoreError> {
        Ok(vec![])
    }

    async fn list_schemas(&self, _catalog: &str) -> Result<Vec<String>, CoreError> {
        Ok(vec![])
    }

    async fn list_tables(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    async fn list_columns(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        _table: &str,
    ) -> Result<Vec<ColumnDetail>, CoreError> {
        Ok(vec![])
    }

    async fn begin_transaction(&self) -> Result<Box<dyn Transaction>, CoreError> {
        Err(CoreError::common(CommonError::NotSupported(
            "JDBC driver transactions not implemented yet".to_string(),
        )))
    }
}
