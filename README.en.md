<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/public/rds-icon-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="assets/public/rds-icon-light.png">
  <img alt="RdataStation" src="assets/public/rds-icon-light.png" width="88">
</picture>

<h1>RdataStation v2</h1>

**A local-first workstation for database analysis and querying**

*Analysis begins where the query ends.*
*取数立本，分析明道；数不虚取，析不妄断。*

[![Rust](https://img.shields.io/badge/Rust-edition%202024-000000?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![GPUI-kit](https://img.shields.io/badge/GPUI--kit-0.12.0-4B8BBE)](https://gpui-kit.com)
[![DuckDB](https://img.shields.io/badge/DuckDB-2.0.1-FFF000)](https://duckdb.org)
[![SQLite](https://img.shields.io/badge/SQLite-rusqlite-003B57?logo=sqlite&logoColor=white)](https://sqlite.org)
[![Crates](https://img.shields.io/badge/workspace-35%20crates-6E4AFF)](#architecture)
[![Status](https://img.shields.io/badge/status-beta-blue)](#release--verification-progress)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

[简体中文](README.md) · **English**

<br>

<img alt="RdataStation v2 in action: insight · asset archive · SQL editor · scratchpad search · mock data · database navigator" src="assets/screenshots/RDS-beta-0.2.18/readme-scroll.gif" width="920">

<sub>Six screens in rotation: insight · asset archive · SQL editor · scratchpad search · mock data · database navigator (Windows · dark theme) · <a href="#screenshots-actual-app">see all screenshots ↓</a></sub>

</div>

---

> **The query finished. Now what?**
>
> Export to CSV → Excel chokes on it → switch to Python and write pandas → paste into Jupyter…
> RdataStation v2 exists to close that gap: **keep the work that happens *after* the query inside one tool.**

## Contents

- [What this is](#what-this-is)
- [Ten highlights](#ten-highlights)
- [Screenshots (actual app)](#screenshots-actual-app)
- [UI preview (design prototypes)](#ui-preview-design-prototypes)
- [One main line: from connection to conclusion](#one-main-line-from-connection-to-conclusion)
- [Architecture](#architecture)
- [Modules & progress](#modules--progress)
- [How it compares](#how-it-compares)
- [Tech stack](#tech-stack)
- [Quick start](#quick-start)
- [Quality & verification](#quality--verification)
- [Documentation map](#documentation-map)
- [Roadmap & known boundaries](#roadmap--known-boundaries)
- [Credits & notes](#credits--notes)

## What this is

RdataStation v2 is a desktop database workbench rebuilt on **Rust + GPUI-kit**: a single application, 35 crates organized by business capability, dependencies pointing strictly downward with no cycles, and **no telemetry, no cloud sync, no accounts**.

It does not try to be "yet another do-everything database client." It concentrates on three stages that are usually split apart:

| Stage | How it's usually done | How RdataStation does it |
| --- | --- | --- |
| **Getting data** | Connect, browse, write SQL | The same — but with a thick foundation: 4 engine families · three-tier metadata cache · paginated large schemas |
| **Analyzing** | Export to Excel / pandas / Jupyter | **One click sends a result set into local DuckDB** (without re-running the source query) · column / table / schema profiling · TOML rule engine |
| **Keeping evidence** | Results scattered in temp files | An **asset archive**: read-only, versioned, with provenance and a sha256 fingerprint — reproducible |

Two supporting pieces round it out: a **scratchpad** (a project-private exploration area) and **mock data generation** (turn a table's *structure* into usable test data — written only into the analysis engine, never back to the source database).

### Explicitly out of scope

Charts / dashboards / reports (left to the plugin ecosystem) · cross-source writes · in-grid result editing · an ODBC / ADBC backbone · filling empty states with fabricated data.

### Project size

| Metric | Value |
| --- | --- |
| Workspace crates | **35** (34 business/foundation crates + the `app` assembly layer) |
| Rust code | **606,026 physical lines** (562,730 non-blank) across 1,483 `.rs` files (`crates/`, excluding `target/`, the `v1/` archive and `vendor/`; measured on this machine, 2026-12-06) |
| Migration assets | **4** SQLite / DuckDB migration sets, with two separate version ledgers |
| Built-in drivers | **4 native** (SQLite / DuckDB / PostgreSQL / MySQL) plus Oracle / SQL Server driver plugins |
| Documentation | 5 kinds of module docs (entry / prototype / interactive mockup / architecture / dev plan / user guide) |

## Ten highlights

### ① Dual engine · two-layer data

SQLite holds transactional metadata (connections, history, drafts, resource catalog, insight cache, logs); DuckDB does the analytical compute (secondary analysis, federation, profiling, mock generation, snapshots). **Two migrators and two version ledgers that must never be mixed** — the SQLite migrator outright rejects `ProjectAnalysis`, and database creation asserts the `DUCK` magic number in the file header.

Data lives on two layers: **system-level, shared across projects** (reusable connections and analysis databases) and **project-level, physically isolated** (`.RSmeta/` travels with the project; projects cannot see each other).

### ② Analysis *after* the query

Click "analyze" on any result set: the rows are bridged into local DuckDB for aggregation, and the **source query is never re-run** — so it still works if the source connection dropped, or if you simply don't want to pay for that slow query twice. You analyze the exact data in front of you. The 20,000-row cap is **stated in the UI** (truncation reports "another N rows were not included"), and the conclusion lands in a **new result set** while the original is left untouched.

### ③ A metadata pipeline built for 100,000-table schemas

Three tiers: **L1 in-process memory** (sub-0.1 ms on hit) → **L2 per-connection SQLite** (under 5 ms, pooled) → **L3 live introspection** (10–500 ms, *not a cache* — it is the source of truth). A hit returns immediately; L2 and L3 results backfill the tiers above them.

Large schemas aren't brute-forced: above 500 objects the first screen pulls a single page from the index, with "load more" appending by offset; counts come straight from the index, so expanding a schema no longer materializes everything just to fill in a number in the title; and the introspection level degrades adaptively based on object count.

### ④ Mock data: turn a table's structure into usable test data

It **never reads your data, only the structure** (column names, types, nullability, primary keys). **143 generators in 15 categories**, including log-normal / Poisson / exponential / Pareto / Beta / binomial distribution families (implemented in-house rather than pulling a distribution crate) and time-series values. A **working calendar lives on the column**: work-week masks such as `1111100`, holiday skip lists, make-up work days, and custom `HH:MM` work-hour windows that may cross midnight.

Three hard boundaries: generation ≠ writing (generation produces only in-memory temp tables and a preview) · output can only go to the analysis engine and project files (**there is no code path that writes to a source database**) · an exit never overwrites an existing table. Same seed plus same config yields a value-for-value identical sequence.

### ⑤ Insight: one more TOML file, one more rule

Six tabs — overview, column profile, table probe, multi-column, schema report, snapshot history — with **one target, one conclusion**, and the sampling basis always visible on screen (`LIMIT 500`).

The rule engine has three scopes (16 built-ins → global → project) and treats **files as the single source of truth** for rule bodies: they go into git, they diff, and editing the directory hot-reloads them. Two safety gates: rule SQL passes a parse-time static gate, and project rules pass a trust gate. The quality score is a weighted four-dimension measure (completeness / uniqueness / type consistency / distribution, thresholds 85 / 70 / 50 / 30) — and an **empty table is never given a fake score**.

### ⑥ Local-first, credentials stay put

No telemetry, no cloud sync, no account system. Connection passwords are stored with **AES-256-GCM** (an `AES:` prefix, idempotent encryption, with a one-time migration of any plaintext at startup). The network chain supports SSH tunnels, TLS, and SOCKS5 proxies, including known-hosts verification. **Strict mode never silently degrades**: a missing auth or network profile is reported honestly rather than quietly reconnecting in plaintext.

### ⑦ Engineering discipline: ports and contracts

The view layer's core pattern is the **host port** — a feature crate defines `trait XxxHost` and ships its own view, `workbench` only forwards, and `workbench_shell` holds the pure data both sides share. The four background-job modules are isomorphic (a process-level single worker thread, a result slot, and a periodic pump), and **`render` is a pure read path**.

Automated contract tests enforce two rules: **no raw sizes** (dimensions come only from constants in `crates/workbench_shell/src/ui.rs`) and **no raw colors** (color comes only from theme tokens). The project's own documentation keeps a standing rule: "numbers serve the narrative; authority belongs to the module docs."

### ⑧ One kernel, three document modes

The same editor kernel serves three document modes, with three separate command-palette entries: **new query** (`Ctrl+N` = SQL) · **new note** (analysis) · **new file** (general). The mode only decides which services and result chrome are attached; the core text buffer and render pipeline stay identical.

- **General (`.txt`)**: a highlighted notepad that **never talks to a database**; local scripts run on a standalone chain (environment picker + run button → result card), independent of connections.
- **SQL (`.sql`)**: script + connection + execution + docked result panel; five execution entries (current statement / selection / all / batch / new result tab) across **three channels** (source database · local DuckDB acceleration · federation). Unavailable channels are greyed out with the reason written next to them.
- **Analysis (`.rdsnote`, badge `NOTE`)**: a notebook-style sequence of cells — add / delete / move up-down / duplicate / run, SQL / text type badges, inline grid capped at 200 rows, empty-state guidance. **In progress**: cell body reuses the editor kernel; the full session and kernel execution are deferred to Phase 1c (see [roadmap](#roadmap-and-known-boundaries)).

### ⑨ Read-only federation

Multiple connected sources are attached to one DuckDB session for **read-only** cross-source queries — no data copy, no writes back to any source database.

- **Two scanner tiers in one pool**: L1 official (MySQL / PostgreSQL / SQLite / DuckDB files / Parquet / CSV / httpfs); L2 community (Oracle and others, `INSTALL … FROM community`). Extensions are managed explicitly: DuckDB's default auto-install / auto-load is off, so nothing silently downloads over the network.
- **Gate**: the federation tier appears only with at least two connected connections that have DuckDB local acceleration enabled.
- **Primary-source semantics**: an unqualified table name resolves against the primary source only; cross-source references must be written `<alias>.<schema>.<table>` (L2 two-part `<alias>.<table>`); a name colliding across sources errors instead of guessing ownership.
- **Credentials and boundary**: credentials live in a session-level secret, never persisted, and are scrubbed before leaving the engine; write statements are rejected at the ATTACH layer (no semantic analysis — refuse an extra statement rather than let a real write through).
- **Gaps**: L3 bridge (pulling rows into temp tables for sources with no scanner) · SQL Server on real hardware · scan / pulled-row visibility · extension install action and progress display.

### ⑩ Unified tags across three modules

A standalone `rds-tag` crate provides the shared model and definition store: global / project scopes, a partial unique index on `(name, scope) WHERE deleted_at IS NULL`, soft-deleted tags can be rebuilt under the same name, and definitions are resolved in bulk by `tag_id` across databases. All three consumers are wired up:

- **Navigation connections**: lightweight connection-level tags — inline chip (the color dot is a name hash mapped to themed semantic colors, never a raw hex) · tag editor (chip set + append input) · `tag:` search facet · facet tags sorted by reference count. Kept deliberately lightweight, no bulk tagging here.
- **Analytics resources**: fuller treatment — list filtering by tag · detail tagging · bulk tagging.
- **Scratchpad**: project-scope tags + the `scratchpad_tags` relation table, list filtering by tag; tags travel across scopes on archive (same name reuses the global definition to avoid same-name different-color).
- **Management overlay**: opened from the navigation panel header "More (⋯) → Manage tags…" — bulk rename (relations follow by `tag_id` naturally) · clean up empty tags (soft delete) · cross-database reference-count aggregation.

## Screenshots (actual app)

> Real screenshots of the **2026-12 development build of rds-app (0.2.18 screenshot set)** running on Windows with the dark theme. The UI keeps evolving — treat the Release package as authoritative.

| Screenshot | What it shows |
| --- | --- |
| ![Insight](assets/screenshots/RDS-beta-0.2.18/洞察.png) | **Insight**: table profile · quality score 18/53 · column distribution (missing / unique / stats) · value distribution · 17 checks with their misses |
| ![Asset archive](assets/screenshots/RDS-beta-0.2.18/资产库.png) | **Asset archive**: archived SQL assets · content preview · version history · properties and content fingerprint |
| ![SQL editor](assets/screenshots/RDS-beta-0.2.18/编辑器-sql.png) | **SQL editor**: a long CTE query · dialect and execution channel · result dock · status bar layout |
| ![Column lineage](assets/screenshots/RDS-beta-0.2.18/编辑器-sql血缘.png) | **Column lineage**: selection → 2 source tables + 2 CTEs → result set; nodes, links and field-level tracing |
| ![Scratchpad search](assets/screenshots/RDS-beta-0.2.18/草稿箱-搜索.png) | **Scratchpad search**: cross-file content search · global replace · matching files with line context |
| ![Mock data](assets/screenshots/RDS-beta-0.2.18/mock.png) | **Mock data**: per-column setup · 1,000-row preview · scenario templates and seeds · generation history |
| ![Database navigator](assets/screenshots/RDS-beta-0.2.18/数据库导航栏.png) | **Database navigator**: data source tree (databases / tables / columns / views / routines / sequences / triggers) · properties panel |

> Screenshots are archived per release under `assets/screenshots/<version>/`: this set lives in `RDS-beta-0.2.18`, earlier ones are kept in `RDS-beta-0.2.7` / `RDS-beta-0.2.4` / `RDS-beta-0.2.2`. The rotating GIF next to the project title (`readme-scroll.gif`) is composed from six of these originals.

## UI preview (design prototypes)

> ⚠️ **These are design prototypes, not app screenshots.** The `*-prototype.html` / `*-showcase.html` files in this repository are **self-contained, offline-openable** interactive mockups (switchable light/dark themes, clickable states) used to lock down layout and interaction before implementation. They share their source of truth with the UI spec and theme design docs — but they are **not screenshots of the running application**.

**How to view them**: clone the repo and open the file in a browser (no build step, no network needed). Prefixing a GitHub file URL with `https://htmlpreview.github.io/?` also renders it in the browser — that preview service is not part of this project and is not guaranteed to be available.

| Module | Prototype file (open in a browser) | What you'll see |
| --- | --- | --- |
| Workbench layout | [`layout/layout-proposal.html`](docs/architecture/layout/layout-proposal.html) | The five-part layout: title bar / activity bars / docks / status bar |
| SQL editor | [`editor/editor-prototype.html`](docs/architecture/editor/editor-prototype.html) | Three modes (text / SQL / analysis) · running and cancelled states · result-set cap eviction · quick filter · cell runs and stale marks |
| Data source tree | [`database/database-navigator-prototype.html`](docs/architecture/database/database-navigator-prototype.html) | Dual-channel badges · ownership column · the "Filter ▾" popover · context menu · empty states · v5→v7 density comparison |
| Insight | [`insight/insight-prototype.html`](docs/architecture/insight/insight-prototype.html) | Five switchable tabs · quality color scale · rule dialog (including disabled rules and validation failures) · empty / skeleton / stale-error states |
| Mock data | [`mock/mock-prototype.html`](docs/architecture/mock/mock-prototype.html) | **18 switchable scenarios**: import structure · generating · generator categories and search · column editing · scenario templates · multi-table results |
| Asset archive | [`analytics_resource/analytics-resource-prototype.html`](docs/architecture/analytics_resource/analytics-resource-prototype.html) | **12 switchable scenarios**: archive · checkout · version history · trash · index repair · read-only rejection |
| Scratchpad | [`scratchpad/scratchpad-prototype.html`](docs/architecture/scratchpad/scratchpad-prototype.html) | The project workspace · tree and interactions |
| Project management | [`project/project-prototype.html`](docs/architecture/project/project-prototype.html) | Picker · card menu · create / settings · greyed-out read-only · typing the name to delete |
| Connections | [`connection/connection-dialog-prototype.html`](docs/architecture/connection/connection-dialog-prototype.html) | The new-connection dialog · five tabs |
| Quick Open | [`quick_open/quick-open-prototype.html`](docs/architecture/quick_open/quick-open-prototype.html) | **9 switchable scenarios**: name / full-text / command (`>`) / single-character threshold / no match |
| Settings | [`settings/settings-prototype.html`](docs/architecture/settings/settings-prototype.html) | Segmented controls · switches · search · restore defaults · dark mode |
| Light/dark theme | [`theme/theme-preview.html`](docs/architecture/theme/theme-preview.html) | RDS Light / Dark color cards side by side |

For a **narrated visual walkthrough**, open the `*-showcase.html` file in each module directory (its hero is a workbench wireframe with clickable states).

## One main line: from connection to conclusion

```mermaid
flowchart TD
    A["1 Connect<br/>MySQL · PostgreSQL · SQLite · DuckDB<br/>SSH / SSL / SOCKS5 chain"]
    B["2 Navigate<br/>data source tree + property panel<br/>three-tier metadata cache"]
    C["3 Edit and execute<br/>one kernel, three modes<br/>source / local acceleration / federation"]
    D["4 Results<br/>multiple result sets · segmented fetch<br/>local filter and sort · five export formats"]
    E["5 Secondary analysis<br/>result set into local DuckDB<br/>source query not re-run"]
    F["6 Insight<br/>column / table / schema profiles<br/>quality scoring + TOML rules"]
    G["7 Retain<br/>asset archive<br/>sha256 fingerprint versioning"]
    A --> B --> C --> D --> E --> F --> G
```

The workbench uses a **five-part layout**: 36 px title bar · 48 px activity bars · left and right docks (starting at 240 px and 280 px, scaled by font size) · status bar. Sidebars have three modes (shown / hidden / collapsed), and the **authoritative sync point is `render`**, flowing one-way from shared state into the dock.

### The editor: one kernel, three document modes

General (`.txt` notepad, no database) · SQL (`.sql` script window) · analysis (`.rdsnote` executable units) share the same text buffer and render pipeline; **the mode only decides which services and result chrome are attached**, and the command palette opens three entries that create the three document types separately (see [highlight ⑧](#⑧-one-kernel-three-document-modes)).

- **Execution**: current statement / selection / all / batch / new result tab — five entry points across **three execution channels** (source database · local DuckDB acceleration · federation). Unavailable channels are greyed out with the reason written next to them.
- **Results**: at most 5 result sets (the oldest unselected one is evicted) · the first segment is 1,000 rows, scrolling to the bottom continues automatically, and an unknown total is shown as `N+` · local filter and sort · frozen columns · "rows from N" positioning.
- **Honesty**: a row's provenance (lineage), its connection, elapsed time, and affected-row count are all shown in the toolbar; failures are recorded rather than backfilled with fake values. Nothing is advertised before it is registered — a shortcut that isn't bound doesn't go into the docs.

## Architecture

### Three layers and 35 crates

```mermaid
flowchart TD
    subgraph P0["Presentation · GPUI-kit"]
        A["app assembly<br/>window / theme / keymap / startup order"]
        B["workbench shell<br/>five-part layout · command palette · host port impls"]
        C["feature-owned views<br/>nav · scratchpad · mock · resources · insight · editor"]
    end
    subgraph S0["Service layer · feature crates"]
        D["M1 project · M3 connection · M4 database · M5 scratchpad"]
        E["M6 analytics_resource · M7 mock · M8 insight · M9 plugin"]
        F["engine dual-engine foundation<br/>drivers · cache · migration · persistence · SQL · logging"]
        G["settings · paths · workbench_shell · shared"]
    end
    subgraph L0["Data layer"]
        H["System level<br/>global.db · system/analytics.duckdb · per-connection metadata cache"]
        I["Project level .RSmeta<br/>project.db · analytics.duckdb · cache · trash"]
        J["Session level<br/>DuckDB process-wide memory singleton · temp table families"]
    end
    A --> B --> C
    B --> D
    B --> E
    D --> F
    E --> F
    F --> G
    F --> H
    D --> I
    E --> I
    F --> J
```

**Dependency rule**: `app → feature → engine / shared → gpui-kit`. A feature may not depend back on the app shell, nor reach into another feature's internals; features cooperate through explicit commands, events, and ports. Shared crates have a bar to clear: a capability goes into `shared/` only when it has a clear name **and at least two real consumers**.

### The metadata read path

```mermaid
flowchart TD
    A["Expand a node / search objects"] --> B{"L1 in-process memory<br/>return on hit"}
    B -->|hit| Z["render"]
    B -->|miss| C{"L2 per-connection SQLite<br/>pooled"}
    C -->|hit| W["backfill L1"]
    C -->|miss| D["L3 live introspection<br/>driver MetadataBrowser"]
    D --> W
    W --> Z
```

There is a **single gate** for metadata access, `database::MetadataService`, sitting on top of the driver's `MetadataBrowser`. The cache **only grows and is never auto-deleted** — it is a user-visible, manageable asset (a cache-management dialog shows per-connection size and allows deletion). This is a deliberate stance: a connection pointing at the same physical database should reopen instantly, which means the cache has to be on disk.

### Module reference

| Crate | One line | Internal dependencies |
| --- | --- | --- |
| `app` | App shell: startup assembly, keymap, theme, global database initialization | nearly everything |
| `workbench` | Five-part layout, shared state, command palette, **all host port implementations** | several feature crates |
| `workbench_shell` | Pure data + size constants + product tokens (zero reverse dependencies) | gpui-kit / serde |
| `project` (M1) | Project lifecycle, `.RSmeta`, instance lock, registry | engine / shared / paths |
| `connection` (M3) | Transport: protocol chain (SSH / SSL / proxy), URLs, DuckDB Secrets | shared |
| `database` (M4) | Navigation domain model + `NavigatorService` + `MetadataService` + cache | engine / shared / workbench_shell |
| `tag` | Product-level unified tagging (shared by M4 navigation connections / M6 analytics resources / M5 scratchpad): unified model + global / project two-scope definition tables + CRUD / soft delete / partial unique index + bulk cross-database resolution by id + reference-count aggregation; three-module relations and the management overlay are wired up | shared / engine / rusqlite |
| `engine` (M2) | Dual engine, driver layer, connection management, multi-tier cache, migration, persistence, SQL services, logging | shared / paths |
| `editor` | SQL editor kernel + execution orchestration + results / history | engine / shared |
| `scratchpad` (M5) | Scratchpad: file semantics + trash + file watching | shared / gpui-kit / workbench_shell |
| `analytics_resource` (M6) | Asset archive / checkout / versioning (sha256 fingerprint) | engine / shared |
| `mock` (M7) | Metadata-driven data generation (analysis engine only) | engine / shared |
| `insight` (M8) | Column / table / schema profiling + TOML rule engine | engine / shared |
| `plugin` (M9) | WASM / Sidecar host (**not wired up**) | engine / shared |
| `settings` | App-level preference registry / persistence / settings page | gpui-kit / workbench_shell / paths |
| `paths` | The single runtime path resolver (lowest layer) | dirs |
| `shared` | Errors / models / crypto / drag-and-drop (entry requires **≥2 consumers**) | paths / gpui-kit |

### Repository layout

```
RdataStation-v2/
├── Cargo.toml               # workspace: 35 crates + the single dependency entry point
├── .cargo/config.toml       # command aliases / RUST_MIN_STACK / DUCKDB_LIB_DIR / RDS_HOME
├── .agents/skills/          # 6 in-repo agent skills: architecture / GPUI-kit / layout / theme / UI spec / plugin authoring
├── assets/
│   ├── themes/              # theme definitions and product semantic tokens
│   └── icons/  public/      # app icons and brand assets
├── crates/                  # the 35 crates (see table above)
├── docs/
│   ├── architecture/        # module doc sets: entry / prototype / mockup / architecture / plan / guide
│   ├── migration/           # v1 → v2 mapping and retired commands
│   └── README.scaffold.md   # early v2 scaffolding notes (archived)
├── third_party/duckdb/      # prebuilt DuckDB kernel (not tracked; fetched by script)
├── tools/                   # fetch / size guard / catalog generation scripts
└── v1/                      # v1 source archive (Vue 3 + Tauri; not compiled)
```

## Release & verification progress

> Single source: [`docs/project-progress.md`](docs/project-progress.md) (module status / release rules / increment plan / branch conventions); execution board: [GitHub Project V2](https://github.com/users/ling-love-xin/projects/5).

| Milestone | Status | Notes |
| --- | --- | --- |
| **beta 0.2.18** (`RDS-beta-0.2.18`) | 🟡 in development · untagged | 2026-12-04, workspace `0.2.18`, **97 commits** over 0.2.17; lineage becomes a real canvas (one board with field rows and a floating chain tree, `WITH` CTEs drawn as their own nodes and pierced down to base tables, table-level solid vs field-level dashed, scope = selection / whole file / single statement, draggable window) · bookmarks rebuilt (persisted, row-anchor recovery, line numbers corrected after edits, gutter as full-height bars) · language profiles expanded to **38** plus per-class invisible-character toggles · EXPLAIN panel (copy as Mermaid) + function-manual popover · execution channels rewired (accel / federation into the engine core, owner bound to the document, no silent fallback) · `network_refs` ordered reference chain wired end to end · standing `cargo clippy --workspace --all-targets` style warnings **1366 → 0** (0 errors); tag and Release not created yet |
| **beta 0.2.17** (`RDS-beta-0.2.17`) | ✅ shipped | 2026-12-03, **221 commits** over 0.2.16; result-set ownership collapsed into **one typed `Rows`** (`CellValue` pages + `Arc<[Row]>` + revision, text materialized only at the boundary, edits live in an overlay where `None` means a real NULL) · export decoupled from rendering and type-faithful (five text encoders stream to disk, DuckDB goes through `COPY` with driver-declared `CAST`, BLOB written as real bytes) · **spill mode** (`rows × cols × 32 B` above 96 MiB lands in `tmp_q_`, Rust keeps a 500-row window, sort / filter / dedupe return rowids only) · editor gains its mode and dialect axes (persisted `DocMeta.mode`, 18 dialects, transpile became preview-then-apply) · column lineage drawn natively on GPUI `canvas` · settings writes get fsync + unique temp name + `.bak`; `cargo test --workspace` **291 result blocks green / 5828 passed / 0 failed** |
| **beta 0.2.16** (`RDS-beta-0.2.16`) | ✅ shipped | 2026-12-01, **548 commits** over 0.2.15 (largest single release on this line); **editor split into `editor/{model,services,ui,runtime}`** with the old `crates/editor` deleted (seam widened to 11 methods, closing the "edited therefore unclosable" dead end) · fetch path reaches four-way pagination (SQLite true push stopping at n+1 rows / PG `bind` + `query_portal` / DuckDB overriding `execute_paged` / MySQL stopping row-by-row and honestly reporting "scan size unknown"), one 500-row step everywhere · NULL carried end to end as a truth bitmap (grid / column stats / predicate / DuckDB bridge / CSV export) · connection side gains `SessionKey`, `TunnelLease` pooling and credential references (ticking "verify server certificate" no longer degrades silently) · every plugin Host API method has an owner and a quota · new read-only audit panel · introspection filled in per driver, fixing MySQL `DECIMAL` / `UNSIGNED` / `BLOB` and PG `timetz` / `money` / `bit` fidelity |
| **beta 0.2.15** (`RDS-beta-0.2.15`) | ✅ shipped | 2026-11-28, **183 commits** over 0.2.14; analytics sessions collapse to "one source, one row; one session, one owner" · catalog facts move into the engine (one fact per alias, `Shared.loaded_files` and `use_duckdb_fed` deleted) · SQL pre-flight before send (table refs / multi-source candidates / alias occupancy, conflicts now refused with the occupant named, in-use aliases refuse `DETACH`) · file assets get CAS publish / fetch / archive and table assets become frozen snapshots (metadata table + manifest + snapshot index) · recycle bin becomes the single entry point · grid row height 26→20, header 28/50, sort icons redrawn as SVG · toolchain pinned to `1.100.0` and 14 unused-dependency warnings cleared |
| **beta 0.2.14** (`RDS-beta-0.2.14`) | ✅ shipped | 2026-11-26, **124 commits** over 0.2.13; **analytics engine moved to DuckDB 2.0.1** (`1.10506.1` → `1.20001.0`, `arrow` 60.2.0; a 2.0 database is `storage version 69` and **unreadable by 1.5 clients**, and 1.5 compatibility was explicitly declined) · engine collapses to "one analytics instance + one session per editor" (multi-instance retired, so `tmp_q_ JOIN source` became a session-boundary question instead of a missing capability) · result grid tightened further (always-on header caret, three-level array expansion, copy-column-names dialog, tab MRU, 250 ms debounced find) · data-object panel gains a base row · asset library gains global references pinned by version · workbench home split into welcome page + stats panel |
| **beta 0.2.13** (`RDS-beta-0.2.13`) | ✅ shipped | 2026-11-25, **213 commits** over 0.2.12; **the whole UI switches to English** (shell / settings / editor / results / insight / resource library / navigation / scratchpad / projects / notifications / mock, glossary 1089 → 1661 entries) · data-object panel rebuilt (source / table / file sections, three-level tree, 200 leaves per page with enumeration moved off the UI thread) · rectangular selection complete (drag from any cell, row-header full row, column-header full column, corner select-all) plus `Home` / `End` focus movement · in-result finder becomes a grid overlay · 11 panel toolbars migrated into one container (theme keys 141 → 143) · project center retired into global settings · notebook accepts keyboard input (`input()` over kernel stdin, `getpass()` masked) |
| **beta 0.2.12** (`RDS-beta-0.2.12`) | ✅ shipped | 2026-11-23, **112 commits** over 0.2.11; data-object panel gains a "connected database tables" section (no mounting needed; expanding a connection introspects catalog → schema → table on demand, remote introspection only on expand) · working set back to multi-select · panel re-fetches its list within a second · result-set filters persisted + three-segment context menu + 31 keybindings wired · **underlying upgrade to gpui-kit 0.10.0** (gpui-fast 0.1.17 / gpui-pre 0.3.12), SQL formatter switched to `lax-sql 0.3.0`, notification center rebuilt |
| **beta 0.2.11** (`RDS-beta-0.2.11`) | ✅ shipped | 2026-11-20, **217 commits** over 0.2.10; data-object panel split into mounted sources / persistent tables / files / temp tables · **connection configuration center takes shape** (three-domain counts, list ⇄ form, three credential-source tiers with full re-encryption on switch) · connection policy can override environment policy (DML confirmation / audit / timeout / row cap per connection, PROD badge in the status bar, schema allow-deny lists driving introspection) · results sidebar six pages toggled individually · Mica / Mica Alt window materials and a master-password unlock screen · SQL formatting toggle with live preview |
| **beta 0.2.10** (`RDS-beta-0.2.10`) | ✅ shipped | 2026-11-17, **209 commits** over 0.2.9; right-click "analyze this result set" (materialize into `tmp_q_` first, then optionally a `res_` project table; insight outputs can be re-analyzed too) · **analytics core reduced to three tiers** (direct source / local acceleration / federation sharing one session entry point) · multi-source sampling in one pass (`SampleSet`, one `tmp_i_` per source, profile computed once all are collected) · new right-dock data-object panel · source picker rewritten (lazy tree, cross-root search, virtual viewport above 60 rows) · asset library gains table assets · DuckDB extension installs funneled into one channel and recorded in `global.sqlite` |
| **beta 0.2.9** (`RDS-beta-0.2.9`) | ✅ shipped | 2026-11-14, **129 commits** over 0.2.8; **plugin manager takes shape** (driver registry table, batch enable / disable, retry-all-errors, per-row detail, operation trail, dependency guard blocking at the entry point) · **native Rust driver plugins for Oracle and SQL Server** · the bundled sqlx drivers retired, one official driver per family plus a `sqlx-rust` two-driver sidecar · theme packs switchable (8 light/dark schemes bundled, including three Chinese-style ones) · swapping a driver package no longer restarts the host |
| **beta 0.2.8** (`RDS-beta-0.2.8`) | ✅ shipped | 2026-11-09, **338 commits** over 0.2.7; **rendering core replaced** (gpui-kit 0.9.0 with the gpui-fast render path enabled) · analysis mode becomes daily-drivable (Python cells wired to a language service — completion / hover / per-cell diagnostics — kernels started via Jupyter kernelspec) · result grid aligned (column widths adaptive and persisted, hide / freeze, multi-column grouping, draggable sidebar, in-place date and boolean editing) · plugin loop closed (install / uninstall / reload / checksums / rollback on failed overwrite) · new asset-library panel (archive / retrieve / version history and diff / recycle bin / index repair / tag grouping) |
| **beta 0.2.7** (`RDS-beta-0.2.7`) | ✅ shipped | 2026-11-02, workspace version `0.2.7` (patch); carries everything 0.2.6 was supposed to ship plus 55 commits after it: insight probe pipeline (#19–#26) + K24 evaluation-chain hardening; Mock column-editor finalization, two-pane generator library, status-bar task progress, componentized preview empty state; 140-key palette wired into a workspace-wide UI guard; repo-wide rustfmt; fixes the 0.2.6 release failure (see below); full-workspace rerun **142 targets / 3687 passed / 0 failed / 49 ignored**; Windows bundle + sha256 attached by cloud CI (Release published 2026-11-02) |
| **beta 0.2.6** (`RDS-beta-0.2.6`) | ❌ build failed | 2026-10-30: the cloud `cargo build --release --locked` failed within seconds — `crates/notification/Cargo.toml` was still pinned to `0.2.5` (not bumped, not workspace-inherited) while Cargo.lock said `0.2.6`, so `--locked` refused the stale lock and no Release page was created; re-shipped as 0.2.7 with the version moved to `version.workspace = true` |
| **beta 0.2.5** (`RDS-beta-0.2.5`) | ✅ shipped | 2026-10-29, workspace version `0.2.5` (patch); new `rds-file-meta` crate (sidecar snapshot file metadata); editor folding & bookmark enhancements; result-panel text cache / column-drag restore / button-link fixes / SQL preview; settings-panel HoverCard & text input; scratchpad connection metadata migrated to sidecar; Windows bundle + sha256 attached by cloud CI |
| **beta 0.2.4** (`RDS-beta-0.2.4`) | ✅ shipped | 2026-10-23, workspace version `0.2.4` (patch); eleventh full-workspace run **108 Running targets + 21 Doc-tests segments / 3162 passed / 1 failed / 48 ignored** (the only failure is the deferred phenomenon-1 command-panel mouse-click case, not fixed in 0.2.4; project's own suite 107 targets / 3161 passed); features: SQL named parameters, insight memory-management chain, global analytics-resource instance distribution, left dock panel assembly fix; fixes: two real application-log bugs (mmap_size PRAGMA misuse of `execute`, local-file source wrongly registering secrets), vendor window-close/blur timing noise no longer written to the log, navigation probe connect failure downgraded from error to warn, **editor receipts drained per document (success/failure result backfill fixed; two documents' results no longer overwrite each other, real-machine regression closed)**, settings/mock parallel-test races fixed; app icons replaced with the revised master (taskbar/window `icon.ico` + macOS `icon.icns` + title bar switches by theme); **known open**: phenomenon-1 command-panel mouse click into right dock deferred to the next version, M9 plugin not wired in; main and tag `RDS-beta-0.2.4` pushed; Windows bundle + sha256 attached by cloud CI |
| **beta 0.2.3** (`RDS-beta-0.2.3`) | ✅ shipped | 2026-10-20, workspace version `0.2.3` (patch); eighth full-workspace run **107 targets / 3074 passed / 0 failed** (plugin included in the full green run for the first time); GPUI-kit 0.7.1 → 0.8.0 upgrade, right dock panel assembly fix (`Shared::open_right_panel` dock sync), insight contract registration fix; Windows bundle + sha256 attached by cloud CI |
| **beta 0.2.2** (`RDS-beta-0.2.2`) | 🟡 tag pushed · Release pending | 2026-10-16, workspace version `0.2.2` (patch); tag `01d3df75` pushed to remote; the Release page and cloud bundle were not backfilled (based on 0.7.1) |
| **beta 0.2.0 / 0.2.1** (`RDS-beta-0.2.0` / `RDS-beta-0.2.1`) | 🟡 partially shipped | Version line on GPUI-kit 0.7.1; `0.2.0` has a prerelease Release page (`52438336`); `0.2.1` (`8e49dde8`) has only the tag, no Release page |
| **beta 0.1.0** (`RDS-beta-0.1.0`) | ✅ shipped | Windows x86_64 bundle + sha256 attached to the Release; cloud pipeline fixed (beta matrix narrowed to Windows) |
| **gpui-kit 0.7.0 → 0.7.1 upgrade** | ✅ merged to main | Branch `verify/gpui-kit-0.7` → main (2026-10-01, `RDS-beta-0.2.0` is based on it); manual `render_dialog_layer` mount removed (0.7 mounts it via Root automatically), workspace 0 error / 0 warning; the 4 `a11y_roles` integration targets all pass under 0.7.1 |
| **Connection increments** (#A traceability / #B environment policy / #C manager dialogs) | 🟡 prototype finalized, review pending | Authoritative design in `docs/architecture/connection/`; interactive prototype v2.3 and increment plan in `docs/tmp/`, review table Y/N/edit to be filled; the connection dialog itself is finished (decisions #104–#109: lists / collapse / switches fully componentized, 2026-09-20) |
| **Data-source ID / credentials / network / environment / tags & groups** | 🟡 in design | dual-track three-state ID, AES-256-GCM field-level encryption, recursive network encryption, environment policy 5+1 (masking explicitly not planned) |

## Modules & progress

Status vocabulary: **✅ main line live** · **🟡 partial** (with named gaps) · **⛔ not wired**. Every gap listed below comes from the module's own authoritative to-do list — nothing is glossed over.

| Module | One-line positioning | Status | Representative capabilities | Known gaps |
| --- | --- | --- | --- | --- |
| **M1 project** | One instance, one project; registry and body kept apart; OS byte lock | ✅ | Project picker (facet search / pin / recent) · unsaved-draft interception and read-only escape hatch · rename without changing the on-disk directory name · bundled sample project · **window-exit draft fallback** (`✕` / `Alt+F4` stashes every open document's session) | Moving a project directory · promote / snapshot |
| **M2 engine** | Dual-engine foundation + unified data access layer | ✅ | 4 native drivers (SQLite / DuckDB / PostgreSQL / MySQL) behind two trait faces, with Oracle / SQL Server as driver plugins · dual migration ledgers · the single `sqlglot` entry point · hand-written statement splitter that handles half-typed SQL | Cache and persistence layers still hold zero-caller items (list in the wiring matrix §7) · incremental sync not wired |
| **M3 connection** | Getting "how to connect to a data source" right, and honest | ✅ | Five-tab dialog · **test connection performs a real connection** · protocol chain and tunnel registry · DuckDB Secret acceleration channel · zero UI-fabricated data | SSH host keys allowed by default · Secrets lack a gated cleanup |
| **M4 database** | Making "which sources exist and what's inside" a readable tree | ✅ | Ownership domain `P/G/GP` column · groups = structure, tags = retrieval · connection tags (inline chip color dot + tag editor + `tag:` search facet + management overlay: bulk rename / clean up empty tags / cross-database reference count) · dual-channel badge · three-tier cache + index paging · cross-connection search (name tier + `#` content tier) · **locating a search hit in the tree** (with page jumping for large schemas) · warm-up and adjacency prefetch | Virtual list · PostgreSQL cross-database browsing · the navigation panel itself exposes no content tier |
| **M5 scratchpad** | A scratch area private to a single project | ✅ | Import vs. reference · project-level trash with an undo bar · content search and replace-all · file watching · conflict strip plus line-level diff (judged by content, not mtime) · project tags (list filter + tagging dialog) · tags travel across scopes on archive (same name reuses the global definition) | Phase D (archive / checkout / versions) · OS drag-in import · jumping to a hit's line |
| **M6 analytics_resource** | A read-only, versioned, provenance-carrying archive | ✅ | The fingerprint decides versioning (unchanged content, no new version) · three-part provenance · index repair for three classes of orphans · triple read-only guard · project-level trash · global instance scope (project / global) · global instance distribution · tag system (list filter · detail tagging · bulk tagging) | Phase 4 analysis-table archive · Phase 5 reference archive · content preview |
| **M7 mock** | Turning table structure into usable test data | ✅ | 143 generators / 15 categories · distribution families and time series · column-level work calendar · 6 scenario templates with column dependencies · persist to the project analysis DB (in-memory temp table written directly via ATTACH · can append to an existing analysis-DB table · **never writes back to a source business DB**) · four exits | Exits are not cancellable · large exports are not streamed · concurrent generation |
| **M8 insight** | Turning data into conclusions | ✅ | Six-tab panel (overview / column / table / multi-column / schema / history) · four-dimension quality score · 16 built-in rules with three scopes and hot reload · snapshot version comparison · structural insight via driver metadata (works on SQLite) · configurable and persisted DuckDB memory limit · full-scan confirmation dialog | Analysis-table archive entry · parse-level policy gate · table / schema snapshots |
| **M9 plugin** | WASM / Sidecar host with four extension points | ⛔ | Design docs and package structure are in place | **No crate depends on it**; wasmtime crashes on Windows + rustc 1.98 (compilation constrained, excluded from `cargo test-all`); awaiting beta 3 planning |
| **editor** | One kernel, three document modes (general / SQL / analysis) | 🟡 | **General** (`.txt` notepad + standalone local-script chain) · **SQL** (`.sql` script + connection + docked results: three execution channels · segmented fetch · real transactions and cancellation · five export formats · formatting / transpiling to 10 dialects / execution plans · completion and snippets · sessions surviving restart · SQL named parameters `:name`) · **analysis** (`.rdsnote` cell sequence + inline output skeleton) | Phase 1c analysis units: cell body reuses the editor kernel · full session and kernel execution (deferred) · value preview / editing · lineage persistence |
| **federation** | Multiple sources attached to one DuckDB session, read-only cross-source query | 🟡 | L1 official scanners (MySQL / PostgreSQL / SQLite / DuckDB files / Parquet / CSV / httpfs) + L2 community scanners (Oracle) in one pool · federation tier appears only with ≥2 connected sources that have local acceleration on · primary-source semantics (unqualified names resolve in the primary source; cross-source references are `<alias>.<schema>.<table>`) · explicit extension management (auto-download off) · write statements rejected at the ATTACH layer · session-level credentials never persisted and scrubbed at the exit | L3 bridge (pull rows into temp tables for scanner-less sources) · SQL Server on real hardware · scan / pulled-row visibility · extension install action and progress display |
| **quick_open** | Metadata search and command palette | ✅ | Three tiers (`>` commands / `#` metadata full-text trigram / bare name tier on `metadata_index`) · content tier on `metadata_fts` trigram (≥3 chars) · 100k-object latency **158 ms → 1.5 ms** · **`⌥↵` locates a hit in the tree** | View / routine definition text is not in the FTS corpus · recent items / empty-state suggestions |
| **settings** | Preference registry + atomic persistence + settings page | ✅ | Three-way scope split (app / project / session) · a registry with five admission rules · atomic writes | The `effect` field has no consumer · no cross-process write lock |

### The full picture of what isn't wired

This repository documents its own state in more detail than most: `docs/architecture/core-design-current.md` carries a "design health table" and a "documentation drift list" stating item by item which capabilities are live, which have zero callers, and which documents are out of date. **Read it before changing anything** — it is newer than any single architecture document.

## How it compares

> **Comparison ground rules (important)**
> For other products, this section states only their **public shape and product orientation**; it does not infer internal implementation. DataGrip is closed-source commercial software, and even for DBeaver the citable material sits at the product-behavior level. This repository's full statement of that ground rule is in `docs/architecture/database/metadata-cache-vs-dbeaver-datagrip.md`.
> Every cell about RdataStation is grounded in code and tests (baseline dates in [Quality & verification](#quality--verification)).
> **The conclusion here is not "who is better" — it is "where the trade-offs differ."**

| Dimension | DBeaver | DataGrip | Navicat | TablePlus | Beekeeper Studio | **RdataStation v2** |
| --- | --- | --- | --- | --- | --- | --- |
| Shape · license | Open-source community edition + commercial | Closed-source commercial (IDE) | Closed-source commercial | Commercial, with a free tier | Open-source community edition + commercial | Open-source project · **MIT** |
| Engine coverage | JDBC ecosystem, very broad | Built-in multi-dialect | Multiple editions per engine | Mainstream engines | Mainstream engines | 4 engine families / 6 drivers + Oracle via federation |
| Metadata cache | Session-scoped memory; re-fetch on reconnect | Persistent local model + introspection levels | Persistent cache, mature | Lightweight, mostly session-scoped | Lightweight, mostly session-scoped | Per-connection SQLite + L1 memory + a **user-manageable asset** |
| 100k-table schemas | Lazy loading + client-side filtering | Introspection levels + per-database lazy loading | Lazy loading | Lazy loading | Lazy loading | **Indexed chunked paging** (above 500 objects, one page first) |
| Metadata search at scale | Loaded nodes or on-demand query | Search Everywhere, served from the local cache | Object search | Object search | Object search | Cross-connection name search on `metadata_index` |
| After the query | Export / data editing / charts | Analysis charts + IDE intelligence | Data migration / sync / backup | Focused on query and edit | Focused on query and edit | **Result set straight into DuckDB for secondary analysis · profiling · archiving** |
| Extensibility | Mature Java plugin ecosystem | IDE plugin ecosystem | Limited | Limited | Limited | WASM / Sidecar host (**designed, not wired**) |

### Where each one shines

These products do different things at a very high level, and that deserves to be said plainly:

- **DBeaver** — a gift to the open-source community. Its JDBC ecosystem gives it the widest engine reach, its "refresh means refresh" mental model is the simplest, and both its plugin ecosystem and data editing are mature.
- **DataGrip** — the benchmark for SQL editing. Its persistent local object model means structure, completion, and whole-database search (Search Everywhere) all work even while disconnected, and introspection levels give large databases the best experience — this project's introspection levels and "search from cache" exist precisely because of what it demonstrated.
- **Navicat** — known for stability and ease of use. Data sync, transfer, backup, and scheduled jobs — the daily operations work of databases — are its most complete area, and it is the default choice for many enterprise users.
- **TablePlus** — native, fast, restrained. Startup and interaction feel excellent, it supports many engines without becoming bloated, and it suits "open it for a quick look" usage perfectly.
- **Beekeeper Studio** — a modern, friendly open-source option. A clean interface and a low learning curve; the community edition is more than enough for day-to-day querying on a small team.

### Which to pick, by scenario

- Many engine types to connect to (Oracle / DB2 / Snowflake / others) → **DBeaver** has the least friction.
- IDE-grade SQL intelligence, refactoring, and team workflows → **DataGrip**.
- Commercial-grade data sync / migration / backup / scheduled jobs → **Navicat**.
- Fast, lightweight, open-and-go → **TablePlus** or **Beekeeper Studio**.
- If your work often stalls at "the results are in — now what?" — that is exactly the segment RdataStation aims to cover.

### Self-imposed constraints: why this project didn't copy

While benchmarking against these products, the repository imposed three hard constraints on itself (see §3 of the comparison document). They explain why some "easier" approaches were rejected:

1. **The metadata cache is an asset, not a temporary artifact** — it is persisted and **never auto-deleted**, so the project must be able to answer "whose file is this, can I delete it, and what happens if I do." DBeaver keeps nothing on disk and never has to answer that.
2. **More than navigation depends on it** — importing column structure into mock generation and the column templates for generated SQL read the same cache, so what gets cached is the **driver-layer structure** (`SchemaObject` / `ColumnDetail`), not "UI nodes."
3. **Single process + project lock** — only one instance of a project runs at a time, which makes "one SQLite file per connection with WAL" a safe choice. Multiple instances writing the same cache file would require handling cross-process consistency the way DataGrip does.

Two things are **deliberately not copied**: keeping the cache in memory only (this project needs structure available with no live connection), and introducing a second source of truth via a local-model ↔ database-structure diff (only "what the driver last reported" is stored; staleness is decided solely by `fresh` and a TTL).

## Tech stack

| Area | Choice | Purpose |
| --- | --- | --- |
| Language | Rust · edition 2024 | The whole stack — including the UI; there is no JS runtime |
| UI | **GPUI-kit 0.12.0** (`gpui-fast` 0.1.20 / `gpui-pre` 0.3.15) | View layer; version-locked to `gpui-base` / `gpui-component` and upgraded as one set |
| Analysis engine | **DuckDB 2.0.1** (dynamically linked; crate `1.20001.0`) | Secondary analysis / federation / profiling / mock data / snapshots |
| Metadata store | **rusqlite 0.40** (bundled) | Transactional metadata + the L2 tier of the metadata cache |
| Drivers | `mysql_async` 0.37 · `tokio-postgres` 0.7 · rusqlite · duckdb-rs | Four official drivers in the kernel; the sqlx implementations (second path for MySQL / PostgreSQL) were extracted into a sidecar plugin (`tools/plugin-drivers/sqlx-rust`, which pins its own versions and lockfile) |
| Connection security | russh 0.63 (ring backend) · native-tls 0.2 · tokio-socks 0.5 | SSH tunnels / TLS / SOCKS5 proxies (certificate validation via the rustls stack) |
| SQL toolchain | **sqlglot-rust 0.11.4** (pinned) · **lax-sql 0.3.0** | Parsing / formatting / transpiling / tokenizing for highlighting / filter rewriting / DDL building |
| Async | tokio 1.54 · tokio-util · futures · async-trait | Async throughout; navigation keeps its own process-level bridge runtime |
| Crypto | aes-gcm 0.11 · sha2 · hex · base64 | Credentials with AES-256-GCM; sha256 content fingerprints for assets |
| Observability | tracing · tracing-subscriber · tracing-appender | One event, three sinks (stderr / daily files / an `app_logs` table) plus redaction |
| Data & files | fake 5.1 · notify 9 · rfd 0.17 · similar 3.2 · opener | Mock corpora / scratchpad watching / native file dialogs / line diffs / reveal in file manager |
| Plugin host | **extism 1.41** (`wasm` feature, off by default) · std-level JSON-RPC sidecar | WASM runtime and the out-of-process sidecar channel (**not wired up yet**) |

Dependency governance: **one entry point for versions**, in the workspace `[workspace.dependencies]`, with every crate writing `dep.workspace = true`. Four things are version-pinned: the gpui-kit family, `specta`, `sqlglot-rust`, and `arrow` (which follows duckdb). See `docs/architecture/dependencies/dependency-strategy.md`.

## Quick start

### 0. Prerequisite: fetch the prebuilt DuckDB kernel

DuckDB is **dynamically linked** (the `bundled` feature is off): compiling the C++ kernel takes minutes, and linking static libraries concurrently exhausts memory.

```bash
# Once per machine / per version. On Windows, run this in Git-Bash or MSYS.
tools/fetch-duckdb.sh

# Verify
cargo check -p rds-engine
```

The library lands in `third_party/duckdb/2.0.1/` (gitignored; `cargo clean` does not remove it). **The crate version and the library version must be upgraded as a pair**: `1.20001.0` ↔ DuckDB `v2.0.1` (the second segment, `20001`, decodes to `2.0.1`). A mismatch shows up at **runtime as missing symbols**, not as a compile error. The 2.0 line brings three coupled constraints: `arrow` must move to `60.2.0` in the same batch (`duckdb 1.20001.0` depends on it non-optionally, and a `RecordBatch` crossing the boundary must be the same `arrow`); databases written by 2.0 default to storage version 69 and **older DuckDB cannot read them** (storage format compatibility is one-way; this project supports the 2.0.1 client only — DuckDB 1.5 is not supported and there is no version-probe / read-only-mount fallback for old files, so back up a file before opening it if you need to keep 1.5 readability); upgrade / rollback notes live in `docs/architecture/dependencies/duckdb-2.0.1-upgrade-report.md`.

### 1. Build and run

```bash
cargo check --workspace     # check the workspace
cargo run -p rds-app        # launch the workbench

cargo check-all             # = check --workspace --all-targets
cargo test-all              # = test --workspace -j 2 (concurrency must be limited)
cargo clippy-all            # = clippy --workspace --all-targets
```

### 2. Releases (download and run; nothing is packaged locally)

Release archives are built **in the cloud by GitHub Actions** and attached to the Release page
(no local compilation, no local packaging, no manual upload):

| Platform | Asset | How to start |
| --- | --- | --- |
| Windows x86_64 | `rds-app-<version>-windows-x86_64.zip` | Unzip and run `rds-app.exe` (`duckdb.dll` sits next to it) |
| Linux x86_64 | `rds-app-<version>-linux-x86_64.tar.gz` | Unzip and run `./rds-app` (the shared library resolves via RPATH, no `LD_LIBRARY_PATH` needed) |
| macOS arm64 / x86_64 | `rds-app-<version>-macos-*.tar.gz` | Unzip to get `RdataStation.app`; it is **unsigned**, so the first launch needs right-click → Open (or `xattr -dr com.apple.quarantine RdataStation.app`) |

**Releasing means pushing a tag**; everything else happens in the cloud:

```bash
# the version lives in [workspace.package] of the root Cargo.toml (keep it in sync with the tag)
git tag v0.1.0 && git push origin v0.1.0
```

Each archive ships with a `.sha256` companion. Archive layout (binary + DuckDB shared library +
`assets/`), platform limitations and troubleshooting: `docs/architecture/release/release-pipeline.md`.

Pull requests and pushes to `main` also run a lightweight compile gate (Linux + Windows run
`clippy-all`, no tests) so that "it compiles on one OS but not the other" is caught before a tag is
pushed: see §9 of the same document.

### Things worth knowing

| Item | Why |
| --- | --- |
| **Always `-j 2`** | During a full build, several rustc processes linking heavy crates at once exhaust memory |
| **Don't drop `RUST_MIN_STACK`** | Under edition 2024 the view layer's deeply chained builders recurse further during codegen; without it, `cargo check` passes while `cargo build` / `cargo test` crash |
| The default build excludes `plugin` | `default-members = ["crates/app"]`, and `plugin` is not on the app's dependency graph — a bare `cargo test` won't cover it either |
| The dev data root is `.rds/` | `RDS_HOME` and `TEMP` are both pinned inside the repository so a `cargo clean` can't wipe `global.db` or the key store; an explicit `RDS_HOME=<path>` on the command line still wins |
| **Run `mkdir -p .rds/tmp` on a fresh clone** | `TEMP`/`TMP`/`TMPDIR` are pinned to the in-repo `.rds/tmp`, which a fresh clone does not have: on Windows the MSVC linker cannot create its temporary files and the build fails with `LNK1104` (invisible on Linux/macOS). Create it once after cloning; both CI workflows do it automatically |
| `target/` grows | `tools/target-guard.sh` reports on it (60 GB threshold by default, exit code 1 above it); `tools/target-guard.sh --clean` removes regenerable files |
| Linux / macOS | Set `LD_LIBRARY_PATH` to `third_party/duckdb/2.0.1` for local development (on Windows, `build.rs` copies the DLL for you); **release archives already bake `$ORIGIN` / `@executable_path` into the RPATH**, so they run straight out of the box |

## Quality & verification

Tests are layered in four tiers: **pure unit tests** → **GPUI headless window tests** → **integration / contract tests** → **real-machine probes** (requiring actual databases, `#[ignore]` by default, following the convention that "a default `cargo test` must not require external services").

> **Latest full baseline (2026-12-03, `RDS-beta-0.2.17`)**:
>
> - `cargo test --workspace --no-fail-fast --test-threads=1` = **291 result blocks all green · 5828 passed · 0 failed · 43 ignored** (the two real-database probes `probe_duckdb_extensions` / `probe_and_connect_all_fixtures` are excluded under the standing convention)
> - `cargo check-all --offline -j 2` = **0 error / 0 warning**; `cargo clippy-all` = **0 error** (1366 standing style lints)
> - `cargo test -p rds-ui-guard` = **5 passed** (no raw sizes / no raw colors / panel registration / shared-field allowlist contracts)
> - CI (`clippy (Linux)` / `clippy (Windows)` / `ui-guard`) all green on that tag's commit
> - **Not a gate**: `cargo fmt --check` still does not gate the build (existing files carry rustfmt drift; the repo only formats the hunk in hand)

> **0.2.18 dev-build addendum (untagged; see [`docs/release/notes/RDS-beta-0.2.18.md`](docs/release/notes/RDS-beta-0.2.18.md))**:
> `cargo test --workspace -j 1 --no-fail-fast` (`RUST_TEST_THREADS=1`) = **300 result blocks all green · 6070 passed · 0 failed**;
> `cargo clippy --workspace --all-targets -j 2` cleared the 1366 standing style lints to **0** (0 error / 0 warning; design-level lints closed with explicit allowances plus written rationale).

> **Historical baseline (2026-10-23, 0.2.4-era eleventh run r9, kept for reference; see [`docs/architecture/module-status.md`](docs/architecture/module-status.md) §6.10 A.3)**:
>
> - `cargo test --workspace -j 2 --no-fail-fast` = **108 Running targets + 21 Doc-tests segments · 3162 passed · 1 failed · 48 ignored**; the single failure `quick_open::tests::clicking_a_row_executes_the_selected_action` is the phenomenon-1 case (mouse click on a command-panel row failing to open a right dock panel, tasks #21/#25), **explicitly deferred and not fixed in 0.2.4**; it is not a compile error. The 48 ignored = lib 28: 24 engine real-machine probes · 1 editor · 3 kernel, plus 20 Doc-tests: 16 engine · 1 each of connection / insight / plugin / workbench_shell
> - Excluding the local-only diagnostic script `zz_fixture_probe`, **the project's own suite is 107 Running targets / 3161 passed**
> - Compile gates: `cargo check --workspace --all-targets` 0 error / 3 pre-existing warning heads (plugin `supervisor.rs` unnecessary mut ×2 · workbench `history_editor_entry` unused import · kernel `registry.rs` unused var); `clippy` 0 error (lint warnings are pre-existing style debt, not a hard CI gate); this round introduced no new warnings
> - 0.2.4 features: ① SQL named parameters (`:name` scan-and-substitute + bind dialog + cancel/abort, with pure-function and window state-machine tests); ② insight memory-management chain (configurable DuckDB memory limit + persisted preferences + full-analysis confirmation dialog); ③ global-scope instance distribution for analytics resources (`RowScope` / `InstanceFilter` + distribution job + fixture adaptation); ④ left dock command-panel assembly fix (`apply_left_mode` symmetric active-tab handle; `OpenLeftPanel` registers before syncing the host). This round's logging and asset fixes: ⑤ `metadata_cache` `PRAGMA mmap_size` misuse of `execute` switched to `query_row` with fault tolerance (498 historical WARN eliminated); ⑥ removed the branch that wrongly registered SQLite/DuckDB secrets for local-file sources (64 historical WARN eliminated); ⑦ GPUI vendor window-close / blur timing noise (`window not found` / invalid window handle / cursor-position access denied, etc.) is filtered before write-db, only when `target=="log"` matches, business messages are not swallowed; ⑧ navigation probe connect failure downgraded from `error!` to `warn!` (the failure result is already backfilled to the panel, an environmental state); ⑨ app icons replaced with the revised master, title bar switches the 32px icon by light/dark theme; ⑩ **editor receipts drained per document** (fixed the free-floating idle panels stealing other documents' receipts, which left both success grids and failure error cards empty; two documents' results no longer overwrite each other — real-machine regression closed on 2026-10-23: all 5 receipts claimed correctly, zero cross-document misclaim); ⑪ fixed two parallel-test races (settings out-of-range font-size assertion, mock unknown-column preview)
> - **Known open items in this release (stated honestly, not shipped)**: phenomenon 1 — command-panel mouse click cannot open Insight / Mock / History (keyboard Enter works; the click does not reach the host port; deferred to the next version); the `tx_notes` / `commit_notes` / `source_notes` / `export_notes` channels still drain all receipts before filtering by document, carrying the same cross-panel receipt-loss risk as phenomenon 2, scheduled for stage 1 of the next version; M9 plugin is not wired into the app at all

The table below is the **2026-09-19 per-package snapshot** (same `cargo test-all`; per-target ledger in the history section of `module-status.md`; the two rounds differ in scope — plugin was excluded after 10-16):

| Suite | Measured this round (2026-09-19) |
| --- | --- |
| **Whole workspace** | **85 targets · 2005 passed · 51 ignored · 0 failed** (includes 1 local-only diagnostic script, see below) |
| `rds-engine --lib` | **452 passed / 24 ignored** |
| `rds-editor --lib` | **377** |
| `rds-insight` | lib **227** + end-to-end **14** |
| `rds-mock` | lib **190** + engine integration **37** + persistence round-trip **5** + history/templates **4** + cleanup **2** |
| `rds-workbench --lib` | **116** |
| `rds-analytics-resource` | lib **125** + panel window **18** + dialog window **9** |
| `rds-connection` | lib **48** + `tunnel_roundtrip` **4** |
| `rds-project` | lib **43** + integration **5** |
| `rds-database` | lib **59** |
| `rds-scratchpad` | lib **37** |
| `rds-shared` · `rds-settings` · `rds-plugin` · `rds-paths` · `rds-workbench-shell` | **22** · **21** · **11** · **11** · **1** |
| `ui_contract` | **7** (no raw sizes / no raw colors / panel registry / shared-field allowlist) |

> The table above comes from **one single `cargo test-all` run** (Windows · stable · `-j 2`, 2026-09-19 snapshot). **The per-target ledger and the reproduction commands are in [`docs/architecture/module-status.md`](docs/architecture/module-status.md)**; that round compiled with zero warnings — see the latest baseline section in that ledger for the current warning state.
>
> **Scope**: 1 of those 85 targets is `rds-workbench --test zz_fixture_probe` — a **local-only diagnostic script** (self-checking four real connections) that has been removed from version control and added to the ignore rules (the local file is kept). Excluding it, **the project's own suite is 84 targets / 2004 passed**. It passes this round; in the previous round it failed because the target DuckDB file was locked by another program (`File is already open in … dbeaver.exe`), which is **unrelated to the code**. In the same run, that script's MySQL / PostgreSQL / SQLite paths — six checks in total — **all passed**.

Real-machine probes (environment variables required, not run by default): `duckdb_accel_probe` · `duckdb_export_probe` · `federation_probe` · `federation_credentials_probe` · `oracle_probe` · `sqlglot_capabilities` · `transaction_affinity` · `official_driver_real` · `insight_schema_real` / `insight_source_real`. (The legacy editor execution-chain probes `editor_exec_real` / `editor_session_real` / `federation_sources` / `oracle_federation` were retired on 2026-11-30 together with the old `rds-editor` crate; real-database coverage of the new execution chain is still to be added — see `docs/architecture/editor/editor-progress.md`.)

### How this project treats its own defects

Worth calling out separately: the repository records "what the docs claim" and "what the code actually does" as two distinct things. Every entry in `core-design-current.md` is tagged **［doc］** the design document says this / **［verified］** the code measures this way / **［drift］** the two disagree, and it maintains a list of fixed defects — for example: project creation once produced an `analytics.duckdb` in SQLite format, `delete_schema` referenced a non-existent table so refresh silently did nothing, the L1 cache was always empty because nothing ever filled it, and every cache access reopened the SQLite file. The v1 → v2 migration also fixed a batch of foundations that "looked present but were fake": score cards that were always empty, an acceleration button hardcoded to `false` that therefore never appeared, and test files that had never once compiled.

## Documentation map

The fastest way in, depending on what you want:

| What you want | Start here |
| --- | --- |
| **The quickest full picture** | `docs/architecture/core-design-current.md` — the current-state core design, with a health table and a documentation drift list |
| **Module status and test baselines** | [`docs/architecture/module-status.md`](docs/architecture/module-status.md) — the one measured ledger in this repo: per-crate baselines, wiring status, reproduction commands |
| Architecture overview | `docs/architecture/overview.md` |
| Individual modules (M1–M9) | `docs/architecture/<module>/README.md` is the entry point; each module has five kinds of docs: entry / prototype design / interactive mockup / architecture / dev plan / user guide |
| Layout / theme / UI spec | `docs/architecture/layout/` · `theme/` · `ui/ui-design-spec.md` |
| Dependencies and DuckDB linking | `docs/architecture/dependencies/` |
| **Releases and packaging (tag = release)** | [`docs/architecture/release/release-pipeline.md`](docs/architecture/release/release-pipeline.md) — four-platform cloud build → Release Assets; archive layout, platform limits, troubleshooting |
| The v1 → v2 migration | `docs/migration/v1-to-v2-mapping.md` |
| Interactive prototypes (open in a browser) | The `*-prototype.html` and `*-showcase.html` files under [`docs/architecture/`](docs/architecture/) (self-contained and offline-openable; **design prototypes, not app screenshots**) |

Each module's doc set is self-contained: a pasteable "one page" write-up, a visual showcase page, a prototype design, an architecture and design-rationale document, a dev plan, and a user guide. Look at the prototype for "what does it look like," the architecture doc for "why is it built this way," and §0 of the dev plan for "how far along is it."

## Roadmap & known boundaries

This project **labels what it has not done yet**, ordered here by how close each item is to being usable:

**Near term (with explicit trigger conditions)**

- **Editor analysis units (Phase 1c, deferred)**: making analysis mode a notebook-style collection of units, sessions, and outputs.
- **Full-text metadata search**: **wired** (name tier on `metadata_index` with infix matching; content tier on `metadata_fts` using trigram, covering comments and data types, via Quick Open's `#` mode with a 3-character minimum). **Still missing**: view / routine definition text is not in the FTS corpus.
- **Locating a search hit in the tree**: **both entry points are wired** — the "locate" action on a navigation search result, and `⌥↵` on a Quick Open metadata hit (both expand the chain and select the node; large schemas jump straight to the target's page). The state machine is **pinned by 3 window-level tests** (expand + select + render window + honest failure notes). **Still missing**: actually scrolling the target into view — the tree is a hand-rolled recursive render (not a `List`), so there is no programmatic scroll entry point.
- **Virtual list for the navigation tree**: today the row count is bounded by paging (one page plus "load more"); 100k rows on screen is not yet verified. **Implementation spec is ready** (`docs/architecture/database/database-nav-dev-plan.md` §2.5: the flattened row sequence already exists, `ListDelegate::scroll_to_item` capability verified, five steps S1–S5).
- **Federation L3 bridge**: pulling rows into temp tables to bring in sources that have no scanner.

**Medium term**

- **Plugin host (M9)**: the four extension points (driver / panel / command / setting) have designs and package structure, but **nothing is wired up**; awaiting beta 3 planning.
- **Analysis-table archive (M6 Phase 4)**: letting mock output and editor results be archived as "query / analysis" assets.
- **Freezing dead code**: zero-caller items remain in the engine's cache and persistence layers (including 5 leftover v1 tables); a mechanism is needed to stop further growth. About 4.3k lines were cleaned up first this round (the `dbi` dead layer, duplicated extension management, persistence v1) — item-by-item list in [`data-layer-wiring-matrix.md`](docs/architecture/data-layer-wiring-matrix.md) §7.

**Engineering to-dos**

- **CI is in place** (`.github/workflows/`): `ci.yml` runs the Linux + Windows compile gate (`clippy-all`) on PRs and `main`; `release.yml` builds in the cloud and auto-creates a Release with assets when an `RDS-beta-*` / `v*` tag is pushed (Windows-only during beta). **Still missing**: the workspace has not been run through `cargo fmt` (the formatting gate is not wired up).
- Per-module test baselines used to be snapshots taken on different dates; they are now consolidated into one measured ledger at `docs/architecture/module-status.md` — please update it when you change the implementation.
- **License**: **MIT** (see [`LICENSE`](LICENSE)).

## Credits & notes

RdataStation was inspired by many excellent products, and its architecture genuinely learned from them (introspection levels follow DataGrip's lead; the property panel and result-set experience follow DBeaver's; the driver descriptor model was informed by DBeaver's driver definitions). Here is what the v1 README said, quoted as-is:

> DBeaver is a treasure of the open-source community. DataGrip sets the benchmark for SQL editing experience. Navicat is known for its stability and ease of use. We have deep respect for all of them.

RdataStation does not exist to replace them. It exists to answer a question that, for historical and architectural reasons, they have not focused on yet: **after the query runs and you get a few hundred thousand rows back, what do you want to do next?**

### A friendly warning

This project is in **beta** (`RDS-beta-*` tags ship Windows builds), and **how much is wired up varies a lot between modules**: M1 / M3 / M4 / M5 / M6 / M7 / M8 and the editor's execution chain are live, while the M9 plugin crate is entirely unwired; once verified, a `v*` tag restores the full platform matrix. Please evaluate it yourself before production use, and note the "known gaps" recorded in each module's documentation.

---

<div align="center">

**Analysis begins where the query ends.**

[⬆ Back to top](#contents) · [简体中文](README.md) · [Current architecture](docs/architecture/core-design-current.md)

</div>
