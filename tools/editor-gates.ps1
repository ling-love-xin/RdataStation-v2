# 责任: 编辑器四 crate 的 L5 结构门禁（七条断言，纯静态扫描：不编译、不启动 GUI）。
#
# 用法（仓库根或任意位置均可）：
#   pwsh -File tools/editor-gates.ps1
#   pwsh -File tools/editor-gates.ps1 -VerboseDetail
#
# 退出码：0 = 全部 PASS；1 = 至少一条 FAIL（FAIL 明细逐行打印）。
# 七条与设计文档 docs/architecture/editor/editor-design-optimal-2026-11.md §10.7 / §12 一一对应：
#   ① ui 层模式字面串 0       ② 依赖方向            ③ block_on 0
#   ④ 硬编码颜色 0            ⑤ unwrap/expect 白名单 ⑥ 兼容 re-export 层 0
#   ⑦ 责任头注释 + 规模（>1200 拦、500–1200 需双注释）
#
# ⑤ 的判定范围是**生产代码**：跳过 `/tests/`、`*_tests.rs`，以及 src 内 `#[cfg(test)] mod …` 之后的内容
# （测试里断言失败就该 panic，不在白名单语义内）。

[CmdletBinding()]
param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [switch]$VerboseDetail
)

$ErrorActionPreference = 'Stop'

# 白名单：每行一个相对仓库根的文件路径，⑸ 命中该文件时跳过
$AllowListPath = Join-Path $Root 'tools/editor-gates-allow.txt'

$crates = [ordered]@{
    model    = 'crates/editor/model'
    ui       = 'crates/editor/ui'
    runtime  = 'crates/editor/runtime'
    services = 'crates/editor/services'
}

# 依赖白名单（键 = 各 crate 的 [package].name；值 = 允许出现在 [dependencies] 的依赖键）
$allowedDeps = @{
    # `unicode-width`：显示宽度查表（CJK / 全角按 2 格）。只给 `model::align` 算对齐的目标列，
    # 无 IO / 无 UI / 无时间，属"文本度量"而非能力层；理由同步写在 crates/editor/model/Cargo.toml。
    # `toolbar-layout`（rds-toolbar-layout）：工具栏**布局模型**，零依赖、无 IO / 无 UI，与 `cell` /
    # `exec-channel` 同性质（2026-12-08 抽出；2026-12-09 由 `rds-toolbar` 更名，原名易被读成组件，
    # 理由见 crates/toolbar-layout/Cargo.toml 头注释）。
    'rds-editor-model'    = @('ids','exec-channel','cell','toolbar-layout','serde','serde_json','unicode-width')
    # `syntect` / `two-face`：语法引擎（与 gpui-kit 的 tree-sitter 同层），只给长尾语言查语法，
    # 不进业务判据；加它们的理由写在 crates/editor/ui/Cargo.toml 与
    # docs/architecture/dependencies/core-packages-2026-12-01-upgrade-assessment.md §5.12 ⑥。
    # `toolbar-ui`（rds-toolbar-ui）：工具栏自定义**面板**的通用渲染层，只依赖 `toolbar-layout` + gpui-kit，
    # 不认识任何业务视图（编辑器注入行投影 / 图标 / 落地回调），与 gpui-kit 同层而非能力层
    # （2026-12-08 刀 2，见 crates/toolbar-ui/Cargo.toml 头注释）。
    'rds-editor-ui'       = @('editor_model', 'toolbar-ui', 'gpui-kit', 'syntect', 'two-face')
    'rds-editor-runtime'  = @('editor_model', 'tokio', 'tokio-util')
    'rds-editor-services' = @(
        'editor_model', 'engine', 'database', 'shared', 'rds-sql', 'rds-kernel',
        'paths', 'settings', 'file_meta', 'lsp-types',
        'anyhow', 'thiserror', 'serde', 'serde_json', 'tokio', 'tokio-util',
        'jupyter-protocol', 'jupyter-zmq-client', 'base64', 'rfd',
        'tracing', 'uuid', 'chrono', 'encoding_rs', 'similar', 'regex'
    )
}

function Get-RustFiles {
    param([string]$Dir)
    if (-not (Test-Path -LiteralPath $Dir)) { return @() }
    Get-ChildItem -LiteralPath $Dir -Recurse -Filter '*.rs' -File |
        Where-Object { $_.FullName -notmatch '\\target\\' } |
        Sort-Object FullName
}

function Read-Lines {
    param([string]$Path)
    [System.IO.File]::ReadAllLines($Path, [System.Text.Encoding]::UTF8)
}

function Get-RelPath {
    param([string]$FullName)
    $FullName.Substring($Root.Length).TrimStart('\', '/').Replace('\', '/')
}

$failures = New-Object System.Collections.Generic.List[string]
function Add-Fail {
    param([string]$Msg)
    $failures.Add($Msg)
}

# ---------------------------------------------------------------- ⓪ 目录在位
foreach ($k in $crates.Keys) {
    $p = Join-Path $Root $crates[$k]
    if (-not (Test-Path -LiteralPath $p)) { Add-Fail "⓪ crate 目录不存在: $($crates[$k])" }
}

# ---------------------------------------------------------------- ① 模式字面串
$pattern1 = '"sql"|"analysis"|"general"'
$uiDir = Join-Path $Root $crates['ui']
$hits1 = @()
foreach ($f in (Get-RustFiles $uiDir)) {
    $rel = Get-RelPath $f.FullName
    if ($rel -match '/tests/|_tests\.rs$') { continue }
    foreach ($m in (Select-String -LiteralPath $f.FullName -Pattern $pattern1 -AllMatches -Encoding utf8)) {
        $hits1 += "${rel}:$($m.LineNumber)"
    }
}
if ($hits1.Count -gt 0) { Add-Fail ("① ui 层模式字面串 " + $hits1.Count + " 处: " + ($hits1 -join ', ')) }

# ---------------------------------------------------------------- ② 依赖方向
$dirFail2 = @()
foreach ($k in $crates.Keys) {
    $toml = Join-Path (Join-Path $Root $crates[$k]) 'Cargo.toml'
    if (-not (Test-Path -LiteralPath $toml)) { continue }
    $lines = Read-Lines $toml
    $pkgName = $null
    $section = ''
    $bad = @()
    foreach ($line in $lines) {
        if ($line -match '^\s*\[(.+)\]\s*$') {
            $section = $Matches[1].Trim()
            continue
        }
        if ($section -eq 'package' -and $line -match '^name\s*=\s*"([^"]+)"') { $pkgName = $Matches[1]; continue }
        # 依赖键必须带可选后缀：`dep.workspace = true` / `dep = {...}` 都要认，
        # 否则全仓主流的 `x.workspace = true` 写法会被静默漏掉（本题已用反证探针验过）。
        if ($section -eq 'dependencies' -and $line -match '^([A-Za-z0-9_-]+)(\.[A-Za-z0-9_-]+)?\s*=') {
            $dep = $Matches[1]
            if ($allowedDeps[$pkgName] -notcontains $dep) { $bad += $dep }
        }
    }
    if ($null -eq $pkgName) { Add-Fail "② 无法解析包名: $($crates[$k])/Cargo.toml"; continue }
    if ($bad.Count -gt 0) { $dirFail2 += "$pkgName 出现未允许依赖: $($bad -join ', ')" }
}
if ($dirFail2.Count -gt 0) { Add-Fail ('② 依赖方向: ' + ($dirFail2 -join ' | ')) }

# ② 之二：对外只有"一个编辑器"。除 app（唯一装配点）外，任何 crate 都不得声明
# editor_model / editor_ui / editor_runtime / editor_services 依赖 —— 否则外部看到的就是
# 四个散装的编辑器，而不是一个模块。workbench 只许经 app 的 adapter 触达。
$editorPkgDirs = @(
    'crates/editor/model', 'crates/editor/ui', 'crates/editor/runtime', 'crates/editor/services'
) | ForEach-Object { (Join-Path $Root $_).Replace('\', '/') }
$surface = @()
foreach ($toml in (Get-ChildItem -LiteralPath (Join-Path $Root 'crates') -Recurse -Filter 'Cargo.toml' -File)) {
    $full = $toml.FullName.Replace('\', '/')
    $inEditor = $false
    foreach ($d in $editorPkgDirs) { if ($full.StartsWith($d + '/')) { $inEditor = $true } }
    if ($inEditor) { continue }
    $lines = Read-Lines $toml.FullName
    $name = $null
    $section = ''
    foreach ($line in $lines) {
        if ($line -match '^\s*\[(.+)\]\s*$') { $section = $Matches[1].Trim(); continue }
        if ($section -eq 'package' -and $line -match '^name\s*=\s*"([^"]+)"') { $name = $Matches[1] }
    }
    if ($name -eq 'rds-app') { continue }
    $section = ''
    foreach ($line in $lines) {
        if ($line -match '^\s*\[(.+)\]\s*$') { $section = $Matches[1].Trim(); continue }
        if ($section -eq 'dependencies' -and $line -match '^(editor_model|editor_ui|editor_runtime|editor_services)(\.[A-Za-z0-9_-]+)?\s*=') {
            $surface += ("$name → " + (Get-RelPath $toml.FullName))
        }
    }
}
if ($surface.Count -gt 0) {
    Add-Fail ('② 对外单一入口: 只有 rds-app 可以依赖 editor_*，实际: ' + ($surface -join ' | '))
}

# ② 之三：源码层同样收口 —— `use editor_{model,ui,runtime,services}::` 只允许出现在
# crates/app/src 下（装配层），别处出现就是外部 crate 伸手进了编辑器内部。
$useHits = @()
foreach ($f in (Get-ChildItem -LiteralPath (Join-Path $Root 'crates') -Recurse -Filter '*.rs' -File)) {
    $rel = Get-RelPath $f.FullName
    if ($rel -like 'crates/app/*') { continue }
    if ($rel -like 'crates/editor/model/*' -or $rel -like 'crates/editor/ui/*' -or
        $rel -like 'crates/editor/runtime/*' -or $rel -like 'crates/editor/services/*') { continue }
    foreach ($m in (Select-String -LiteralPath $f.FullName -Pattern 'use editor_(model|ui|runtime|services)::' -AllMatches -Encoding utf8)) {
        $useHits += "${rel}:$($m.LineNumber)"
    }
}
if ($useHits.Count -gt 0) {
    Add-Fail ("② 对外单一入口(源码): 编辑器内部模块被外部 use " + $useHits.Count + " 处: " + ($useHits -join ', '))
}

# ---------------------------------------------------------------- ③ block_on
$hits3 = @()
foreach ($k in @('ui', 'runtime')) {
    foreach ($f in (Get-RustFiles (Join-Path $Root $crates[$k]))) {
        $rel = Get-RelPath $f.FullName
        foreach ($m in (Select-String -LiteralPath $f.FullName -Pattern 'block_on\s*\(' -AllMatches -Encoding utf8)) {
            $hits3 += "${rel}:$($m.LineNumber)"
        }
    }
}
if ($hits3.Count -gt 0) { Add-Fail ("③ block_on " + $hits3.Count + " 处: " + ($hits3 -join ', ')) }

# ---------------------------------------------------------------- ④ 硬编码颜色
$hits4 = @()
foreach ($f in (Get-RustFiles $uiDir)) {
    $rel = Get-RelPath $f.FullName
    if ($rel -match '/tests/|_tests\.rs$') { continue }
    foreach ($m in (Select-String -LiteralPath $f.FullName -Pattern '\brgba?\s*\(|\bhsla?\s*\(|0x[0-9a-fA-F]{6,8}\b' -AllMatches -Encoding utf8)) {
        $hits4 += "${rel}:$($m.LineNumber)"
    }
}
if ($hits4.Count -gt 0) { Add-Fail ("④ ui 硬编码颜色 " + $hits4.Count + " 处: " + ($hits4 -join ', ')) }

# ---------------------------------------------------------------- ⑤ unwrap / expect
$allow = @()
if (Test-Path -LiteralPath $AllowListPath) {
    $allow = Read-Lines $AllowListPath | ForEach-Object { $_.Trim().Replace('\', '/') } |
        Where-Object { $_ -and -not $_.StartsWith('#') }
}
$hits5 = @()
foreach ($k in $crates.Keys) {
    foreach ($f in (Get-RustFiles (Join-Path $Root $crates[$k]))) {
        $rel = Get-RelPath $f.FullName
        if ($rel -match '/tests/|_tests\.rs$|/tests\.rs$') { continue }
        if ($allow -contains $rel) { continue }
        # 只判生产代码：`#[cfg(test)] mod …` 之后算测试模块（本仓一律放文件尾），不扫。
        # 判据要"属性行 + 下一非空行以 mod 开头"，避免 `#[cfg(test)] use …` 把整文件后半段放过。
        $lines = Read-Lines $f.FullName
        $limit = $lines.Count
        for ($i = 0; $i -lt $lines.Count; $i++) {
            if ($lines[$i].Trim() -ne '#[cfg(test)]') { continue }
            $j = $i + 1
            while ($j -lt $lines.Count -and [string]::IsNullOrWhiteSpace($lines[$j])) { $j++ }
            if ($j -lt $lines.Count -and $lines[$j].TrimStart().StartsWith('mod ')) { $limit = $i; break }
        }
        for ($i = 0; $i -lt $limit; $i++) {
            if ($lines[$i] -match '\.unwrap\(\)|\.expect\(') { $hits5 += "${rel}:$($i + 1)" }
        }
    }
}
if ($hits5.Count -gt 0) { Add-Fail ("⑤ 生产代码 unwrap/expect " + $hits5.Count + " 处: " + ($hits5 -join ', ')) }

# ---------------------------------------------------------------- ⑥ 兼容 re-export 层
$hits6 = @()
foreach ($k in $crates.Keys) {
    $lib = Join-Path (Join-Path $Root $crates[$k]) 'src/lib.rs'
    if (-not (Test-Path -LiteralPath $lib)) { Add-Fail "⑥ lib.rs 不存在: $($crates[$k])"; continue }
    $i = 0
    foreach ($line in (Read-Lines $lib)) {
        $i++
        if ($line -match '^\s*pub use\s') { $hits6 += "$($crates[$k])/src/lib.rs:$i" }
    }
}
if ($hits6.Count -gt 0) { Add-Fail ("⑥ lib.rs 兼容 re-export " + $hits6.Count + " 处: " + ($hits6 -join ', ')) }

# ---------------------------------------------------------------- ⑦ 责任头 + 规模
$hits7 = @()
$scanned = 0
foreach ($k in $crates.Keys) {
    foreach ($f in (Get-RustFiles (Join-Path $Root $crates[$k]))) {
        $scanned++
        $rel = Get-RelPath $f.FullName
        $lines = Read-Lines $f.FullName
        $n = $lines.Count
        $head = if ($n -le 25) { $lines } else { $lines[0..24] }
        $hasDuty = ($head | Where-Object { $_ -match '责任:' }).Count -gt 0
        if (-not $hasDuty) { $hits7 += "$rel (缺 `// 责任:` 头注释)"; continue }
        if ($n -gt 1200) { $hits7 += "$rel ($n 行 > 1200 硬拦)"; continue }
        if ($n -ge 500) {
            $all = ($lines | Where-Object { $_ -match '责任:' }).Count
            $why = ($lines | Where-Object { $_ -match '不拆理由:' }).Count
            if ($all -eq 0 -or $why -eq 0) { $hits7 += "$rel ($n 行，500–1200 需 `// 责任:` + `// 不拆理由:`)" }
        }
    }
}
if ($hits7.Count -gt 0) { Add-Fail ('⑦ ' + ($hits7 -join ' ; ')) }

# ---------------------------------------------------------------- 汇总
$titles = @(
    '⓪ 四 crate 目录在位',
    '① ui 模式字面串 0',
    '② 依赖方向',
    '③ block_on 0（ui/runtime）',
    '④ 硬编码颜色 0（ui）',
    '⑤ 生产 unwrap/expect 白名单',
    '⑥ lib.rs 兼容 re-export 0',
    '⑦ 责任头 + 规模'
)

# 按编号归类失败
$byCheck = @{}
foreach ($f in $failures) {
    $key = $f.Substring(0, 1)
    if (-not $byCheck.ContainsKey($key)) { $byCheck[$key] = @() }
    $byCheck[$key] += $f
}

$symbols = @('⓪', '①', '②', '③', '④', '⑤', '⑥', '⑦')
$failCount = 0
for ($i = 0; $i -lt $titles.Count; $i++) {
    $sym = $symbols[$i]
    if ($byCheck.ContainsKey($sym)) {
        $failCount++
        Write-Output ("[FAIL] " + $titles[$i])
        foreach ($d in $byCheck[$sym]) { Write-Output ("       - " + $d) }
    } else {
        Write-Output ("[PASS] " + $titles[$i])
    }
}

Write-Output ("扫描 .rs 文件数: " + $scanned)
if ($failCount -eq 0) {
    Write-Output ("结果: 全部 PASS（0 条失败）")
    exit 0
}
Write-Output ("结果: " + $failCount + " 条 FAIL")
exit 1
