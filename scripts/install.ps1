<#
.SYNOPSIS
Installs Prometheon for this user on Windows: no administrator rights, no network, no Node or pnpm.

.DESCRIPTION
A release (an unpacked folder next to this script, or a .zip given with -FromArchive) holds
flow-daemon.exe and the built web UI in ui\. They go to <Prefix>\lib\prometheon, and the
prometheon launcher to <Prefix>\bin. Running it again installs the same files over the old
ones. install.sh is the same installer for macOS and Linux.

.EXAMPLE
.\install.ps1 -FromArchive .\prometheon-windows-x64.zip
.\install.ps1 -Uninstall            # asks first; your data is kept
.\install.ps1 -Uninstall -RemoveData -Yes
#>
[CmdletBinding()]
param(
    # Install from a release archive on this computer (never downloads).
    [string]$FromArchive = "",
    # Where to install (default: $env:PROMETHEON_PREFIX or %LOCALAPPDATA%\Prometheon).
    [string]$Prefix = $(if ($env:PROMETHEON_PREFIX) { $env:PROMETHEON_PREFIX } else { Join-Path $env:LOCALAPPDATA "Prometheon" }),
    # Remove the launcher and the app; asks first. Your data is kept.
    [switch]$Uninstall,
    # With -Uninstall: also delete the data folder (prometheon uninstall --remove-data).
    [switch]$RemoveData,
    # Do not ask (needed when no console can answer).
    [switch]$Yes
)
$ErrorActionPreference = "Stop"

function Fail([string]$Message) { [Console]::Error.WriteLine("install.ps1: $Message"); exit 1 }
function Step([string]$Message) { Write-Host "==> $Message" }

$identity = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if ($identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Fail "run this as your own user, not as administrator: Prometheon installs for one user and never needs elevation."
}
if (-not [IO.Path]::IsPathRooted($Prefix)) { Fail "-Prefix must be an absolute folder, not '$Prefix'." }

$AppDir = Join-Path $Prefix "lib\prometheon"
$BinDir = Join-Path $Prefix "bin"
$Shim = Join-Path $BinDir "prometheon.cmd"
$Daemon = Join-Path $AppDir "flow-daemon.exe"

function Confirm-Removal {
    if ($Yes) { return }
    if ([Console]::IsInputRedirected) { Fail "nothing was removed: no console can confirm, so pass -Yes." }
    $answer = Read-Host "Type yes to continue"
    if ($answer -ne "yes") { Fail "cancelled; nothing was removed." }
}

function Invoke-Uninstall {
    if (-not (Test-Path -LiteralPath $Shim) -and -not (Test-Path -LiteralPath $AppDir)) {
        Write-Host "Prometheon is not installed under $Prefix; nothing to remove."
        return
    }
    Write-Host "This removes:`n  $Shim`n  $AppDir"
    if ($RemoveData) {
        Write-Host "  and your Prometheon data folder. Workspaces keep their .prometheon folders."
    } else {
        Write-Host "Your data is kept (add -RemoveData to delete it). Workspaces keep their .prometheon folders."
    }
    Confirm-Removal
    if ($RemoveData) {
        if (-not (Test-Path -LiteralPath $Daemon)) { Fail "cannot find $Daemon to remove your data; nothing was removed." }
        Step "Removing your data folder (prometheon uninstall --remove-data)"
        & $Daemon uninstall --remove-data --yes
        if ($LASTEXITCODE -ne 0) { Fail "your data folder was not removed; nothing else was removed." }
    }
    Step "Removing $Shim"
    Remove-Item -LiteralPath $Shim -Force -ErrorAction SilentlyContinue
    Step "Removing $AppDir"
    if (Test-Path -LiteralPath $AppDir) { Remove-Item -LiteralPath $AppDir -Recurse -Force }
    Write-Host "Prometheon is uninstalled."
}

function Invoke-Install {
    $stage = $null
    try {
        if ($FromArchive) {
            if (-not (Test-Path -LiteralPath $FromArchive -PathType Leaf)) {
                Fail "'$FromArchive' is not a file on this computer; this installer never downloads anything."
            }
            $stage = Join-Path ([IO.Path]::GetTempPath()) ("prometheon-install-" + [Guid]::NewGuid().ToString("N"))
            Step "Unpacking $FromArchive"
            Expand-Archive -LiteralPath $FromArchive -DestinationPath $stage -Force
            $src = $stage
        } else {
            $src = $PSScriptRoot
        }
        if (-not (Test-Path -LiteralPath (Join-Path $src "flow-daemon.exe"))) {
            Fail "no flow-daemon.exe in '$src': run this from an unpacked release, or pass -FromArchive <prometheon-*.zip>."
        }
        if (-not (Test-Path -LiteralPath (Join-Path $src "ui\index.html"))) {
            Fail "no ui\index.html in '$src': the release is incomplete."
        }

        Step "Creating $AppDir and $BinDir"
        New-Item -ItemType Directory -Force -Path $AppDir, $BinDir | Out-Null
        Step "Copying flow-daemon.exe to $AppDir"
        Copy-Item -LiteralPath (Join-Path $src "flow-daemon.exe") -Destination "$Daemon.new" -Force
        Move-Item -LiteralPath "$Daemon.new" -Destination $Daemon -Force
        Step "Copying the web UI to $AppDir\ui"
        $ui = Join-Path $AppDir "ui"
        if (Test-Path -LiteralPath "$ui.new") { Remove-Item -LiteralPath "$ui.new" -Recurse -Force }
        Copy-Item -LiteralPath (Join-Path $src "ui") -Destination "$ui.new" -Recurse -Force
        if (Test-Path -LiteralPath $ui) { Remove-Item -LiteralPath $ui -Recurse -Force }
        Move-Item -LiteralPath "$ui.new" -Destination $ui
        Step "Writing the prometheon launcher to $Shim"
        Set-Content -LiteralPath "$Shim.new" -Value "@echo off`r`n`"$Daemon`" %*" -Encoding ASCII
        Move-Item -LiteralPath "$Shim.new" -Destination $Shim -Force

        Write-Host "Prometheon is installed. Start it with: prometheon start"
        $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
        if (-not (($userPath -split ";") -contains $BinDir)) {
            Write-Host "Add $BinDir to your user Path (Settings > System > About > Advanced system settings > Environment Variables) to run prometheon from any terminal."
        }
    } finally {
        if ($stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force }
    }
}

if ($Uninstall) {
    Invoke-Uninstall
} else {
    if ($RemoveData -or $Yes) { Fail "-RemoveData and -Yes go with -Uninstall." }
    Invoke-Install
}
