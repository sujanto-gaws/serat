# Task #375 (NFR-SEC-03, ADR-0024 Amendment 9 section 4): the two things no hosted run
# shows. On a desktop Windows, from a standard account that never ran Serat or its tests:
#
#   powershell -ExecutionPolicy Bypass -File crates\serat-extract\tests\desktop-check.ps1
#
# It needs a checkout, the Rust toolchain and the internet, and prints PASS, FAIL or
# INCONCLUSIVE. It checks that
#   1. every probe of the confinement passes,
#   2. each format extracts with the workers in a user folder and under Program Files,
#   3. a worker that aborts while holding a marker leaves no crash report or dump with it,
#      at the machine's own settings.
#
# It asks for elevation once. An elevated helper makes two things only an administrator
# can: a folder under Program Files, and LocalDumps\probe.exe in the registry, which makes
# Windows keep a full dump of a program of that name. That dump is the control of check 3: a
# crash of the same kind outside the confinement must leave a dump holding the marker, or
# "no report" proves nothing. The helper undoes both when this script says so, when this
# script's process ends, or after 20 minutes. The command that undoes them by hand is
# printed before anything changes; it is needed only if the helper dies with the machine.
#
# Microsoft's page "Collecting User-Mode Dumps" does not say whether the LocalDumps key,
# which has to exist above probe.exe, turns dumps on for every program with its defaults
# (a mini dump in the crashing user's own %LOCALAPPDATA%\CrashDumps). Assume that it may,
# for as long as the helper runs.
#
# -CrashControlOnly is the hosted job's part (ci.yml, windows-machine-checks): it runs
# elevated already, and does the dump control and the confined crash only. It refuses to run
# anywhere but on a GitHub-hosted runner.

param([switch] $CrashControlOnly)

$ErrorActionPreference = "Stop"

if ($CrashControlOnly -and -not ($env:GITHUB_ACTIONS -eq "true" -and $env:RUNNER_ENVIRONMENT -eq "github-hosted")) {
    Write-Host "-CrashControlOnly changes the machine and runs only on a GitHub-hosted runner"
    exit 1
}

# What this script and its elevated helper both run. The helper is given the text of it,
# so it reads no file that a standard user could change.
$common = {
    $werRoot = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"
    $dumpsKey = "$werRoot\LocalDumps"
    $probeKey = "$dumpsKey\probe.exe"

    # Full dumps for programs named probe.exe. The caller has seen that the key is not there.
    function Enable-Probe-Dumps([string] $folder) {
        New-Item -Path $probeKey -Force | Out-Null
        New-ItemProperty -Path $probeKey -Name DumpFolder -PropertyType ExpandString -Value $folder -Force | Out-Null
        New-ItemProperty -Path $probeKey -Name DumpType -PropertyType DWord -Value 2 -Force | Out-Null
    }

    # Removes what Enable-Probe-Dumps made. Each step is tried whatever the others do.
    function Undo-Probe-Dumps([bool] $hadDumpsKey) {
        $left = @()
        try {
            if (Test-Path $probeKey) { Remove-Item -Path $probeKey -Recurse -Force }
        } catch { $left += "$probeKey ($_)" }
        try {
            if (-not $hadDumpsKey -and (Test-Path $dumpsKey)) {
                $key = Get-Item -Path $dumpsKey
                # Something else's by now, if it is no longer empty.
                if ($key.ValueCount -eq 0 -and $key.SubKeyCount -eq 0) { Remove-Item -Path $dumpsKey -Force }
            }
        } catch { $left += "$dumpsKey ($_)" }
        if ($left.Count -gt 0) { throw "not removed: $($left -join '; ')" }
    }
}
. $common

# The elevated helper. $Source, $DumpFolder, $Done, $ParentId and $Minutes are written
# above it as literals when it is started. $Done is only looked for, never read, and nothing
# is written where a standard user can write.
$helper = {
    $ErrorActionPreference = "Stop"
    # No module of a user's own may stand in for a command.
    $env:PSModulePath = Join-Path $PSHOME "Modules"
    $installed = Join-Path ([Environment]::GetFolderPath("ProgramFiles")) "SeratConfinementCheck"
    $caller = Get-Process -Id $ParentId -ErrorAction SilentlyContinue

    function Test-Over {
        (Test-Path -LiteralPath $Done) -or -not (Test-Path -LiteralPath (Split-Path $Done)) -or
            -not $caller -or $caller.HasExited
    }

    if (Test-Over) { exit 0 }
    if ((Test-Path $installed) -or (Test-Path $probeKey)) { exit 1 }
    $hadDumpsKey = Test-Path $dumpsKey
    $code = 1
    try {
        New-Item -ItemType Directory -Path $installed | Out-Null
        foreach ($format in "pdf", "docx", "xlsx", "csv", "pptx", "epub", "eml") {
            $file = Get-Item -LiteralPath (Join-Path $Source "serat-extract-$format.exe")
            foreach ($item in $file, $file.Directory) {
                if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$($item.FullName) is a link" }
            }
            Copy-Item -LiteralPath $file.FullName -Destination $installed
        }
        Enable-Probe-Dumps $DumpFolder
        New-Item -ItemType File -Path (Join-Path $installed "ready") | Out-Null
        $limit = (Get-Date).AddMinutes($Minutes)
        while (-not (Test-Over) -and (Get-Date) -lt $limit) { Start-Sleep -Seconds 1 }
        $code = 0
    } finally {
        try { Undo-Probe-Dumps $hadDumpsKey } catch { $code = 1 }
        try {
            if (Test-Path $installed) { Remove-Item -Path $installed -Recurse -Force }
        } catch { $code = 1 }
    }
    exit $code
}

# A string as a single-quoted PowerShell literal.
function ConvertTo-Literal([string] $text) {
    return "'" + [Management.Automation.Language.CodeGeneration]::EscapeSingleQuotedStringContent($text) + "'"
}

function Get-Helper-Script([string] $source, [string] $dumpFolder, [string] $done) {
    $inputs = @(
        "`$Source = $(ConvertTo-Literal $source)",
        "`$DumpFolder = $(ConvertTo-Literal $dumpFolder)",
        "`$Done = $(ConvertTo-Literal $done)",
        "`$ParentId = $PID",
        "`$Minutes = 20"
    )
    return ($inputs + $common.ToString() + $helper.ToString()) -join "`n"
}

# Throws if the prompt is declined or times out, with nothing changed.
function Start-Helper([string] $script) {
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script))
    $shell = Join-Path ([Environment]::SystemDirectory) "WindowsPowerShell\v1.0\powershell.exe"
    Start-Process -FilePath $shell -Verb RunAs -WindowStyle Hidden `
        -ArgumentList "-NoProfile -NonInteractive -EncodedCommand $encoded"
}

# One line for an elevated command prompt that undoes what the helper does.
function Get-Undo-Command([bool] $hadDumpsKey, [string] $installed) {
    $key = "HKLM\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps"
    if ($hadDumpsKey) { $registry = "reg delete `"$key\probe.exe`" /f" }
    else { $registry = "reg delete `"$key`" /f" }
    return "$registry & rmdir /s /q `"$installed`""
}

$installed = Join-Path ([Environment]::GetFolderPath("ProgramFiles")) "SeratConfinementCheck"

$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
$id = [guid]::NewGuid().ToString("N").Substring(0, 8)
$work = Join-Path $env:TEMP "serat-check-$id"
New-Item -ItemType Directory -Path $work | Out-Null
$results = New-Object System.Collections.ArrayList
$failed = $false
$unproven = $false

function Add-Result([string] $verdict, [string] $what) {
    [void] $results.Add(("{0,-12} {1}" -f $verdict, $what))
    Write-Host ("{0}: {1}" -f $verdict, $what)
    if ($verdict -eq "FAIL") { $script:failed = $true }
    if ($verdict -eq "INCONCLUSIVE") { $script:unproven = $true }
}

function Invoke-Cargo([string[]] $arguments) {
    & cargo @arguments | Out-Host
    return $LASTEXITCODE -eq 0
}

# A process started by a build tool or a CI agent may have inherited an error mode that
# keeps Windows Error Reporting away from a crash (SEM_NOGPFAULTERRORBOX, 0x2), and hands
# it on to cargo, the test and the probe. A program a person starts has none. Printed,
# then cleared for this script and its children.
function Reset-Error-Mode {
    Add-Type -Namespace SeratCheck -Name Native -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern uint GetErrorMode();
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern uint SetErrorMode(uint mode);
"@
    Write-Host ("WER: inherited error mode 0x{0:x}, now cleared" -f [SeratCheck.Native]::GetErrorMode())
    [void] [SeratCheck.Native]::SetErrorMode(0)
}

# What decides whether Windows reports a crash and keeps a dump. Prints only.
function Show-Wer-State {
    Get-Service -Name WerSvc -ErrorAction SilentlyContinue |
        ForEach-Object { Write-Host "WER: service WerSvc $($_.Status), start type $($_.StartType)" }
    $keys = @(
        $werRoot,
        $dumpsKey,
        $probeKey,
        "HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Error Reporting",
        "HKCU:\SOFTWARE\Microsoft\Windows\Windows Error Reporting",
        "HKCU:\SOFTWARE\Policies\Microsoft\Windows\Windows Error Reporting",
        "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\AeDebug"
    )
    foreach ($path in $keys) {
        if (-not (Test-Path $path)) { Write-Host "WER: no key $path"; continue }
        $key = Get-Item -Path $path
        Write-Host "WER: key $path"
        foreach ($name in $key.GetValueNames()) {
            Write-Host "WER:   $name = $($key.GetValue($name, $null, 'DoNotExpandEnvironmentNames'))"
        }
        foreach ($sub in $key.GetSubKeyNames()) { Write-Host "WER:   subkey $sub" }
    }
}

# Printed when a crash that must leave a dump left none.
function Show-Crash-Traces([datetime] $since, [string] $dumpFolder) {
    Show-Wer-State
    Write-Host "WER: the dump folder $dumpFolder holds:"
    Get-ChildItem -Path $dumpFolder -Force -ErrorAction SilentlyContinue |
        ForEach-Object { Write-Host "WER:   $($_.Name) ($($_.Length) bytes)" }
    foreach ($place in "$env:ProgramData\Microsoft\Windows\WER", "$env:LOCALAPPDATA\Microsoft\Windows\WER", "$env:LOCALAPPDATA\CrashDumps") {
        Get-ChildItem -Path $place -Recurse -Force -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $since } |
            ForEach-Object { Write-Host "WER:   new $($_.FullName)" }
    }
    Get-WinEvent -FilterHashtable @{ LogName = "Application"; StartTime = $since } -ErrorAction SilentlyContinue |
        ForEach-Object { Write-Host "WER:   event $($_.ProviderName) $($_.Id)" }
}

# Every file a crash may have been written to, changed since $since.
function Get-Crash-Files([datetime] $since, [string] $dumpFolder) {
    $places = @(
        $dumpFolder,
        "$env:LOCALAPPDATA\CrashDumps",
        "$env:LOCALAPPDATA\Microsoft\Windows\WER",
        "$env:ProgramData\Microsoft\Windows\WER",
        "$env:LOCALAPPDATA\Packages\serat.extraction.test",
        "$env:WINDIR\Temp"
    )
    $script:unread = 0
    foreach ($place in $places) {
        if ($place -and (Test-Path $place)) {
            $denied = @()
            Get-ChildItem -Path $place -Recurse -File -Force -ErrorAction SilentlyContinue -ErrorVariable denied |
                Where-Object { $_.LastWriteTime -ge $since }
            # Any refusal where reports are kept: what is in there is not known. Elsewhere,
            # only one of the probe's or Serat's own: other folders are refused to everyone.
            $script:unread += @($denied | Where-Object {
                $place -eq $dumpFolder -or $place -match "\\WER$|CrashDumps" -or "$($_.TargetObject)" -match "probe|serat"
            }).Count
        }
    }
}

# Whether the file holds the marker, looking into a report's cabinet. $null: not readable.
function Test-Holds-Marker([string] $path, [string] $marker) {
    try {
        if ($path -like "*.cab") {
            $out = Join-Path $work ("cab-" + [guid]::NewGuid().ToString("N"))
            New-Item -ItemType Directory -Path $out | Out-Null
            & expand.exe $path "-F:*" $out | Out-Null
            if ($LASTEXITCODE -ne 0) { return $null }
            foreach ($file in Get-ChildItem -Path $out -Recurse -File) {
                if (Test-Holds-Marker $file.FullName $marker) { return $true }
            }
            return $false
        }
        $bytes = [IO.File]::ReadAllBytes($path)
        $text = [Text.Encoding]::GetEncoding(28591).GetString($bytes)
        $wide = [Text.Encoding]::GetEncoding(28591).GetString([Text.Encoding]::Unicode.GetBytes($marker))
        return $text.Contains($marker) -or $text.Contains($wide)
    } catch {
        return $null
    }
}

# One crash, confined or not. Returns what it left.
function Invoke-Crash([string] $arm, [string] $dumpFolder) {
    $marker = "SERATMARK" + [guid]::NewGuid().ToString("N")
    $since = (Get-Date).AddSeconds(-1)
    $env:SERAT_MARKER = $marker
    $env:SERAT_CRASH_ARM = $arm
    $ran = Invoke-Cargo @("test", "-p", "serat-extract", "--lib", "--", "--ignored", "an_abort_holding_a_marker", "--nocapture")
    Remove-Item Env:\SERAT_MARKER, Env:\SERAT_CRASH_ARM
    # Windows Error Reporting may still be writing after the process has ended.
    Start-Sleep -Seconds 45
    for ($i = 0; $i -lt 180 -and (Get-Process -Name WerFault -ErrorAction SilentlyContinue); $i++) {
        Start-Sleep -Seconds 1
    }
    Write-Host "WER: waited $(45 + $i) s for reports after the $arm crash"
    $files = @(Get-Crash-Files $since $dumpFolder)
    $holding = @()
    $unreadable = $script:unread
    foreach ($file in $files) {
        $holds = Test-Holds-Marker $file.FullName $marker
        if ($null -eq $holds) { $unreadable += 1 } elseif ($holds) { $holding += $file.FullName }
    }
    $events = @(Get-WinEvent -FilterHashtable @{ LogName = "Application"; StartTime = $since } -ErrorAction SilentlyContinue |
        Where-Object { $_.Message -match "probe\.exe" })
    # Windows' record of this crash, not of anything else that wrote a file meanwhile.
    $reports = @($files | Where-Object { $_.FullName -match "probe\.exe" -and $_.Length -gt 0 })
    Write-Host "$arm crash: $($files.Count) new files, $($events.Count) events"
    $files | ForEach-Object { Write-Host "  $($_.FullName) ($($_.Length) bytes)" }
    $events | ForEach-Object { Write-Host "  event $($_.ProviderName) $($_.Id)" }
    return @{
        Since      = $since
        Ran        = $ran
        Holding    = $holding
        Unreadable = $unreadable
        Records    = $reports.Count + $events.Count
        Dumps      = @($holding | Where-Object { $_ -like "*.dmp" })
    }
}

function Test-Dump-Control([string] $dumpFolder) {
    $control = Invoke-Crash "unconfined" $dumpFolder
    if (-not $control.Ran) {
        Add-Result "FAIL" "control: the unconfined crash did not happen as expected"
    } elseif ($control.Dumps.Count -eq 0) {
        Show-Crash-Traces $control.Since $dumpFolder
        Add-Result "INCONCLUSIVE" "control: an unconfined crash left no dump holding the marker, so finding none proves nothing"
    } else {
        Add-Result "PASS" "control: with full dumps on, an unconfined crash leaves a dump holding the marker"
    }
    # Recorded and not judged: full dumps are the user's own choice (ADR-0024 Amendment 9).
    $confined = Invoke-Crash "confined" $dumpFolder
    if (-not $confined.Ran) {
        Add-Result "FAIL" "the confined crash did not happen as expected"
    } else {
        Add-Result "NOTE" "with full dumps on, $($confined.Holding.Count) files hold the confined worker's marker"
    }
}

Push-Location $root
try {
    $env:SERAT_WINDOWS_STRICT = "1"
    $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    $isElevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    $dumpFolder = Join-Path $work "dumps"
    New-Item -ItemType Directory -Path $dumpFolder | Out-Null

    Reset-Error-Mode

    if ($CrashControlOnly) {
        if (-not $isElevated) { throw "-CrashControlOnly needs an elevated shell" }
        if (Test-Path $probeKey) { throw "$probeKey is there already" }
        $hadDumpsKey = Test-Path $dumpsKey
        try {
            Enable-Probe-Dumps $dumpFolder
            Show-Wer-State
            Test-Dump-Control $dumpFolder
        } finally {
            Undo-Probe-Dumps $hadDumpsKey
        }
    } else {
        if ($isElevated) { throw "run this without elevation, from a standard account" }
        # Read, never changed: the check is of the machine's own settings.
        Show-Wer-State
        if ((Test-Path $installed) -or (Test-Path $probeKey)) {
            throw "left by an earlier run; in an elevated command prompt: $(Get-Undo-Command $true $installed)"
        }
        if ((whoami /groups) -match "S-1-5-32-544") {
            Add-Result "INCONCLUSIVE" "this account is an administrator; the check is owed from a standard account"
        }
        $had = $false
        foreach ($name in "serat.extraction", "serat.extraction.test") {
            if (Test-Path "$env:LOCALAPPDATA\Packages\$name") {
                $had = $true
                Add-Result "INCONCLUSIVE" "this account has had the container $name before"
            }
        }
        $env:CARGO_TARGET_DIR = Join-Path $work "target"
        try {
            if (Invoke-Cargo @("test", "-p", "serat-extract", "--lib", "--test", "windows", "--test", "pdf", "--no-fail-fast", "--", "--test-threads=1", "--nocapture")) {
                Add-Result "PASS" "the probes and the confined workers' tests"
            } else {
                Add-Result "FAIL" "the probes and the confined workers' tests"
            }

            if (-not (Invoke-Cargo @("build", "-p", "serat-extract-worker", "--bins"))) { throw "the workers did not build" }
            $user = Join-Path $work "workers of a user"
            New-Item -ItemType Directory -Path $user | Out-Null
            Get-ChildItem (Join-Path $env:CARGO_TARGET_DIR "debug\serat-extract-*.exe") |
                Where-Object { $_.Name -ne "serat-extract-spike.exe" } |
                Copy-Item -Destination $user

            $extract = @("test", "-p", "serat-extract", "--test", "windows", "--", "--ignored", "every_format_extracts_from_the_installed_folder", "--nocapture")
            $env:SERAT_WORKER_DIR = $user
            if (Invoke-Cargo $extract) { Add-Result "PASS" "seven formats, workers in a user folder" }
            else { Add-Result "FAIL" "seven formats, workers in a user folder" }

            # The machine as it is: nothing has been set yet.
            $confined = Invoke-Crash "confined" ""
            if (-not $confined.Ran) {
                Add-Result "FAIL" "default settings: the confined crash did not happen as expected"
            } elseif ($confined.Holding.Count -gt 0) {
                Add-Result "FAIL" "default settings: the marker is in $($confined.Holding -join ', ')"
            } elseif ($confined.Unreadable -gt 0) {
                Add-Result "INCONCLUSIVE" "default settings: $($confined.Unreadable) report files could not be read"
            } else {
                Add-Result "PASS" "default settings: no crash report or dump holds the confined worker's marker"
            }
            $plain = Invoke-Crash "unconfined" ""
            if ($plain.Records -eq 0) {
                Add-Result "INCONCLUSIVE" "default settings: Windows recorded nothing of an unconfined crash either"
            }

            $hadDumpsKey = Test-Path $dumpsKey
            $undo = Get-Undo-Command $hadDumpsKey $installed
            Write-Host ""
            Write-Host "The next step asks for elevation and changes the machine. It undoes itself."
            Write-Host "If the machine dies before it has, run this in an elevated command prompt:"
            Write-Host "  $undo"
            Write-Host ""
            $done = Join-Path $work "undo-now"
            $asked = $false
            try {
                $asked = $true
                $elevated = Start-Helper (Get-Helper-Script $user $dumpFolder $done)
                $ready = Join-Path $installed "ready"
                for ($i = 0; $i -lt 120 -and -not (Test-Path $ready); $i++) { Start-Sleep -Seconds 1 }
                if (-not (Test-Path $ready)) { throw "the elevated set-up did not happen" }
                $env:SERAT_WORKER_DIR = $installed
                if (Invoke-Cargo $extract) { Add-Result "PASS" "seven formats, workers under Program Files" }
                else { Add-Result "FAIL" "seven formats, workers under Program Files" }
                Test-Dump-Control $dumpFolder
            } finally {
                if ($asked) {
                    New-Item -ItemType File -Path $done -Force | Out-Null
                    # Looked at from here, not taken from the helper.
                    for ($i = 0; $i -lt 60; $i++) {
                        $left = (Test-Path $installed) -or (Test-Path $probeKey) -or
                            (-not $hadDumpsKey -and (Test-Path $dumpsKey))
                        if (-not $left) { break }
                        Start-Sleep -Seconds 1
                    }
                    if ($left) { Add-Result "FAIL" "clean-up: in an elevated command prompt: $undo" }
                }
            }
        } finally {
            # Only what this run made: a container that was there before is left.
            if (-not $had -and -not (Invoke-Cargo @("test", "-p", "serat-extract", "--lib", "--", "--ignored", "delete_the_containers"))) {
                Add-Result "FAIL" "clean-up: the containers serat.extraction and serat.extraction.test are still there"
            }
            Remove-Item Env:\SERAT_WORKER_DIR, Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
        }
    }
} catch {
    Add-Result "FAIL" "$_"
} finally {
    Pop-Location
    # The build and the dumps, which hold the markers and nothing else of anyone's.
    Remove-Item -Path $work -Recurse -Force -ErrorAction SilentlyContinue
    if (Test-Path $work) { Add-Result "NOTE" "could not remove $work" }
}

Write-Host ""
$results | ForEach-Object { Write-Host $_ }
if ($failed) { Write-Host "RESULT: FAIL"; exit 1 }
if ($unproven) { Write-Host "RESULT: INCONCLUSIVE"; exit 2 }
Write-Host "RESULT: PASS"
exit 0
