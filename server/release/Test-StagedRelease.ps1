# Offline functional check using a fresh temporary copy, never the running installation.
[CmdletBinding()]param([Parameter(Mandatory)][string]$Feed,[Parameter(Mandatory)][string]$Updater)
$ErrorActionPreference='Stop'
$Feed=(Resolve-Path -LiteralPath $Feed).Path
$base=(Join-Path ([IO.Path]::GetTempPath()) ('pc-buddy-feed-qa-'+[guid]::NewGuid().ToString('N')))
$assets=Join-Path $base 'feed'
[IO.Directory]::CreateDirectory($assets)|Out-Null
$exe=Join-Path $base 'PocketPCRemoteUpdate.exe'
[IO.File]::Copy((Resolve-Path -LiteralPath $Updater).Path,$exe,$false)
[IO.File]::WriteAllText((Join-Path $base 'release-feed.txt'),$assets,[Text.UTF8Encoding]::new($false))
$doc=Get-Content -LiteralPath (Join-Path $Feed 'latest.json') -Raw|ConvertFrom-Json
$payload=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($doc.payload))|ConvertFrom-Json
foreach($ext in 'exe','apk'){
 $meta=if($ext -eq 'exe'){$payload.windows}else{$payload.android}
 if($meta.sha256 -cnotmatch '^[a-f0-9]{64}$'){throw 'Invalid test fixture hash'}
 $name=$meta.sha256+'.'+$ext
 [IO.File]::Copy((Join-Path $Feed $name),(Join-Path $assets $name),$false)
}
$latest=Join-Path $assets 'latest.json'
$orig=[IO.File]::ReadAllBytes((Join-Path $Feed 'latest.json'))
[IO.File]::WriteAllBytes($latest,$orig)
function Check([bool]$good,[string]$name) {
 $info=[Diagnostics.ProcessStartInfo]::new()
 $info.FileName=$exe;$info.Arguments='--verify-feed';$info.UseShellExecute=$false
 $info.CreateNoWindow=$true;$info.RedirectStandardOutput=$true;$info.RedirectStandardError=$true
 $p=[Diagnostics.Process]::Start($info)
 try{if(-not $p.WaitForExit(20000)){throw 'Verifier did not complete in time'};if(($p.ExitCode -eq 0) -ne $good){throw ('Unexpected verification result: '+$name)};Write-Output ("PASS: "+$name)} finally{$p.Dispose()}
}
Check $true 'signed manifest and both original binaries accepted'
$sig=[Convert]::FromBase64String($doc.signature);$sig[0]=$sig[0] -bxor 1;$doc.signature=[Convert]::ToBase64String($sig)
[IO.File]::WriteAllText($latest,($doc|ConvertTo-Json -Compress),[Text.UTF8Encoding]::new($false))
Check $false 'changed signature rejected'
[IO.File]::WriteAllBytes($latest,$orig)
$file=Join-Path $assets ($payload.android.sha256+'.apk')
$s=[IO.File]::Open($file,[IO.FileMode]::Open,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
try{$byte=$s.ReadByte();$s.Position=0;$s.WriteByte($byte -bxor 1);$s.Flush()}finally{$s.Dispose()}
Check $false 'changed APK, same length, rejected'
# Remove only this script's fixed names and known hash-derived files from its unique temporary copy.
foreach($path in @($file,(Join-Path $assets ($payload.windows.sha256+'.exe')),$latest,(Join-Path $base 'release-feed.txt'),$exe)){[IO.File]::Delete($path)}
[IO.Directory]::Delete($assets,$false);[IO.Directory]::Delete($base,$false)
