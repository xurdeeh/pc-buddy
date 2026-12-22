# Run on Windows with Rust (MSVC + SDK, or MinGW with windres) and Cargo.
# Builds only; does not sign, publish, install, or start the application.
[CmdletBinding()]param([switch]$Offline,[switch]$SkipTests,[string]$TargetDir)
$ErrorActionPreference='Stop'
$root=(Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
if(-not $TargetDir){$TargetDir=Join-Path $root 'target-public'}
$TargetDir=[IO.Path]::GetFullPath($TargetDir)
$names='CARGO_ENCODED_RUSTFLAGS','CARGO_TARGET_DIR','PCBUDDY_UPDATE_BASE'
$saved=@{};foreach($n in $names){$saved[$n]=[Environment]::GetEnvironmentVariable($n,'Process')}
Push-Location -LiteralPath $root
try {
 $env:PCBUDDY_UPDATE_BASE='https://github.com/xurdeeh/pc-buddy/releases/latest/download/'
 $env:CARGO_TARGET_DIR=$TargetDir
 $flags=@()
 if($env:CARGO_ENCODED_RUSTFLAGS){$flags=@($env:CARGO_ENCODED_RUSTFLAGS.Split([char]31))}
 elseif($env:RUSTFLAGS){$flags=@($env:RUSTFLAGS -split '\s+' | Where-Object {$_})}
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
  if(-not $ascii.Contains($env:PCBUDDY_UPDATE_BASE)){throw "Official channel not embedded in $n"}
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