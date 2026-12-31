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
# "no report" proves nothing. While it is set, a probe.exe of any account that crashes would
# be dumped into this user's temporary folder. The helper also searches the machine-wide
# report folders, which a standard account may not all list. It only reads there, and only
# counts come out, into its folder under Program Files; it does not enter a link it sees,
# though a folder could be swapped for one after it was listed. It undoes both changes when
# this script says so, when this script's process ends, or after 30 minutes. The command that
# undoes them by hand is printed before anything changes. It is needed if the helper does not
# live to do it: power loss, a restart or shutdown, signing out, or an administrator ending
# the helper's process.
#
# Then see once that closing the window undoes it too; the hosted run uses one account and
# cannot show that. After a run that has finished, start the script again. When the lines
# "helper: ... listed" appear, close the window. Within a few seconds both of these, typed in
# a new window, must print False:
#   Test-Path "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\probe.exe"
#   Test-Path "$env:ProgramFiles\SeratConfinementCheck"
# If either still prints True after a minute, that is a failure: report it, and run the
# command the script printed. A closed window cleans up nothing else, so afterwards delete
# the folders serat-check-* in %TEMP% and, from the checkout,
#   cargo test -p serat-extract --features windows-workers --lib -- --ignored delete_the_containers
#
# Microsoft's page "Collecting User-Mode Dumps" does not say whether the LocalDumps key,
# which has to exist above probe.exe, turns dumps on for every program with its defaults
# (a mini dump in the crashing user's own %LOCALAPPDATA%\CrashDumps). Assume that it may,
# for as long as the helper runs.
#
# Two switches are the hosted job's (ci.yml, windows-machine-checks). Its runner is elevated
# already, and they refuse to run anywhere but on a GitHub-hosted one. -CrashControlOnly does
# the dump control and the confined crash. -HostedHelperCheck starts the elevated helper as a
# desktop run does and takes it through set-up, search, both signals and the undo, on the
# real registry key and folders.

param([switch] $CrashControlOnly, [switch] $HostedHelperCheck)

$ErrorActionPreference = "Stop"

if (($CrashControlOnly -or $HostedHelperCheck) -and -not ($env:GITHUB_ACTIONS -eq "true" -and $env:RUNNER_ENVIRONMENT -eq "github-hosted")) {
    Write-Host "-CrashControlOnly and -HostedHelperCheck change the machine and run only on a GitHub-hosted runner"
    exit 1
}

# What this script and its elevated helper both run. The helper is given the text of it.
$common = {
    $werRoot = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"
    $dumpsKey = "$werRoot\LocalDumps"
    $probeKey = "$dumpsKey\probe.exe"
    $formats = "pdf", "docx", "xlsx", "csv", "pptx", "epub", "eml"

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

    # Whether the file holds the marker, as bytes or as UTF-16. $null: not read to the end.
    function Test-File-Holds([string] $path, [string] $marker, [scriptblock] $stop) {
        try {
            $latin = [Text.Encoding]::GetEncoding(28591)
            $needles = $marker, $latin.GetString([Text.Encoding]::Unicode.GetBytes($marker))
            $stream = [IO.File]::Open($path, "Open", "Read", "ReadWrite, Delete")
            try {
                $buffer = New-Object byte[] 1048576
                $tail = ""
                while (($read = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                    if ($stop -and (& $stop)) { return $null }
                    $text = $tail + $latin.GetString($buffer, 0, $read)
                    foreach ($needle in $needles) { if ($text.Contains($needle)) { return $true } }
                    # Enough to find one that lies across two reads.
                    $keep = [Math]::Min($text.Length, 2 * $marker.Length)
                    $tail = $text.Substring($text.Length - $keep)
                }
                return $false
            } finally { $stream.Dispose() }
        } catch { return $null }
    }

    # What one report folder holds: files written since $since, how many of them have the
    # marker or could not be searched, and the reports of probe.exe written since
    # $plainSince. Reads only. A link is not followed and counts as not searched, and so
    # does a cabinet, which would have to be unpacked somewhere.
    function Search-Report-Folder([string] $root, [string] $marker, [datetime] $since, [datetime] $plainSince, [scriptblock] $stop) {
        $found = @{ Listed = 1; Files = 0; Holding = 0; Unsearched = 0; Reports = 0 }
        $queue = New-Object System.Collections.Queue
        try {
            if (-not (Test-Path -LiteralPath $root)) { return $found }
            if ((Get-Item -LiteralPath $root -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
                $found.Listed = 0
                return $found
            }
            $queue.Enqueue($root)
        } catch {
            $found.Listed = 0
        }
        while ($queue.Count -gt 0) {
            if ($stop -and (& $stop)) { throw "stopped" }
            try { $items = @(Get-ChildItem -LiteralPath $queue.Dequeue() -Force -ErrorAction Stop) }
            catch { $found.Listed = 0; continue }
            foreach ($item in $items) {
                if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { $found.Unsearched += 1; continue }
                if ($item.PSIsContainer) { $queue.Enqueue($item.FullName); continue }
                if ($item.LastWriteTimeUtc -ge $plainSince -and $item.FullName -match "probe\.exe" -and $item.Length -gt 0) {
                    $found.Reports += 1
                }
                if ($item.LastWriteTimeUtc -lt $since) { continue }
                $found.Files += 1
                if ($item.Name -like "*.cab") { $found.Unsearched += 1; continue }
                $holds = Test-File-Holds $item.FullName $marker $stop
                if ($null -eq $holds) { $found.Unsearched += 1 } elseif ($holds) { $found.Holding += 1 }
            }
        }
        return $found
    }

    # The folders under ...\Windows\WER that the helper searches.
    $reportFolders = "ReportQueue", "ReportArchive", "Temp"
}
. $common

# The elevated helper. $Source, $DumpFolder, $Search, $Done, $ParentId, $Minutes, $Marker,
# $SinceTicks, $PlainSinceTicks and $Hashes are written above it as literals when it is
# started. $Search and $Done are only looked for, never read, and nothing is written where a
# standard user can write. Its exit codes: 3 its own file had changed (Get-Helper-Command),
# 4 an earlier run's folder or key is there, 5 a worker had changed, 1 anything else.
$helper = {
    $ErrorActionPreference = "Stop"
    # No module of a user's own may stand in for a command.
    $env:PSModulePath = Join-Path $PSHOME "Modules"
    $installed = Join-Path ([Environment]::GetFolderPath("ProgramFiles")) "SeratConfinementCheck"
    $caller = Get-Process -Id $ParentId -ErrorAction SilentlyContinue
    # Held open, so that the id cannot pass to another process while it is asked about.
    if ($caller) { $null = $caller.Handle }

    function Test-Over {
        (Test-Path -LiteralPath $Done) -or -not (Test-Path -LiteralPath (Split-Path $Done)) -or
            -not $caller -or $caller.HasExited
    }

    if (Test-Over) { exit 0 }
    if ((Test-Path $installed) -or (Test-Path $probeKey)) { exit 4 }
    # Each worker is read once, and what is written below is the bytes that were checked: a
    # file or folder swapped for a link meanwhile gives other bytes, which are refused.
    $workers = @{}
    foreach ($format in $Hashes.Keys) {
        $bytes = [IO.File]::ReadAllBytes((Join-Path $Source "serat-extract-$format.exe"))
        $hash = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes))
        if ($hash.Replace("-", "") -ne $Hashes[$format]) { exit 5 }
        $workers[$format] = $bytes
    }
    $hadDumpsKey = Test-Path $dumpsKey
    $code = 1
    try {
        New-Item -ItemType Directory -Path $installed | Out-Null
        foreach ($format in $workers.Keys) {
            [IO.File]::WriteAllBytes((Join-Path $installed "serat-extract-$format.exe"), $workers[$format])
        }
        Enable-Probe-Dumps $DumpFolder
        New-Item -ItemType File -Path (Join-Path $installed "ready") | Out-Null
        $limit = (Get-Date).AddMinutes($Minutes)
        $stop = { (Test-Over) -or (Get-Date) -ge $limit }
        $searched = $false
        while (-not (& $stop)) {
            if (-not $searched -and (Test-Path -LiteralPath $Search)) {
                $searched = $true
                try {
                    $wer = Join-Path ([Environment]::GetFolderPath("CommonApplicationData")) "Microsoft\Windows\WER"
                    $since = New-Object DateTime $SinceTicks, ([DateTimeKind]::Utc)
                    $plainSince = New-Object DateTime $PlainSinceTicks, ([DateTimeKind]::Utc)
                    $lines = foreach ($name in $reportFolders) {
                        $f = Search-Report-Folder (Join-Path $wer $name) $Marker $since $plainSince $stop
                        "$name $($f.Listed) $($f.Files) $($f.Holding) $($f.Unsearched) $($f.Reports)"
                    }
                    # Whole or not there, for the script that is waiting for it.
                    Set-Content -LiteralPath (Join-Path $installed "answer.tmp") -Value $lines
                    Rename-Item -LiteralPath (Join-Path $installed "answer.tmp") -NewName "answer.txt"
                } catch {
                    # No answer, so what was refused to the script stays unknown.
                    Write-Host $_
                }
            }
            Start-Sleep -Seconds 1
        }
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

function Get-Helper-Script([string] $source, [string] $dumpFolder, [string] $search, [string] $done, [string] $marker, [datetime] $since, [datetime] $plainSince) {
    $hashes = foreach ($format in $formats) {
        "$format = '$(Get-Hash ([IO.File]::ReadAllBytes((Join-Path $source "serat-extract-$format.exe"))))'"
    }
    $inputs = @(
        "`$Hashes = @{ $($hashes -join '; ') }",
        "`$Source = $(ConvertTo-Literal $source)",
        "`$DumpFolder = $(ConvertTo-Literal $dumpFolder)",
        "`$Search = $(ConvertTo-Literal $search)",
        "`$Done = $(ConvertTo-Literal $done)",
        "`$ParentId = $PID",
        "`$Minutes = 30",
        "`$Marker = $(ConvertTo-Literal $marker)",
        "`$SinceTicks = $($since.ToUniversalTime().Ticks)",
        "`$PlainSinceTicks = $($plainSince.ToUniversalTime().Ticks)"
    )
    return (@($inputs) + $common.ToString() + $helper.ToString()) -join "`n"
}

# The helper's text is far longer than a command line may be: Start-Process -Verb RunAs goes
# through ShellExecuteEx, which may cut one at about 2,048 characters. So the text goes in a
# file, which a standard user can change, and the command line carries its SHA-256. The
# elevated process reads the bytes once, checks them and runs those same bytes, so a change
# made to the file before or after is refused (exit code 3) or never seen. A folder only an
# administrator can write would need a prompt of its own to be filled.
function Get-Helper-Command([string] $file, [string] $hash) {
    # No double quote and no cmdlet: nothing is looked up in a module path a user can set.
    $stub = "`$ErrorActionPreference='Stop';" +
        "`$b=[IO.File]::ReadAllBytes($(ConvertTo-Literal $file));" +
        "`$h=[BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash(`$b)).Replace('-','');" +
        "if(`$h -ne '$hash'){exit 3};" +
        "& ([scriptblock]::Create([Text.Encoding]::UTF8.GetString(`$b)))"
    return "-NoProfile -NonInteractive -Command `"$stub`""
}

function Get-Hash([byte[]] $bytes) {
    return [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)).Replace("-", "")
}

# Starts an elevated PowerShell with these arguments. Throws if the prompt is declined or
# times out, with nothing changed.
function Start-Elevated([string] $arguments) {
    $shell = Join-Path ([Environment]::SystemDirectory) "WindowsPowerShell\v1.0\powershell.exe"
    $length = $shell.Length + $arguments.Length + 3
    if ($length -gt 2000) { throw "the helper's command line is $length characters, over 2000" }
    Write-Host "helper: command line of $length characters"
    Start-Process -FilePath $shell -Verb RunAs -WindowStyle Hidden -PassThru -ArgumentList $arguments
}

function Start-Helper([string] $script, [string] $file) {
    $bytes = (New-Object Text.UTF8Encoding $false).GetBytes($script)
    [IO.File]::WriteAllBytes($file, $bytes)
    Start-Elevated (Get-Helper-Command $file (Get-Hash $bytes))
}

# One line for an elevated command prompt that undoes what the helper does.
function Get-Undo-Command([bool] $hadDumpsKey, [string] $installed) {
    $key = "HKLM\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps"
    if ($hadDumpsKey) { $registry = "reg delete `"$key\probe.exe`" /f" }
    else { $registry = "reg delete `"$key`" /f" }
    return "$registry & rmdir /s /q `"$installed`""
}

$installed = Join-Path ([Environment]::GetFolderPath("ProgramFiles")) "SeratConfinementCheck"

# The helper's answer, by folder; $null if it gave none.
function Read-Answer([string] $path) {
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    $answer = @{}
    foreach ($line in Get-Content -LiteralPath $path) {
        $name, $listed, $files, $holding, $unsearched, $reports = $line -split " "
        $answer[$name] = @{
            Listed = [int] $listed; Files = [int] $files; Holding = [int] $holding
            Unsearched = [int] $unsearched; Reports = [int] $reports
        }
    }
    return $answer
}

# The verdicts on the two crashes at the machine's own settings, from what this script saw
# and what the helper answered. Each is a verdict and its text. A path this script was
# refused is known only if it lies in a folder the helper listed and searched whole.
function Get-Default-Verdicts($confined, $plain, $answer, [string] $wer) {
    $holding = @($confined.Holding)
    $reports = $plain.Records
    if ($answer) {
        foreach ($name in $answer.Keys) {
            $f = $answer[$name]
            if ($f.Holding -gt 0) { $holding += "$($f.Holding) files in $(Join-Path $wer $name)" }
            $reports += $f.Reports
        }
    }
    $unknown = @(foreach ($path in $confined.Refused) {
        $known = $false
        if ($answer) {
            foreach ($name in $answer.Keys) {
                $folder = Join-Path $wer $name
                $inside = $path -eq $folder -or $path.StartsWith($folder + [IO.Path]::DirectorySeparatorChar, "OrdinalIgnoreCase")
                if ($inside -and $answer[$name].Listed -eq 1 -and $answer[$name].Unsearched -eq 0) { $known = $true }
            }
        }
        if (-not $known) { $path }
    })
    if (-not $confined.Ran) {
        @{ Verdict = "FAIL"; What = "default settings: the confined crash did not happen as expected" }
    } elseif ($holding.Count -gt 0) {
        @{ Verdict = "FAIL"; What = "default settings: the marker is in $($holding -join ', ')" }
    } elseif ($unknown.Count -gt 0) {
        @{ Verdict = "INCONCLUSIVE"; What = "default settings: not searched: $($unknown -join ', ')" }
    } else {
        @{ Verdict = "PASS"; What = "default settings: no crash report or dump holds the confined worker's marker" }
    }
    if ($reports -eq 0) {
        @{ Verdict = "INCONCLUSIVE"; What = "default settings: Windows recorded nothing of an unconfined crash either" }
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

# Waits up to $seconds for $done to say so.
function Wait-Until([int] $seconds, [scriptblock] $done) {
    for ($i = 0; $i -lt $seconds -and -not (& $done); $i++) { Start-Sleep -Seconds 1 }
    return [bool] (& $done)
}

# Whether the elevated process has ended, as far as this one may ask.
function Test-Ended($process) {
    try { return [bool] $process.HasExited } catch { return $false }
}

# How the helper ended, for the message when it did not set up.
function Get-End($process) {
    if (-not (Test-Ended $process)) { return "the helper has not ended" }
    try { $code = $process.ExitCode } catch { return "the helper ended, with a code this account may not read" }
    $why = switch ($code) {
        0 { "the run was already over: the undo signal, this script's end or its folder gone" }
        3 { "its file was changed before it was read" }
        4 { "an earlier run's folder or key is there" }
        5 { "a worker was changed after it was built" }
        default { "it failed, or could not undo all it had done" }
    }
    return "the helper ended with $code, $why"
}

function Add-Check([bool] $held, [string] $what) {
    if ($held) { Add-Result "PASS" $what } else { Add-Result "FAIL" $what }
}

# The hosted job's proof that the elevation path works: the desktop run's helper, started the
# same way, on the real key and folders. The workers are stand-ins, which it only copies, and
# the report it must find is one planted here. A prompt, which a hosted runner does not show,
# would hold Start-Process until the job's time limit.
function Test-Helper-Path([string] $dumpFolder) {
    if ((Test-Path $installed) -or (Test-Path $probeKey)) { throw "$installed or $probeKey is there already" }
    $hadDumpsKey = Test-Path $dumpsKey
    $wer = Join-Path ([Environment]::GetFolderPath("CommonApplicationData")) "Microsoft\Windows\WER"
    $marker = "SERATMARK" + [guid]::NewGuid().ToString("N")
    $since = (Get-Date).AddSeconds(-1)
    $source = Join-Path $work "workers of a user's"
    New-Item -ItemType Directory -Path $source | Out-Null
    foreach ($format in $formats) {
        Set-Content -LiteralPath (Join-Path $source "serat-extract-$format.exe") -Value "stand-in $format"
    }
    $planted = Join-Path $wer "ReportQueue\AppCrash_probe.exe_serat-check-$id"
    $search = Join-Path $work "search-now"
    $done = Join-Path $work "undo-now"
    $file = Join-Path $work "helper.ps1"
    $helperProcess = $null
    $undone = { -not (Test-Path $installed) -and -not (Test-Path $probeKey) -and (Test-Path $dumpsKey) -eq $hadDumpsKey }
    try {
        New-Item -ItemType Directory -Path $planted -Force | Out-Null
        Set-Content -LiteralPath (Join-Path $planted "Report.wer") -Value $marker

        Set-Content -LiteralPath $file -Value "exit 0"
        $refused = Start-Elevated (Get-Helper-Command $file ("0" * 64))
        $null = $refused.Handle
        Add-Check ($refused.WaitForExit(60000) -and $refused.ExitCode -eq 3 -and (& $undone)) "a helper file that does not have its hash is not run"

        $text = Get-Helper-Script $source $dumpFolder $search $done $marker $since $since
        $worker = Join-Path $source "serat-extract-pdf.exe"
        Set-Content -LiteralPath $worker -Value "swapped"
        $swapped = Start-Helper $text $file
        $null = $swapped.Handle
        Add-Check ($swapped.WaitForExit(60000) -and $swapped.ExitCode -eq 5 -and (& $undone)) "a worker changed after its hash was taken is not copied"
        Set-Content -LiteralPath $worker -Value "stand-in pdf"

        $helperProcess = Start-Helper $text $file
        $null = $helperProcess.Handle
        $ready = Join-Path $installed "ready"
        $null = Wait-Until 120 { (Test-Path $ready) -or $helperProcess.HasExited }
        if (-not (Test-Path $ready)) {
            throw "no set-up: $(Get-End $helperProcess)"
        }
        $set = Get-ItemProperty -Path $probeKey
        Add-Check ($set.DumpFolder -eq $dumpFolder -and $set.DumpType -eq 2) "set-up: LocalDumps\probe.exe"
        $same = @($formats | Where-Object {
            $name = "serat-extract-$_.exe"
            $copy = Join-Path $installed $name
            (Test-Path -LiteralPath $copy) -and (Get-Hash ([IO.File]::ReadAllBytes($copy))) -eq
                (Get-Hash ([IO.File]::ReadAllBytes((Join-Path $source $name))))
        })
        Add-Check ($same.Count -eq 7 -and @(Get-ChildItem -Path $installed -Filter "*.exe").Count -eq 7) "set-up: seven files under Program Files, each the bytes of its source"

        New-Item -ItemType File -Path $search | Out-Null
        $answerFile = Join-Path $installed "answer.txt"
        $null = Wait-Until 300 { Test-Path $answerFile }
        $answer = Read-Answer $answerFile
        if (-not $answer) { throw "the helper gave no answer to the search" }
        Get-Content -LiteralPath $answerFile | ForEach-Object { Write-Host "helper: $_" }
        Add-Check (@($reportFolders | Where-Object { $answer[$_].Listed -eq 1 }).Count -eq 3) "search: the three report folders were listed"
        Add-Check ($answer.ReportQueue.Holding -eq 1 -and $answer.ReportQueue.Reports -ge 1) "search: the planted report was found"
        Add-Check (-not $helperProcess.HasExited) "the helper waits for the second signal"

        New-Item -ItemType File -Path $done | Out-Null
        Add-Check ($helperProcess.WaitForExit(120000) -and $helperProcess.ExitCode -eq 0) "the helper ended cleanly on the undo signal"
        Add-Check (& $undone) "undo: the registry and Program Files are as before"
    } finally {
        New-Item -ItemType File -Path $done -Force | Out-Null
        if ($helperProcess) { $null = $helperProcess.WaitForExit(120000) }
        Remove-Item -LiteralPath $planted -Recurse -Force -ErrorAction SilentlyContinue
        if (-not (& $undone)) { Add-Result "FAIL" "clean-up: $(Get-Undo-Command $hadDumpsKey $installed)" }
    }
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
    $script:refused = @()
    foreach ($place in $places) {
        if ($place -and (Test-Path $place)) {
            $denied = @()
            Get-ChildItem -Path $place -Recurse -File -Force -ErrorAction SilentlyContinue -ErrorVariable denied |
                Where-Object { $_.LastWriteTime -ge $since }
            # Any refusal where reports are kept: what is in there is not known. Elsewhere,
            # only one of the probe's or Serat's own: other folders are refused to everyone.
            $script:refused += @($denied | ForEach-Object { "$($_.TargetObject)" } | Where-Object {
                $place -eq $dumpFolder -or $place -match "\\WER$|CrashDumps" -or $_ -match "probe|serat"
            })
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
        return Test-File-Holds $path $marker $null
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
    $ran = Invoke-Cargo @("test", "-p", "serat-extract", "--features", "windows-workers", "--lib", "--", "--ignored", "an_abort_holding_a_marker", "--nocapture")
    Remove-Item Env:\SERAT_MARKER, Env:\SERAT_CRASH_ARM
    # Windows Error Reporting may still be writing after the process has ended.
    Start-Sleep -Seconds 45
    for ($i = 0; $i -lt 180 -and (Get-Process -Name WerFault -ErrorAction SilentlyContinue); $i++) {
        Start-Sleep -Seconds 1
    }
    Write-Host "WER: waited $(45 + $i) s for reports after the $arm crash"
    $files = @(Get-Crash-Files $since $dumpFolder)
    $holding = @()
    $refused = @($script:refused)
    foreach ($file in $files) {
        $holds = Test-Holds-Marker $file.FullName $marker
        if ($null -eq $holds) { $refused += $file.FullName } elseif ($holds) { $holding += $file.FullName }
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
        Marker     = $marker
        Ran        = $ran
        Holding    = $holding
        Refused    = $refused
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

    if ($HostedHelperCheck) {
        if (-not $isElevated) { throw "-HostedHelperCheck needs an elevated shell" }
        Test-Helper-Path $dumpFolder
    } elseif ($CrashControlOnly) {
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
            # Whether LocalDumps was there before that run is not known here.
            throw ("left by an earlier run. Run, in an elevated command prompt, the command that run printed. Without it: " +
                "$(Get-Undo-Command $true $installed), then delete the key LocalDumps too if it is empty, " +
                "because on its own it may turn dumps on for every program")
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
            if (Invoke-Cargo @("test", "-p", "serat-extract", "--features", "windows-workers", "--lib", "--test", "windows", "--test", "pdf", "--no-fail-fast", "--", "--test-threads=1", "--nocapture")) {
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

            $extract = @("test", "-p", "serat-extract", "--features", "windows-workers", "--test", "windows", "--", "--ignored", "every_format_extracts_from_the_installed_folder", "--nocapture")
            $env:SERAT_WORKER_DIR = $user
            if (Invoke-Cargo $extract) { Add-Result "PASS" "seven formats, workers in a user folder" }
            else { Add-Result "FAIL" "seven formats, workers in a user folder" }

            # The machine as it is: nothing has been set yet.
            $confined = Invoke-Crash "confined" ""
            $plain = Invoke-Crash "unconfined" ""
            $answer = $null
            $wer = Join-Path ([Environment]::GetFolderPath("CommonApplicationData")) "Microsoft\Windows\WER"

            $hadDumpsKey = Test-Path $dumpsKey
            $undo = Get-Undo-Command $hadDumpsKey $installed
            Write-Host ""
            Write-Host "The next step asks for elevation and changes the machine. It undoes itself."
            Write-Host "If it cannot (power loss, restart, signing out, or an administrator ending it),"
            Write-Host "run this in an elevated command prompt:"
            Write-Host "  $undo"
            Write-Host ""
            $search = Join-Path $work "search-now"
            $done = Join-Path $work "undo-now"
            $asked = $false
            try {
                $asked = $true
                $text = Get-Helper-Script $user $dumpFolder $search $done $confined.Marker $confined.Since $plain.Since
                $elevated = Start-Helper $text (Join-Path $work "helper.ps1")
                $ready = Join-Path $installed "ready"
                $null = Wait-Until 120 { (Test-Path $ready) -or (Test-Ended $elevated) }
                if (-not (Test-Path $ready)) { throw "the elevated set-up did not happen: $(Get-End $elevated)" }
                # At once: the reports it counts are those of the crashes made so far, and
                # the dump control below crashes probe.exe again, with dumps on.
                New-Item -ItemType File -Path $search | Out-Null
                $file = Join-Path $installed "answer.txt"
                $null = Wait-Until 600 { Test-Path $file }
                $answer = Read-Answer $file
                if ($answer) {
                    foreach ($name in $answer.Keys) {
                        $f = $answer[$name]
                        Write-Host "helper: $name listed $($f.Listed), $($f.Files) new files, $($f.Holding) with the marker, $($f.Unsearched) not searched, $($f.Reports) reports of probe.exe"
                    }
                } else {
                    Write-Host "helper: no answer from the search of the report folders"
                }
                $env:SERAT_WORKER_DIR = $installed
                if (Invoke-Cargo $extract) { Add-Result "PASS" "seven formats, workers under Program Files" }
                else { Add-Result "FAIL" "seven formats, workers under Program Files" }
                Test-Dump-Control $dumpFolder
            } finally {
                foreach ($verdict in Get-Default-Verdicts $confined $plain $answer $wer) {
                    Add-Result $verdict.Verdict $verdict.What
                }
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
            if (-not $had -and -not (Invoke-Cargo @("test", "-p", "serat-extract", "--features", "windows-workers", "--lib", "--", "--ignored", "delete_the_containers"))) {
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
