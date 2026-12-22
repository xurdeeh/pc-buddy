# Builds only; does not sign, publish, install, or start the application.
# Local (default): no public update channel. Official/Fork are explicit choices.
[CmdletBinding()]param(
 [switch]$Offline,[switch]$SkipTests,[string]$TargetDir,
 [ValidateSet('Local','Official','Fork')][string]$Mode='Local',
 [string]$UpdateBase,
 [switch]$GnuSelfContained,[switch]$AllowUnpinnedToolchain
)
$ErrorActionPreference='Stop'
$root=(Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
if(-not $TargetDir){$TargetDir=Join-Path $root 'target-public'}
$TargetDir=[IO.Path]::GetFullPath($TargetDir)
$official='https://github.com/xurdeeh/pc-buddy/releases/latest/download/'
$officialKeyHash='1CB99C9C6A76C6F1AE2C1FAE27E3332070B57DD4A1126B526150FADEC7859793'
$pubKey=([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'public-key.hex'))).Trim().ToLowerInvariant()
if($pubKey -notmatch '^04[0-9a-f]{128}$'){throw 'Invalid public P-256 key.'}
$sha=[Security.Cryptography.SHA256]::Create()
try{$keyHash=([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::ASCII.GetBytes($pubKey)))).Replace('-','')}finally{$sha.Dispose()}
if(-not $UpdateBase){$UpdateBase=$env:PCBUDDY_UPDATE_BASE}
switch($Mode){
 'Local' {
   if($UpdateBase -and $UpdateBase -ne 'disabled'){throw 'Local mode disables public updates. Select Official or Fork explicitly.'}
   $base='disabled'
 }
 'Official' {
   if($UpdateBase -and $UpdateBase -ne $official){throw 'Official mode requires the official release channel.'}
   if($keyHash -ne $officialKeyHash){throw 'Official mode requires the existing official public key.'}
   $base=$official
 }
 'Fork' {
   if(-not $UpdateBase -or $UpdateBase -eq $official -or $UpdateBase -notmatch '^https://[A-Za-z0-9.-]+/[A-Za-z0-9_/.\-]*/$'){throw 'Fork mode requires a distinct fixed HTTPS directory URL ending with a slash.'}
   if($keyHash -eq $officialKeyHash){throw 'Fork mode requires a separate public verification key; do not reuse the official publisher trust.'}
   $base=$UpdateBase
 }
}
$names='CARGO_ENCODED_RUSTFLAGS','CARGO_TARGET_DIR','PCBUDDY_UPDATE_BASE','PCBUDDY_UPDATE_PUBLIC_KEY'
$saved=@{};foreach($n in $names){$saved[$n]=[Environment]::GetEnvironmentVariable($n,'Process')}
Push-Location -LiteralPath $root
try {
$rustVersion=(& rustc --version)
if($LASTEXITCODE){throw 'Rust compiler is unavailable.'}
if($rustVersion -notmatch '^rustc 1\.100\.1\b'){
 if($Mode -ne 'Local' -or -not $AllowUnpinnedToolchain){throw "Release toolchain is Rust 1.100.1 (found $rustVersion). Install the pinned toolchain or explicitly opt into an unpinned local test build."}
 Write-Warning "Unpinned local test toolchain: $rustVersion"
}
 $env:PCBUDDY_UPDATE_BASE=$base
 $env:PCBUDDY_UPDATE_PUBLIC_KEY=$pubKey
 $env:CARGO_TARGET_DIR=$TargetDir
 $flags=@()
 if($env:CARGO_ENCODED_RUSTFLAGS){$flags=@($env:CARGO_ENCODED_RUSTFLAGS.Split([char]31))}
 elseif($env:RUSTFLAGS){$flags=@($env:RUSTFLAGS -split '\s+' | Where-Object {$_})}
 if($GnuSelfContained){
  $hostLine=(& rustc -vV | Where-Object {$_ -like 'host:*'})
  $target=if($env:CARGO_BUILD_TARGET){$env:CARGO_BUILD_TARGET}else{($hostLine -replace '^host:\s*','')}
  if($target -notmatch 'windows-gnu$'){throw '-GnuSelfContained requires a Windows GNU target.'}
  if(($flags -join ' ') -match 'link-self-contained'){throw 'Specify GNU self-contained linking once, not both in RUSTFLAGS and -GnuSelfContained.'}
  $flags+=@('-C','link-self-contained=yes')
 }
 # Rust uses last matching prefix. Narrow mappings must be after broad ones.
 $maps=@(
  ,@($env:USERPROFILE,'/build/home')
  ,@($root,'/build/pc-buddy')
  ,@($(if($env:RUSTUP_HOME){$env:RUSTUP_HOME}else{Join-Path $env:USERPROFILE '.rustup'}),'/build/rustup')
  ,@($(if($env:CARGO_HOME){$env:CARGO_HOME}else{Join-Path $env:USERPROFILE '.cargo'}),'/build/cargo')
  ,@($TargetDir,'/build/target')
 )
 foreach($m in $maps){if($m[0]){foreach($p in @([string]$m[0],([string]$m[0]).Replace('\','/'))|Select-Object -Unique){$flags+=('--remap-path-prefix='+$p+'='+$m[1])}}}
 $env:CARGO_ENCODED_RUSTFLAGS=$flags -join [char]31
 $common=@('--release','--locked');if($Offline){$common+='--offline'}
 if(-not $SkipTests){& cargo test @common; if($LASTEXITCODE){throw 'Cargo release tests failed.'}}
 & cargo build @common --bins; if($LASTEXITCODE){throw 'Cargo release build failed.'}
 foreach($n in 'pocket-pc-remote.exe','PocketPCRemoteUpdate.exe'){
  $p=Join-Path (Join-Path $TargetDir 'release') $n
  $bytes=[IO.File]::ReadAllBytes($p);$ascii=[Text.Encoding]::ASCII.GetString($bytes)
  if($Mode -ne 'Local' -and -not $ascii.Contains($base)){throw "Selected channel not embedded in $n"}
  if($Mode -eq 'Local' -and $ascii.Contains($official)){throw "Official channel unexpectedly embedded in local $n"}
  $utf16=[Text.Encoding]::Unicode.GetString($bytes)
  $forbidden=@($root,$env:USERPROFILE,$env:CARGO_HOME,$env:RUSTUP_HOME)|Where-Object {$_}
  foreach($v in $forbidden){foreach($path in @($v,$v.Replace('\','/'))){
   if($ascii.IndexOf($path,[StringComparison]::OrdinalIgnoreCase) -ge 0 -or $utf16.IndexOf($path,[StringComparison]::OrdinalIgnoreCase) -ge 0){throw "Local developer path in $n"}
  }}
  Get-FileHash -LiteralPath $p -Algorithm SHA256
 }
}finally{
 Pop-Location
 foreach($n in $names){[Environment]::SetEnvironmentVariable($n,$saved[$n],'Process')}
}
