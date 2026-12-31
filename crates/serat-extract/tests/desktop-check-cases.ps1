# Drives the verdict rules of desktop-check.ps1 (#375) with stood-in data: no registry, no
# elevation, no build, nothing changed. It loads that script's functions, not its body, so it
# runs under PowerShell 7 anywhere and under Windows PowerShell 5.1 (ci.yml,
# windows-machine-checks). Exit code 1 if a case fails.

param([string] $Script)

$ErrorActionPreference = "Stop"
# Not a default in param: Windows PowerShell may not have $PSScriptRoot there yet.
if (-not $Script) { $Script = Join-Path $PSScriptRoot "desktop-check.ps1" }
$errors = $null; $tokens = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($Script, [ref] $tokens, [ref] $errors)
if ($errors.Count) { $errors | ForEach-Object { Write-Host $_ }; exit 1 }

function Get-Assignment([string] $name) {
    $ast.Find({ param($n) $n -is [System.Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -eq "`$$name" }, $true)
}
foreach ($d in $ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Parent.Parent -eq $ast }, $true)) {
    . ([scriptblock]::Create($d.Extent.Text))
}
foreach ($name in "common", "reportingValues") { . ([scriptblock]::Create((Get-Assignment $name).Extent.Text)) }
. $common

$script:bad = 0
function Check([string] $what, [bool] $held) {
    if ($held) { Write-Host "ok    $what" } else { Write-Host "FAIL  $what"; $script:bad += 1 }
}
# A case that throws has failed, and the others still run.
function Case([string] $what, [scriptblock] $body) {
    try { Check $what ([bool] (& $body)) } catch { Check "$what (threw: $_)" $false }
}

$temp = Join-Path ([IO.Path]::GetTempPath()) ("serat-cases-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $temp | Out-Null

# ---- the verdicts
function New-Confined { @{ Ran = $true; Holding = @(); Dumped = @(); OtherDumps = @(); Refused = @(); Has1001 = $true } }
function New-Plain { @{ Records = 3; OnDisk = 1; Dumped = @("x\probe.exe.1.dmp"); ListsFiles = $true } }
function Get-Words($confined, $plain, $answer = $null, $offline = $false, $online = $false) {
    @(Get-Default-Verdicts $confined $plain $answer "w" @() $offline $online | ForEach-Object { $_.Verdict }) -join ","
}
Case "everything held: PASS" { (Get-Words (New-Confined) (New-Plain)) -eq "PASS" }
Case "no event 1001 of the confined crash: not a PASS" {
    $c = New-Confined; $c.Has1001 = $false
    (Get-Words $c (New-Plain)) -eq "INCONCLUSIVE"
}
Case "offline with a network: inconclusive" { (Get-Words (New-Confined) (New-Plain) $null $true $true) -eq "PASS,INCONCLUSIVE" }
Case "offline without a report of the unconfined crash on disk: inconclusive" {
    $p = New-Plain; $p.OnDisk = 0
    (Get-Words (New-Confined) $p $null $true) -eq "PASS,INCONCLUSIVE"
}
Case "offline does not ask event 1001 to list files" {
    $p = New-Plain; $p.ListsFiles = $false
    (Get-Words (New-Confined) $p $null $true) -eq "PASS"
}
Case "no dump of the unconfined crash: inconclusive" {
    $p = New-Plain; $p.Dumped = @()
    (Get-Words (New-Confined) $p) -eq "PASS,INCONCLUSIVE"
}
Case "a dump of the unconfined crash the helper saw counts" {
    $p = New-Plain; $p.Dumped = @()
    $a = @{ ReportQueue = @{ Listed = 1; Holding = 0; Unsearched = 0; Reports = 0; Dumps = 0; OtherDumps = 0; PlainDumps = 1 } }
    (Get-Words (New-Confined) $p $a) -eq "PASS"
}
Case "a dump of the confined probe: FAIL" { $c = New-Confined; $c.Dumped = @("probe.exe.2.dmp"); (Get-Words $c (New-Plain)) -eq "FAIL" }
Case "other programs' dumps are counted, not named" {
    $c = New-Confined; $c.OtherDumps = @("d\secretapp.exe.1.dmp", "d\other.dmp")
    $v = @(Get-Default-Verdicts $c (New-Plain) $null "w" @() $false $false)
    $v[0].Verdict -eq "INCONCLUSIVE" -and $v[0].What -notmatch "secretapp" -and $v[0].What -match "2 of other programs"
}

# ---- the events read again after both crashes
$script:events = @()
function Get-WinEvent($FilterHashtable, $ErrorAction) { $script:events }
function Start-Sleep($Seconds) { }
function New-Event([int] $id, [string] $report, [string] $more = "") {
    [pscustomobject]@{ Id = $id; ProviderName = "p"; Properties = @(); Message = "P1: probe.exe`nReport Id: $report`n$more" }
}
$first = "11111111-aaaa-bbbb-cccc-000000000001"; $second = "22222222-aaaa-bbbb-cccc-000000000002"
function Complete([object[]] $events) {
    $script:events = $events
    $c = New-Confined; $p = New-Plain
    foreach ($pair in @($c, $first), @($p, $second)) {
        $arm = $pair[0]; $arm.ReportIds = @($pair[1]); $arm.Printed = @(); $arm.Since = Get-Date; $arm.Has1001 = $false; $arm.ListsFiles = $false; $arm.Dumped = @()
    }
    Complete-Records $c $p 6>$null
    return $c, $p
}
Case "a late event 1001 of the confined crash is read and judged" {
    $c, $p = Complete (New-Event 1000 $first), (New-Event 1000 $second), (New-Event 1001 $second "a.xml"), (New-Event 1001 $first "C:\t\WER1.tmp.mdmp")
    $c.Has1001 -and $p.Has1001 -and $p.ListsFiles -and @($c.Dumped).Count -eq 1 -and @($p.Dumped).Count -eq 0
}
Case "a 1000 without a 1001 stays without one" {
    $c, $p = Complete (New-Event 1000 $first), (New-Event 1000 $second), (New-Event 1001 $second "a.xml")
    -not $c.Has1001
}
Case "a dump named by a 1001 of neither crash is not passed over" {
    $c, $p = Complete (New-Event 1001 "33333333-aaaa-bbbb-cccc-000000000003" "x.hdmp")
    @($c.OtherDumps).Count -eq 1
}

# ---- the report folders
$folder = Join-Path $temp "wer"
New-Item -ItemType Directory -Path (Join-Path $folder "AppCrash_probe.exe_1"), (Join-Path $folder "Temp") | Out-Null
$now = [datetime]::UtcNow
function Set-Stand-In([string] $path, [string] $text, [int] $age) {
    $full = Join-Path $folder $path
    [IO.File]::WriteAllText($full, $text)
    (Get-Item -LiteralPath $full).LastWriteTimeUtc = $now.AddMinutes(-$age)
}
Set-Stand-In "AppCrash_probe.exe_1/nameless" "MDMPxxxx" 8
Set-Stand-In "AppCrash_probe.exe_1/own.dmp" "x" 4
Set-Stand-In "AppCrash_probe.exe_1/after.dmp" "x" 1
$found = Search-Report-Folder $folder "MARKER" $now.AddMinutes(-10) $now.AddMinutes(-6) $now.AddMinutes(-2) $null
Case "a minidump is known by its first bytes" { $found.Dumps -eq 1 }
Case "what the probes leave later counts for neither crash" { $found.PlainDumps -eq 1 -and $found.Reports -eq 1 }
Case "MDMP without the ending is a dump" { Test-Is-Dump (Join-Path $folder "AppCrash_probe.exe_1/nameless") }

# ---- diagnostic data
function Get-Settings([hashtable] $registry) {
    function Test-Path($Path) { $registry.ContainsKey($Path) }
    function Get-Item($Path) {
        $o = [pscustomobject]@{ ValueCount = $registry[$Path].Count; SubKeyCount = 0; Values = $registry[$Path] }
        $o | Add-Member -PassThru ScriptMethod GetValue { param($n) $this.Values[$n] } |
            Add-Member -PassThru ScriptMethod GetValueNames { @($this.Values.Keys) }
    }
    function Get-ItemProperty($Path) { [pscustomobject]@{} }
    function Get-Service($Name, $ErrorAction) { [pscustomobject]@{ StartType = "Manual" } }
    $dumpsKey = "no such key"
    @(Get-Changed-Settings 6>$null)
}
$used = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\DataCollection"
$policy = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"
$user = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"
Case "diagnostic data 3 everywhere it is set: no reason" { @(Get-Settings @{ $used = @{ AllowTelemetry = 3 } }).Count -eq 0 }
Case "one place saying less than 3 is a reason, whichever it is" {
    @(Get-Settings @{ $used = @{ AllowTelemetry = 1 }; $policy = @{ AllowTelemetry = 3 } }).Count -eq 1 -and
        @(Get-Settings @{ $used = @{ AllowTelemetry = 3 }; $user = @{ AllowTelemetry = 1 } }).Count -eq 1
}
Case "set nowhere is a reason" { @(Get-Settings @{}).Count -eq 1 }

# ---- the undo line, run on stand-ins
function Invoke-Undo([bool] $hadDumpsKey, [bool] $added) {
    $script:keys = @{ "LocalDumps" = $true; "probe.exe" = $true }
    if ($added) { $script:keys["other.exe"] = $true }
    function Remove-Item($LiteralPath, [switch] $Recurse, [switch] $Force) {
        $leaf = ($LiteralPath -split '[\\/]')[-1]
        $script:keys.Remove($leaf)
        if ($leaf -eq "LocalDumps") { $script:keys.Clear() }
    }
    function Get-Item($LiteralPath) { [pscustomobject]@{ ValueCount = 0; SubKeyCount = @($script:keys.Keys).Count - 1 } }
    . ([scriptblock]::Create((Get-Undo-Command $hadDumpsKey "C:\x\Check")))
    return $script:keys
}
Case "the undo line keeps LocalDumps if something else has come into it" { $k = Invoke-Undo $false $true; $k.ContainsKey("other.exe") -and -not $k.ContainsKey("probe.exe") }
Case "the undo line removes a LocalDumps it left empty" { -not (Invoke-Undo $false $false).ContainsKey("LocalDumps") }
Case "the undo line keeps a LocalDumps that was there before" { (Invoke-Undo $true $false).ContainsKey("LocalDumps") }

# ---- the helper
Case "a folder held for a while is deleted once it is let go" {
    $script:held = 3
    function Test-Path($Path) { $true }
    function Remove-Item($Path, [switch] $Recurse, [switch] $Force) { if ($script:held-- -gt 0) { throw "in use" } }
    (Remove-Folder-Retrying "f" 30) -and $script:held -lt 0
}
Case "the module path is set before the helper's first command" {
    $block = (Get-Assignment "helper").Right
    $set = $block.Find({ param($n) $n -is [System.Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -eq '$env:PSModulePath' }, $true)
    $isCommand = { param($n) $n -is [System.Management.Automation.Language.CommandAst] }
    $early = @($block.FindAll($isCommand, $true) | Where-Object { $_.Extent.StartOffset -le $set.Extent.EndOffset })
    # What the helper is given before this block only defines and assigns.
    $top = (Get-Assignment "common").Right.Find({ param($n) $n -is [System.Management.Automation.Language.ScriptBlockAst] }, $true)
    $run = @($top.EndBlock.Statements | Where-Object { $_ -is [System.Management.Automation.Language.PipelineAst] })
    $early.Count -eq 0 -and $run.Count -eq 0
}
Case "both default-settings crashes come before the probes" {
    $text = $ast.Extent.Text
    $crash = $text.IndexOf('$plain = Invoke-Crash "unconfined"')
    $crash -ge 0 -and $crash -lt $text.IndexOf('"--test", "windows", "--test", "pdf"')
}
Case "no program is run by its name alone" {
    @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.CommandAst] -and $n.GetCommandName() -match "^(whoami|expand)(\.exe)?$" }, $true)).Count -eq 0
}

# ---- what is printed
$env:USERPROFILE = "C:\Users\Jane Doe"; $env:COMPUTERNAME = "JANES-LONG-LAPT"; $env:USERNAME = "jane.d"
$env:USERDOMAIN = "CORPDOM"; $env:USERDNSDOMAIN = "corp.example"
$installed = "C:\Program Files\SeratConfinementCheck"; $work = "C:\Temp\serat-check-1"; $root = "D:\serat"
foreach ($hidden in @("a profile folder at the end of a path", "C:\Users\Jane Doe"), @("the domain", "CORPDOM\x"),
        @("the DNS domain", "host.corp.example"), @("the server of a long UNC path", "\\?\UNC\filesrv9\share\a\b.txt"),
        @("the host name in full", "on $([Net.Dns]::GetHostName()) now")) {
    $private = "Jane Doe|CORPDOM|corp\.example|filesrv9|" + [regex]::Escape([Net.Dns]::GetHostName())
    Case "masked: $($hidden[0])" { (Hide-Private $hidden[1]) -notmatch $private }
}
Case "the check's own folder stays" { (Hide-Private "rmdir $installed") -match [regex]::Escape($installed) }

Case "cargo is read as UTF-8, and the console is put back" {
    $before = [Console]::OutputEncoding.WebName
    [Console]::OutputEncoding = [Text.Encoding]::GetEncoding(28591)
    function cargo { $script:during = [Console]::OutputEncoding.WebName; $global:LASTEXITCODE = 0 }
    Invoke-Cargo @("x") 6>$null | Out-Null
    $after = [Console]::OutputEncoding.WebName
    [Console]::OutputEncoding = [Text.Encoding]::GetEncoding($before)
    $script:during -eq "utf-8" -and $after -eq "iso-8859-1"
}
Case "only the values that are checked are printed, and no subkey by name" {
    function Get-Service { }
    function Test-Path($Path) { $Path -eq $werRoot }
    function Get-Item($Path) {
        [pscustomobject]@{} | Add-Member -PassThru ScriptMethod GetValueNames { "DontShowUI", "SecretTool" } |
            Add-Member -PassThru ScriptMethod GetValue { "1" } | Add-Member -PassThru ScriptMethod GetSubKeyNames { "secretapp.exe" }
    }
    $said = (Show-Wer-State 6>&1 | ForEach-Object { "$_" }) -join "`n"
    $said -match "DontShowUI" -and $said -notmatch "SecretTool|secretapp"
}

Microsoft.PowerShell.Management\Remove-Item -LiteralPath $temp -Recurse -Force
if ($script:bad) { Write-Host "$($script:bad) cases failed"; exit 1 }
Write-Host "every case held"
