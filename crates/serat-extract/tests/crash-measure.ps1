# Task #258 (NFR-SEC-03, ADR-0024 Amendment 9 section 4, *The proposal*): whether a probe
# that crashes holding document text, with full dumps switched on, leaves nothing of it,
# now that a worker sets its own error mode in `confirm`.
# Run by ci.yml, windows-machine-checks, under Windows PowerShell 5.1. It changes the
# machine (LocalDumps\probe.exe) and puts it back, so it refuses to run anywhere but on a
# GitHub-hosted runner.
#
# LocalDumps\probe.exe asks for full dumps (DumpType 2) throughout. A crash is an abort or
# a stack overflow of the probe holding a marker on its stack and heap. For each it prints
# the dumps, the report files, the events 1000 and 1001, the error mode read in the probe
# before it crashed, and one line that begins "LEFT". Asserted: the controls leave a dump
# with the marker and an event 1000; the confined probe, and the unconfined one that calls
# `confirm`, leave no dump, no report file, no event 1000 or 1001, and nothing that holds
# the marker. A file under ProgramData\Microsoft\Windows\WER\Temp is recorded while it
# is 0 bytes and fails the run with any content. The exit code is 1 if any of that did not
# hold or the run could not measure.
#
# The candidates measured before the call was built (runs 52902763644, 52905024745 and
# 52906630469) are recorded in the amendment.
#
# Those arms are the part "dumps". The part "reports" is the other case, a machine where
# nobody switched dumps on: no LocalDumps for probe.exe, and Windows told to keep every
# report on the machine (ForceQueue, ConfigureArchive, BypassDataThrottling; put back
# afterwards). It judges by report files and event 1001, not by event 1000, and prints one
# line that begins "SHOWN" or "NOTHING SHOWN" for each way of crashing. Nothing is shown if
# an unconfined crash leaves no report. It has arms with error mode 0x3 too. Where the first
# unconfined crashes leave no report, a second try runs with the default consent set to "all
# data" (Consent\DefaultConsent = 4), which is put back like the rest. -Part runs one part
# alone, and "all" both, which is what the script does when no part is named. ci.yml names
# one: "dumps" on a dispatch unless another is chosen, because a hosted
# runner leaves no report even of its unconfined control, so "reports" exits 1 there.

param([ValidateSet("all", "dumps", "reports")] [string] $Part = "all")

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

# The controls first and last. Mode is the error mode this script has, and hands on,
# while the arm runs: 0 in every arm, so what an Asserted arm does not leave is the work
# of the mode the probe sets on itself in `confirm`, as a worker does. A confined stack
# overflow leaves nothing even without it, so arm 3 is what shows the call for that one.
$arms = @(
    @{ Name = "1 control, unconfined"; Confined = "unconfined"; Mode = 0; Control = $true; Asserted = $false; Kinds = "abort", "overflow" },
    @{ Name = "2 the worker: confined"; Confined = "confined"; Mode = 0; Control = $false; Asserted = $true; Kinds = "abort", "overflow" },
    @{ Name = "3 unconfined, calls confirm"; Confined = "confirm"; Mode = 0; Control = $false; Asserted = $true; Kinds = "abort", "overflow" },
    @{ Name = "4 control again, unconfined"; Confined = "unconfined"; Mode = 0; Control = $true; Asserted = $false; Kinds = "abort", "overflow" }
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
    $lines = & cargo test -p serat-extract --features windows-workers --lib --no-run --message-format=json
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

# The probe's error mode, read while it waits for its marker. $null: not read. A probe
# that sets the mode itself ($sets) may be found before it has, so it is read again for up
# to 3 s until it has SEM_NOGPFAULTERRORBOX.
function Read-Probe-Mode($test, [bool] $sets) {
    if (-not $readerAgrees) { return $null }
    $mode = $null
    $again = 15
    for ($i = 0; $i -lt 300 -and -not $test.HasExited; $i++) {
        $probe = @(Get-Process -Name probe -ErrorAction SilentlyContinue)
        if ($probe.Count -eq 1) {
            try { $mode = Get-Mode-Of $probe[0].Handle }
            catch { Write-Host "  the probe's error mode was not read: $_"; return $mode }
            if (-not $sets -or ($mode -band 2) -or $again-- -le 0) { return $mode }
        }
        Start-Sleep -Milliseconds 200
    }
    return $mode
}

# One crash. Ran is $true only if that one test passed.
function Invoke-Probe([string] $exe, [bool] $sets) {
    $test = Start-Test $exe
    $output = $test.StandardOutput.ReadToEndAsync()
    $mode = Read-Probe-Mode $test $sets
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

# Prints the events since $since and counts those of this crash, which $ids then names.
function Read-New-Events([datetime] $since, $ids, [string] $crash) {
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
    foreach ($id in $new) { $ids[$id] = $crash }
    return @{ First = $first; Second = $second }
}

# Nothing left under mode 0x3 means the mode arrived and works. Something left says so only
# if the probe is seen to have had it. A probe that calls `confine` or `confirm` sets the
# mode itself, whatever it inherited.
function Test-Mode-Arrived($arm, [string] $kind, $read, [bool] $something) {
    $arrived = $null -ne $read -and ($read -band 2) -eq 2
    if ($arm.Confined -ne "unconfined") {
        if ($null -ne $read -and -not $arrived) {
            Add-Problem "$($arm.Name), ${kind}: the probe did not set SEM_NOGPFAULTERRORBOX on itself"
        }
    } elseif (($arm.Mode -band 2) -and $something -and -not $arrived) {
        Add-Problem "$($arm.Name), ${kind}: something was left, and the probe is not seen to have had the mode, so this shows nothing"
    }
    if ($arm.Confined -eq "unconfined" -and -not ($arm.Mode -band 2) -and $arrived) {
        Add-Problem "$($arm.Name), ${kind}: the probe had SEM_NOGPFAULTERRORBOX, which this arm is without"
    }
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
    $crash = Invoke-Probe $exe ($arm.Confined -ne "unconfined")
    Remove-Item Env:\SERAT_MARKER, Env:\SERAT_CRASH_ARM, Env:\SERAT_CRASH_KIND, Env:\SERAT_CRASH_HOLD_MS
    $mode = if ($null -eq $crash.Mode) { "not read" } else { "0x{0:x}" -f $crash.Mode }
    if (-not $crash.Ran) { Add-Problem "$($arm.Name), ${kind}: the crash did not happen as expected" }
    # A LocalDumps dump is written before the process ends; an event may follow it.
    Start-Sleep -Seconds 20
    for ($i = 0; $i -lt 180 -and (Get-Process -Name WerFault -ErrorAction SilentlyContinue); $i++) {
        Start-Sleep -Seconds 1
    }
    if ($i -ge 180) { Add-Problem "$($arm.Name), ${kind}: WerFault was still running after 200 s" }

    $dumps = 0; $holding = 0; $reports = 0; $others = 0; $marks = 0; $empty = 0
    $werTemp = "$env:ProgramData\Microsoft\Windows\WER\Temp\"
    $filled = @(); $unread = @()
    foreach ($file in @(Get-New-Files $since $dumpFolder $seen)) {
        $seen[$file.FullName] = $true
        $holds = Test-File-Holds $file.FullName $marker
        $marked = if ($null -eq $holds) { "not readable" } elseif ($holds) { "HOLDS THE MARKER" } else { "no marker" }
        if ($holds) { $marks += 1 }
        # What cannot be read may hold the marker, wherever it lies.
        if ($null -eq $holds) {
            $file.Refresh()
            if ($file.Length -gt 0) { $unread += "$($file.FullName) ($($file.Length) bytes)" }
        }
        if ($file.FullName.StartsWith($werTemp, [StringComparison]::OrdinalIgnoreCase)) {
            # The size as it is now: the listing may be from before it was written to.
            $file.Refresh()
            if ($file.Length -eq 0) { $empty += 1 } else { $filled += "$($file.FullName) ($($file.Length) bytes)" }
        }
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
    $events = Read-New-Events $since $ids "$($arm.Name), $kind"
    $first = $events.First; $second = $events.Second

    $left = "LEFT $($arm.Name), ${kind}: $dumps dumps ($holding with the marker), $reports report files, $first events 1000, $second events 1001, $others other new files ($empty empty in WER\Temp); error mode in the probe: $mode"
    Write-Host $left
    if ($arm.Control -and ($holding -eq 0 -or $first -eq 0)) {
        Add-Problem "$($arm.Name), ${kind}: the control left no dump with the marker, or no event 1000"
    }
    if ($arm.Asserted -and ($dumps + $reports + $first + $second + $marks + $filled.Count) -gt 0) {
        $also = if ($filled) { "; with content in WER\Temp: $($filled -join ', ')" } else { "" }
        Add-Problem "$($arm.Name), ${kind}: something was left, so the measure did not hold$also"
    }
    if ($arm.Asserted -and $unread) {
        Add-Problem "$($arm.Name), ${kind}: a file that could not be read, so nothing is shown: $($unread -join ', ')"
    }
    # One crash, one dump: a second is a late one of the arm before.
    if ($arm.Control -and $dumps -gt 1) {
        Add-Problem "$($arm.Name), ${kind}: $dumps dumps for one crash"
    }
    $something = $dumps + $reports + $first -gt 0
    Test-Mode-Arrived $arm $kind $crash.Mode $something
    return $left
}

function Add-Name-Exclusion([string] $hive) {
    $result = Add-Exclusion ($hive -eq "HKLM")
    Write-Host ""
    Write-Host ("WerAddExcludedApplication returned 0x{0:x8}" -f $result)
    $value = Get-Excluded-Value $excludedKeys[$hive]
    Write-Host "  $($excludedKeys[$hive]) probe.exe = $value"
    if ($result -ne 0 -or $null -eq $value) { throw "probe.exe was not excluded" }
}

function Remove-Name-Exclusion([string] $hive) {
    $path = $excludedKeys[$hive]
    $result = Remove-Exclusion ($hive -eq "HKLM")
    Write-Host ("WerRemoveExcludedApplication returned 0x{0:x8}" -f $result)
    if ($null -ne (Get-Excluded-Value $path)) {
        Add-Problem "the exclusion was still there after its removal; the value was deleted by hand"
        Remove-ItemProperty -Path $path -Name "probe.exe"
    }
    Write-Host "  $path probe.exe = $(Get-Excluded-Value $path) (after removal)"
}

# The part "dumps": full dumps switched on for probe.exe.
function Measure-Dumps([string] $exe) {
    foreach ($path in $excludedKeys.Values) { if ($null -ne (Get-Excluded-Value $path)) { throw "probe.exe is excluded already in $path" } }
    if (Test-Path $probeKey) { throw "$probeKey is there already" }
    $had = @{ $dumpsKey = Test-Path $dumpsKey }
    try {
        New-Item -Path $probeKey -Force | Out-Null
        New-ItemProperty -Path $probeKey -Name DumpFolder -PropertyType ExpandString -Value $dumpFolder -Force | Out-Null
        New-ItemProperty -Path $probeKey -Name DumpType -PropertyType DWord -Value 2 -Force | Out-Null
        # The default keeps 10, which is the number of crashes here.
        New-ItemProperty -Path $probeKey -Name DumpCount -PropertyType DWord -Value 50 -Force | Out-Null

        foreach ($arm in $arms) {
            try {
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
            }
        }

        # An event 1001 may come long after its crash.
        Write-Host ""
        Write-Host "every event 1001 of probe.exe, by the crash whose report id it has:"
        foreach ($entry in @(Get-Probe-Events $started | Where-Object { $_.Id -eq 1001 })) {
            $of = @(Get-Report-Ids $entry.Text | Where-Object { $ids.ContainsKey($_) } | ForEach-Object { $ids[$_] })
            Write-Host "  $($entry.Time): $(if ($of) { $of[0] } else { 'of no crash above' })"
            # A crash that left no event at its time has no id here.
            if (-not $of -or $of[0] -notmatch "control") {
                Add-Problem "an event 1001 of probe.exe came that is not a control's"
            }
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

    Write-Host ""
    $lines | ForEach-Object { Write-Host $_ }
    if ($lines.Count -ne $expected) { Add-Problem "$($lines.Count) of $expected crashes were measured" }
}

# ---- the part "reports"

# What makes Windows keep a report here and whole: queued and not sent, archived with all
# its data, and not held back for being like the last one.
$reportSettings = [ordered]@{ ForceQueue = 1; ConfigureArchive = 2; BypassDataThrottling = 1 }

# The controls first and last. R4 runs only if R3 left something.
$reportArms = @(
    @{ Id = "R1"; Name = "R1 control, unconfined"; Confined = "unconfined"; Mode = 0; Excluded = $null; After = $null },
    @{ Id = "R2"; Name = "R2 confined, not excluded"; Confined = "confined"; Mode = 0; Excluded = $null; After = $null },
    @{ Id = "R3"; Name = "R3 confined, name excluded for the current user"; Confined = "confined"; Mode = 0; Excluded = "HKCU"; After = $null },
    @{ Id = "R4"; Name = "R4 confined, name excluded for all users"; Confined = "confined"; Mode = 0; Excluded = "HKLM"; After = "R3" },
    @{ Id = "R6"; Name = "R6 confined, inherited mode 0x3"; Confined = "confined"; Mode = 3; Excluded = $null; After = $null },
    @{ Id = "R7"; Name = "R7 unconfined, inherited mode 0x3"; Confined = "unconfined"; Mode = 3; Excluded = $null; After = $null },
    @{ Id = "R5"; Name = "R5 control again, unconfined"; Confined = "unconfined"; Mode = 0; Excluded = $null; After = $null }
)

# As Test-File-Holds, looking into a report's cabinet.
function Test-Report-Holds([string] $path, [string] $marker) {
    if ($path -notlike "*.cab") { return Test-File-Holds $path $marker }
    try {
        $out = Join-Path $work ("cab-" + [guid]::NewGuid().ToString("N"))
        New-Item -ItemType Directory -Path $out | Out-Null
        & (Join-Path ([Environment]::SystemDirectory) "expand.exe") $path "-F:*" $out | Out-Null
        if ($LASTEXITCODE -ne 0) { return $null }
        foreach ($file in Get-ChildItem -Path $out -Recurse -File) {
            if (Test-File-Holds $file.FullName $marker) { return $true }
        }
        return $false
    } catch { return $null }
}

# One crash, judged by what a report would be.
function Measure-Report($arm, [string] $kind, [string] $exe) {
    Write-Host ""
    Write-Host "=== $($arm.Name), $kind"
    $marker = "SERATMARK" + [guid]::NewGuid().ToString("N")
    $since = (Get-Date).AddSeconds(-1)
    $env:SERAT_MARKER = $marker
    $env:SERAT_CRASH_ARM = $arm.Confined
    $env:SERAT_CRASH_KIND = $kind
    $env:SERAT_CRASH_HOLD_MS = "5000"
    $crash = Invoke-Probe $exe ($arm.Confined -ne "unconfined")
    Remove-Item Env:\SERAT_MARKER, Env:\SERAT_CRASH_ARM, Env:\SERAT_CRASH_KIND, Env:\SERAT_CRASH_HOLD_MS
    if (-not $crash.Ran) { Add-Problem "$($arm.Name), ${kind}: the crash did not happen as expected" }
    # The same wait for every arm: nothing left means something only if a report had the
    # time to come.
    Start-Sleep -Seconds 60
    for ($i = 0; $i -lt 180 -and (Get-Process -Name WerFault -ErrorAction SilentlyContinue); $i++) {
        Start-Sleep -Seconds 1
    }
    if ($i -ge 180) { Add-Problem "$($arm.Name), ${kind}: WerFault was still running after 240 s" }

    $reports = 0; $holding = 0; $dumps = 0; $others = 0
    foreach ($file in @(Get-New-Files $since $dumpFolder $seen)) {
        $seen[$file.FullName] = $true
        $holds = Test-Report-Holds $file.FullName $marker
        $marked = if ($null -eq $holds) { "not readable" } elseif ($holds) { "HOLDS THE MARKER" } else { "no marker" }
        if ($holds) { $holding += 1 }
        $inWer = $file.FullName -match "\\WER\\|/WER/"
        $dump = Test-Is-Dump $file.FullName
        if ($inWer -and $file.Length -gt 0 -and ($holds -or $dump -or $file.FullName -match "probe\.exe|Report(Queue|Archive)|[\\/]WER[^\\/]*\.tmp" -or
                (Test-File-Holds $file.FullName "probe.exe"))) {
            $reports += 1
            $what = "report"
        } elseif ($dump) {
            $dumps += 1
            $what = "dump outside a report"
        } else {
            $others += 1
            $what = "other"
        }
        Write-Host "  $what $($file.FullName) ($($file.Length) bytes, $marked)"
    }
    $events = Read-New-Events $since $ids "$($arm.Name), $kind"
    $mode = if ($null -eq $crash.Mode) { "not read" } else { "0x{0:x}" -f $crash.Mode }
    $something = $reports -gt 0 -or $events.Second -gt 0 -or $holding -gt 0 -or $dumps -gt 0
    Test-Mode-Arrived $arm $kind $crash.Mode $something
    $line = "LEFT $($arm.Name), ${kind}: $reports report files, $($events.Second) events 1001, $holding files with the marker, $dumps dumps outside a report, $others other new files ($($events.First) events 1000, which are not judged); error mode in the probe: $mode"
    Write-Host $line
    return @{
        Name = "$($arm.Name), $kind"; Line = $line; Marker = $marker; Holding = $holding
        Report = $reports -gt 0 -or $events.Second -gt 0
        Left = $something
    }
}

# A report may be written or moved long after its crash. Each crash's marker and report id
# say whose it is.
function Read-Late-Reports([datetime] $since, $results) {
    Write-Host ""
    Write-Host "files not counted at their crash, and every event 1001, by whose they are:"
    Start-Sleep -Seconds 60
    foreach ($file in @(Get-New-Files $since $dumpFolder $seen)) {
        $of = @($results.Values | Where-Object { Test-Report-Holds $file.FullName $_.Marker })
        foreach ($result in $of) { $result.Holding += 1; $result.Left = $true; $result.Report = $true }
        $whose = if ($of) { "holds the marker of $($of[0].Name)" } else { "with no crash's marker" }
        Write-Host "  $($file.FullName) ($($file.Length) bytes, $whose)"
    }
    foreach ($entry in @(Get-Probe-Events $since | Where-Object { $_.Id -eq 1001 })) {
        foreach ($id in @(Get-Report-Ids $entry.Text | Where-Object { $ids.ContainsKey($_) })) {
            foreach ($result in @($results.Values | Where-Object { $_.Name -eq $ids[$id] })) {
                $result.Left = $true; $result.Report = $true
                Write-Host "  event 1001 at $($entry.Time), of $($result.Name)"
            }
        }
    }
}

# Both controls of this way of crashing left a report.
function Test-Controls($results, [string] $kind) {
    return @(@($results["R1|$kind"], $results["R5|$kind"]) | Where-Object { $_ -and $_.Report }).Count -eq 2
}

# What each way of crashing showed in one try, one line for it.
function Write-Shown($results, $kinds, [string] $try) {
    foreach ($kind in $kinds) {
        if (-not (Test-Controls $results $kind)) {
            Write-Host "NOTHING SHOWN, ${kind}, ${try}: an unconfined crash left no report, so a confined one that leaves none says nothing"
            continue
        }
        $said = foreach ($arm in $reportArms | Where-Object { $_.Id -notmatch "R[15]" }) {
            $result = $results["$($arm.Id)|$kind"]
            if ($result) { "$($arm.Name): $(if ($result.Left) { 'something left' } else { 'nothing left' })" }
            elseif (-not $arm.After) { "$($arm.Name): not measured" }
        }
        $note = ""
        if ($results["R2|$kind"] -and -not $results["R2|$kind"].Left) {
            $note = "; silent without an exclusion or a mode too, so confined, this way of crashing tests neither"
        }
        if (@(@($results["R1|$kind"], $results["R5|$kind"]) | Where-Object { $_.Holding -gt 0 }).Count -eq 0) {
            $note += "; the controls' reports hold no marker, so 'no marker' says nothing"
        }
        if ($results["R3|$kind"].Left -and -not $results["R4|$kind"]) {
            $note += "; R4 was not run: what R3 left came late, or R4 failed"
        }
        Write-Host "SHOWN, ${kind}, ${try}: $($said -join '; ')$note"
    }
}

# A registry value set for the reports part, remembering what was there, and whether its
# key was.
function Set-Kept([string] $path, [string] $name, [int] $value, $saved) {
    $had = Test-Path $path
    if (-not $had) { New-Item -Path $path -Force | Out-Null }
    $was = (Get-Item -Path $path).GetValue($name)
    [void] $saved.Add(@{ Path = $path; Name = $name; Was = $was; HadKey = $had })
    New-ItemProperty -Path $path -Name $name -PropertyType DWord -Value $value -Force | Out-Null
    Write-Host "$path $name = $value (was $(if ($null -eq $was) { 'not set' } else { $was }))"
}

function Restore-Kept($saved) {
    foreach ($item in $saved) {
        $path = $item.Path; $name = $item.Name
        try {
            if ($null -eq $item.Was) { Remove-ItemProperty -Path $path -Name $name -ErrorAction SilentlyContinue }
            else { New-ItemProperty -Path $path -Name $name -PropertyType DWord -Value $item.Was -Force | Out-Null }
            $now = (Get-Item -Path $path).GetValue($name)
            if ("$now" -ne "$($item.Was)") { throw "it is $now" }
            Write-Host "$name put back ($(if ($null -eq $now) { 'not set' } else { $now }))"
            if (-not $item.HadKey) {
                $key = Get-Item -Path $path
                if ($key.ValueCount -eq 0 -and $key.SubKeyCount -eq 0) { Remove-Item -Path $path -Force }
            }
        } catch { Add-Problem "$name was not put back: $_" }
    }
}

# One arm, for each of $kinds.
function Measure-Report-Arm($arm, $kinds, [string] $exe, $results) {
    $added = $false
    try {
        if ($arm.Excluded) { $added = $true; Add-Name-Exclusion $arm.Excluded }
        Set-Mode $arm.Mode
        if ((Get-Mode) -ne $arm.Mode) { throw "the error mode was not set" }
        foreach ($kind in $kinds) {
            $results["$($arm.Id)|$kind"] = Measure-Report $arm $kind $exe
        }
    } catch {
        Add-Problem "$($arm.Name) was not measured: $_"
    } finally {
        Set-Mode 0
        if ($added) { Remove-Name-Exclusion $arm.Excluded }
    }
}

# Every arm for each of $kinds, under the settings as they are. With $giveUp, a way of
# crashing whose first control left no report gets no other arm.
function Measure-Try($kinds, [string] $exe, [bool] $giveUp) {
    $results = @{}
    $from = Get-Date
    Measure-Report-Arm $reportArms[0] $kinds $exe $results
    $going = @($kinds | Where-Object { -not $giveUp -or ($results["R1|$_"] -and $results["R1|$_"].Report) })
    foreach ($arm in $reportArms | Select-Object -Skip 1) {
        if ($going.Count -eq 0) { break }
        if ($arm.After -and @($going | Where-Object { $results["$($arm.After)|$_"].Left }).Count -eq 0) {
            Write-Host ""
            Write-Host "$($arm.Name): not run, as $($arm.After) left nothing"
            continue
        }
        Measure-Report-Arm $arm $going $exe $results
    }
    Read-Late-Reports $from $results
    Write-Host ""
    $results.Keys | Sort-Object | ForEach-Object { Write-Host $results[$_].Line }
    return $results
}

function Measure-Reports([string] $exe) {
    Write-Host ""
    Write-Host "##### reports, with LocalDumps off"
    if (Test-Path $probeKey) { throw "$probeKey is there: LocalDumps is not off" }
    if (Test-Path $dumpsKey) {
        foreach ($name in (Get-Item -Path $dumpsKey).GetValueNames()) {
            if ($name -match "^Dump") { throw "LocalDumps has a value $name for every program: it is not off" }
        }
    }
    foreach ($path in $excludedKeys.Values) { if ($null -ne (Get-Excluded-Value $path)) { throw "probe.exe is excluded already in $path" } }
    $had = @{}
    foreach ($path in $excludedKeys.Values) { $had[$path] = Test-Path $path }
    $saved = New-Object System.Collections.ArrayList
    $started = $false
    $tries = New-Object System.Collections.ArrayList
    try {
        foreach ($name in $reportSettings.Keys) { Set-Kept $werRoot $name $reportSettings[$name] $saved }
        foreach ($hive in "HKLM", "HKCU") {
            $consent = if ($hive -eq "HKLM") { "$werRoot\Consent" } else { "HKCU:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\Consent" }
            $value = if (Test-Path $consent) { (Get-Item -Path $consent).GetValue("DefaultConsent") }
            Write-Host "$hive Consent\DefaultConsent: $(if ($null -eq $value) { 'not set' } else { $value })"
        }
        # Stopped until something asks for it: started, so that no crash waits on that.
        $service = Get-Service -Name WerSvc
        Write-Host "service WerSvc $($service.Status)"
        if ("$($service.Status)" -ne "Running") {
            $started = $true
            Start-Service -Name WerSvc
        }
        $all = "abort", "overflow"
        Write-Host ""
        Write-Host "#### try 1: consent as it is"
        $first = Measure-Try $all $exe $true
        [void] $tries.Add(@{ Name = "try 1"; Results = $first; Kinds = $all })
        $missing = @($all | Where-Object { -not (Test-Controls $first $_) })
        if ($missing.Count -gt 0) {
            Write-Host ""
            Write-Host "#### try 2, for $($missing -join ' and '): with the default consent `"all data`""
            Set-Kept "$werRoot\Consent" "DefaultConsent" 4 $saved
            $second = Measure-Try $missing $exe $false
            [void] $tries.Add(@{ Name = "try 2 (consent 4)"; Results = $second; Kinds = $missing })
            $missing = @($missing | Where-Object { -not (Test-Controls $second $_) })
        }
        foreach ($kind in $missing) { [void] $nothing.Add($kind) }
    } finally {
        Restore-Kept $saved
        foreach ($path in $had.Keys) {
            if (-not $had[$path] -and (Test-Path $path)) {
                $key = Get-Item -Path $path
                if ($key.ValueCount -eq 0 -and $key.SubKeyCount -eq 0) { Remove-Item -Path $path -Force }
            }
        }
        if ($started) {
            try { Stop-Service -Name WerSvc -Force } catch { Add-Problem "WerSvc was started and not stopped again: $_" }
        }
    }

    Write-Host ""
    foreach ($try in $tries) { Write-Shown $try.Results $try.Kinds $try.Name }
}

# ---- run

$work = Join-Path $env:TEMP "serat-measure-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
$dumpFolder = Join-Path $work "dumps"
New-Item -ItemType Directory -Path $dumpFolder | Out-Null
$lines = New-Object System.Collections.ArrayList
$seen = @{}
$ids = @{}
$nothing = New-Object System.Collections.ArrayList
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
    if ($Part -ne "reports") { Measure-Dumps $exe }
    # A part that could not start does not keep the other from running.
    if ($Part -ne "dumps") { Measure-Reports $exe }
} catch {
    Add-Problem "$_"
} finally {
    Pop-Location
    Remove-Item -Path $work -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ""
if ($problems.Count -gt 0) {
    $problems | ForEach-Object { Write-Host "PROBLEM: $_" }
    Write-Host "RESULT: the measure did not hold, or the run counts for nothing or not for every arm"
    exit 1
}
if ($nothing.Count -gt 0) {
    Write-Host "RESULT: nothing shown for $($nothing -join ' and ') in the part reports"
    exit 1
}
Write-Host "RESULT: measured; what is asserted held. Read the LEFT and SHOWN lines."
exit 0
