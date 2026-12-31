# Task #258 (NFR-SEC-03, ADR-0024 Amendment 9 section 4, the ruling on crash dumps): which
# measure leaves nothing of a confined probe that crashes while full dumps are switched on.
# Run by ci.yml, windows-machine-checks, under Windows PowerShell 5.1. It changes the
# machine (LocalDumps\probe.exe, an exclusion from error reporting) and puts it back, so it
# refuses to run anywhere but on a GitHub-hosted runner.
#
# LocalDumps\probe.exe asks for full dumps (DumpType 2) throughout. A crash is an abort or
# a stack overflow of the probe holding a marker on its stack and heap. For each it prints
# the dumps, the report files, the events 1000 and 1001, the error mode read in the probe
# before it crashed, and one line that begins "LEFT". What an arm leaves is a result to
# read and fails nothing. The exit code is 1 only if a control failed or the run could not
# measure.
#
# Run 52902763644 (b6446d3) measured the confined probe as it is (the abort left a dump,
# the overflow nothing) and the exclusion for the current user (the same), so neither is
# repeated here.

$ErrorActionPreference = "Stop"

if (-not ($env:GITHUB_ACTIONS -eq "true" -and $env:RUNNER_ENVIRONMENT -eq "github-hosted")) {
    Write-Host "crash-measure.ps1 changes the machine and runs only on a GitHub-hosted runner"
    exit 1
}

$werRoot = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"
$dumpsKey = "$werRoot\LocalDumps"
$probeKey = "$dumpsKey\probe.exe"
$werKey = "SOFTWARE\Microsoft\Windows\Windows Error Reporting\ExcludedApplications"
$excludedKeys = @{ HKCU = "HKCU:\$werKey"; HKLM = "HKLM:\$werKey" }

# The controls first and last. Mode is the error mode this script has, and hands on, while
# the arm runs. Excluded is the hive the exclusion by name is in, if any.
$arms = @(
    @{ Name = "1 control, unconfined"; Confined = "unconfined"; Mode = 0; Excluded = $null; Control = $true; Kinds = "abort", "overflow" },
    @{ Name = "4 B: confined, inherited mode 0x3"; Confined = "confined"; Mode = 3; Excluded = $null; Control = $false; Kinds = "abort", "overflow" },
    # Needs an administrator, so it could not be Serat's own measure: it says whether an
    # exclusion stops a LocalDumps dump at all. The confined overflow is silent without it.
    @{ Name = "3b confined, name excluded for all users"; Confined = "confined"; Mode = 0; Excluded = "HKLM"; Control = $false; Kinds = @("abort") },
    # The error mode without the container and its job: is it the mode or the job's flag
    # that keeps the confined overflow silent?
    @{ Name = "6 unconfined, inherited mode 0x3"; Confined = "unconfined"; Mode = 3; Excluded = $null; Control = $false; Kinds = "abort", "overflow" },
    @{ Name = "5 control again, unconfined"; Confined = "unconfined"; Mode = 0; Excluded = $null; Control = $true; Kinds = "abort", "overflow" }
)
$expected = ($arms | ForEach-Object { $_.Kinds.Count } | Measure-Object -Sum).Sum

# Why the run counts for nothing, or an arm of it was not measured.
$problems = New-Object System.Collections.ArrayList
function Add-Problem([string] $what) {
    [void] $problems.Add($what)
    Write-Host "PROBLEM: $what"
}

$nativeSource = @"
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern uint GetErrorMode();
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern uint SetErrorMode(uint mode);
[System.Runtime.InteropServices.DllImport("wer.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern int WerAddExcludedApplication(string name, bool allUsers);
[System.Runtime.InteropServices.DllImport("wer.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern int WerRemoveExcludedApplication(string name, bool allUsers);
[System.Runtime.InteropServices.DllImport("ntdll.dll")]
public static extern int NtQueryInformationProcess(System.IntPtr process, int infoClass, out uint value, int length, out int returned);
"@

function Import-Native { Add-Type -Namespace SeratMeasure -Name Native -MemberDefinition $nativeSource }
function Get-Mode { return [SeratMeasure.Native]::GetErrorMode() }
function Set-Mode([int] $mode) { [void] [SeratMeasure.Native]::SetErrorMode($mode) }
function Add-Exclusion([bool] $allUsers) { return [SeratMeasure.Native]::WerAddExcludedApplication("probe.exe", $allUsers) }
function Remove-Exclusion([bool] $allUsers) { return [SeratMeasure.Native]::WerRemoveExcludedApplication("probe.exe", $allUsers) }

# The error mode of a process, as GetErrorMode would give it there, read from outside, so
# that nothing of the process changes it. $null if Windows does not say. 12 is
# ProcessDefaultHardErrorMode, where the lowest bit is kept the other way round; the script
# checks both on itself against GetErrorMode before it relies on them.
function Get-Mode-Of([IntPtr] $handle) {
    $value = [uint32] 0
    $returned = 0
    $status = [SeratMeasure.Native]::NtQueryInformationProcess($handle, 12, [ref] $value, 4, [ref] $returned)
    if ($status -ne 0) { return $null }
    return [int] ($value -bxor 1)
}

# The value of probe.exe under an ExcludedApplications key, or $null.
function Get-Excluded-Value([string] $path) {
    if (-not (Test-Path $path)) { return $null }
    return (Get-Item -Path $path).GetValue("probe.exe")
}

# The test binary and the probe, built before the first crash: a build would fall into a
# crash's time. The test builds the probe again itself and finds it done.
function Build-Probe {
    $lines = & cargo test -p serat-extract --lib --no-run --message-format=json
    if ($LASTEXITCODE -ne 0) { throw "the test binary did not build" }
    $exe = $lines | ForEach-Object { try { $_ | ConvertFrom-Json } catch { } } |
        Where-Object { $_.reason -eq "compiler-artifact" -and ($_.target.name -replace "-", "_") -eq "serat_extract" -and @($_.target.kind) -contains "lib" -and $_.profile.test -and $_.executable } |
        ForEach-Object { $_.executable } | Select-Object -Last 1
    if (-not $exe) { throw "cargo named no test binary for serat-extract" }
    & cargo build -p serat-extract-worker --bin serat-extract-spike
    if ($LASTEXITCODE -ne 0) { throw "the probe did not build" }
    return $exe
}

# The test of windows_tests.rs as a child of this script, so that no cargo stands between
# this script's error mode and the test. It inherits the mode, as CreateProcess does.
function Start-Test([string] $exe) {
    $start = New-Object System.Diagnostics.ProcessStartInfo $exe, "an_abort_holding_a_marker --ignored --nocapture"
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    return [System.Diagnostics.Process]::Start($start)
}

# The probe's error mode, read while it waits for its marker. $null: not read.
function Read-Probe-Mode($test) {
    if (-not $readerAgrees) { return $null }
    for ($i = 0; $i -lt 300 -and -not $test.HasExited; $i++) {
        $probe = @(Get-Process -Name probe -ErrorAction SilentlyContinue)
        if ($probe.Count -eq 1) {
            try { return Get-Mode-Of $probe[0].Handle }
            catch { Write-Host "  the probe's error mode was not read: $_"; return $null }
        }
        Start-Sleep -Milliseconds 200
    }
    return $null
}

# One crash. Ran is $true only if that one test passed.
function Invoke-Probe([string] $exe) {
    $test = Start-Test $exe
    $output = $test.StandardOutput.ReadToEndAsync()
    $mode = Read-Probe-Mode $test
    $test.WaitForExit()
    $said = @($output.Result -split "`r?`n" | Where-Object { $_ })
    $said | ForEach-Object { Write-Host "  | $_" }
    $ran = $test.ExitCode -eq 0 -and @($said | Where-Object { $_ -match "test result: ok\. 1 passed" }).Count -eq 1
    return @{ Ran = $ran; Mode = $mode }
}

# Whether the file holds the text, as bytes or as UTF-16. $null: not read to the end.
function Test-File-Holds([string] $path, [string] $text) {
    try {
        $latin = [Text.Encoding]::GetEncoding(28591)
        $needles = $text, $latin.GetString([Text.Encoding]::Unicode.GetBytes($text))
        $stream = [IO.File]::Open($path, "Open", "Read", "ReadWrite, Delete")
        try {
            $buffer = New-Object byte[] 1048576
            $tail = ""
            while (($read = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                $all = $tail + $latin.GetString($buffer, 0, $read)
                foreach ($needle in $needles) { if ($all.Contains($needle)) { return $true } }
                $tail = $all.Substring($all.Length - [Math]::Min($all.Length, 2 * $text.Length))
            }
            return $false
        } finally { $stream.Dispose() }
    } catch { return $null }
}

# A dump by its name, or by the four bytes a minidump of any kind begins with.
function Test-Is-Dump([string] $path) {
    if ($path -match "\.(dmp|mdmp|hdmp)$") { return $true }
    try {
        $stream = [IO.File]::Open($path, "Open", "Read", "ReadWrite, Delete")
        try {
            $first = New-Object byte[] 4
            return $stream.Read($first, 0, 4) -eq 4 -and [Text.Encoding]::ASCII.GetString($first) -ceq "MDMP"
        } finally { $stream.Dispose() }
    } catch { return $false }
}

# Where a crash may be written.
function Get-Places([string] $dumpFolder) {
    return @(
        $dumpFolder,
        "$env:LOCALAPPDATA\CrashDumps",
        "$env:LOCALAPPDATA\Microsoft\Windows\WER",
        "$env:ProgramData\Microsoft\Windows\WER",
        "$env:LOCALAPPDATA\Packages\serat.extraction.test",
        "$env:WINDIR\Temp"
    )
}

# The files written since $since that no earlier crash has been given.
function Get-New-Files([datetime] $since, [string] $dumpFolder, $seen) {
    foreach ($place in Get-Places $dumpFolder) {
        if (-not (Test-Path $place)) { continue }
        $denied = @()
        Get-ChildItem -Path $place -Recurse -File -Force -ErrorAction SilentlyContinue -ErrorVariable denied |
            Where-Object { $_.LastWriteTime -ge $since -and -not $seen.ContainsKey($_.FullName) }
        # A refusal where dumps and reports are kept: what is there is not known.
        if ($denied -and $place -match "WER$|CrashDumps|dumps$") {
            Add-Problem "could not list under ${place}: $(@($denied)[0])"
        }
    }
}

function Get-Report-Ids([string] $text) {
    [regex]::Matches($text, "[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}") |
        ForEach-Object { $_.Value.ToLower() } | Where-Object { $_ -match "[1-9a-f]" } | Select-Object -Unique
}

# The events 1000 and 1001 that name probe.exe since $since.
function Get-Probe-Events([datetime] $since) {
    $events = Get-WinEvent -FilterHashtable @{ LogName = "Application"; Id = 1000, 1001; StartTime = $since } -ErrorAction SilentlyContinue
    foreach ($entry in $events) {
        $text = "$($entry.Message)`n$(@($entry.Properties | ForEach-Object { $_.Value }) -join "`n")"
        if ($text -match "probe\.exe") {
            @{ Id = $entry.Id; Source = $entry.ProviderName; Text = $text; Time = $entry.TimeCreated }
        }
    }
}

function Write-Event($entry, [string] $note) {
    Write-Host "  event $($entry.Source) $($entry.Id) $note"
    foreach ($line in $entry.Text -split "`r?`n") { if ($line) { Write-Host "    $line" } }
}

# One crash of one arm, and what it left. $seen and $ids hold what earlier crashes have
# been given; a late event of one of them is printed as such and not counted again.
function Measure-Crash($arm, [string] $kind, [string] $exe, [string] $dumpFolder, $seen, $ids) {
    Write-Host ""
    Write-Host "=== $($arm.Name), $kind"
    $marker = "SERATMARK" + [guid]::NewGuid().ToString("N")
    $since = (Get-Date).AddSeconds(-1)
    $env:SERAT_MARKER = $marker
    $env:SERAT_CRASH_ARM = $arm.Confined
    $env:SERAT_CRASH_KIND = $kind
    # The probe waits this long for its marker, in which its error mode is read.
    $env:SERAT_CRASH_HOLD_MS = "5000"
    $crash = Invoke-Probe $exe
    Remove-Item Env:\SERAT_MARKER, Env:\SERAT_CRASH_ARM, Env:\SERAT_CRASH_KIND, Env:\SERAT_CRASH_HOLD_MS
    $mode = if ($null -eq $crash.Mode) { "not read" } else { "0x{0:x}" -f $crash.Mode }
    if (-not $crash.Ran) { Add-Problem "$($arm.Name), ${kind}: the crash did not happen as expected" }
    # A LocalDumps dump is written before the process ends; an event may follow it.
    Start-Sleep -Seconds 20
    for ($i = 0; $i -lt 180 -and (Get-Process -Name WerFault -ErrorAction SilentlyContinue); $i++) {
        Start-Sleep -Seconds 1
    }
    if ($i -ge 180) { Add-Problem "$($arm.Name), ${kind}: WerFault was still running after 200 s" }

    $dumps = 0; $holding = 0; $reports = 0; $others = 0
    foreach ($file in @(Get-New-Files $since $dumpFolder $seen)) {
        $seen[$file.FullName] = $true
        $holds = Test-File-Holds $file.FullName $marker
        $marked = if ($null -eq $holds) { "not readable" } elseif ($holds) { "HOLDS THE MARKER" } else { "no marker" }
        if (Test-Is-Dump $file.FullName) {
            $dumps += 1
            if ($holds) { $holding += 1 }
            $what = "dump"
        } elseif ($file.FullName -match "\\WER\\|/WER/" -and ($file.FullName -match "probe\.exe" -or (Test-File-Holds $file.FullName "probe.exe"))) {
            $reports += 1
            $what = "report"
        } else {
            $others += 1
            $what = "other"
        }
        Write-Host "  $what $($file.FullName) ($($file.Length) bytes, $marked)"
    }
    $first = 0; $second = 0
    $new = @()
    foreach ($entry in @(Get-Probe-Events $since)) {
        $own = @(Get-Report-Ids $entry.Text)
        if (@($own | Where-Object { $ids.ContainsKey($_) }).Count -gt 0) {
            Write-Event $entry "(late, of an earlier crash)"
            continue
        }
        Write-Event $entry ""
        $new += $own
        if ($entry.Id -eq 1000) { $first += 1 } else { $second += 1 }
    }
    foreach ($id in $new) { $ids[$id] = "$($arm.Name), $kind" }

    $left = "LEFT $($arm.Name), ${kind}: $dumps dumps ($holding with the marker), $reports report files, $first events 1000, $second events 1001, $others other new files; error mode in the probe: $mode"
    Write-Host $left
    if ($arm.Control -and ($holding -eq 0 -or $first -eq 0)) {
        Add-Problem "$($arm.Name), ${kind}: the control left no dump with the marker, or no event 1000"
    }
    # Nothing left under mode 0x3 means the mode arrived and works. Something left says so
    # only if the probe is seen to have had it.
    $something = $dumps + $reports + $first -gt 0
    $arrived = $null -ne $crash.Mode -and ($crash.Mode -band 2) -eq 2
    if (($arm.Mode -band 2) -and $something -and -not $arrived) {
        Add-Problem "$($arm.Name), ${kind}: something was left, and the probe is not seen to have had the mode, so this shows nothing"
    }
    if (-not ($arm.Mode -band 2) -and $arrived) {
        Add-Problem "$($arm.Name), ${kind}: the probe had SEM_NOGPFAULTERRORBOX, which this arm is without"
    }
    return $left
}

# ---- run

$work = Join-Path $env:TEMP "serat-measure-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
$dumpFolder = Join-Path $work "dumps"
New-Item -ItemType Directory -Path $dumpFolder | Out-Null
$lines = New-Object System.Collections.ArrayList
$seen = @{}
$ids = @{}
$readerAgrees = $true
$started = Get-Date
Push-Location (Join-Path $PSScriptRoot "..\..\..")
try {
    Import-Native
    Write-Host "inherited error mode 0x$('{0:x}' -f (Get-Mode))"
    foreach ($mode in 0, 3) {
        Set-Mode $mode
        $own = Get-Mode
        $read = Get-Mode-Of (Get-Process -Id $PID).Handle
        Write-Host ("reader on this script: GetErrorMode 0x{0:x}, read from outside 0x{1:x}" -f $own, $read)
        # Not the end of the run: a crash that leaves nothing needs no reader.
        if ($read -ne $own) { $readerAgrees = $false }
    }
    if (-not $readerAgrees) { Write-Host "the reader does not agree with GetErrorMode: no probe's error mode is read" }
    Set-Mode 0
    $v = Get-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion"
    Write-Host "Windows: $($v.ProductName) $($v.DisplayVersion), build $($v.CurrentBuild).$($v.UBR)"
    Get-Service -Name WerSvc -ErrorAction SilentlyContinue |
        ForEach-Object { Write-Host "service WerSvc $($_.Status), start type $($_.StartType)" }
    foreach ($path in $werRoot, "HKCU:\SOFTWARE\Microsoft\Windows\Windows Error Reporting") {
        if (-not (Test-Path $path)) { continue }
        $key = Get-Item -Path $path
        foreach ($name in $key.GetValueNames()) { Write-Host "$path $name = $($key.GetValue($name))" }
    }

    $exe = Build-Probe
    foreach ($path in $excludedKeys.Values) { if ($null -ne (Get-Excluded-Value $path)) { throw "probe.exe is excluded already in $path" } }
    if (Test-Path $probeKey) { throw "$probeKey is there already" }
    $hadDumpsKey = Test-Path $dumpsKey
    $had = @{ $dumpsKey = $hadDumpsKey }
    foreach ($path in $excludedKeys.Values) { $had[$path] = Test-Path $path }
    try {
        New-Item -Path $probeKey -Force | Out-Null
        New-ItemProperty -Path $probeKey -Name DumpFolder -PropertyType ExpandString -Value $dumpFolder -Force | Out-Null
        New-ItemProperty -Path $probeKey -Name DumpType -PropertyType DWord -Value 2 -Force | Out-Null
        # The default keeps 10, which is the number of crashes here.
        New-ItemProperty -Path $probeKey -Name DumpCount -PropertyType DWord -Value 50 -Force | Out-Null

        foreach ($arm in $arms) {
            $added = $null
            try {
                if ($arm.Excluded) {
                    $added = $excludedKeys[$arm.Excluded]
                    $result = Add-Exclusion ($arm.Excluded -eq "HKLM")
                    Write-Host ""
                    Write-Host ("WerAddExcludedApplication returned 0x{0:x8}" -f $result)
                    $value = Get-Excluded-Value $added
                    Write-Host "  $added probe.exe = $value"
                    if ($result -ne 0 -or $null -eq $value) { throw "probe.exe was not excluded" }
                }
                Set-Mode $arm.Mode
                $mode = Get-Mode
                Write-Host ""
                Write-Host ("{0}: error mode of this script 0x{1:x}" -f $arm.Name, $mode)
                if ($mode -ne $arm.Mode) { throw "the error mode was not set" }
                foreach ($kind in $arm.Kinds) {
                    [void] $lines.Add((Measure-Crash $arm $kind $exe $dumpFolder $seen $ids))
                }
            } catch {
                Add-Problem "$($arm.Name) was not measured: $_"
            } finally {
                Set-Mode 0
                if ($added) {
                    $result = Remove-Exclusion ($arm.Excluded -eq "HKLM")
                    Write-Host ("WerRemoveExcludedApplication returned 0x{0:x8}" -f $result)
                    if ($null -ne (Get-Excluded-Value $added)) {
                        Add-Problem "the exclusion was still there after its removal; the value was deleted by hand"
                        Remove-ItemProperty -Path $added -Name "probe.exe"
                    }
                    Write-Host "  $added probe.exe = $(Get-Excluded-Value $added) (after removal)"
                }
            }
        }

        # An event 1001 may come long after its crash.
        Write-Host ""
        Write-Host "every event 1001 of probe.exe, by the crash whose report id it has:"
        foreach ($entry in @(Get-Probe-Events $started | Where-Object { $_.Id -eq 1001 })) {
            $of = @(Get-Report-Ids $entry.Text | Where-Object { $ids.ContainsKey($_) } | ForEach-Object { $ids[$_] })
            Write-Host "  $($entry.Time): $(if ($of) { $of[0] } else { 'of no crash above' })"
        }
    } finally {
        if (Test-Path $probeKey) { Remove-Item -Path $probeKey -Recurse -Force }
        foreach ($path in $had.Keys) {
            if (-not $had[$path] -and (Test-Path $path)) {
                $key = Get-Item -Path $path
                if ($key.ValueCount -eq 0 -and $key.SubKeyCount -eq 0) { Remove-Item -Path $path -Force }
            }
        }
    }
} catch {
    Add-Problem "$_"
} finally {
    Pop-Location
    Remove-Item -Path $work -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ""
$lines | ForEach-Object { Write-Host $_ }
if ($lines.Count -ne $expected) { Add-Problem "$($lines.Count) of $expected crashes were measured" }
if ($problems.Count -gt 0) {
    $problems | ForEach-Object { Write-Host "PROBLEM: $_" }
    Write-Host "RESULT: the run counts for nothing, or not for every arm"
    exit 1
}
Write-Host "RESULT: measured; the controls held. Read the LEFT lines."
exit 0
