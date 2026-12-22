# Project-local publisher. PowerShell 7 or Windows PowerShell 5.1 with .NET 4.7.2+.
[CmdletBinding(DefaultParameterSetName='Publish')]
param(
 [Parameter(Mandatory,ParameterSetName='Init')][switch]$InitializeKey,
 [Parameter(Mandatory,ParameterSetName='Publish')][ValidatePattern('^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$')][string]$Version,
 [Parameter(Mandatory,ParameterSetName='Publish')][ValidateRange(1,2147483647)][int]$AndroidVersionCode,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$WindowsExe,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$AndroidApk,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$Feed,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$Setup,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$Updater,
 [Parameter(ParameterSetName='Publish')][string]$Sensor,
 [Parameter(Mandatory,ParameterSetName='Publish')][string]$AndroidBuildTools,
 [Parameter(ParameterSetName='Publish')][string]$PreviousFeed,
 [Parameter(ParameterSetName='Publish')][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$FirstAndroidSigner,
 [Parameter(ParameterSetName='Publish')][version]$MinimumHelperVersion='1.2.3',
 [Parameter(ParameterSetName='Publish')][switch]$RequireFullInstaller,
 [Parameter(ParameterSetName='Publish')][switch]$FirstRelease,
 [Parameter(ParameterSetName='Publish')][ValidatePattern('^[0-9a-f]{64}$')][string]$AndroidReinstallSigner,
 [Parameter(ParameterSetName='Publish')][switch]$ValidateOnly,
 [Parameter(Mandatory,ParameterSetName='Verify')][string]$VerifyIndex,
 [Parameter(Mandatory,ParameterSetName='Verify')][string]$VerifyFile,
 [Parameter(Mandatory,ParameterSetName='Verify')][ValidateSet('setup','windows','updater','android','sensor')][string]$Role
)
$ErrorActionPreference='Stop'

function VerifiedPayload([string]$file){
 $fi=Get-Item -LiteralPath $file;if($fi.Length -lt 1 -or $fi.Length -gt 16384){throw 'Invalid signed document size'}
 $envDoc=[IO.File]::ReadAllText($fi.FullName)|ConvertFrom-Json
 $point=[IO.File]::ReadAllText((Join-Path $PSScriptRoot 'public-key.hex')).Trim()
 if($point -cnotmatch '^04[0-9a-f]{128}$'){throw 'Invalid trusted public key'}
 # BCRYPT_ECCPUBLIC_BLOB for a P-256 verification-only key, never the named publisher key.
 $buf=[byte[]]::new(72);[Array]::Copy([Text.Encoding]::ASCII.GetBytes('ECS1'),$buf,4);$buf[4]=32
 for($i=0;$i -lt 64;$i++){$buf[8+$i]=[Convert]::ToByte($point.Substring(2+2*$i,2),16)}
 $p=[Convert]::FromBase64String($envDoc.payload);$sig=[Convert]::FromBase64String($envDoc.signature)
 $public=[Security.Cryptography.CngKey]::Import($buf,[Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
 try{$verify=[Security.Cryptography.ECDsaCng]::new($public);try{if($sig.Length -ne 64 -or !$verify.VerifyData($p,$sig,[Security.Cryptography.HashAlgorithmName]::SHA256)){throw 'Signature verification failed'}}finally{$verify.Dispose()}}finally{$public.Dispose()}
 return ([Text.Encoding]::UTF8.GetString($p)|ConvertFrom-Json)
}
function Ident([string]$path){
 $f=Get-Item -LiteralPath $path;if($f.PSIsContainer -or ($f.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $f.Length -lt 1 -or $f.Length -gt 67108864){throw 'Invalid release artifact'}
 return [ordered]@{sha256=(Get-FileHash -LiteralPath $f.FullName -Algorithm SHA256).Hash.ToLowerInvariant();size=[long]$f.Length}
}
if($PSCmdlet.ParameterSetName -eq 'Verify'){
 $index=VerifiedPayload $VerifyIndex;if($index.schema -ne 1 -or $index.product -cne 'pc-buddy-distribution'){throw 'Wrong document/product'}
 $match=@($index.files|Where-Object {$_.role -ceq $Role});$id=Ident $VerifyFile
 if($match.Count -ne 1 -or $match[0].sha256 -cne $id.sha256 -or $match[0].size -ne $id.size){throw 'Artifact does not match signed inventory'}
 Write-Output ("Verified "+$Role+" "+$index.version);return
}
function PEVersion([string]$path){$v=[Diagnostics.FileVersionInfo]::GetVersionInfo((Resolve-Path -LiteralPath $path).Path);return ('{0}.{1}.{2}' -f $v.FileMajorPart,$v.FileMinorPart,$v.FileBuildPart)}
function ApkInfo([string]$path){
 $aapt=Join-Path $AndroidBuildTools 'aapt.exe';$signer=Join-Path $AndroidBuildTools 'apksigner.bat'
 $a=@(& $aapt dump badging $path);if($LASTEXITCODE -ne 0){throw 'Cannot inspect Android package'}
 $line=@($a|Where-Object {$_ -match '^package: '});if($line.Count -ne 1 -or $line[0] -notmatch "^package: name='([^']+)' versionCode='([0-9]+)' versionName='([^']+)'"){throw 'Missing Android package identity'}
 $pkg=$Matches[1];$code=[long]$Matches[2];$name=$Matches[3];$report=@(& $signer verify --verbose --print-certs $path)
 if($LASTEXITCODE -ne 0){throw 'APK signing verification failed'}
 $prints=@($report|Where-Object {$_ -match '^Signer #[0-9]+ certificate SHA-256 digest: ([0-9A-Fa-f]{64})$'}|ForEach-Object {$Matches[1].ToLowerInvariant()})
 if($prints.Count -ne 1){throw 'Require exactly one verified APK certificate'}
 return @{package=$pkg;code=$code;version=$name;certificate=$prints[0]}
}
function AssertPreviousApk($old,$previous,$current,[string]$version,[long]$code,[string]$reinstallSigner){
 if($old.version -cne $previous.version -or [long]$old.version_code -ne [long]$previous.code -or $previous.package -cne $current.package){throw 'Prior APK identity/version differs from authenticated baseline or requested signer'}
 if([version]$version -le [version]$previous.version -or $code -le [long]$previous.code){throw 'New version must exceed actual prior APK'}
 if($reinstallSigner){
  # One explicit recovery release only, following the loss of the original Android key.
  # This is NOT a compatible in-place Android update. Both certificates must match the reviewed identities.
  if($previous.package -cne 'ru.pocketpc.remote' -or $previous.version -cne '1.2.4' -or $previous.code -ne 7 -or $version -cne '1.2.5' -or $code -ne 8 -or $previous.certificate -cne '2bb42abcff90e1ca5601ac744732ef6225158929187988540618e5e5a1b4fc74' -or $reinstallSigner -cnotmatch '^[0-9a-f]{64}$' -or $current.certificate -cne $reinstallSigner -or $current.certificate -ceq $previous.certificate){throw 'Invalid explicitly authorized Android reinstall transition'}
 } elseif($previous.certificate -cne $current.certificate){throw 'Prior APK identity/version differs from authenticated baseline or requested signer'}
}
$locks=New-Object 'System.Collections.Generic.List[System.IO.FileStream]'
try{
if($PSCmdlet.ParameterSetName -eq 'Publish'){
 if([version]$Version -ge [version]'1.2.6' -and (!$Sensor -or !$RequireFullInstaller)){throw 'Sensor-capable releases require a verified CPU sensor setup and full installer migration.'}
 $Feed=[IO.Path]::GetFullPath($Feed);if($Feed -notmatch '^[A-Za-z]:\\' -or $Feed.StartsWith('\\')){throw 'Use a local release directory'}
 if($MinimumHelperVersion.ToString() -notmatch '^\d+\.\d+\.\d+$' -or $MinimumHelperVersion -gt [version]$Version){throw 'MinimumHelperVersion must be three components <= release version'}
 $roles=[ordered]@{windows=$WindowsExe;android=$AndroidApk;setup=$Setup;updater=$Updater};if($Sensor){$roles.sensor=$Sensor}
 $inventory=@(foreach($entry in $roles.GetEnumerator()){$path=(Resolve-Path -LiteralPath $entry.Value).Path;$locks.Add([IO.File]::Open($path,'Open','Read','Read'));$id=Ident $path
 [ordered]@{role=$entry.Key;sha256=$id.sha256;size=$id.size}})
 foreach($p in @($WindowsExe,$Updater,$Setup)){if((PEVersion $p) -ne $Version){throw 'PE file version differs from requested release'}}
 $apkInfo=ApkInfo $AndroidApk
 if($apkInfo.package -cne 'ru.pocketpc.remote' -or $apkInfo.code -ne $AndroidVersionCode -or $apkInfo.version -cne $Version){throw 'Android package/versionName/versionCode differs from requested release'}
 if(!$ValidateOnly){[IO.Directory]::CreateDirectory($Feed)|Out-Null;$locks.Add([IO.File]::Open((Join-Path $Feed '.publisher.lock'),'OpenOrCreate','ReadWrite','None'))}
 $bases=@();if([IO.File]::Exists((Join-Path $Feed 'latest.json'))){$bases+=$Feed};if($PreviousFeed){$bases+=(Resolve-Path -LiteralPath $PreviousFeed).Path}
 if($AndroidReinstallSigner -and (!$PreviousFeed -or $FirstRelease -or !$RequireFullInstaller)){throw 'An Android reinstall recovery requires authenticated previous feed and full installer'}
 if(!$bases.Count){if(!$FirstRelease -or !$FirstAndroidSigner -or $FirstAndroidSigner -ne $apkInfo.certificate){throw 'Provide previous authenticated release directory, or explicit first-release signer/bootstrap'}}
 else{if($FirstRelease){throw 'First-release mode cannot replace a prior signed release'}}
 foreach($base in $bases|Select-Object -Unique){
  $old=VerifiedPayload (Join-Path $base 'latest.json');if($old.schema -ne 1 -or $old.product -cne 'pocket-pc-remote' -or $old.android.sha256 -cnotmatch '^[0-9a-f]{64}$'){throw 'Invalid old manifest'}
  if(([version]$Version -le [version]$old.version) -or $AndroidVersionCode -le [long]$old.version_code){throw 'Both Windows version and Android code must increase, not overwrite a published version'}
  $prior=Join-Path $base ($old.android.sha256+'.apk');$locks.Add([IO.File]::Open($prior,'Open','Read','Read'));$id=Ident $prior
  if($id.sha256 -cne $old.android.sha256 -or $id.size -ne $old.android.size){throw 'Unverified previous APK'}
  $previous=ApkInfo $prior;AssertPreviousApk $old $previous $apkInfo $Version $AndroidVersionCode $AndroidReinstallSigner
 }
 if(Test-Path -LiteralPath (Join-Path $Feed ('artifacts-'+$Version+'.json'))){throw 'Existing immutable distribution version'}
 # First-install verifier inspects the exact local build (never run a third-party setup).
 $verifyScript=Join-Path (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent) 'installer\tests\Verify-PublicSetup.ps1'
 $vArgs=@{Setup=$Setup;Version=$Version;ServerSha256=($inventory|Where-Object role -eq windows).sha256;UpdaterSha256=($inventory|Where-Object role -eq updater).sha256}
 if($Sensor){$vArgs.SensorSha256=($inventory|Where-Object role -eq sensor).sha256}
 & $verifyScript @vArgs|Out-Null
 if($AndroidReinstallSigner){Write-Warning 'Android 1.2.5 requires manual reinstall; existing Android installations will reject the different certificate.'}
 if($ValidateOnly){Write-Output 'Preflight passed. No signing key opened, no publication performed.';return}
}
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
 if(![IO.File]::Exists($pubFile)){throw 'Missing pinned key'}
 $win=Blob $WindowsExe 'exe'; $apk=Blob $AndroidApk 'apk'
 $m=[ordered]@{schema=1;product='pocket-pc-remote';version=$Version;version_code=$AndroidVersionCode;windows=$win;android=$apk}
 $payload=[Text.Encoding]::UTF8.GetBytes(($m|ConvertTo-Json -Depth 4 -Compress))
 $s=[Security.Cryptography.ECDsaCng]::new($k)
 try {
   $sig=$s.SignData($payload,[Security.Cryptography.HashAlgorithmName]::SHA256)
   if ($sig.Length -ne 64) { throw 'Unexpected signature size.' }
   $envDoc=[ordered]@{payload=[Convert]::ToBase64String($payload);signature=[Convert]::ToBase64String($sig)}
   # Separate signed inventory: v1 clients intentionally accept only their original two entries.
   $inv=[ordered]@{schema=1;product='pc-buddy-distribution';version=$Version;minimum_helper=$MinimumHelperVersion.ToString();windows_update=$(if($RequireFullInstaller){'full-installer'}else{'main-only'});files=$inventory}
   $ip=[Text.Encoding]::UTF8.GetBytes(($inv|ConvertTo-Json -Depth 6 -Compress))
   $isig=$s.SignData($ip,[Security.Cryptography.HashAlgorithmName]::SHA256)
   $index=Join-Path $Feed ('artifacts-'+$Version+'.json');if([IO.File]::Exists($index)){throw 'Distribution version already exists; choose a higher version'}
   $ix=[ordered]@{payload=[Convert]::ToBase64String($ip);signature=[Convert]::ToBase64String($isig)}
   $itmp=Join-Path $Feed ('.index-'+[guid]::NewGuid().ToString('N')+'.part')
   try{[IO.File]::WriteAllText($itmp,($ix|ConvertTo-Json -Compress),[Text.UTF8Encoding]::new($false));[IO.File]::Move($itmp,$index)}finally{if([IO.File]::Exists($itmp)){[IO.File]::Delete($itmp)}}
   $tmp=Join-Path $Feed ('.publish-'+[guid]::NewGuid().ToString('N')+'.json')
   $latest=Join-Path $Feed 'latest.json'
   try {
    [IO.File]::WriteAllText($tmp,($envDoc|ConvertTo-Json -Compress),[Text.UTF8Encoding]::new($false))
    if ([IO.File]::Exists($latest)) { [IO.File]::Replace($tmp,$latest,($latest+'.previous'),$true) } else { [IO.File]::Move($tmp,$latest) }
   } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
   Write-Output ("Published version {0}, Android code {1}. Feed: {2}" -f $Version,$AndroidVersionCode,$Feed)
 } finally { $s.Dispose() }
} finally { $k.Dispose() }
}finally{foreach($h in $locks){$h.Dispose()}}
