# Offline functional check using a fresh temporary copy, never the running installation.
[CmdletBinding()]param([Parameter(Mandatory)][string]$Feed,[Parameter(Mandatory)][string]$Updater,[string]$ScratchRoot=[IO.Path]::GetTempPath())
$ErrorActionPreference='Stop'
$Feed=(Resolve-Path -LiteralPath $Feed).Path
$base=(Join-Path (Resolve-Path -LiteralPath $ScratchRoot) ('pc-buddy-feed-qa-'+[guid]::NewGuid().ToString('N')))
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
# Windows-safe ownership: retain the specific process object's SafeHandle before the
# wait. Do not look up a PID or stop any other instance of the same executable.
function Wait-OwnedVerifier([Diagnostics.Process]$process,[int]$milliseconds){
 $owned=$process.SafeHandle
 if($process.WaitForExit($milliseconds)){return}
 if(!('PCBuddyQA.VerifierNative' -as [type])){
  Add-Type -TypeDefinition 'using Microsoft.Win32.SafeHandles; using System.Runtime.InteropServices; namespace PCBuddyQA { public static class VerifierNative { [DllImport("kernel32.dll",SetLastError=true)] public static extern bool TerminateProcess(SafeProcessHandle process,uint status); } }'
 }
 $stopped=[PCBuddyQA.VerifierNative]::TerminateProcess($owned,124)
 if(!$process.WaitForExit(5000)){throw "Timed-out verifier did not exit (TerminateProcess=$stopped)"}
 throw 'Verifier exceeded its deadline and was stopped'
}
function Check([bool]$good,[string]$name,[string]$mode="--verify-feed") {
 $info=[Diagnostics.ProcessStartInfo]::new()
 $info.FileName=$exe;$info.Arguments=$mode;$info.UseShellExecute=$false
 $info.CreateNoWindow=$true;$info.RedirectStandardOutput=$true;$info.RedirectStandardError=$true
 $p=[Diagnostics.Process]::Start($info)
 try{Wait-OwnedVerifier $p 20000;if(($p.ExitCode -eq 0) -ne $good){throw ('Unexpected verification result: '+$name)};Write-Output ("PASS: "+$name)} finally{$p.Dispose()}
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
[IO.File]::Delete($file);$n=(Get-Item -LiteralPath $latest).Length
Check $true ("metadata verified without an APK ("+$n+" manifest bytes; 0 APK bytes)") '--verify-offline-metadata'
Check $false 'APK delivery refuses missing artifact'
# Load only the pure version comparison, not publisher initialization/signing.
$parserErrors=$null;$tokens=$null;$tree=[Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'Publish-Release.ps1'),[ref]$tokens,[ref]$parserErrors)
if($parserErrors.Count){throw 'Invalid publisher script'}
$fn=$tree.Find({param($n)$n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -ceq 'AssertPreviousApk'},$true)
if(!$fn){throw 'Missing release identity check'}
. ([ScriptBlock]::Create($fn.Extent.Text))
$meta=@{version='1.2.1';version_code=4};$actual=@{package='ru.pocketpc.remote';version='1.2.0';code=3;certificate=('a'*64)}
$refused=$false;try{AssertPreviousApk $meta $actual $actual '1.2.3' 6}catch{$refused=$_.Exception.Message -like 'Prior APK identity/version*'}
if(!$refused){throw 'Historical mixed baseline was accepted'};Write-Output 'PASS: signed version metadata cannot mask a different actual prior APK'
$meta=@{version='1.2.0';version_code=3};AssertPreviousApk $meta $actual $actual '1.2.3' 6
$refused=$false;try{AssertPreviousApk $meta $actual $actual '1.2.0' 3}catch{$refused=$_.Exception.Message -like 'New version must exceed actual prior APK*'}
if(!$refused){throw 'Actual previous version could be reused'};Write-Output 'PASS: actual previous APK version/code must both increase'
# Remove only this script's fixed names and known hash-derived files from its unique temporary copy.
foreach($path in @($file,(Join-Path $assets ($payload.windows.sha256+'.exe')),$latest,(Join-Path $base 'release-feed.txt'),$exe)){[IO.File]::Delete($path)}
[IO.Directory]::Delete($assets,$false);[IO.Directory]::Delete($base,$false)
