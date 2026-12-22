# Project-local publisher. PowerShell 7 or Windows PowerShell 5.1 with .NET 4.7.2+.
[CmdletBinding(DefaultParameterSetName='Publish')]
param(
 [Parameter(Mandatory,ParameterSetName='Init')][switch]$InitializeKey,
 [Parameter(Mandatory,ParameterSetName='Publish')][ValidatePattern('^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$')][string]$Version,
 [Parameter(Mandatory,ParameterSetName='Publish')][ValidateRange(1,2147483647)][int]$AndroidVersionCode,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$WindowsExe,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$AndroidApk,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$Feed
)
$ErrorActionPreference='Stop'
$keyName='PocketPCRemote.ReleaseSigning.P256.v1'
$provider=[Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider
$pubFile=Join-Path $PSScriptRoot 'public-key.hex'
if (-not [Security.Cryptography.CngKey]::Exists($keyName,$provider)) {
 if (-not $InitializeKey -or (Test-Path -LiteralPath $pubFile)) { throw 'Existing release signing key not available. Do not silently rotate the key.' }
 $kp=[Security.Cryptography.CngKeyCreationParameters]::new()
 $kp.Provider=$provider
 $kp.ExportPolicy=[Security.Cryptography.CngExportPolicies]::None
 $kp.KeyUsage=[Security.Cryptography.CngKeyUsages]::Signing
 $k=[Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::ECDsaP256,$keyName,$kp)
} else { $k=[Security.Cryptography.CngKey]::Open($keyName,$provider) }
try {
 $b=$k.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
 if ($b.Length -ne 72) { throw 'Unexpected public key format' }
 $pub='04'+[BitConverter]::ToString($b,8,64).Replace('-','').ToLowerInvariant()
 if (Test-Path -LiteralPath $pubFile) {
   if ([IO.File]::ReadAllText($pubFile).Trim() -cne $pub) { throw 'Signing identity does not match the pinned key.' }
 } elseif ($InitializeKey) { [IO.File]::WriteAllText($pubFile,$pub,[Text.Encoding]::ASCII) } else { throw 'Missing pinned key.' }
 if ($InitializeKey) { Write-Output 'Publisher identity ready; only the public key was saved in the project.'; return }
 $Feed=[IO.Path]::GetFullPath($Feed)
 if ($Feed -notmatch '^[A-Za-z]:\\' -or $Feed.StartsWith('\\')) { throw 'Use an absolute directory on a local disk.' }
 [IO.Directory]::CreateDirectory($Feed)|Out-Null
 function Blob([string]$path,[string]$ext) {
   $src=(Get-Item -LiteralPath $path)
   if ($src.PSIsContainer -or $src.Length -lt 1 -or $src.Length -gt 67108864) { throw 'Invalid release artifact size.' }
   $hash=(Get-FileHash -LiteralPath $src.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
   $dest=Join-Path $Feed ($hash+'.'+$ext)
   if (-not [IO.File]::Exists($dest)) {
     $part=Join-Path $Feed ('.publish-'+[guid]::NewGuid().ToString('N')+'.part')
     try {
       [IO.File]::Copy($src.FullName,$part,$false)
       if ((Get-FileHash -LiteralPath $part -Algorithm SHA256).Hash.ToLowerInvariant() -cne $hash) { throw 'Changed during publication.' }
       [IO.File]::Move($part,$dest)
     } finally { if ([IO.File]::Exists($part)) { [IO.File]::Delete($part) } }
   }
   if ((Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant() -cne $hash) { throw 'Existing content-addressed file is invalid.' }
   return [ordered]@{sha256=$hash;size=[long]$src.Length}
 }
 $win=Blob $WindowsExe 'exe'; $apk=Blob $AndroidApk 'apk'
 $m=[ordered]@{schema=1;product='pocket-pc-remote';version=$Version;version_code=$AndroidVersionCode;windows=$win;android=$apk}
 $payload=[Text.Encoding]::UTF8.GetBytes(($m|ConvertTo-Json -Depth 4 -Compress))
 $s=[Security.Cryptography.ECDsaCng]::new($k)
 try {
   $sig=$s.SignData($payload,[Security.Cryptography.HashAlgorithmName]::SHA256)
   if ($sig.Length -ne 64) { throw 'Unexpected signature size.' }
   $envDoc=[ordered]@{payload=[Convert]::ToBase64String($payload);signature=[Convert]::ToBase64String($sig)}
   $tmp=Join-Path $Feed ('.publish-'+[guid]::NewGuid().ToString('N')+'.json')
   $latest=Join-Path $Feed 'latest.json'
   try {
    [IO.File]::WriteAllText($tmp,($envDoc|ConvertTo-Json -Compress),[Text.UTF8Encoding]::new($false))
    if ([IO.File]::Exists($latest)) { [IO.File]::Replace($tmp,$latest,($latest+'.previous'),$true) } else { [IO.File]::Move($tmp,$latest) }
   } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
   Write-Output ("Published version {0}, Android code {1}. Feed: {2}" -f $Version,$AndroidVersionCode,$Feed)
 } finally { $s.Dispose() }
} finally { $k.Dispose() }
