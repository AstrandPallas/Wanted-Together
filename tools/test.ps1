<#
.SYNOPSIS
The test to run after every update: builds, tests and lints the workspace,
builds the release, checks the log checker, and (with switches) installs the
mod, checks a game log, or starts the bot for a run in the game.

.DESCRIPTION
Runs every step in turn and prints a PASS/FAIL table at the end. Only a
failed build stops it early. Exit code 0 when every step passed, 1 otherwise.

Steps:
  build         cargo build --workspace
  test          cargo test --workspace
  clippy        cargo clippy --workspace --all-targets: any warning in mods\
                or crates\ fails (vendor\ is not ours)
  release       cargo build --release -p gta6coop -p coop-bot
  check_log     python tools\check_log.py --selftest
  install       (-Install) copies the release into VODKA and Larp
  log           (-Log PATH or -LatestLog) checks a game log, and shows the
                last crash from the crash log if it came after the log began
  bot           (-Bot) starts coop-bot hosting with a crowd, in a new window

.EXAMPLE
tools\test.ps1
tools\test.ps1 -Install
tools\test.ps1 -LatestLog
tools\test.ps1 -Log "E:\Gta6lol\New folder\VODKA\mods\gta6coop\logs\coop-20261217-142648.log"
tools\test.ps1 -Install -Bot
#>
param(
    # Copy the release build into the game folders.
    [switch]$Install,
    # The VODKA mods folder (gta6coop.asi goes here; with VISE, in plugins beside it).
    [string]$VodkaMods = "E:\Gta6lol\New folder\VODKA\mods",
    # The Larp mods folder (gta6coop.dll goes here, if the folder exists).
    [string]$LarpMods = "E:\Gta6lol\Larp\mods",
    # Check this game log.
    [string]$Log = "",
    # Check the newest coop-*.log in the mod's logs folder.
    [switch]$LatestLog,
    # The game's crash log.
    [string]$CrashLog = "E:\Gta6lol\VODKA\data\7952987A\crashes.log",
    # Start coop-bot hosting with a crowd, for a run in the game.
    [switch]$Bot,
    # How big the bot's crowd is.
    [int]$Crowd = 12
)

$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# With VISE installed beside vodka.exe, the mod lives in VISE's plugins
# folder and keeps its settings and logs in a gta6coop folder beside
# ViceHook.dll, which is then beside vodka.exe too.
$vodkaRoot = Split-Path -Parent $VodkaMods
$vodkaVise = Join-Path $vodkaRoot "vise_core.dll"
$dataDir = if (Test-Path $vodkaVise) { Join-Path $vodkaRoot "gta6coop" } else { Join-Path $VodkaMods "gta6coop" }

$results = New-Object System.Collections.Generic.List[object]
function Add-Result([string]$Step, [string]$Result, [string]$Note) {
    $results.Add([pscustomobject]@{ Step = $Step; Result = $Result; Note = $Note })
    $color = "Green"
    if ($Result -eq "FAIL") { $color = "Red" } elseif ($Result -ne "PASS") { $color = "Yellow" }
    Write-Host ("[{0}] {1} {2}" -f $Result, $Step, $Note) -ForegroundColor $color
}

function Write-Table {
    Write-Host ""
    Write-Host "==================== results ====================" -ForegroundColor Cyan
    $results | Format-Table -AutoSize -Wrap | Out-String -Width 200 | Write-Host
    $failed = @($results | Where-Object { $_.Result -eq "FAIL" })
    if ($failed.Count -gt 0) {
        Write-Host ("FAIL: {0} of {1} steps failed" -f $failed.Count, $results.Count) -ForegroundColor Red
    } else {
        Write-Host ("PASS: all {0} steps" -f $results.Count) -ForegroundColor Green
    }
    return $failed.Count
}

# Runs a command, shows its output as it comes, and gives its exit code and
# the lines it wrote (stderr included).
function Invoke-Step([string]$Exe, [string[]]$Arguments) {
    Write-Host ""
    Write-Host ("> {0} {1}" -f $Exe, ($Arguments -join " ")) -ForegroundColor Cyan
    $lines = New-Object System.Collections.Generic.List[string]
    # cmd /c merges stderr into stdout without PowerShell 5.1 turning each
    # stderr line into an error record.
    $quoted = ($Arguments | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join " "
    & cmd.exe /c "$Exe $quoted 2>&1" | ForEach-Object {
        $lines.Add([string]$_)
        Write-Host $_
    }
    return [pscustomobject]@{ Code = $LASTEXITCODE; Lines = $lines }
}

function Test-GameRunning {
    # The game, not its launcher: a launcher left open holds none of the mod's files.
    $names = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { ($_.ProcessName -like "vodka*" -or $_.ProcessName -like "larp*") -and $_.ProcessName -notlike "*launcher*" } | ForEach-Object { $_.ProcessName })
    return $names
}

# ---------------------------------------------------------------- build

$r = Invoke-Step "cargo" @("build", "--workspace")
if ($r.Code -ne 0) {
    Add-Result "build" "FAIL" "cargo build --workspace failed: nothing else can run"
    $null = Write-Table
    exit 1
}
Add-Result "build" "PASS" ""

# ---------------------------------------------------------------- test

# --no-fail-fast: every crate's tests run, even after one fails.
$r = Invoke-Step "cargo" @("test", "--workspace", "--no-fail-fast")
$passed = 0
$failedTests = 0
foreach ($l in $r.Lines) {
    if ($l -match "test result: \w+\. (\d+) passed; (\d+) failed") {
        $passed += [int]$Matches[1]
        $failedTests += [int]$Matches[2]
    }
}
if ($r.Code -eq 0) {
    Add-Result "test" "PASS" "$passed passed"
} else {
    # The link tests time real sockets; with the game running on this PC one
    # can miss its window. The names that failed, then one more full run.
    $names = @($r.Lines | Where-Object { $_ -match "^test (\S+) \.\.\. FAILED" } | ForEach-Object { $Matches[1] })
    Write-Host "test: $failedTests failed ($($names -join ', ')): running the tests once more" -ForegroundColor Yellow
    $again = Invoke-Step "cargo" @("test", "--workspace", "--no-fail-fast")
    if ($again.Code -eq 0) {
        Add-Result "test" "WARN" "passed on a second run; flaky the first time: $($names -join ', ')"
    } else {
        Add-Result "test" "FAIL" "$passed passed, $failedTests failed twice (or a test did not build): $($names -join ', ')"
    }
}

# ---------------------------------------------------------------- clippy

$r = Invoke-Step "cargo" @("clippy", "--workspace", "--all-targets")
$ours = New-Object System.Collections.Generic.List[string]
$theirs = 0
$current = $null
foreach ($l in $r.Lines) {
    if ($l -match "^(warning|error)(\[\w+\])?: (.*)$") {
        $current = $l
        continue
    }
    if ($current -and $l -match "^\s*-->\s*(\S+?):\d+") {
        $file = $Matches[1] -replace "/", "\"
        if ($file -match "^(mods|crates)\\") {
            $ours.Add("$file : $current")
        } else {
            $theirs += 1
        }
        $current = $null
    }
}
if ($r.Code -ne 0) {
    Add-Result "clippy" "FAIL" "clippy failed to run or found errors ($($ours.Count) in mods\ or crates\)"
} elseif ($ours.Count -gt 0) {
    Add-Result "clippy" "FAIL" "$($ours.Count) warning(s) in mods\ or crates\"
    $ours | Select-Object -Unique | ForEach-Object { Write-Host "    $_" -ForegroundColor Red }
} else {
    $note = ""
    if ($theirs -gt 0) { $note = "($theirs in vendor\, ignored)" }
    Add-Result "clippy" "PASS" $note
}

# ---------------------------------------------------------------- release

$r = Invoke-Step "cargo" @("build", "--release", "-p", "gta6coop", "-p", "coop-bot")
$releaseOk = $r.Code -eq 0
if ($releaseOk) {
    Add-Result "release" "PASS" "target\release\gta6coop.dll, coop-bot.exe"
} else {
    Add-Result "release" "FAIL" "cargo build --release failed"
}

# ---------------------------------------------------------------- check_log

$r = Invoke-Step "python" @("tools\check_log.py", "--selftest")
if ($r.Code -eq 0) { Add-Result "check_log" "PASS" "self-test" } else { Add-Result "check_log" "FAIL" "self-test failed" }

# ---------------------------------------------------------------- install

if ($Install) {
    $running = Test-GameRunning
    if (-not $releaseOk) {
        Add-Result "install" "FAIL" "no release build to install"
    } elseif ($running.Count -gt 0) {
        Add-Result "install" "FAIL" ("the game is running ({0}): close it first, its files are in use" -f (($running | Select-Object -Unique) -join ", "))
    } else {
        $dll = Join-Path $root "target\release\gta6coop.dll"
        $pdb = Join-Path $root "target\release\gta6coop.pdb"
        $notes = New-Object System.Collections.Generic.List[string]
        $ok = $true
        try {
            if (-not (Test-Path $VodkaMods)) { throw "no VODKA mods folder at $VodkaMods (-VodkaMods)" }
            # With VISE, plugins go in its plugins folder, on its ViceHook.
            $into = if (Test-Path $vodkaVise) { Join-Path $vodkaRoot "plugins" } else { $VodkaMods }
            $asi = Join-Path $into "gta6coop.asi"
            if (Test-Path $asi) { Copy-Item $asi "$asi.bak" -Force -ErrorAction Stop }
            Copy-Item $dll $asi -Force -ErrorAction Stop
            if (Test-Path $pdb) { Copy-Item $pdb (Join-Path $into "gta6coop.pdb") -Force -ErrorAction Stop }
            if ((Test-Path $vodkaVise) -and (Test-Path (Join-Path $VodkaMods "ViceHook.dll"))) {
                $notes.Add("WARNING: mods\ViceHook.dll is back beside VISE; move it to mods_disabled_external")
            }
            $notes.Add("VODKA: $asi (old one in gta6coop.asi.bak)")
        } catch {
            $ok = $false
            $notes.Add("VODKA: $_")
        }
        if (Test-Path $LarpMods) {
            try {
                Copy-Item $dll (Join-Path $LarpMods "gta6coop.dll") -Force -ErrorAction Stop
                if (Test-Path $pdb) { Copy-Item $pdb (Join-Path $LarpMods "gta6coop.pdb") -Force -ErrorAction Stop }
                $notes.Add("Larp: $LarpMods\gta6coop.dll")
            } catch {
                $ok = $false
                $notes.Add("Larp: $_")
            }
        } else {
            $notes.Add("Larp: no folder at $LarpMods, skipped")
        }
        if ($ok) { Add-Result "install" "PASS" ($notes -join "; ") } else { Add-Result "install" "FAIL" ($notes -join "; ") }
    }
}

# ---------------------------------------------------------------- log

if ($LatestLog -and -not $Log) {
    $logs = Join-Path $dataDir "logs"
    $newest = Get-ChildItem -Path $logs -Filter "coop-*.log" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($newest) {
        $Log = $newest.FullName
    } else {
        Add-Result "log" "FAIL" "no coop-*.log in $logs"
    }
}
if ($Log) {
    if (-not (Test-Path $Log)) {
        Add-Result "log" "FAIL" "no log at $Log"
    } else {
        $r = Invoke-Step "python" @("tools\check_log.py", $Log)
        $verdict = ($r.Lines | Where-Object { $_ -match "^RESULT: " } | Select-Object -Last 1)
        if ($r.Code -eq 0) { Add-Result "log" "PASS" "$verdict ($Log)" } else { Add-Result "log" "FAIL" "$verdict ($Log)" }

        # The newest crash, if it came after the log began.
        $first = Get-Content -Path $Log -TotalCount 1
        $logStart = $null
        if ($first -match "^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)") {
            $logStart = [datetime]::ParseExact($Matches[1], "yyyy-MM-ddTHH:mm:ss", [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AssumeUniversal -bor [Globalization.DateTimeStyles]::AdjustToUniversal)
        }
        if (Test-Path $CrashLog) {
            $entries = ((Get-Content -Path $CrashLog -Raw) -split "(\r?\n){2,}") | Where-Object { $_ -match "unix time (\d+)" }
            $last = $entries | Select-Object -Last 1
            if ($last -and $last -match "unix time (\d+)") {
                $crashAt = ([datetime]"1970-01-01T00:00:00Z").ToUniversalTime().AddSeconds([double]$Matches[1])
                if ($logStart -and $crashAt -ge $logStart) {
                    Write-Host ""
                    Write-Host ("The game crashed at {0:u} (after this log began):" -f $crashAt) -ForegroundColor Red
                    Write-Host $last.Trim()
                    Add-Result "crash" "FAIL" ("crash at {0:u} in {1}" -f $crashAt, $CrashLog)
                } else {
                    Add-Result "crash" "PASS" ("no crash since the log began (last one {0:u})" -f $crashAt)
                }
            } else {
                Add-Result "crash" "PASS" "the crash log has no entries"
            }
        } else {
            Add-Result "crash" "PASS" "no crash log at $CrashLog"
        }
    }
}

# ---------------------------------------------------------------- bot

if ($Bot) {
    $exe = Join-Path $root "target\release\coop-bot.exe"
    if (-not (Test-Path $exe)) {
        Add-Result "bot" "FAIL" "no $exe (the release build failed?)"
    } else {
        $botLogs = Join-Path $root "bot-logs"
        Start-Process -FilePath $exe -ArgumentList @("host", "--crowd", "$Crowd", "--log", "`"$botLogs`"") -WorkingDirectory $root
        Add-Result "bot" "STARTED" "coop-bot host --crowd $Crowd in a new window (log in bot-logs)"
        Write-Host ""
        Write-Host "In the game:" -ForegroundColor Cyan
        Write-Host "  1. Load your save and stand somewhere with people and traffic about."
        Write-Host "  2. Open the phone and the Co-op app on it (with VISE; F1 without it), choose Join an address... and type 127.0.0.1."
        Write-Host "     Backspace at the top of the app goes back to the phone's home screen; putting the phone away closes the app."
        Write-Host "  3. Get in a car once and out again: the bot uses its model for the crowd's cars."
        Write-Host "  4. Watch the street: $Crowd copies (cars with drivers and people walking) 30-80 m round you, and none of your own."
        Write-Host "  5. Shoot one of the walking copies: the bot's window prints IMPACT, and it falls dead."
        Write-Host "  6. In the bot window type tour for every feature in turn (crowd steps included), or crowd kill / crowd cops."
        Write-Host "  7. Drive fast for a minute: the crowd should keep up (it moves to you past 150 m) and your street stay hidden."
        Write-Host "  8. Press Home when something looks wrong. Then leave the session from the menu, and close the game."
        Write-Host "  9. Run: tools\test.ps1 -LatestLog   (and send the log and the bot's log from bot-logs)"
    }
}

$failedCount = Write-Table
if ($failedCount -gt 0) { exit 1 }
exit 0
