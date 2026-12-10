//! Tag index: read-write of the scratchpad_tags table.
//
//! Split out of `store.rs` (W5) - pure move, behavior unchanged.



use shared::error::{CoreError, StorageError};


use super::*;

impl ScratchpadStore {
    /// 打开项目库标签表（scope=project；`tags` 表由 TagTable 懒建 ensure_tables，幂等）。
    pub(super) fn project_tags(&self) -> Result<tag::TagTable, CoreError> {
        tag::TagTable::open_project(&self.project_root)
    }
    /// 项目标签定义（活跃，按名称升序）。
    pub fn list_project_tags(&self) -> Result<Vec<tag::Tag>, CoreError> {
        use ::tag::TagDefinitions as _;
        self.project_tags()?.list_tags()
    }
    /// 新建项目标签（同名活跃存在时撞部分唯一索引报错；`key:value` 约定见规格 §6）。
    pub fn create_project_tag(&self, name: &str) -> Result<tag::Tag, CoreError> {
        use ::tag::TagDefinitions as _;
        self.project_tags()?.create_tag(name, None, None)
    }
    /// 某草稿条目的活跃标签（关联 + 定义同库 JOIN，过滤软删；按名称升序）。
    pub fn tags_of_entry(&self, rel_path: &str) -> Result<Vec<tag::Tag>, CoreError> {
        let table = self.project_tags()?;
        let mut stmt = table
            .conn()
            .prepare(
                "SELECT t.id, t.name, t.color, t.icon, t.scope, t.created_at, t.deleted_at
                 FROM scratchpad_tags st
                 JOIN tags t ON t.id = st.tag_id
                 WHERE st.entry_id = ?1 AND t.deleted_at IS NULL
                 ORDER BY t.name COLLATE NOCASE, t.created_at",
            )
            .map_err(|e| self.tag_err("prepare_entry_tags", e))?;
        let rows = stmt
            .query_map([rel_path], |row| {
                Ok(tag::Tag {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    icon: row.get(3)?,
                    scope: row.get(4)?,
                    created_at: row.get(5)?,
                    deleted_at: row.get(6)?,
                })
            })
            .map_err(|e| self.tag_err("query_entry_tags", e))?;
        let mut tags = Vec::new();
        for row in rows {
            tags.push(row.map_err(|e| self.tag_err("row_entry_tags", e))?);
        }
        Ok(tags)
    }
    /// 全部草稿条目的活跃标签（一次查全，列表标签筛选的数据源；键 = 模块内相对路径）。
    pub fn tags_by_entry(
        &self,
    ) -> Result<std::collections::HashMap<String, Vec<tag::Tag>>, CoreError> {
        let table = self.project_tags()?;
        let mut stmt = table
            .conn()
            .prepare(
                "SELECT st.entry_id, t.id, t.name, t.color, t.icon, t.scope, t.created_at, t.deleted_at
                 FROM scratchpad_tags st
                 JOIN tags t ON t.id = st.tag_id
                 WHERE t.deleted_at IS NULL
                 ORDER BY t.name COLLATE NOCASE, t.created_at",
            )
            .map_err(|e| self.tag_err("prepare_all_entry_tags", e))?;
        let rows = stmt
            .query_map([], |row| {
                let tag = tag::Tag {
                    id: row.get(1)?,
                    name: row.get(2)?,
                    color: row.get(3)?,
                    icon: row.get(4)?,
                    scope: row.get(5)?,
                    created_at: row.get(6)?,
                    deleted_at: row.get(7)?,
                };
                Ok((row.get::<_, String>(0)?, tag))
            })
            .map_err(|e| self.tag_err("query_all_entry_tags", e))?;
        let mut out = std::collections::HashMap::<String, Vec<tag::Tag>>::new();
        for row in rows {
            let (entry_id, tag) = row.map_err(|e| self.tag_err("row_all_entry_tags", e))?;
            out.entry(entry_id).or_default().push(tag);
        }
        Ok(out)
    }
    /// 打标（幂等：重复关联忽略）。
    pub fn attach_tag(&self, rel_path: &str, tag_id: &str) -> Result<(), CoreError> {
        let table = self.project_tags()?;
        table
            .conn()
            .execute(
                "INSERT OR IGNORE INTO scratchpad_tags (entry_id, tag_id) VALUES (?1, ?2)",
                rusqlite::params![rel_path, tag_id],
            )
            .map_err(|e| self.tag_err("attach_tag", e))?;
        Ok(())
    }
    /// 去标（不存在则无操作）。
    pub fn detach_tag(&self, rel_path: &str, tag_id: &str) -> Result<(), CoreError> {
        let table = self.project_tags()?;
        table
            .conn()
            .execute(
                "DELETE FROM scratchpad_tags WHERE entry_id = ?1 AND tag_id = ?2",
                rusqlite::params![rel_path, tag_id],
            )
            .map_err(|e| self.tag_err("detach_tag", e))?;
        Ok(())
    }
    /// 标签操作错误（定义侧错误由 `tag::TagTable` 自带透传）。
    pub(super) fn tag_err(&self, operation: &str, reason: impl std::fmt::Display) -> CoreError {
        CoreError::storage(StorageError::Persistence {
            store: "scratchpad_tags".to_string(),
            operation: operation.to_string(),
            reason: reason.to_string(),
        })
    }
}
