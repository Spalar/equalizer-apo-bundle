#Requires -Version 5.1
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Manifest = Get-Content (Join-Path $PSScriptRoot 'installer-manifest.json') -Raw | ConvertFrom-Json
$PayloadDir = if ($env:PayloadDir) { $env:PayloadDir } else { Join-Path $PSScriptRoot 'payload' }
$ApoPin = '7403be7427bbe1936a40dded082829b6e217fc4f5990fee5cba501f0ae055afa'
$ApoFile = Join-Path $PayloadDir $Manifest.equalizer_apo.file
$OutDir = Join-Path $Root 'dist'
$StageDir = Join-Path $OutDir 'bundle-stage'

function Fail([string]$Message) { throw $Message }
function Hash([string]$Path) {
  if (-not (Test-Path -LiteralPath $Path)) { Fail "Missing artifact $Path" }
  return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
function Invoke-Checked([string]$Label, [scriptblock]$Command) {
  & $Command
  if ($LASTEXITCODE -ne 0) { Fail "$Label failed with exit $LASTEXITCODE" }
}

Invoke-Checked 'bundle verification' { node (Join-Path $Root 'packaging\verify-bundle.mjs') }
if ($Manifest.equalizer_apo.sha256 -ne $ApoPin) { Fail 'Manifest SHA-256 pin mismatch' }
if ($Manifest.equalizer_apo.silent_arg -ne '/S') { Fail 'Manifest is missing /S' }
if (-not (Test-Path -LiteralPath $ApoFile)) { Fail "Place $($Manifest.equalizer_apo.file) in $PayloadDir" }
if ((Hash $ApoFile) -ne $ApoPin) { Fail 'Equalizer APO SHA-256 mismatch. Nothing will be bundled.' }

$Source = Join-Path $PayloadDir $Manifest.equalizer_apo.corresponding_source
if ($env:APO_SOURCE_SHA256 -notmatch '^[a-fA-F0-9]{64}$' -or (Hash $Source) -ne $env:APO_SOURCE_SHA256) {
  Fail 'Supply the reviewed Equalizer APO source archive and its approved APO_SOURCE_SHA256'
}
$Notice = Join-Path $PSScriptRoot 'THIRD_PARTY_LICENSES.md'

# Allow only Cargo's built-in crates.io source. Reject inherited replacement settings.
if ($Manifest.registry -cne 'https://index.crates.io') { Fail 'Unapproved registry' }
$CargoHome = if ($env:CARGO_HOME) { (Resolve-Path $env:CARGO_HOME).Path } else { Join-Path $HOME '.cargo' }
function Check-Config([string]$Dir) {
  foreach ($File in 'config', 'config.toml') {
    if (Test-Path -LiteralPath (Join-Path $Dir $File)) { Fail "Use a clean release environment without Cargo overrides in $Dir" }
  }
}
Check-Config $CargoHome
$env:CARGO_HOME = $CargoHome
for ($Dir = Get-Item (Join-Path $Root 'src-tauri'); $Dir; $Dir = $Dir.Parent) {
  Check-Config (Join-Path $Dir.FullName '.cargo')
}
if (Get-ChildItem Env: | Where-Object Name -Match '^CARGO_(REGISTR|SOURCE_|TARGET_DIR|BUILD_TARGET)') {
  Fail 'Remove Cargo registry, source and target overrides'
}
$env:CARGO_REGISTRIES_CRATES_IO_PROTOCOL = 'sparse'
$null = Invoke-WebRequest -Uri "$($Manifest.registry)/config.json" -UseBasicParsing -TimeoutSec 20

$Ui = Join-Path $Root 'ui'
Invoke-Checked 'locked UI install' { npm.cmd --prefix $Ui ci --ignore-scripts }
Invoke-Checked 'UI build' { npm.cmd --prefix $Ui run build }
if (-not (Test-Path (Join-Path $Ui 'dist\index.html'))) { Fail 'Missing built UI' }

New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
function Stage([string]$File, [string]$Destination, [string]$Pin) {
  $Path = Join-Path $Destination (Split-Path $File -Leaf)
  Copy-Item -LiteralPath $File -Destination $Path -Force
  if ((Hash $Path) -ne $Pin) { Fail "Digest mismatch for $Path" }
}
$HostDir = Join-Path $Root 'src-tauri'
Push-Location $HostDir
try {
  if (-not (Test-Path -LiteralPath 'Cargo.lock')) {
    Invoke-Checked 'cargo generate-lockfile' { cargo generate-lockfile }
  }
  $Metadata = cargo metadata --locked --format-version 1
  if ($LASTEXITCODE -ne 0 -or !$Metadata) { Fail 'cargo metadata failed' }
  foreach ($Package in ($Metadata | ConvertFrom-Json).packages) {
    if ($Package.source -and $Package.source -cne 'registry+https://github.com/rust-lang/crates.io-index') {
      Fail "Unapproved source for $($Package.name)"
    }
  }
  $Lock = Join-Path $HostDir 'Cargo.lock'
  $LockPin = Hash $Lock
} finally { Pop-Location }

$env:EQAPO_APO_SHA256 = $ApoPin
$env:EQAPO_APP_SHA256 = $null
$env:EQAPO_SETUP_SHA256 = $null
$env:EQAPO_HELPER_SHA256 = $null
Push-Location $Root
try {
  Invoke-Checked 'helper build' { cargo build --release --locked --bin eqapo-elevated-helper -p eqapo-win }
  $Helper = Join-Path $Root 'target\release\eqapo-elevated-helper.exe'
  $env:EQAPO_HELPER_SHA256 = Hash $Helper
  Stage $Helper $StageDir $env:EQAPO_HELPER_SHA256

  Set-Location $HostDir
  Invoke-Checked 'host build' { cargo build --release --locked --bin eqapo-modern }
  $App = Join-Path $HostDir 'target\release\eqapo-modern.exe'
  $env:EQAPO_APP_SHA256 = Hash $App
  Stage $App $StageDir $env:EQAPO_APP_SHA256

  Set-Location $Root
  Invoke-Checked 'worker build' { cargo build --release --locked --bins -p eqapo-win }
  $Setup = Join-Path $Root 'target\release\eqapo-setup.exe'
  $env:EQAPO_SETUP_SHA256 = Hash $Setup
  Stage $Setup $StageDir $env:EQAPO_SETUP_SHA256

  Set-Location $HostDir
  Invoke-Checked 'bootstrap build' { cargo build --release --locked --bins }
  $Bootstrap = Join-Path $HostDir 'target\release\eqapo-bootstrap.exe'
  $BootstrapPin = Hash $Bootstrap
  Stage $Bootstrap $StageDir $BootstrapPin
} finally { Pop-Location }

Stage $ApoFile $StageDir $ApoPin
Stage $Notice $StageDir (Hash $Notice)
Stage $Notice $OutDir (Hash $Notice)
Stage $Source $OutDir $env:APO_SOURCE_SHA256
Stage $Lock $OutDir $LockPin
$Pins = @{
  'eqapo-modern.exe' = $env:EQAPO_APP_SHA256
  'eqapo-elevated-helper.exe' = $env:EQAPO_HELPER_SHA256
  'eqapo-setup.exe' = $env:EQAPO_SETUP_SHA256
  'eqapo-bootstrap.exe' = $BootstrapPin
  'EqualizerAPO-x64-1.4.2.exe' = $ApoPin
}
foreach ($File in $Pins.Keys) {
  if ((Hash (Join-Path $StageDir $File)) -ne $Pins[$File]) { Fail "Staged pin mismatch for $File" }
}

$Makensis = Get-Command makensis -ErrorAction SilentlyContinue
if (-not $Makensis) { Fail 'NSIS makensis is required' }
Invoke-Checked 'NSIS bundle' { & makensis (Join-Path $PSScriptRoot 'bundle.nsi') }

$Bundle = Join-Path $OutDir 'EqApoModern-Setup.exe'
if (-not (Test-Path -LiteralPath $Bundle)) { Fail 'NSIS did not produce EqApoModern-Setup.exe' }
if ($env:SIGNTOOL -and $env:SIGN_CERT) {
  Invoke-Checked 'signtool' { & $env:SIGNTOOL sign /fd SHA256 /a /f $env:SIGN_CERT $Bundle }
}
Write-Host "Bundle ready: $Bundle"
Write-Host 'Release stays blocked until the disposable Windows VM checklist in README.md passes.'
