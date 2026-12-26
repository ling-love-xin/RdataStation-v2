# RdataStation v2 文档总览

> 本目录是项目的所有文档：架构设计、迁移指南、测试报告、竞品分析等。

## 目录结构

```
docs/
├── README.md                    # 本文件（总览）
├── CHANGELOG.md                 # 版本变更记录
├── project-progress.md          # 项目进度与计划
├── backlog.md                   # 跨领域工程待办索引（优先级 / 依赖 / 验收口径）
├── architecture/                # 架构设计（核心文档）
│   ├── audits/                  # 审计程序与各类审计报告
│   ├── dependencies/            # 依赖台账：核心包升级评估、私有 patch、重复依赖
│   ├── runtime/                 # 运行时与数据目录、日志
│   └── <模块>/                  # 各模块的 README / 架构 / 原型 / 开发方案
├── business/                    # 对外业务向说明（业务定位、场景、硬指标）
├── release/                     # 发布说明（notes/RDS-beta-<版本>.md）
├── migration/                   # v1 → v2 迁移记录
├── reports/                     # 测试报告
├── analysis/                    # 竞品分析、调研（不入库）
└── tmp/                         # 临时产物（不入库）
```

## 快速导航

### 1. 架构设计（`architecture/`）
**先读这个：**
- [`overview.md`](architecture/overview.md) - 架构总览
- [`core-design-current.md`](architecture/core-design-current.md) - 核心设计现状版
- [`module-status.md`](architecture/module-status.md) - 模块状态与测试基线

**按模块：**
| 模块 | 说明 | 文档入口 |
|------|------|----------|
| 连接 | 数据源连接管理 | [`connection/README.md`](architecture/connection/README.md) |
| 数据库导航 | 数据源管理与元数据浏览 | [`database/README.md`](architecture/database/README.md) |
| 编辑器 | SQL 编辑器 | [`editor/README.md`](architecture/editor/README.md) |
| 草稿箱 | 项目工作区 | [`scratchpad/README.md`](architecture/scratchpad/README.md) |
| 洞察 | 数据分析与洞察 | [`insight/README.md`](architecture/insight/README.md) |
| Mock | 测试数据生成 | [`mock/README.md`](architecture/mock/README.md) |
| 资产库 | 分析存档与复现 | [`analytics_resource/README.md`](architecture/analytics_resource/README.md) |
| 项目管理 | 项目与实例 | [`project/README.md`](architecture/project/README.md) |
| 设置 | 设置系统 | [`settings/settings-architecture.md`](architecture/settings/settings-architecture.md) |
| 主题 | 主题与配色 | [`theme/theme-design.md`](architecture/theme/theme-design.md) |
| 布局 | 工作台布局 | [`layout/layout-design.md`](architecture/layout/layout-design.md) |
| 插件 | 插件系统 | [`plugin/README.md`](architecture/plugin/README.md) |
| 通知 | 通知系统（新） | [`notification-crate-design.md`](architecture/notification-crate-design.md) |
| 联邦查询 | 多源跨源查询 | [`federation/README.md`](architecture/federation/README.md) |
| 文件元数据 | 外部文件的元信息与指纹 | [`file-meta/README.md`](architecture/file-meta/README.md) |
| SQL 语言服务 | 方言 / 语法服务 / EXPLAIN | [`sql/sql-language-service-architecture.md`](architecture/sql/sql-language-service-architecture.md) |
| 界面规范 | 设计系统与样式统一 | [`ui/design-spec.md`](architecture/ui/design-spec.md) |
| 审计 | 审计程序与报告 | [`audits/audit-program.md`](architecture/audits/audit-program.md) |
| 依赖台账 | 升级评估与私有 patch | [`dependencies/dependency-strategy.md`](architecture/dependencies/dependency-strategy.md) |
| 发布 | 发布流水线 | [`release/release-pipeline.md`](architecture/release/release-pipeline.md) |
| 发布 | 性能预算与可回归基线 | [`release/perf-budget.md`](architecture/release/perf-budget.md) |
| 发布 | 埋点 / 探针 / 脚手架存量盘点 | [`release/instrumentation-inventory.md`](architecture/release/instrumentation-inventory.md) |

### 2. 业务说明（`business/`）
- [`README.md`](business/README.md) - 对外业务向：定位、三个场景、硬指标、明确不做什么（不含实现细节）

### 3. 发布说明（`release/`）
- [`README.md`](release/README.md) - 发布流程入口
- `release/notes/RDS-beta-<版本>.md` - 每个 beta 的变更与验证口径

### 4. 迁移指南（`migration/`）
- v1 → v2 迁移记录与命令退役

### 5. 测试报告（`reports/`）
- 各模块的测试报告与性能基线

### 6. 竞品分析（`analysis/`）
- 竞品深度调研（不入库）
- 参考项目：navop / zqlz / dbflux / dbui / sqlab / DBeaver / DataGrip

### 7. 工程待办（`backlog.md`）
- [`backlog.md`](backlog.md) - 跨领域待办总入口：优先级、依赖图、每项验收口径；只索引，不复制各领域台账正文

## 文档约定

### 模块文档集（每个功能模块应具备）
| 类型 | 作用 | 命名示例 |
|------|------|----------|
| 模块入口 | 从哪开始读 | `README.md` |
| 原型设计 | 长什么样 | `*-prototype-design.md` |
| 可交互原型 | 可切换的视觉稿 | `*-prototype.html` |
| 架构与设计理念 | 为什么这样设计 | `*-architecture.md` |
| 开发方案 | 做什么、做到哪 | `*-dev-plan.md` |
| 使用手册 | 怎么用 | `*-user-guide.md` |
| 一页看懂 | 可贴版总结 | `*-showcase.md` |

### 不入库的目录
- `docs/tmp/` - 临时分析产物、日志、截图
- `docs/analysis/` - 竞品研究、过程性调研
- `docs/**/_backup/` - 版本备份
- `docs/**/_shots/` - 截图

### 文档新鲜度：现行文档 vs 冻结历史

| 类别 | 例子 | 路径引用怎么维护 |
|------|------|------------------|
| **现行文档**（随代码改） | 各模块 `README.md`、`*-architecture.md`、`overview.md`、`module-status.md`、`driver-capability-matrix.md` | 引用源码必须写**当前路径**；改代码搬了文件就顺手改。例外：文首已挂「时点/路径」标记的（`editor/editor-architecture.md`、`data-layer-wiring-matrix.md`）结构看新文档，路径按对照表换算 |
| **冻结历史**（记录当时事实） | `module-status.md` 的事件日志段、`*-dev-plan.md` 的进度段、`migration/**`、`release/notes/**`、`reports/**` | **不追改**：正文里的路径是当时的真相，改写等于篡改历史 |

拆分前的旧路径（如 `crates/editor/src/**`、`crates/engine/src/driver/**`）现在在哪，
统一查 [`architecture/path-migration-map.md`](architecture/path-migration-map.md)——
该表由 git 改名记录生成，不靠文件名猜测。

## 阅读顺序建议

1. **新人入门**：`architecture/overview.md` → `architecture/core-design-current.md` → 按需进入具体模块
2. **改某个模块**：先读该模块的 `README.md` → 再读 `architecture.md` → 最后看 `dev-plan.md`
3. **了解项目进度**：`project-progress.md` → `architecture/module-status.md`

## 相关链接

- 仓库根目录：`../README.md`（项目介绍）
- 各 crate 内的 `README.md`：该模块的入口与特点提炼
