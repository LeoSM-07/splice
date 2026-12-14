# Splice Windows update helper (written to %LOCALAPPDATA%\Splice\Updates\helper by update.rs and
# started detached by powershell.exe once a downloaded update is verified and staged).
#
# Waits for the running Splice process to exit, replaces the files in the install folder with
# the staged ones (backing up overwritten files first and rolling back on any failure), then
# relaunches splice.exe. Must stay compatible with Windows PowerShell 5.1.
param(
    [Parameter(Mandatory = $true)][int]$ProcessId,
    [Parameter(Mandatory = $true)][string]$InstallDir,
    [Parameter(Mandatory = $true)][string]$StagedDir,
    [Parameter(Mandatory = $true)][string]$ExeName,
    [Parameter(Mandatory = $true)][string]$LogPath
)

$ErrorActionPreference = "Stop"

function Write-Log([string]$Message) {
    try {
        Add-Content -LiteralPath $LogPath -Value ("{0} {1}" -f (Get-Date).ToString("o"), $Message)
    } catch {
    }
}

try {
    Write-Log "waiting for process $ProcessId"
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline) {
        $proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
        if (-not $proc) { break }
        try {
            if ($proc.HasExited) { break }
        } catch {
        }
        Start-Sleep -Milliseconds 200
    }
    if (Get-Process -Id $ProcessId -ErrorAction SilentlyContinue) {
        Write-Log "process $ProcessId did not exit; leaving the install untouched"
        exit 2
    }

    # Give Windows a moment to release the executable and DLL handles.
    Start-Sleep -Milliseconds 500

    if (-not (Test-Path -LiteralPath $InstallDir)) {
        New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    }
    if (-not (Test-Path -LiteralPath $StagedDir)) {
        Write-Log "staged folder $StagedDir is missing"
        exit 3
    }

    $stagedRoot = (Resolve-Path -LiteralPath $StagedDir).Path.TrimEnd('\', '/')
    $backup = Join-Path $InstallDir (".splice-update-backup-" + $ProcessId)
    if (Test-Path -LiteralPath $backup) {
        Remove-Item -LiteralPath $backup -Recurse -Force
    }
    New-Item -ItemType Directory -Path $backup -Force | Out-Null

    $installed = New-Object 'System.Collections.Generic.List[string]'
    $replaced = New-Object 'System.Collections.Generic.List[string]'
    $ok = $false

    try {
        $files = Get-ChildItem -LiteralPath $StagedDir -Recurse -File -Force
        foreach ($file in $files) {
            $rel = $file.FullName.Substring($stagedRoot.Length).TrimStart('\', '/')
            if ([string]::IsNullOrEmpty($rel)) { continue }
            $dest = Join-Path $InstallDir $rel
            $destParent = Split-Path -Parent $dest
            if (-not (Test-Path -LiteralPath $destParent)) {
                New-Item -ItemType Directory -Path $destParent -Force | Out-Null
            }
            if (Test-Path -LiteralPath $dest) {
                $bak = Join-Path $backup $rel
                $bakParent = Split-Path -Parent $bak
                if (-not (Test-Path -LiteralPath $bakParent)) {
                    New-Item -ItemType Directory -Path $bakParent -Force | Out-Null
                }
                Copy-Item -LiteralPath $dest -Destination $bak -Force
                $replaced.Add($rel)
            }
            $attempt = 0
            while ($true) {
                try {
                    Copy-Item -LiteralPath $file.FullName -Destination $dest -Force -ErrorAction Stop
                    break
                } catch {
                    $attempt += 1
                    if ($attempt -ge 20) { throw }
                    Start-Sleep -Milliseconds 250
                }
            }
            $installed.Add($rel)
        }
        $ok = $true
    } catch {
        Write-Log ("replace failed: " + $_.Exception.Message)
        # Roll back: remove new files and restore every file we backed up.
        foreach ($rel in $installed) {
            try { Remove-Item -LiteralPath (Join-Path $InstallDir $rel) -Force -ErrorAction SilentlyContinue } catch {}
        }
        foreach ($rel in $replaced) {
            try {
                $bak = Join-Path $backup $rel
                if (Test-Path -LiteralPath $bak) {
                    Copy-Item -LiteralPath $bak -Destination (Join-Path $InstallDir $rel) -Force
                }
            } catch {
            }
        }
    }

    if (-not $ok) {
        Write-Log "update failed; old files restored"
        exit 1
    }

    Remove-Item -LiteralPath $backup -Recurse -Force -ErrorAction SilentlyContinue
    $exe = Join-Path $InstallDir $ExeName
    Start-Process -FilePath $exe -WorkingDirectory $InstallDir
    Write-Log "updated and relaunched $exe"
    # Remove the staged files (and their cache folder) after the new copy is safely in place.
    Remove-Item -LiteralPath $StagedDir -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath (Split-Path -Parent $StagedDir) -Recurse -Force -ErrorAction SilentlyContinue
} catch {
    Write-Log ("fatal: " + $_.Exception.Message)
    exit 1
}
