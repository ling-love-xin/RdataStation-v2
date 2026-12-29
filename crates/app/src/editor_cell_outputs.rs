// 责任: 分析模式的**逐格输出存储**（刀 D-3 第一段）——按执行句柄记住每一格的运行态
//       （Running / Done / Failed / Cancelled / Stale）、流式累积文本与终态信封，供底部卡片栈按格读。
//
// 口径:
//   - 键是**执行句柄** `cell-{index}-{seq}`（`editor_adapter::run_cell` 生成），不是格号：
//     格号会随上方插入分隔行而移动，句柄不会；
//   - 但"同一格重跑"要让位：`started` 到来时先摘掉同文档同 `index` 的旧卡——Jupyter 语义是
//     一格一份输出，否则重跑十次会堆十张卡；
//   - 只认 `cell-` 前缀的句柄：单文档执行（`run-N`）不该出现在这本账里，SQL 结果区管它；
//   - **陈旧不在本模块算**：判陈旧要正文（`cell_scan` 的 marker + body 哈希），存储拿不到文本；
//     宿主重扫后调 `stamp` 盖指纹、`is_stale` 比对。这里不读文档、不猜格号；
//   - 不通知、不重绘：谁写谁标脏（泵把写入次数与受影响的文档交出去），下一帧重画由宿主决定。
//
// 不拆理由: 状态机、句柄解析、陈旧比对共用同一份「格卡」定义；拆开会让三处对同一张卡
// 各写一套字段，迟早出现"泵认为 Done、卡片认为 Running"这类两套真相。

use std::collections::HashMap;

use editor_model::cell_scan;
use editor_model::ids::DocumentId;
use editor_model::result::{Envelope, Outcome, StreamChunk};

/// 句柄前缀（与 `editor_adapter::run_cell` 的 `cell-{index}-{seq}` 是同一个口径）
const CELL_PREFIX: &str = "cell-";

/// 格正文的指纹（FNV-1a 64）
///
/// 为什么不用 `std::hash::DefaultHasher`：它的算法与种子是**未承诺稳定**的实现细节，
/// 换个 Rust 版本就可能算出别的数，而指纹要跨"跑的那一刻 / 重扫的那一刻"比对，
/// 中间隔着任意长的编辑时间。FNV-1a 是两个常数 + 异或乘，行为写在纸面上，永不变。
pub fn fingerprint(body: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in body.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 整篇文本按 `# %%` 切开后每一格正文的指纹（下标即格号）
///
/// 只取**正文**：标题 / 语言提示改了不改输出（输出是代码跑出来的），改了分隔行位置
/// 会让指纹跟着换格号——那由 `rescan` 的 `prune` 兜。
pub fn fingerprints(text: &str) -> Vec<u64> {
    cell_scan::scan(text)
        .iter()
        .map(|span| fingerprint(&text[span.body.clone()]))
        .collect()
}

/// 一次重扫的结果
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rescan {
    /// 因正文变了被标成 `Stale` 的张数
    pub marked: usize,
    /// 因格已不存在被删掉的张数
    pub pruned: usize,
}

impl Rescan {
    /// 这一趟有没有改动（宿主据此决定要不要重绘）
    pub fn touched(self) -> bool {
        self.marked + self.pruned > 0
    }
}

/// 一张格卡当前处在什么状态
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellState {
    /// 已受理、还在跑（`Started` 到了、终态没到）
    Running,
    /// 跑完且成功
    ///
    /// 执行序号 `In[n]` **不在这里**：它是"这次执行是这份文档的第几次"，属于执行身份，
    /// 失败 / 取消的卡同样占号（Jupyter 的 `In[n]` 就是这么排的）。序号挂在
    /// [`CellOutput::in_n`] 上，卡头照着摆。
    Done { elapsed_ms: Option<u64> },
    /// 失败（原文，不加工）
    Failed(String),
    /// 用户取消
    Cancelled,
    /// 格内容在跑完之后变过：输出是旧的（不隐藏，卡片上挂"内容已变"徽标）
    Stale,
}

/// 一格的一次执行（重跑会换一张新卡，旧的按 `index` 摘掉）
#[derive(Debug, Clone, PartialEq)]
pub struct CellOutput {
    pub document: DocumentId,
    /// 执行句柄（取消反查 / 日志用）
    pub cell: String,
    /// 格号（0 基；卡片排序与"跳格"读它）
    pub index: usize,
    pub state: CellState,
    /// 终态信封（富输出渲染读 `Outcome`；运行中为 `None`）
    pub outcome: Option<Outcome>,
    /// 流式累积（`Chunk` 边到边拼；终态是 `Stream` 而在跑时没收到块时用终态拼一次）
    pub stream: String,
    /// 跑这一格时正文的指纹（宿主盖；`None` = 还没盖，判不了陈旧）
    fingerprint: Option<u64>,
    /// 执行序号（`In[n]`，1 基；`None` = 这条还不是格句柄 / 账里没给过号）
    ///
    /// 由本账按**文档**发号（`counters`），发号点在"卡被建起来"那一刻（`Started` 到账，
    /// 或后端从不发 `Started` 时的第一段块 / 终态）——对齐 Jupyter：`In[n]` 在执行开跑
    /// 时就定下来，不是跑完才补。同一格重跑换新卡，也就换新号。
    in_n: Option<u64>,
}

impl CellOutput {
    /// 这张卡对应正文的指纹（宿主盖过才有）
    pub fn fingerprint(&self) -> Option<u64> {
        self.fingerprint
    }

    /// 这张卡是这份文档的第几次执行（`In[n]`；`None` = 没发过号）
    pub fn in_n(&self) -> Option<u64> {
        self.in_n
    }

    /// 正文指纹对不上 → 这张卡的输出是旧的
    ///
    /// 还在跑的卡不判陈旧：它跑的就是当前正文（用户中途改了正文，结果到账后下一次重扫再判）。
    pub fn is_stale(&self, current: u64) -> bool {
        if matches!(self.state, CellState::Running) {
            return false;
        }
        self.fingerprint.is_some_and(|known| known != current)
    }
}

/// 一批「全部运行」跑到哪了（排程进度，不是格的输出）
///
/// 为什么记在格账里：唯一读它的是逐格输出宿主，而宿主手上只有这一份 `Rc`（`ExecPump::cells`）。
/// 再开一份共享状态要把它同时塞进泵、宿主与网关三处，三处任一处漏装就是"进度永远不动"。
///
/// `done` 只数**收过终态**的格（失败也算跑过）；`total` 是这一批排了多少格（可执行格数，
/// 不是全篇格数——说明格不排，报进去会显得"永远跑不完"）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunProgress {
    pub done: usize,
    pub total: usize,
    /// 收尾原因：`false` = 还在跑，`true` = 提前停了（失败 / 取消）
    ///
    /// 只留一个布尔：完整那句（"第 4 格失败，已停止：…"）在日志与失败卡上，
    /// 状态栏只报"已停止"——一段话塞进状态栏会挤掉真正要看的东西。
    pub stopped: bool,
}

/// 按 `(文档, 句柄)` 存的格卡表
#[derive(Debug, Default)]
pub struct CellOutputs {
    map: HashMap<(DocumentId, String), CellOutput>,
    /// 已提交、卡片还没建起来时的正文指纹（键 = 文档 + 格号）
    ///
    /// 提交与 `Started` 之间有一段时间（请求要过执行通道），这段时间用户的编辑不该算进
    /// "跑的是哪段正文"——所以指纹在**提交那一刻**就定下来，`started` 建卡时取走。
    pending: HashMap<(DocumentId, usize), u64>,
    /// 「全部运行」的进度（每份文档一条；跑完 / 清文档时摘掉）
    runs: HashMap<DocumentId, RunProgress>,
    /// 每份文档已发到第几个执行序号（`In[n]`；清输出**不**回零——那是会话计数）
    counters: HashMap<DocumentId, u64>,
}

impl CellOutputs {
    pub fn new() -> Self {
        Self::default()
    }

    /// 句柄 → 格号（`cell-3-17` → 3）；不是格句柄返回 `None`
    ///
    /// 只认第一段是数字、第二段是序号的三段式；`cell-3` / `cell-x-1` 一律不认（宁可不认，
    /// 也不把单文档的句柄混进来）。
    pub fn index_of(handle: &str) -> Option<usize> {
        let rest = handle.strip_prefix(CELL_PREFIX)?;
        let (index, seq) = rest.split_once('-')?;
        let index = index.parse::<usize>().ok()?;
        (!seq.is_empty() && seq.chars().all(|c| c.is_ascii_digit())).then_some(index)
    }

    /// 给这份文档的下一次执行发号（`In[1]` / `In[2]` …）
    ///
    /// 唯一发号口：所有建卡路径都从这里取号，序号才不会一处跳号一处重号。
    fn take_in_n(&mut self, document: &DocumentId) -> u64 {
        let next = self.counters.entry(document.clone()).or_insert(0);
        *next += 1;
        *next
    }

    /// 受理一格：置 `Running`，并摘掉同文档同格号的旧卡（重跑让位）
    ///
    /// 返回 `false` = 不是格句柄（本账不管）。
    pub fn started(&mut self, document: &DocumentId, handle: &str) -> bool {
        let Some(index) = Self::index_of(handle) else {
            return false;
        };
        self.map.retain(|(known_document, known_handle), _| {
            known_document != document || Self::index_of(known_handle) != Some(index)
        });
        // 提交时定下的指纹此刻才有着落（`intend` 在受理之前，见字段注释）
        let fingerprint = self.pending.remove(&(document.clone(), index));
        let in_n = Some(self.take_in_n(document));
        self.map.insert(
            (document.clone(), handle.to_string()),
            CellOutput {
                document: document.clone(),
                cell: handle.to_string(),
                index,
                state: CellState::Running,
                outcome: None,
                stream: String::new(),
                fingerprint,
                in_n,
            },
        );
        true
    }

    /// 提交一格前记下"跑的是哪段正文"的指纹（`Started` 到账时由 `started` 取走）
    ///
    /// 返回 `false` = 不是格句柄。同一格重复提交时后一次覆盖前一次：以最后一次受理的为准。
    pub fn intend(&mut self, document: &DocumentId, handle: &str, fingerprint: u64) -> bool {
        let Some(index) = Self::index_of(handle) else {
            return false;
        };
        self.pending.insert((document.clone(), index), fingerprint);
        true
    }

    /// 途中一段输出：追加到该格的流；卡还没建（后端没发 `Started`）就补建
    ///
    /// 返回 `false` = 不是格句柄或空块（空串不产文本，但空行照收——`print()` 的输出就是空行）。
    pub fn chunk(&mut self, document: &DocumentId, handle: &str, chunk: &StreamChunk) -> bool {
        let Some(index) = Self::index_of(handle) else {
            return false;
        };
        let key = (document.clone(), handle.to_string());
        if !self.map.contains_key(&key) {
            let fingerprint = self.pending.remove(&(document.clone(), index));
            let in_n = Some(self.take_in_n(document));
            self.map.insert(
                key.clone(),
                CellOutput {
                    document: document.clone(),
                    cell: handle.to_string(),
                    index,
                    state: CellState::Running,
                    outcome: None,
                    stream: String::new(),
                    fingerprint,
                    in_n,
                },
            );
        }
        let Some(entry) = self.map.get_mut(&key) else {
            return false;
        };
        // stderr 与 stdout 拼进同一段文本：卡片正文是一段等宽文本，不在这里分色
        // （分色要有行级来源，`Stream` 位得跟着行存；等真需要再升成 Vec<(Stream, String)>）
        entry.stream.push_str(chunk.text());
        !chunk.text().is_empty()
    }

    /// 终态到账：写状态与信封；`Started` 没到过的句柄也会补建（进程后端可能从不发 `Started`）
    ///
    /// 返回 `false` = 不是格句柄。
    pub fn finish(&mut self, envelope: &Envelope) -> bool {
        let handle = envelope.handle();
        let Some(index) = Self::index_of(handle) else {
            return false;
        };
        let document = envelope.document();
        let key = (document.clone(), handle.to_string());
        if !self.map.contains_key(&key) {
            let fingerprint = self.pending.remove(&(document.clone(), index));
            let in_n = Some(self.take_in_n(document));
            self.map.insert(
                key.clone(),
                CellOutput {
                    document: document.clone(),
                    cell: handle.to_string(),
                    index,
                    state: CellState::Running,
                    outcome: None,
                    stream: String::new(),
                    fingerprint,
                    in_n,
                },
            );
        }
        let Some(entry) = self.map.get_mut(&key) else {
            return false;
        };
        entry.state = match envelope.outcome() {
            Outcome::Error(reason) => CellState::Failed(reason.clone()),
            Outcome::Cancelled => CellState::Cancelled,
            _ => CellState::Done {
                elapsed_ms: envelope.elapsed_ms(),
            },
        };
        entry.outcome = Some(envelope.outcome().clone());
        // 跑时一个块都没收到、终态却是流：用终态的块拼一次（否则卡片正文是空的）
        if entry.stream.is_empty()
            && let Some(Outcome::Stream(chunks)) = entry.outcome.as_ref()
        {
            let text: String = chunks.iter().map(StreamChunk::text).collect();
            entry.stream = text;
        }
        true
    }

    /// 给某格刚跑完的卡盖正文指纹（宿主重扫后调用）
    ///
    /// 只盖**最近一次**执行（同格号的卡只有一张，见 `started` 的让位口径）。
    /// 返回盖了几张（0 = 这一格没有输出卡）。
    pub fn stamp(&mut self, document: &DocumentId, index: usize, fingerprint: u64) -> usize {
        let mut stamped = 0;
        for output in self.map.values_mut() {
            if &output.document == document && output.index == index {
                output.fingerprint = Some(fingerprint);
                stamped += 1;
            }
        }
        stamped
    }

    /// 按现行指纹判陈旧并落成 `Stale`；返回标了几张
    ///
    /// 只在"确实变了"时改状态：没盖过指纹的卡不判（不知道跑的是哪段正文，不能凭空说它旧）。
    pub fn mark_stale(&mut self, document: &DocumentId, index: usize, current: u64) -> usize {
        let mut marked = 0;
        for output in self.map.values_mut() {
            if &output.document != document || output.index != index {
                continue;
            }
            if output.is_stale(current) && output.state != CellState::Stale {
                output.state = CellState::Stale;
                marked += 1;
            }
        }
        marked
    }

    /// 重扫一次：正文变了的卡标陈旧、格没了的卡删掉
    ///
    /// 这是"编辑之后"的唯一入口（宿主在正文变更事件里调）：调用方给**当前整篇文本**，
    /// 本模块自己切格、算指纹、对账——切分判据只有 `cell_scan` 一份，不在这里再写一遍。
    ///
    /// 没盖过指纹的卡不判陈旧（不知道它跑的是哪段正文，不能凭空说它旧）：那不是漏判，
    /// 是"提交侧没经过 `intend`"的如实结果（例如卡片是从旧会话恢复的）。
    pub fn rescan(&mut self, document: &DocumentId, text: &str) -> Rescan {
        let current = fingerprints(text);
        let mut outcome = Rescan::default();
        // 先裁剪：格没了就不该再参与比对（否则删掉一格后，后面那些格的指纹会整体错位）
        let live: Vec<usize> = (0..current.len()).collect();
        outcome.pruned = self.prune(document, &live);
        for (index, fingerprint) in current.iter().enumerate() {
            outcome.marked += self.mark_stale(document, index, *fingerprint);
        }
        outcome
    }

    /// 正在跑的那一格（0 基；`None` = 这份文档此刻没有格在跑）
    ///
    /// 判据是卡自己的状态（`Started` 到了、终态没到），不是宿主记的"我刚提交过"：
    /// 提交被通道拒掉、进程崩掉之后，卡会以失败 / 取消收尾，这里自然回到 `None`。
    /// 同一时刻只可能有一格在跑（内核侧串行），真有并列就报格号最小的那张。
    pub fn running(&self, document: &DocumentId) -> Option<usize> {
        self.map
            .values()
            .filter(|output| &output.document == document)
            .filter(|output| matches!(output.state, CellState::Running))
            .map(|output| output.index)
            .min()
    }

    /// 一份文档的卡，按格号升序（同格号不可能有多张，见 `started`）
    pub fn cells(&self, document: &DocumentId) -> Vec<&CellOutput> {
        let mut cells: Vec<&CellOutput> = self
            .map
            .values()
            .filter(|output| &output.document == document)
            .collect();
        cells.sort_by_key(|output| (output.index, output.cell.clone()));
        cells
    }

    /// 开一批「全部运行」：`total` = 这一批排了多少格
    ///
    /// 重复开始（用户连点「全部运行」）直接覆盖：新一批的进度才是用户此刻关心的事实。
    pub fn begin_run(&mut self, document: &DocumentId, total: usize) {
        self.runs.insert(
            document.clone(),
            RunProgress {
                done: 0,
                total,
                stopped: false,
            },
        );
    }

    /// 一格收了终态：`done + 1`（封顶 `total`；排程器保证不超发，封顶只是防御）
    ///
    /// 没有在跑的批次时什么也不做（单格执行不该凭空长出一条进度）。
    pub fn settle_run(&mut self, document: &DocumentId) {
        if let Some(run) = self.runs.get_mut(document) {
            run.done = (run.done + 1).min(run.total);
        }
    }

    /// 收尾：`stopped = true` 留一条"已停止"，`false`（全跑完）直接摘掉
    ///
    /// 全跑完还挂一条"已跑 6/6"是噪声——跑完了就是没有悬而未决的事实。
    pub fn finish_run(&mut self, document: &DocumentId, stopped: bool) {
        if stopped {
            if let Some(run) = self.runs.get_mut(document) {
                run.stopped = true;
            }
        } else {
            self.runs.remove(document);
        }
    }

    /// 这一份的批次进度（宿主每拍读一次推给状态栏）
    pub fn run(&self, document: &DocumentId) -> Option<RunProgress> {
        self.runs.get(document).copied()
    }

    /// 按句柄取一张卡
    pub fn get(&self, document: &DocumentId, handle: &str) -> Option<&CellOutput> {
        self.map.get(&(document.clone(), handle.to_string()))
    }

    /// 有没有任何格卡（宿主判"要不要画卡片栈"）
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// 关文档 / 重开时清空
    pub fn clear_document(&mut self, document: &DocumentId) -> usize {
        let before = self.map.len();
        self.map.retain(|(known, _), _| known != document);
        self.pending.retain(|(known, _), _| known != document);
        self.runs.remove(document);
        before - self.map.len()
    }

    /// 重扫后裁掉已经不存在的格（分隔行被删掉的那些）
    ///
    /// `live` 是当前文本里的格号集合。返回删掉的张数。不裁陈旧——内容变了但格还在的，
    /// 走 `mark_stale`（卡片留着、挂徽标），那是另一件事。
    pub fn prune(&mut self, document: &DocumentId, live: &[usize]) -> usize {
        let before = self.map.len();
        self.map
            .retain(|_, output| &output.document != document || live.contains(&output.index));
        self.pending
            .retain(|(known, index), _| known != document || live.contains(index));
        before - self.map.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_model::result::{Outcome, Stream, StreamChunk};

    fn doc() -> DocumentId {
        DocumentId::new("note-1")
    }

    fn envelope(handle: &str, outcome: Outcome, elapsed: Option<u64>) -> Envelope {
        Envelope::new(doc().as_str(), handle, elapsed, outcome)
            .with_meta(editor_model::result::ExecMeta::default())
    }

    #[test]
    fn only_cell_handles_enter_the_ledger() {
        assert_eq!(CellOutputs::index_of("cell-0-1"), Some(0));
        assert_eq!(CellOutputs::index_of("cell-12-340"), Some(12));
        assert_eq!(CellOutputs::index_of("run-7"), None);
        assert_eq!(CellOutputs::index_of("cell-3"), None);
        assert_eq!(CellOutputs::index_of("cell-x-1"), None);
        assert_eq!(CellOutputs::index_of("cell-1-x"), None);

        let mut cells = CellOutputs::new();
        assert!(!cells.started(&doc(), "run-7"), "单文档句柄不进格账");
        assert!(cells.is_empty());
    }

    #[test]
    fn a_rerun_takes_over_the_same_cell_instead_of_stacking_cards() {
        let mut cells = CellOutputs::new();
        cells.started(&doc(), "cell-1-1");
        cells.chunk(
            &doc(),
            "cell-1-1",
            &StreamChunk::new(Stream::Stdout, "old\n"),
        );
        cells.started(&doc(), "cell-1-2");

        let cards = cells.cells(&doc());
        assert_eq!(cards.len(), 1, "重跑换新卡，旧卡让位");
        assert_eq!(cards[0].cell, "cell-1-2");
        assert_eq!(cards[0].state, CellState::Running);
        assert!(cards[0].stream.is_empty(), "新卡不带上一轮的流");
    }

    #[test]
    fn chunks_accumulate_and_a_finished_stream_backfills_an_empty_one() {
        let mut cells = CellOutputs::new();
        cells.started(&doc(), "cell-0-1");
        cells.chunk(&doc(), "cell-0-1", &StreamChunk::new(Stream::Stdout, "a"));
        cells.chunk(&doc(), "cell-0-1", &StreamChunk::new(Stream::Stderr, "b\n"));
        assert_eq!(
            cells.get(&doc(), "cell-0-1").map(|c| c.stream.as_str()),
            Some("ab\n")
        );

        // 另一格：跑时没收到块，终态是 Stream → 用终态拼
        cells.finish(&envelope(
            "cell-1-1",
            Outcome::Stream(vec![StreamChunk::new(Stream::Stdout, "done\n")]),
            Some(12),
        ));
        let card = cells.get(&doc(), "cell-1-1").expect("补建");
        assert_eq!(card.stream, "done\n");
        assert_eq!(
            card.state,
            CellState::Done {
                elapsed_ms: Some(12)
            }
        );
        assert_eq!(card.in_n(), Some(2), "第一格占 In[1]，这一格是 In[2]");
    }

    #[test]
    fn in_n_is_a_per_document_counter_that_survives_reruns_and_failures() {
        let mut cells = CellOutputs::new();
        let other = DocumentId::new("note-2");

        cells.started(&doc(), "cell-0-1");
        assert_eq!(
            cells.get(&doc(), "cell-0-1").and_then(CellOutput::in_n),
            Some(1),
            "受理即占号（不等跑完）"
        );
        // 失败也占号：下一格是 In[3]，不跳回 In[1]
        cells.finish(&envelope("cell-1-1", Outcome::Error("boom".into()), None));
        assert_eq!(
            cells.get(&doc(), "cell-1-1").and_then(CellOutput::in_n),
            Some(2)
        );
        // 同一格重跑换新卡，也就换新号
        cells.started(&doc(), "cell-0-2");
        assert_eq!(
            cells.get(&doc(), "cell-0-2").and_then(CellOutput::in_n),
            Some(3),
            "重跑换新号，不沿用上一张卡"
        );
        // 另一份文档自己从 1 数
        cells.finish(
            &Envelope::new(
                other.as_str(),
                "cell-0-1",
                None,
                Outcome::Message("ok".into()),
            )
            .with_meta(editor_model::result::ExecMeta::default()),
        );
        assert_eq!(
            cells.get(&other, "cell-0-1").and_then(CellOutput::in_n),
            Some(1),
            "序号按文档各记各的"
        );
        // 清输出不回零：这是会话计数，不是"当前有几张卡"
        cells.clear_document(&doc());
        cells.started(&doc(), "cell-0-3");
        assert_eq!(
            cells.get(&doc(), "cell-0-3").and_then(CellOutput::in_n),
            Some(4),
            "清掉输出后序号继续往下走"
        );
    }

    #[test]
    fn failure_and_cancel_are_told_apart() {
        let mut cells = CellOutputs::new();
        cells.finish(&envelope("cell-0-1", Outcome::Error("boom".into()), None));
        cells.finish(&envelope("cell-1-1", Outcome::Cancelled, None));

        assert_eq!(
            cells.get(&doc(), "cell-0-1").map(|c| c.state.clone()),
            Some(CellState::Failed("boom".into()))
        );
        assert_eq!(
            cells.get(&doc(), "cell-1-1").map(|c| c.state.clone()),
            Some(CellState::Cancelled)
        );
    }

    #[test]
    fn stale_needs_a_stamped_fingerprint_and_never_touches_a_running_card() {
        let mut cells = CellOutputs::new();
        cells.started(&doc(), "cell-0-1");
        // 没盖指纹：说不清跑的是哪段正文，不判旧
        assert_eq!(cells.mark_stale(&doc(), 0, 99), 0);

        cells.finish(&envelope("cell-0-1", Outcome::Message("ok".into()), None));
        assert_eq!(cells.stamp(&doc(), 0, 7), 1);
        assert_eq!(cells.mark_stale(&doc(), 0, 7), 0, "指纹一致不算陈旧");
        assert_eq!(cells.mark_stale(&doc(), 0, 8), 1);
        assert_eq!(
            cells.get(&doc(), "cell-0-1").map(|c| c.state.clone()),
            Some(CellState::Stale)
        );

        // 还在跑的卡不判陈旧
        cells.started(&doc(), "cell-2-5");
        assert_eq!(cells.mark_stale(&doc(), 2, 999), 0);
    }

    #[test]
    fn cards_sort_by_cell_index_and_prune_drops_the_gone_ones() {
        let mut cells = CellOutputs::new();
        for handle in ["cell-2-1", "cell-0-2", "cell-1-3"] {
            cells.finish(&envelope(handle, Outcome::Message("ok".into()), None));
        }
        let order: Vec<usize> = cells.cells(&doc()).iter().map(|c| c.index).collect();
        assert_eq!(order, vec![0, 1, 2], "卡片按格号排，不按到账顺序");

        assert_eq!(cells.prune(&doc(), &[0, 2]), 1, "第 1 格没了（分隔行被删）");
        assert_eq!(cells.len(), 2);
        assert_eq!(cells.clear_document(&doc()), 2);
        assert!(cells.is_empty());
    }

    // 指纹口径、提交-受理的指纹交接、重扫（标陈旧 / 裁格）三条在
    // `tests/editor_cell_outputs.rs` 里跑——只用公开面，不必占 lib test 的编译通道。

    #[test]
    fn run_progress_counts_settled_cells_and_goes_away_when_done() {
        let mut cells = CellOutputs::new();
        assert_eq!(cells.run(&doc()), None, "没开批次就没有进度");

        cells.begin_run(&doc(), 3);
        assert_eq!(
            cells.run(&doc()),
            Some(RunProgress {
                done: 0,
                total: 3,
                stopped: false
            })
        );

        // 单格执行不该凭空长进度
        cells.settle_run(&DocumentId::new("other"));
        assert_eq!(cells.run(&DocumentId::new("other")), None);

        cells.settle_run(&doc());
        assert_eq!(cells.run(&doc()).map(|run| run.done), Some(1));
        // 封顶：排程器保证不超发，超了也不报 4/3
        for _ in 0..5 {
            cells.settle_run(&doc());
        }
        assert_eq!(cells.run(&doc()).map(|run| run.done), Some(3));

        // 全跑完：进度摘掉（跑完了没有悬而未决的事实）
        cells.finish_run(&doc(), false);
        assert_eq!(cells.run(&doc()), None);
    }

    #[test]
    fn a_stopped_run_keeps_its_numbers_until_the_document_is_cleared() {
        let mut cells = CellOutputs::new();
        cells.begin_run(&doc(), 4);
        cells.settle_run(&doc());
        cells.settle_run(&doc());
        cells.finish_run(&doc(), true);
        assert_eq!(
            cells.run(&doc()),
            Some(RunProgress {
                done: 2,
                total: 4,
                stopped: true
            }),
            "停了要留一句\"跑到这就停了\""
        );

        // 下一条单格执行不清它（用户还要看得见"停在哪"）；关文档才清
        cells.clear_document(&doc());
        assert_eq!(cells.run(&doc()), None);
    }
}
