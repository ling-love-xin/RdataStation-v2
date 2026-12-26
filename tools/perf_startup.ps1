# 冷启动到首帧的多次测量。
#
# 口径：进程起始 → 主窗口首帧渲染完成（应用内埋点 `[perf] startup_first_frame_ms=`）。
# 设计说明见 docs/architecture/release/perf-budget.md §3。
#
# 用法（仓库根执行）：
#   powershell -File tools/perf_startup.ps1                 # release 版，跑 5 次
#   powershell -File tools/perf_startup.ps1 -Runs 9
#   powershell -File tools/perf_startup.ps1 -Exe target\debug\rds-app.exe
#
# 注意：每次测量都会真的把应用拉起来（窗口会闪一下），测完由本脚本结束进程。

[CmdletBinding()]
param(
    [int]$Runs = 5,
    [int]$Warmup = 1,
    [string]$Exe = 'target\release\rds-app.exe',
    [int]$TimeoutSec = 30
)

$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$exeFull = if ([IO.Path]::IsPathRooted($Exe)) { $Exe } else { Join-Path $repo $Exe }
if (-not (Test-Path -LiteralPath $exeFull -PathType Leaf)) {
    throw "找不到被测可执行文件：$exeFull（先 cargo build --release -p rds-app）"
}

# 抢 CPU 会让数字虚高：有编译在跑就不测。
$busy = @(Get-Process -Name cargo, rustc -ErrorAction SilentlyContinue)
if ($busy.Count -gt 0) {
    throw "检测到 cargo/rustc 正在运行（$($busy.Count) 个进程），先等编译结束再测，否则数字不可信"
}

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$tmpDir = Join-Path $repo '.rds\tmp'
if (-not (Test-Path -LiteralPath $tmpDir)) { New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null }
$csv = Join-Path $tmpDir "perf-startup-$stamp.csv"
'run,first_frame_ms,window_opened_ms,note' | Set-Content -LiteralPath $csv -Encoding UTF8

$previousTrace = $env:RDS_PERF_TRACE
$env:RDS_PERF_TRACE = '1'

Write-Host "被测：$exeFull"
Write-Host ("数据根 RDS_HOME：{0}" -f ($(if ($env:RDS_HOME) { $env:RDS_HOME } else { '(未设，用 exe 同级目录)' })))
Write-Host "跑 $Warmup 轮预热 + $Runs 轮统计（每次真的启动应用）"
Write-Host ''

# 拉起一次，等到首帧埋点出现（或超时），结束后杀掉进程，返回两个数。
function Measure-Once {
    param([string]$Tag)

    $log = Join-Path $tmpDir "perf-$stamp-$Tag.log"
    $proc = Start-Process -FilePath $exeFull -PassThru `
        -WorkingDirectory (Split-Path -Parent $exeFull) `
        -RedirectStandardError $log -RedirectStandardOutput "$log.out" `
        -WindowStyle Normal

    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    $firstFrame = $null
    $windowOpened = $null
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 100
        if (-not (Test-Path -LiteralPath $log)) { continue }
        $text = Get-Content -LiteralPath $log -Raw -Encoding utf8 -ErrorAction SilentlyContinue
        if (-not $text) { continue }
        $m1 = [regex]::Match($text, 'startup_first_frame_ms=([0-9]+\.[0-9]+)')
        $m2 = [regex]::Match($text, 'startup_window_opened_ms=([0-9]+\.[0-9]+)')
        if ($m2.Success -and -not $windowOpened) { $windowOpened = [double]$m2.Groups[1].Value }
        if ($m1.Success) { $firstFrame = [double]$m1.Groups[1].Value; break }
        if ($proc.HasExited) { break }
    }

    if (-not $proc.HasExited) {
        try { Stop-Process -Id $proc.Id -Force -ErrorAction Stop } catch { }
        # 退出钩子要落最后一批日志，给它一点时间再继续
        Start-Sleep -Milliseconds 300
    }

    [pscustomobject]@{
        FirstFrame  = $firstFrame
        WindowOpened = $windowOpened
        Log         = $log
    }
}

for ($i = 1; $i -le $Warmup; $i++) {
    $r = Measure-Once -Tag "warmup$i"
    $note = if ($null -eq $r.FirstFrame) { 'TIMEOUT' } else { 'warmup' }
    $ff = if ($null -eq $r.FirstFrame) { '' } else { $r.FirstFrame }
    $wo = if ($null -eq $r.WindowOpened) { '' } else { $r.WindowOpened }
    ('warmup{0},{1},{2},{3}' -f $i, $ff, $wo, $note) | Add-Content -LiteralPath $csv -Encoding UTF8
    if ($null -eq $r.FirstFrame) {
        Write-Host ("预热 {0}: TIMEOUT（见日志 {1}）" -f $i, $r.Log)
    } else {
        Write-Host ("预热 {0}: {1:N1} ms" -f $i, $r.FirstFrame)
    }
}

$samples = @()
for ($i = 1; $i -le $Runs; $i++) {
    $r = Measure-Once -Tag "run$i"
    if ($null -eq $r.FirstFrame) {
        'run{0},,,TIMEOUT' -f $i | Add-Content -LiteralPath $csv -Encoding UTF8
        Write-Host ("第 {0} 次: TIMEOUT（见日志 {1}）" -f $i, $r.Log)
        continue
    }
    $samples += $r.FirstFrame
    $wo = if ($null -eq $r.WindowOpened) { '' } else { $r.WindowOpened }
    ('run{0},{1},{2},ok' -f $i, $r.FirstFrame, $wo) | Add-Content -LiteralPath $csv -Encoding UTF8
    if ($null -eq $r.WindowOpened) {
        Write-Host ("第 {0} 次: {1:N1} ms（窗口就绪 ?）" -f $i, $r.FirstFrame)
    } else {
        Write-Host ("第 {0} 次: {1:N1} ms（窗口就绪 {2:N1} ms）" -f $i, $r.FirstFrame, $r.WindowOpened)
    }
}

Write-Host ''
if ($samples.Count -eq 0) {
    Write-Host '没有拿到任何有效样本（全部 TIMEOUT）：先看上面的日志，多半是解锁窗或启动报错。'
    exit 1
}

$sorted = $samples | Sort-Object
$n = $sorted.Count
$median = if ($n % 2 -eq 1) { $sorted[[int](($n - 1) / 2)] } else { ($sorted[$n / 2 - 1] + $sorted[$n / 2]) / 2 }
Write-Host ('median {0:N1} ms · min {1:N1} ms · max {2:N1} ms · n={3}' -f $median, $sorted[0], $sorted[-1], $n)
Write-Host "样本 CSV：$csv"
Write-Host ''
Write-Host '把 median / min / max 连同数据根、被测 exe 一起抄进 docs/architecture/release/perf-budget.md §3.5。'
