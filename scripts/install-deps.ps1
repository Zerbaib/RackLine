<#
.SYNOPSIS
    Installe tout ce qu'il faut pour compiler RackLine sous Windows.

.DESCRIPTION
    Installe avec winget, en sautant ce qui est déjà présent :
      - Visual Studio Build Tools avec les outils C++ (MSVC + SDK Windows),
      - Rust via rustup, chaîne stable-msvc (version 1.89 minimum).
    Avec -Tests, ajoute MariaDB Server pour lancer les tests sur une vraie base.

.PARAMETER DryRun
    Affiche ce qui serait fait sans rien installer.

.PARAMETER SansRust
    N'installe pas et ne met pas à jour Rust.

.PARAMETER Tests
    Installe aussi MariaDB Server.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\install-deps.ps1
#>
[CmdletBinding()]
param(
    [switch]$DryRun,
    [switch]$SansRust,
    [switch]$Tests
)

$ErrorActionPreference = 'Stop'
$RustMin = [version]'1.89'

function Info([string]$Texte) { Write-Host "==> $Texte" -ForegroundColor Cyan }
function Ok([string]$Texte) { Write-Host " ok $Texte" -ForegroundColor Green }
function Erreur([string]$Texte) { Write-Host "erreur : $Texte" -ForegroundColor Red }

# Exécute une commande externe, ou l'affiche seulement avec -DryRun.
function Lancer([string]$Programme, [string[]]$Arguments) {
    if ($DryRun) {
        Write-Host "   + $Programme $($Arguments -join ' ')"
        return
    }
    & $Programme @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Programme a échoué (code $LASTEXITCODE)."
    }
}

# Installe un paquet winget en acceptant les licences (installation sans question).
function Installer-Winget([string]$Id, [string[]]$Extra = @()) {
    $arguments = @('install', '--id', $Id, '--exact', '--source', 'winget',
        '--accept-package-agreements', '--accept-source-agreements') + $Extra
    Lancer 'winget' $arguments
}

# Recharge le PATH depuis le registre (après une installation dans la même console).
function Recharger-Path {
    $machine = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    $utilisateur = [Environment]::GetEnvironmentVariable('Path', 'User')
    $env:Path = "$machine;$utilisateur;$env:USERPROFILE\.cargo\bin"
}

function Version-Rust {
    $texte = (& rustc --version) -split ' '
    return [version](($texte[1] -split '-')[0])
}

# --- Prérequis ----------------------------------------------------------------

if (-not $IsWindows -and $PSVersionTable.PSEdition -eq 'Core') {
    Erreur 'ce script est pour Windows. Sous Linux, utilisez scripts/install-deps.sh.'
    if (-not $DryRun) { exit 1 }
}

if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
    Erreur "winget est introuvable. Installez « App Installer » depuis le Microsoft Store :"
    Write-Host '       https://apps.microsoft.com/detail/9NBLGGH4NNS1'
    if (-not $DryRun) { exit 1 }
}

# --- Outils C++ (MSVC) --------------------------------------------------------

Info 'Outils de compilation C++ (Visual Studio Build Tools)'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$msvc = $null
if (Test-Path $vswhere) {
    $msvc = & $vswhere -latest -products * `
        -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
        -property installationPath
}
if ($msvc) {
    Ok "déjà présents : $msvc"
} else {
    Installer-Winget 'Microsoft.VisualStudio.2022.BuildTools' @('--override',
        '--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended')
    Ok 'Build Tools installés (outils C++ et SDK Windows)'
}

# --- MariaDB (tests) ----------------------------------------------------------

if ($Tests) {
    Info 'MariaDB Server (tests sur une vraie base)'
    if (Get-Service -Name 'MariaDB*' -ErrorAction SilentlyContinue) {
        Ok 'déjà présent'
    } else {
        Installer-Winget 'MariaDB.Server'
        Ok 'MariaDB installé'
    }
}

# --- Rust ---------------------------------------------------------------------

if (-not $SansRust) {
    Recharger-Path
    if (Get-Command rustup -ErrorAction SilentlyContinue) {
        Info 'Mise à jour de Rust (rustup, canal stable-msvc)'
        Lancer 'rustup' @('toolchain', 'install', 'stable-msvc', '--profile', 'minimal',
            '-c', 'rustfmt', '-c', 'clippy')
    } else {
        Info 'Installation de Rust avec rustup'
        Installer-Winget 'Rustlang.Rustup'
        Recharger-Path
        Lancer 'rustup' @('toolchain', 'install', 'stable-msvc', '--profile', 'minimal',
            '-c', 'rustfmt', '-c', 'clippy')
    }
    Lancer 'rustup' @('default', 'stable-msvc')

    if (-not $DryRun) {
        $version = Version-Rust
        if ($version -lt $RustMin) {
            Erreur "Rust $version est trop ancien : il faut au moins $RustMin."
            exit 1
        }
        Ok "Rust $version (minimum $RustMin)"
    }
}

# --- Fin ----------------------------------------------------------------------

Write-Host ''
Ok 'Tout est prêt. Ouvrez une nouvelle console, puis :'
Write-Host '     cargo install --path crates/tui    # TUI : rackline et rl'
