<#
The speed measurements a gate needs from the Windows reference computer, in one command
(task #477; NFR-PRF-01..06, NFR-PRF-08, FR-VLT-01, FR-VLT-04; ADR-0019).
The page to follow is docs/05-testing/owner-gate-run.md.

    powershell -ExecutionPolicy Bypass -File bench\budget\owner-gate-run.ps1 -Commit <commit>

It runs the harnesses of .github/workflows/budgets.yml, with --profile reference where a
harness takes a profile. The limits, sample counts and verdicts are the harnesses' own.

It writes one file, serat-gate-run.json, at the top of the repository: times, verdicts, the
commit, and facts about the computer (cores, memory, Windows and WebView2 versions, power
plan, scanner state, processor load). Folder paths, the user name and the computer name
are removed before anything is written. It sends nothing anywhere. cargo downloads the
Rust libraries it needs when it builds.

YOUR OWN SERAT IS NOT TOUCHED: not your vault, not the vault Serat remembers, not your
settings, not its web view data; and no window of yours is closed. Serat is started only on
a made-up vault in bench\vaults, with settings and web view folders of its own inside
bench\out\owner-gate. Before the first figure the script proves that Serat reads the
settings folder it was given. Do not run the script as administrator.

WHAT IT TOUCHES: this checkout (the build in target, the made-up vaults, bench\out,
serat-gate-run.json), the temporary folder, and cargo's own folder for libraries it
downloads. It changes no Windows setting, no power plan and nothing in the virus scanner.
While it runs it asks Windows not to sleep; the request ends with it.

  -Only a,b    run these parts again (names are printed at the start)
  -Restart     forget the finished parts; the old file is kept as serat-gate-run.previous.json
  -Rehearsal   for the hosted test of this script: report what is wrong with the computer
               and go on. The figures are then not gate figures.
  -Sample      with -Rehearsal: very few samples, only to see that the script works
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Commit,
    [string[]]$Only = @(),
    [switch]$Restart,
    [switch]$Rehearsal,
    [switch]$Sample
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2

# Not a verdict rule: above this processor load, before a part starts, it waits.
$MaxLoadPercent = 20
$MinFreeGB = 20

$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $root
$work = Join-Path $root 'bench\out\owner-gate'
$logs = Join-Path $work 'logs'
$profileDir = Join-Path $work 'profile'
$resultFile = Join-Path $root 'serat-gate-run.json'
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$built = Join-Path $target 'release'
$realProfile = $env:USERPROFILE

function Stop-Run([string]$Sentence) {
    Write-Host ''
    Write-Host "Stopped: $Sentence"
    exit 2
}

function Hide-Personal([string]$Text) {
    if ([string]::IsNullOrEmpty($Text)) { return '' }
    foreach ($known in @($work, $root, $env:TEMP, $realProfile)) {
        if ($known) {
            foreach ($form in @($known, $known.Replace('\', '/'), $known.Replace('\', '\\'))) {
                $Text = [regex]::Replace($Text, [regex]::Escape($form), '<folder>', 'IgnoreCase')
            }
        }
    }
    # Any other path: from the drive letter or the share to the end of the line or quote.
    $Text = [regex]::Replace($Text, '(?<![A-Za-z0-9])[A-Za-z]:[\\/][^"''\r\n]*', '<path>')
    $Text = [regex]::Replace($Text, '\\\\[^"''\r\n]*', '<path>')
    foreach ($name in @($env:USERNAME, $env:COMPUTERNAME)) {
        if ($name -and $name.Length -ge 2) {
            $Text = [regex]::Replace($Text, '\b' + [regex]::Escape($name) + '\b', '<name>', 'IgnoreCase')
        }
    }
    return $Text
}

# The parts, those of the P1 gate first. Minutes are estimates for the reference computer.
function New-Part($Name, $Gate, $Ids, $Minutes, $Exe, [string[]]$Arguments, [string[]]$Few) {
    @{ Name = $Name; Gate = $Gate; Ids = $Ids; Minutes = $Minutes; Exe = $Exe
       Arguments = $Arguments; Few = $Few; Vault = $false; App = $false; Env = @{}; Judged = $true }
}
$ref = @('--profile', 'reference')
$parts = @(
    (New-Part 'serat-term' 'P1' 'NFR-PRF-01' 3 'prf01-serat-term' $ref @('--iterations', '2'))
    (New-Part 'cold-start' 'P1' 'NFR-PRF-01' 5 'prf01-cold-start' $ref @('--iterations', '2'))
    (New-Part 'save-to-index' 'P1' 'NFR-PRF-03' 4 'prf03-save-to-index' $ref @('--iterations', '5'))
    (New-Part 'hub-save' 'P1' 'NFR-PRF-03' 19 'p1-save-tail' @('--vault', '20k', '--iterations', '1000', '--gap-ms', '1000', '--assert') @('--vault', '20k', '--iterations', '5', '--gap-ms', '50'))
    (New-Part 'rebuild' 'P1' 'NFR-PRF-04' 4 'prf04-full-rebuild' $ref @('--iterations', '1'))
    (New-Part 'external-change' 'P1' 'FR-VLT-04' 8 'p1-external-change' @('--vault', '20k', '--single', '100', '--batches', '20', '--assert', '--quiesce-checkpointer') @('--vault', '20k', '--single', '3', '--batches', '2', '--assert', '--quiesce-checkpointer'))
    (New-Part 'file-tree' 'P1' 'FR-VLT-01' 3 'p1-tree-path' @('--vault', '20k', '--assert') @('--iterations', '3', '--cold-iterations', '1'))
    (New-Part 'switcher-20k' 'P1' 'NFR-PRF-06' 3 'p1-switcher' @('--vault', '20k', '--assert') @('--passes', '1'))
    (New-Part 'switcher-50k' 'P1' 'NFR-PRF-06' 7 'p1-switcher' @('--vault', '50k') @('--passes', '1'))
    (New-Part 'read-paths' 'P1' 'FR-NAV-02 NFR-PRF-03' 6 'p1-read-paths' @('--vault', '20k') @('--iterations', '3'))
    (New-Part 'query-shapes' 'P2' 'NFR-PRF-05' 5 'p2-query' @('--assert') @())
    (New-Part 'range-scan' 'P2' 'NFR-PRF-05 FR-STR-05' 3 'cargo' @('test', '--release', '-p', 'budget', '--test', 'range_scan', '--', '--nocapture') @())
    (New-Part 'tag-index-save' 'P2' 'NFR-PRF-03 NFR-PRF-05' 15 'p2-tag-save' @() @())
)
foreach ($p in $parts) {
    if (@('serat-term', 'cold-start', 'save-to-index') -contains $p.Name) { $p.App = $true }
    # Each CI job starts from a newly made vault, and so does each part.
    if ($p.Name -ne 'range-scan') { $p.Vault = $true }
    if (@('switcher-50k', 'read-paths', 'tag-index-save') -contains $p.Name) { $p.Judged = $false }
    if ($p.Name -eq 'range-scan') { $p.Env = @{ SERAT_BUDGET_ASSERT = '1' } }
}

$Only = @($Only | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
foreach ($name in $Only) {
    if (@($parts | Where-Object { $_.Name -eq $name }).Count -eq 0) {
        Stop-Run "there is no part called '$name'; the parts are $(($parts | ForEach-Object { $_.Name }) -join ', ')."
    }
}
if ($Sample -and -not $Rehearsal) { Stop-Run '-Sample is only for the hosted test and needs -Rehearsal.' }
Write-Host 'Your own Serat is not touched: not its vault, settings or web view data, and no window is closed.'
Write-Host 'Written to: this checkout, the temporary folder and cargo''s library folder.'
if ($Sample) {
    Write-Host ''
    Write-Host 'SAMPLE RUN: very few samples. NO FIGURE FROM IT COUNTS, and nothing in it is a pass or a miss.'
} elseif ($Rehearsal) {
    Write-Host 'REHEARSAL: the computer is not checked. No figure from it is a gate figure.'
}

# ---- Checks that need no build ------------------------------------------------------
function Need([bool]$Ok, [string]$Sentence) {
    if ($Ok) { return }
    if ($Rehearsal) { Write-Host "Rehearsal, going on although: $Sentence"; return }
    Stop-Run $Sentence
}
foreach ($tool in @('git', 'cargo', 'rustc')) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        Stop-Run "$tool was not found; install Git and Rust (rustup) and open a new terminal."
    }
}
$head = (& git rev-parse HEAD)
if ($LASTEXITCODE -ne 0) { Stop-Run 'this folder is not a git checkout of Serat.' }
if ($Commit.Length -lt 7 -or -not $head.StartsWith($Commit.ToLower())) {
    Stop-Run "this checkout is at $($head.Substring(0, 12)) and not at $Commit; run 'git fetch' and then 'git checkout $Commit'."
}
if (@(& git status --porcelain).Count -ne 0) {
    Stop-Run "the checkout has changed or new files ('git status' lists them); undo or move them and run again."
}
$drive = (Get-Item $root).PSDrive
Need (($drive.Free / 1GB) -ge $MinFreeGB) "drive $($drive.Name): has less than $MinFreeGB GB free; free some space."
Add-Type -AssemblyName System.Windows.Forms
function Test-Mains { "$([System.Windows.Forms.SystemInformation]::PowerStatus.PowerLineStatus)" -ne 'Offline' }
Need (Test-Mains) 'the computer is on battery; plug in the mains adapter.'
function Test-Scanner {
    try { return [bool](Get-MpComputerStatus).RealTimeProtectionEnabled } catch { return $false }
}
Need (Test-Scanner) 'real-time protection is off or cannot be read; turn it on by hand in Windows Security, Virus and threat protection, Manage settings, for the length of the run.'
Need (@(Get-Process -Name serat -ErrorAction SilentlyContinue).Count -eq 0) 'Serat is running; close it yourself when you are ready, then run the same command again. The script closes nothing of yours.'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$asAdministrator = (New-Object Security.Principal.WindowsPrincipal($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
# As administrator WebView2 may ignore the folder it is given and use your own.
Need (-not $asAdministrator) 'this window runs as administrator; open an ordinary PowerShell window and run the command there.'

New-Item -ItemType Directory -Force -Path $logs, (Join-Path $profileDir 'AppData\Roaming'), (Join-Path $profileDir 'AppData\Local') | Out-Null

# ---- The result file, which is also what a later run carries on from ----------------
$mode = if ($Sample) { 'sample' } elseif ($Rehearsal) { 'rehearsal' } else { 'gate' }
$done = @{}
if (Test-Path $resultFile) {
    $old = [IO.File]::ReadAllText($resultFile) | ConvertFrom-Json
    if ($Restart -or $old.commit -ne $head -or $old.mode -ne $mode) {
        Move-Item -Force $resultFile (Join-Path $root 'serat-gate-run.previous.json')
        Write-Host 'The old result file was kept as serat-gate-run.previous.json; starting fresh.'
    } else {
        foreach ($entry in @($old.parts)) { $done[$entry.name] = $entry }
    }
}

function Get-WebView2Version {
    $key = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    foreach ($path in @("HKLM:\SOFTWARE\WOW6432Node\$key", "HKLM:\SOFTWARE\$key", "HKCU:\Software\$key")) {
        $found = Get-ItemProperty -Path $path -Name pv -ErrorAction SilentlyContinue
        if ($found) { return $found.pv }
    }
    return 'unknown'
}
$os = Get-CimInstance Win32_OperatingSystem
$node = if (Get-Command node -ErrorAction SilentlyContinue) { "$(& node --version)" } else { 'not installed (no part of this run needs it)' }
$computer = [ordered]@{
    windows       = "$($os.Caption) build $($os.BuildNumber)"
    processor     = "$((Get-CimInstance Win32_Processor | Select-Object -First 1).Name)".Trim()
    logical_cores = [Environment]::ProcessorCount
    # What Windows says the screen refreshes at (task #480). Read only.
    screen_hz     = [int[]]@(Get-CimInstance Win32_VideoController | Where-Object { $_.CurrentRefreshRate } | ForEach-Object { $_.CurrentRefreshRate })
    memory_gb     = [math]::Round($os.TotalVisibleMemorySize / 1MB, 1)
    webview2      = Get-WebView2Version
    rustc         = "$(& rustc --version)"
    node          = $node
}

function Save-Result {
    $entries = @(foreach ($p in $parts) { if ($done.ContainsKey($p.Name)) { $done[$p.Name] } })
    $file = [ordered]@{
        task     = '#477'
        commit   = $head
        mode     = $mode
        note     = $(if ($mode -eq 'gate') { 'Gate conditions were checked before each part; each attempt records them.' } else { 'NOT GATE FIGURES.' })
        computer = $computer
        parts    = $entries
    }
    $json = ConvertTo-Json $file -Depth 12
    [IO.File]::WriteAllText($resultFile, $json, (New-Object Text.UTF8Encoding($false)))
}

# ---- Running a program -------------------------------------------------------------
function Invoke-Program([string]$Path, [string[]]$Arguments, [string]$Label, [hashtable]$Environment) {
    $out = Join-Path $logs "$Label.out.txt"
    $err = Join-Path $logs "$Label.err.txt"
    $saved = @{}
    foreach ($key in $Environment.Keys) {
        $saved[$key] = [Environment]::GetEnvironmentVariable($key)
        [Environment]::SetEnvironmentVariable($key, $Environment[$key])
    }
    try {
        $start = @{ FilePath = $Path; WorkingDirectory = $root; NoNewWindow = $true; PassThru = $true
                    RedirectStandardOutput = $out; RedirectStandardError = $err }
        if ($Arguments.Count -gt 0) { $start.ArgumentList = $Arguments }
        $process = Start-Process @start
        $null = $process.Handle # without this, ExitCode is empty afterwards
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while (-not $process.WaitForExit(120000)) {
            Write-Host ("    still running after {0:0} min" -f $clock.Elapsed.TotalMinutes)
        }
        $process.WaitForExit()
        return @{ Code = $process.ExitCode; Out = @([IO.File]::ReadAllLines($out)); Err = @([IO.File]::ReadAllLines($err)) }
    } finally {
        foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) }
    }
}

function Get-Last([string[]]$Lines, [int]$Count) {
    [string[]]@($Lines | Select-Object -Last $Count | ForEach-Object { Hide-Personal $_ })
}

# ---- Build -------------------------------------------------------------------------
# The environment a build or a harness sees is the terminal's own, minus these.
foreach ($name in @('SERAT_BENCH_WEBVIEW_DATA_PER_LAUNCH', 'SERAT_BUDGET_ASSERT', 'SERAT_REPO_ROOT', 'SERAT_STARTUP_TRACE', 'WEBVIEW2_USER_DATA_FOLDER', 'WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS')) {
    [Environment]::SetEnvironmentVariable($name, $null)
}
$env:SERAT_BIN = Join-Path $built 'serat.exe'

$wanted = @($parts | Where-Object {
    if ($Only.Count -gt 0) { $Only -contains $_.Name }
    else { -not $done.ContainsKey($_.Name) -or $done[$_.Name].status -eq 'not run' }
})
if ($Sample) { $wanted = @($wanted | Where-Object { $_.Name -ne 'tag-index-save' }) }
if ($wanted.Count -eq 0) {
    Write-Host "Every part is already in serat-gate-run.json. To run one again: -Only <name>."
    exit 0
}
$minutes = ($wanted | ForEach-Object { $_.Minutes } | Measure-Object -Sum).Sum
Write-Host ""
Write-Host "Parts to run: $(($wanted | ForEach-Object { $_.Name }) -join ', ')"
if ($Sample) { Write-Host 'The times below are for a full run, not for a sample.' }
Write-Host "About 10 to 20 minutes of building the first time, then about $minutes minutes of measuring."
Write-Host "Do not use the computer, close the lid or lock the screen until it says Done."
Write-Host ""

try {
    $awake = Add-Type -Name Awake -Namespace Serat -PassThru -MemberDefinition '[DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint flags);'
    # Continuous, system required, display required. A request, not a setting.
    $null = $awake::SetThreadExecutionState([uint32]'2147483651')
} catch { Write-Host 'Could not ask Windows to stay awake; do not let the computer sleep.' }

function Invoke-Cargo([string[]]$Arguments) {
    Write-Host "Building: cargo $($Arguments -join ' ')"
    $ErrorActionPreference = 'Continue'
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) {
        Stop-Run 'the build failed and nothing was measured; send the lines that start with "error", after taking out any folder names.'
    }
}
Invoke-Cargo @('build', '--release', '-p', 'serat-app')
Invoke-Cargo @('build', '--release', '-p', 'vaultgen')
$bins = @('environment') + @($parts | Where-Object { $_.Exe -ne 'cargo' } | ForEach-Object { $_.Exe } | Select-Object -Unique)
Invoke-Cargo (@('build', '--release', '-p', 'budget') + @($bins | ForEach-Object { '--bin'; $_ }))
Invoke-Cargo @('test', '--release', '-p', 'budget', '--test', 'range_scan', '--no-run')

$digest = [regex]::Match([IO.File]::ReadAllText((Join-Path $root '.github\workflows\budgets.yml')), '--preset 20k --force --expect ([0-9a-f]+)').Groups[1].Value
if (-not $digest) { Stop-Run 'the vault digest was not found in .github\workflows\budgets.yml.' }

# ---- Conditions before and after each part -----------------------------------------
function Get-Conditions {
    $run = Invoke-Program (Join-Path $built 'environment.exe') @() 'environment' @{}
    $text = $run.Out -join "`n"
    $load = [regex]::Match($text, 'cpu load (\d+)%')
    $other = [regex]::Match($text, 'rustc/link processes (\d+)')
    @{
        Lines    = Get-Last $run.Out 5
        Eligible = ($run.Code -eq 0)
        Load     = $(if ($load.Success) { [int]$load.Groups[1].Value } else { $null })
        Builds   = $(if ($other.Success) { [int]$other.Groups[1].Value } else { $null })
        Mains    = (Test-Mains)
    }
}
function Wait-Quiet {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        $c = Get-Conditions
        $problem = $null
        if (-not $c.Eligible) { $problem = 'real-time protection is off or unreadable; turn it on by hand and run the same command again.' }
        elseif (-not $c.Mains) { $problem = 'the computer is on battery; plug it in and run the same command again.' }
        elseif ($null -ne $c.Builds -and $c.Builds -gt 0) { $problem = 'another program is compiling; close it and run the same command again.' }
        elseif ($null -ne $c.Load -and $c.Load -gt $MaxLoadPercent) { $problem = "something else is using the processor ($($c.Load)%); close it and run the same command again." }
        if (-not $problem -or $Rehearsal) { return $c }
        if ($clock.Elapsed.TotalMinutes -ge 5) { Stop-Run $problem }
        Write-Host "    waiting: $problem"
        Start-Sleep -Seconds 30
    }
}

# ---- A settings folder for Serat alone ---------------------------------------------
# Windows works out AppData from USERPROFILE of the process that asks. Serat is started
# with another USERPROFILE, and the script checks that it took effect before starting it.
$separate = @{
    USERPROFILE  = $profileDir
    APPDATA      = (Join-Path $profileDir 'AppData\Roaming')
    LOCALAPPDATA = (Join-Path $profileDir 'AppData\Local')
    # WebView2's own variable, naming the folder Serat would use there anyway.
    WEBVIEW2_USER_DATA_FOLDER = (Join-Path $profileDir 'AppData\Local\app.serat.desktop')
}
$appState = @{ Checked = $false; Problem = $null }
function Test-SeparateProfile {
    if ($appState.Checked) { return }
    $appState.Checked = $true
    $ask = '[Environment]::GetFolderPath(''ApplicationData'') + ''|'' + [Environment]::GetFolderPath(''LocalApplicationData'')'
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($ask))
    $run = Invoke-Program 'powershell.exe' @('-NoProfile', '-NonInteractive', '-EncodedCommand', $encoded) 'profile-check' $separate
    $answer = ($run.Out -join '').Trim()
    $expected = "$($separate.APPDATA)|$($separate.LOCALAPPDATA)"
    if ($answer -ne $expected) {
        $appState.Problem = 'Windows did not give a separate settings folder, so Serat was not started.'
        return
    }
    # One start that is not measured. It proves that Serat reads the settings folder it was
    # given: a settings file there that cannot be read makes Serat keep a copy beside it.
    # A start with --exit-after-ready writes no settings. It also makes the new web view
    # folder, as on a computer where Serat has run before.
    $settings = Join-Path $separate.APPDATA 'Serat\settings.toml'
    $kept = "$settings.bad"
    New-Item -ItemType Directory -Force -Path (Split-Path $settings) | Out-Null
    Remove-Item -Force -ErrorAction SilentlyContinue $settings, $kept
    [IO.File]::WriteAllText($settings, 'probe = [ not toml')
    Write-Host '    first start of Serat in its own folder (not measured)'
    $vault = Join-Path $root 'bench\vaults\vault-20k'
    $null = Invoke-Program $env:SERAT_BIN @('--vault', "`"$vault`"", '--exit-after-ready') 'warm-up' $separate
    if (-not (Test-Path $kept)) {
        $appState.Problem = 'Serat did not read the settings folder it was given, so its parts were not run.'
    }
    Remove-Item -Force -ErrorAction SilentlyContinue $settings, $kept
}

# ---- What a part's run says --------------------------------------------------------
# The harness's own words and exit code, sorted into: within the limit, missed, undecided,
# could not measure, not valid, reported only. Nothing here changes a verdict.
function Get-Outcome($Part, $Run, $Figures) {
    $out = @($Run.Out)
    $all = @($Run.Out) + @($Run.Err)
    if ($Run.Code -eq 3) { return 'COULD NOT MEASURE: Serat was not found' }
    if ($Part.Exe -like 'prf*') {
        $words = @($out | Where-Object { $_ -cmatch '^(PASS|FAIL|INDETERMINATE|REPORTED|REPORT-ONLY)\s' } | ForEach-Object { ($_ -split '\s+')[0] })
        if ($Run.Code -eq 0) {
            if ($words -contains 'PASS') { return 'within the limit' }
            if ($words.Count -gt 0) { return 'reported, not judged' }
            return 'COULD NOT MEASURE: exit 0 and no verdict line'
        }
        if ($words -contains 'INDETERMINATE') { return 'UNDECIDED: the samples fall on both sides of the limit' }
        if ($words -contains 'FAIL') {
            $why = @($Figures | Where-Object { $_.PSObject.Properties['degraded'] -and $_.degraded } | ForEach-Object { $_.degraded })
            if ($why.Count -gt 0) { return "NOT VALID: $($why -join '; ')" }
            return 'MISSED the limit'
        }
        return "COULD NOT MEASURE: exit $($Run.Code)"
    }
    if ($Part.Name -eq 'hub-save') {
        $verdict = @($out | Where-Object { $_ -match '^NFR-PRF-03 hub-note save verdict:' })
        if ($Sample -and $Run.Code -eq 0) { return 'reported, not judged' }
        if ($Run.Code -eq 0 -and @($verdict -match ': within ').Count -gt 0) { return 'within the limit' }
        if ($Run.Code -eq 1 -and @($verdict -match ': over ').Count -gt 0) { return 'MISSED the limit' }
        if ($Run.Code -eq 2 -and @($verdict -match ': undecided').Count -gt 0) { return 'UNDECIDED: saves on both sides of the limit, waits for the owner' }
        return "COULD NOT MEASURE: exit $($Run.Code)"
    }
    if ($Run.Code -eq 0) {
        if (-not $Part.Judged) { return 'reported, not judged' }
        if (@($out | Where-Object { $_ -match 'report-only here' }).Count -gt 0) { return 'reported, not judged here (not gate eligible)' }
        return 'within the limit'
    }
    # p1-external-change exits 1 for a miss and 2 when it cannot measure. The others say it.
    if ($Part.Name -eq 'external-change' -and $Run.Code -eq 1) { return 'MISSED the limit' }
    if (@($all | Where-Object { $_ -match '\(--assert\)|gated shapes over|over 100ms:' }).Count -gt 0) { return 'MISSED the limit' }
    return "COULD NOT MEASURE: exit $($Run.Code)"
}

# The main figures of a part, for the console: times and limits, no paths.
function Get-Main($Part, $Run, $Figures) {
    $lines = @()
    $out = @($Run.Out)
    if ($Part.Exe -like 'prf*') {
        foreach ($f in @($Figures | Where-Object { $_.PSObject.Properties['value_ms'] })) {
            # A figure that is not a gate has its old limit beside it, which is not applied.
            $limit = if ($f.PSObject.Properties['gated'] -and -not $f.gated) { 'reported, not judged' } else { "limit $($f.limit_ms) ms" }
            $lines += "$($f.budget_id): $($f.statistic) $($f.value_ms) ms, max $($f.max_ms) ms, $limit, n=$($f.samples_n)"
        }
        # For a save over the limit, where its time went.
        $lines += @($out | Where-Object { $_ -match '^\s+(over limit\s|sample\s+\d+ [\d.]+ ms:)' } | Select-Object -First 7)
        for ($i = 0; $i -lt $out.Count; $i++) {
            if ($out[$i] -match 'scale independence') { $lines += $out[$i..([math]::Min($i + 3, $out.Count - 1))] }
        }
    } elseif ($Part.Name -eq 'hub-save') {
        $lines += @($out | Where-Object { $_ -match '^NFR-PRF-03 hub-note save|^  longest: ' })
    } elseif ($Part.Name -eq 'query-shapes') {
        $lines += @($out | Where-Object { $_ -match '\sp95\s+[\d.]+ ms' } |
            Sort-Object { [double][regex]::Match($_, 'p95\s+([\d.]+)').Groups[1].Value } -Descending | Select-Object -First 5)
        $lines += @($out | Where-Object { $_ -match '^NFR-PRF-05:' })
    } elseif ($Part.Name -eq 'read-paths') {
        for ($i = 1; $i -lt $out.Count; $i++) {
            if ($out[$i] -match 'p50 .* p95 .* max ') { $lines += "$($out[$i - 1].Trim()): $($out[$i].Trim())" }
        }
    } else {
        $pattern = switch -Wildcard ($Part.Name) {
            'external-change' { '^(single|batch): p95|^write to visible|^checkpointer quiet' }
            'file-tree' { 'p95 .* max|Rust-side lower bound' }
            'switcher-*' { 'own row|keystroke 3|(default|heading) mode .* max' }
            'range-scan' { 'p95 .*limit' }
            default { 'p95 with the index|^condition 4' }
        }
        $lines += @($out | Where-Object { $_ -match $pattern })
    }
    foreach ($line in @($lines | Select-Object -First 14)) {
        $line = Hide-Personal $line
        if ($Sample) { $line = $line -creplace '\b(PASS|FAIL|INDETERMINATE|REPORTED|REPORT-ONLY|MISS|OVER)\b', '-' -replace ': within\b', ':' }
        if ($line.Length -gt 220) { $line = $line.Substring(0, 220) + '...' }
        $line
    }
}

# ---- The parts ---------------------------------------------------------------------
$number = 0
foreach ($part in $wanted) {
    $number++
    $left = ($wanted | Select-Object -Skip ($number - 1) | ForEach-Object { $_.Minutes } | Measure-Object -Sum).Sum
    Write-Host ("[{0}/{1}] {2} ({3} gate, {4}), about {5} min; about {6} min left. Started {7:HH:mm}." -f $number, $wanted.Count, $part.Name, $part.Gate, $part.Ids, $part.Minutes, $left, (Get-Date))
    $attempts = @()
    if ($done.ContainsKey($part.Name)) { $attempts = @($done[$part.Name].attempts) }
    $arguments = [string[]]$part.Arguments
    if ($Sample -and $part.Few.Count -gt 0) {
        # Only the counts change: they follow the part's own arguments, except where a
        # harness refuses a count given twice.
        # p1-save-tail also refuses to judge a short series, so --assert is left out.
        $arguments = [string[]]$(if (@('external-change', 'hub-save') -contains $part.Name) { $part.Few } else { $part.Arguments + $part.Few })
    }
    $status = 'not run'
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $attempt = [ordered]@{ started_utc = (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd HH:mm'); arguments = $arguments }
    try {
        if ($part.Vault) {
            $vaultRun = Invoke-Program (Join-Path $built 'vaultgen.exe') @('--preset', '20k', '--force', '--expect', $digest) 'vault' @{}
            if ($vaultRun.Code -ne 0) { throw "the made-up vault could not be made: $((Get-Last $vaultRun.Err 3) -join ' ')" }
        }
        $environment = @{}
        foreach ($key in $part.Env.Keys) { $environment[$key] = $part.Env[$key] }
        if ($part.App) {
            Test-SeparateProfile
            if ($appState.Problem) { throw $appState.Problem }
            foreach ($key in $separate.Keys) { $environment[$key] = $separate[$key] }
        }
        $before = Wait-Quiet
        $attempt.before = [string[]]$before.Lines
        $attempt.mains_before = $before.Mains
        $path = if ($part.Exe -eq 'cargo') { 'cargo' } else { Join-Path $built "$($part.Exe).exe" }
        $since = (Get-Date).ToUniversalTime().AddSeconds(-2)
        $run = Invoke-Program $path $arguments $part.Name $environment
        $after = Get-Conditions
        $attempt.after = [string[]]$after.Lines
        $attempt.mains_after = $after.Mains
        $attempt.exit_code = $run.Code
        # The harness's own result files, written during this part.
        $figures = @(Get-ChildItem (Join-Path $root 'bench\out\budgets') -Filter *.json -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTimeUtc -ge $since } |
            ForEach-Object { Hide-Personal ([IO.File]::ReadAllText($_.FullName)) | ConvertFrom-Json })
        $attempt.figures = $figures
        # hub-save ends with one line for each save above the limit, up to all 1,000.
        $keep = if ($part.Name -eq 'hub-save') { 1500 } else { 400 }
        $attempt.output = [string[]](Get-Last $run.Out $keep)
        $outcome = Get-Outcome $part $run $figures
        $measured = -not $outcome.StartsWith('COULD NOT MEASURE')
        $attempt.main = [string[]]@(Get-Main $part $run $figures)
        if ($Sample) {
            $attempt.verdict = if ($measured) { 'sample: ran' } else { "sample: $outcome" }
        } else {
            $attempt.verdict = "$outcome (harness exit $($run.Code))"
        }
        if (-not $measured -or ($run.Code -ne 0 -and -not $Sample)) { $attempt.errors = [string[]](Get-Last $run.Err 25) }
        if ($measured) {
            $status = 'measured'
            if (-not $Rehearsal -and -not ($after.Eligible -and $after.Mains)) {
                $attempt.verdict += '; CONDITIONS CHANGED during the part, not a gate figure'
                $status = 'not run'
            }
        }
    } catch {
        $attempt.verdict = 'not run: ' + (Hide-Personal "$_")
    }
    $done[$part.Name] = [ordered]@{
        name = $part.Name; gate = $part.Gate; requirements = $part.Ids; status = $status
        attempts = @($attempts) + $attempt
    }
    $attempt.minutes = [math]::Round($clock.Elapsed.TotalMinutes, 1)
    Save-Result
    Write-Host "    $($attempt.verdict), took $($attempt.minutes) min"
    if ($attempt.Contains('main')) { $attempt.main | ForEach-Object { Write-Host "      $_" } }
    if ($attempt.Contains('errors')) { $attempt.errors | Select-Object -Last 5 | ForEach-Object { Write-Host "      $_" } }
}

Write-Host ''
Write-Host 'Summary'
$unfinished = 0
foreach ($p in $parts) {
    if (-not $done.ContainsKey($p.Name)) { Write-Host ("  {0,-16} not run yet" -f $p.Name); if (-not $Sample) { $unfinished++ }; continue }
    $last = @($done[$p.Name].attempts)[-1]
    Write-Host ("  {0,-16} {1}" -f $p.Name, $last.verdict)
    if ($done[$p.Name].status -ne 'measured') { $unfinished++ }
}
Write-Host ''
if ($unfinished -gt 0) {
    Write-Host "$unfinished part(s) still to run. Run the same command again; finished parts are skipped."
}
if (@($done.Values | Where-Object { @($_.attempts)[-1].verdict -cmatch 'UNDECIDED|MISSED|NOT VALID' }).Count -gt 0) {
    Write-Host 'Some parts are not "within the limit". Send the file all the same; we will say whether a second run is needed.'
}
Write-Host 'Done. The result is the file serat-gate-run.json at the top of the Serat folder.'
Write-Host 'Send only that file. Nothing was sent anywhere. You can now put real-time protection back as you had it.'
exit $(if ($unfinished -gt 0) { 1 } else { 0 })
