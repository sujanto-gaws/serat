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
# It asks for elevation twice, to set up and to undo two things only an administrator can:
# the folder under Program Files, and the registry key that makes Windows keep a full dump
# (LocalDumps). The second is the control of check 3: a crash of the same kind outside the
# confinement must leave a dump holding the marker, or "no report" proves nothing. Both are
# undone, and the undoing is checked.
#
# -CrashControlOnly is the hosted job's part (ci.yml, windows-machine-checks): it runs
# elevated already, and does the dump control and the confined crash only.

param(
    [switch] $CrashControlOnly,
    # Internal: what an elevated copy of this script does.
    [ValidateSet("", "setup", "teardown")] [string] $Elevated = "",
    [string] $Workers = "",
    [string] $Dumps = ""
)

$ErrorActionPreference = "Stop"

$installed = Join-Path $env:ProgramFiles "SeratConfinementCheck"
$werKey = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps"
$names = @("DumpFolder", "DumpType")

function Get-Dumps-Setting {
    $state = @{ Existed = (Test-Path $werKey); Values = @{} }
    if ($state.Existed) {
        $key = Get-Item -Path $werKey
        foreach ($name in $names) {
            if ($key.GetValueNames() -contains $name) {
                $state.Values[$name] = @{
                    Kind  = [string] $key.GetValueKind($name)
                    Value = $key.GetValue($name, $null, "DoNotExpandEnvironmentNames")
                }
            }
        }
    }
    return $state
}

function Set-Dumps-Setting([string] $folder) {
    if (-not (Test-Path $werKey)) { New-Item -Path $werKey -Force | Out-Null }
    New-ItemProperty -Path $werKey -Name DumpFolder -PropertyType ExpandString -Value $folder -Force | Out-Null
    New-ItemProperty -Path $werKey -Name DumpType -PropertyType DWord -Value 2 -Force | Out-Null
}

# Puts back what Get-Dumps-Setting read, and throws if it is not back.
function Restore-Dumps-Setting($state) {
    if (-not $state.Existed) {
        if (Test-Path $werKey) { Remove-Item -Path $werKey -Recurse -Force }
    } else {
        foreach ($name in $names) {
            if ($state.Values.ContainsKey($name)) {
                New-ItemProperty -Path $werKey -Name $name -PropertyType $state.Values[$name].Kind `
                    -Value $state.Values[$name].Value -Force | Out-Null
            } else {
                Remove-ItemProperty -Path $werKey -Name $name -ErrorAction SilentlyContinue
            }
        }
    }
    $now = Get-Dumps-Setting
    $same = $now.Existed -eq $state.Existed -and $now.Values.Count -eq $state.Values.Count
    foreach ($name in $state.Values.Keys) {
        $same = $same -and $now.Values.ContainsKey($name) -and
            $now.Values[$name].Kind -eq $state.Values[$name].Kind -and
            "$($now.Values[$name].Value)" -eq "$($state.Values[$name].Value)"
    }
    if (-not $same) { throw "the LocalDumps registry key was not restored: look at $werKey" }
}

# What was there before is kept where only an administrator writes.
$before = Join-Path $installed "localdumps-before.xml"

if ($Elevated -ne "") {
    try {
        if ($Elevated -eq "setup") {
            if (Test-Path $installed) { throw "$installed is there already; remove it first" }
            New-Item -ItemType Directory -Path $installed | Out-Null
            Copy-Item -Path (Join-Path $Workers "serat-extract-*.exe") -Destination $installed
            Get-Dumps-Setting | Export-Clixml -Path $before
            Set-Dumps-Setting $Dumps
        } else {
            if (Test-Path $before) { Restore-Dumps-Setting (Import-Clixml -Path $before) }
            if (Test-Path $installed) { Remove-Item -Path $installed -Recurse -Force }
        }
        exit 0
    } catch {
        Write-Host "elevated ${Elevated}: $_"
        Start-Sleep -Seconds 20
        exit 1
    }
}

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

$werRoot = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"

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
        $werKey,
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
            # Another user's folders are refused to everyone; this user's reports are not.
            $script:unread += @($denied | Where-Object { "$($_.TargetObject)" -match "probe|serat" }).Count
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
    Write-Host "$arm crash: $($files.Count) new files, $($events.Count) events"
    $files | ForEach-Object { Write-Host "  $($_.FullName) ($($_.Length) bytes)" }
    $events | ForEach-Object { Write-Host "  event $($_.ProviderName) $($_.Id)" }
    return @{
        Since      = $since
        Ran        = $ran
        Holding    = $holding
        Unreadable = $unreadable
        Records    = $files.Count + $events.Count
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
        $state = Get-Dumps-Setting
        # A hosted image may have reporting switched off, which a desktop has not.
        $disabled = (Get-ItemProperty -Path $werRoot -Name Disabled -ErrorAction SilentlyContinue).Disabled
        try {
            Set-Dumps-Setting $dumpFolder
            Show-Wer-State
            if ($disabled) { Set-ItemProperty -Path $werRoot -Name Disabled -Value 0 }
            Test-Dump-Control $dumpFolder
        } finally {
            if ($disabled) {
                Set-ItemProperty -Path $werRoot -Name Disabled -Value $disabled
                if ((Get-ItemProperty -Path $werRoot -Name Disabled).Disabled -ne $disabled) {
                    throw "error reporting was not switched off again: look at $werRoot"
                }
            }
            Restore-Dumps-Setting $state
        }
    } else {
        if ($isElevated) { throw "run this without elevation, from a standard account" }
        # Read, never changed: the check is of the machine's own settings.
        Show-Wer-State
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

            $arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
            $setup = Start-Process powershell -Verb RunAs -Wait -PassThru `
                -ArgumentList "$arguments -Elevated setup -Workers `"$user`" -Dumps `"$dumpFolder`""
            try {
                if ($setup.ExitCode -ne 0) { throw "the elevated setup failed" }
                $env:SERAT_WORKER_DIR = $installed
                if (Invoke-Cargo $extract) { Add-Result "PASS" "seven formats, workers under Program Files" }
                else { Add-Result "FAIL" "seven formats, workers under Program Files" }
                Test-Dump-Control $dumpFolder
            } finally {
                $undo = Start-Process powershell -Verb RunAs -Wait -PassThru -ArgumentList "$arguments -Elevated teardown"
                if ($undo.ExitCode -ne 0 -or (Test-Path $installed)) {
                    Add-Result "FAIL" "clean-up: undo by hand $installed and $werKey"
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
