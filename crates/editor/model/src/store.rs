//! 文档集合。
// 责任: 唯一持有文档集合与激活状态（打开 / 关闭 / 激活 / 另存为 / 版本推进）。
//
// 状态只有这一处所有者：UI 侧不缓存 `Doc` 的副本，只拿着 `DocumentId` 向这里查询。
// 文档顺序即 tab 顺序（打开顺序），不做排序。

use std::fmt;
use std::path::PathBuf;

use crate::doc::Doc;
use crate::ids::DocumentId;

/// `open` 的结果：同一个 id 已经打开时不覆盖，只激活（防丢改动）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenOutcome {
    Opened,
    AlreadyOpen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    UnknownDocument(DocumentId),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::UnknownDocument(id) => write!(f, "文档未打开: {id}"),
        }
    }
}

impl std::error::Error for StoreError {}

#[derive(Debug, Default)]
pub struct DocumentStore {
    docs: Vec<Doc>,
    active: Option<DocumentId>,
    untitled_seq: u64,
}

impl DocumentStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// 按打开顺序返回全部文档（tab 顺序）
    pub fn docs(&self) -> &[Doc] {
        &self.docs
    }

    pub fn active_id(&self) -> Option<&DocumentId> {
        self.active.as_ref()
    }

    pub fn active(&self) -> Option<&Doc> {
        match &self.active {
            Some(id) => self.get(id),
            None => None,
        }
    }

    pub fn contains(&self, id: &DocumentId) -> bool {
        self.index_of(id).is_some()
    }

    pub fn get(&self, id: &DocumentId) -> Option<&Doc> {
        match self.index_of(id) {
            Some(i) => Some(&self.docs[i]),
            None => None,
        }
    }

    pub fn get_mut(&mut self, id: &DocumentId) -> Option<&mut Doc> {
        match self.index_of(id) {
            Some(i) => Some(&mut self.docs[i]),
            None => None,
        }
    }

    /// 打开一份文档并激活；同一个 id 已存在时不覆盖内容，只激活。
    pub fn open(&mut self, doc: Doc) -> OpenOutcome {
        let id = doc.id().clone();
        if self.contains(&id) {
            self.active = Some(id);
            return OpenOutcome::AlreadyOpen;
        }
        self.docs.push(doc);
        self.active = Some(id);
        OpenOutcome::Opened
    }

    /// 新建空白文档（无路径），id 由内部序号生成，必然唯一
    pub fn new_untitled(&mut self) -> DocumentId {
        self.untitled_seq += 1;
        let id = DocumentId::new(format!("untitled-{}", self.untitled_seq));
        self.docs.push(Doc::new(id.clone(), None));
        self.active = Some(id.clone());
        id
    }

    /// 关闭一份文档；若关的是当前文档，激活位顺延到"同位置的下一个，否则上一个"。
    pub fn close(&mut self, id: &DocumentId) -> Result<Doc, StoreError> {
        let i = match self.index_of(id) {
            Some(i) => i,
            None => return Err(StoreError::UnknownDocument(id.clone())),
        };
        let removed = self.docs.remove(i);
        if self.active.as_ref() == Some(id) {
            self.active = if self.docs.is_empty() {
                None
            } else if i < self.docs.len() {
                Some(self.docs[i].id().clone())
            } else {
                Some(self.docs[i - 1].id().clone())
            };
        }
        Ok(removed)
    }

    pub fn activate(&mut self, id: &DocumentId) -> Result<(), StoreError> {
        if self.contains(id) {
            self.active = Some(id.clone());
            Ok(())
        } else {
            Err(StoreError::UnknownDocument(id.clone()))
        }
    }

    /// 内容变更：推进版本号并返回新版本
    pub fn touch(&mut self, id: &DocumentId) -> Result<u64, StoreError> {
        match self.get_mut(id) {
            Some(doc) => Ok(doc.touch()),
            None => Err(StoreError::UnknownDocument(id.clone())),
        }
    }

    /// 存盘成功
    pub fn mark_saved(&mut self, id: &DocumentId) -> Result<(), StoreError> {
        match self.get_mut(id) {
            Some(doc) => {
                doc.mark_saved();
                Ok(())
            }
            None => Err(StoreError::UnknownDocument(id.clone())),
        }
    }

    /// 另存为：只改路径，`DocumentId` 不变（tab / 结果集 / 书签全部继续有效）
    pub fn save_as(&mut self, id: &DocumentId, path: PathBuf) -> Result<(), StoreError> {
        match self.get_mut(id) {
            Some(doc) => {
                doc.set_path(Some(path));
                Ok(())
            }
            None => Err(StoreError::UnknownDocument(id.clone())),
        }
    }

    fn index_of(&self, id: &DocumentId) -> Option<usize> {
        self.docs.iter().position(|d| d.id() == id)
    }
}
