[CmdletBinding()]param([Parameter(Mandatory)][string]$Setup,[Parameter(Mandatory)][string]$Version,[Parameter(Mandatory)][string]$ServerSha256,[Parameter(Mandatory)][string]$UpdaterSha256,[string]$SensorSha256,[string]$ScratchRoot=[IO.Path]::GetTempPath(),[switch]$AllowFixture,[switch]$AllowLocal)
$ErrorActionPreference='Stop'
# Verify only an installer from your own authenticated release build; do not run unknown downloaded EXEs.
foreach($h in @($ServerSha256,$UpdaterSha256,$SensorSha256)|Where-Object {$_}){if($h -notmatch '^[A-Fa-f0-9]{64}$'){throw 'Expected SHA-256 digest'}}
$Setup=(Resolve-Path -LiteralPath $Setup).Path
if(!$AllowFixture){$expectedName=if($AllowLocal){'PC-Buddy-Setup-'+$Version+'-x64-local.exe'}else{'PC-Buddy-Setup-'+$Version+'-x64.exe'};if([IO.Path]::GetFileName($Setup) -ne $expectedName){throw 'Wrong installer filename'}}
$work=Join-Path (Resolve-Path -LiteralPath $ScratchRoot) ('PCBuddy-release-verify-'+[guid]::NewGuid().ToString('N'))
if(Test-Path -LiteralPath $work){throw 'Temp collision'}
[void][IO.Directory]::CreateDirectory($work)
$a=[Reflection.Assembly]::Load([IO.File]::ReadAllBytes($Setup));$st=[Reflection.BindingFlags]'Static,NonPublic,Public';$b=$a.GetType('Brand')
if(!$b -or [bool]$b.GetField('Fixture',$st).GetRawConstantValue() -ne $AllowFixture.IsPresent -or $b.GetField('Version',$st).GetRawConstantValue() -ne $Version){throw 'Wrong product metadata'}
$expected='Firewall.ps1,FirewallPins.ps1,NetworkProbe.gz,Payload.msi,PublicFirewall.ps1,PublicFirewallEntry.ps1,PublicNetwork.ps1';$hash='not included';$hashField=$b.GetField('SensorHash',$st)
if($SensorSha256){
 $expected+=',SensorSetup.exe'
 if(!$hashField -or $hashField.GetRawConstantValue() -ne $SensorSha256){throw 'Wrong sensor pin'}
 $f=$a.GetManifestResourceStream('SensorSetup.exe');try{$sha=[Security.Cryptography.SHA256]::Create();try{$hash=[BitConverter]::ToString($sha.ComputeHash($f)).Replace('-','')}finally{$sha.Dispose()}}finally{$f.Dispose()};if($hash -ne $SensorSha256){throw 'Sensor bootstrap mismatch'}
}elseif($hashField -or $a.GetType('SensorAddon')){throw 'Unexpected sensor code in base product'}
if((@($a.GetManifestResourceNames()|Sort-Object) -join ',') -ne $expected){throw 'Unexpected/missing embedded resources'}
$probe=$a.GetManifestResourceStream('NetworkProbe.gz')
try{$gzip=[IO.Compression.GZipStream]::new($probe,[IO.Compression.CompressionMode]::Decompress);try{$sha=[Security.Cryptography.SHA256]::Create();try{$probeHash=[BitConverter]::ToString($sha.ComputeHash($gzip)).Replace('-','')}finally{$sha.Dispose()}}finally{$gzip.Dispose()}}finally{$probe.Dispose()}
if($probeHash -ne $ServerSha256){throw 'Native discovery probe digest mismatch'}
# Read the embedded package as data: no invocation of setup/msiexec or any MSI action sequence.
$msi=Join-Path $work 'Payload.msi';$resource=$a.GetManifestResourceStream('Payload.msi')
try{$ms=[IO.File]::Open($msi,'CreateNew','Write','None');try{$resource.CopyTo($ms)}finally{$ms.Dispose()}}finally{$resource.Dispose()}
if((Get-FileHash $msi).Hash -ne $b.GetField('Sha256',$st).GetRawConstantValue()){throw 'Payload mismatch'}
if(!('PCBuddyQA.ReadMsi' -as [type])){
 Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
namespace PCBuddyQA { public static class ReadMsi{
 [DllImport("msi.dll",CharSet=CharSet.Unicode)]static extern uint MsiOpenDatabaseW(string path,IntPtr mode,out uint db);
 [DllImport("msi.dll",CharSet=CharSet.Unicode)]static extern uint MsiDatabaseOpenViewW(uint db,string query,out uint view);
 [DllImport("msi.dll")]static extern uint MsiViewExecute(uint view,uint param);
 [DllImport("msi.dll")]static extern uint MsiViewFetch(uint view,out uint record);
 [DllImport("msi.dll",CharSet=CharSet.Unicode)]static extern uint MsiRecordGetStringW(uint rec,uint field,StringBuilder s,ref uint n);
 [DllImport("msi.dll")]static extern uint MsiRecordReadStream(uint rec,uint field,byte[] buf,ref uint n);
 [DllImport("msi.dll")]static extern uint MsiCloseHandle(uint handle);
 static void Check(uint c){if(c!=0)throw new IOException("MSI read error "+c);}
 public static void Extract(string msi,string path,string version){
  uint db;Check(MsiOpenDatabaseW(msi,IntPtr.Zero,out db));
  try{
   // Enumerate the database, not just four filenames requested from a CAB.
   var expected=new System.Collections.Generic.Dictionary<string,string>{{"AppExe","POCKETPC.EXE|PocketPCRemote.exe"},{"UpdateExe","PCUPDATE.EXE|PocketPCRemoteUpdate.exe"},{"Notices","LICENSES.ZIP|ThirdParty-Licenses.zip"},{"Guide","README.TXT|Readme.txt"},{"RuntimeExe","POCKETPC.EXE|PocketPCRemote.exe"},{"RuntimeUpdate","PCUPDATE.EXE|PocketPCRemoteUpdate.exe"}};
   uint view;Check(MsiDatabaseOpenViewW(db,"SELECT File,FileName FROM File",out view));
   try{Check(MsiViewExecute(view,0));for(;;){uint row;uint rc=MsiViewFetch(view,out row);if(rc==259)break;Check(rc);try{
    var a=new StringBuilder(256);var b=new StringBuilder(256);uint na=256,nb=256;Check(MsiRecordGetStringW(row,1,a,ref na));Check(MsiRecordGetStringW(row,2,b,ref nb));
    string n;if(!expected.TryGetValue(a.ToString(),out n)||n!=b.ToString())throw new IOException("Unexpected MSI File row");expected.Remove(a.ToString());
   }finally{MsiCloseHandle(row);}}if(expected.Count!=0)throw new IOException("Missing MSI File row");}finally{MsiCloseHandle(view);}
   Check(MsiDatabaseOpenViewW(db,"SELECT Name FROM _Tables WHERE Name='CustomAction'",out view));try{
    Check(MsiViewExecute(view,0));uint row;uint rc=MsiViewFetch(view,out row);if(rc==0){MsiCloseHandle(row);throw new IOException("Unexpected MSI CustomAction table");}if(rc!=259)Check(rc);
   }finally{MsiCloseHandle(view);}
   foreach(string q in new[]{"SELECT Value FROM Property WHERE Property='ProductVersion'","SELECT Data FROM _Streams WHERE Name='payload.cab'"}){
    uint v;Check(MsiDatabaseOpenViewW(db,q,out v));try{Check(MsiViewExecute(v,0));uint r;Check(MsiViewFetch(v,out r));
     try{if(q.StartsWith("SELECT Value")){
      var s=new StringBuilder(128);uint len=128;Check(MsiRecordGetStringW(r,1,s,ref len));if(s.ToString()!=version)throw new IOException("MSI ProductVersion mismatch");
     }else{
      using(var f=new FileStream(path,FileMode.CreateNew,FileAccess.Write,FileShare.None)){var b=new byte[32768];uint n;do{n=(uint)b.Length;Check(MsiRecordReadStream(r,1,b,ref n));if(n==0)break;if(f.Length+n>64L*1024*1024)throw new IOException("Oversized CAB");f.Write(b,0,(int)n);}while(n>0);}
     }}finally{MsiCloseHandle(r);}
    }finally{MsiCloseHandle(v);}
   }
  }finally{MsiCloseHandle(db);}
 }
}}
"@
}
$dest=Join-Path $work 'extract';[void][IO.Directory]::CreateDirectory($dest)
$cab=Join-Path $work 'payload.cab';[PCBuddyQA.ReadMsi]::Extract($msi,$cab,$Version)
$map=[ordered]@{AppExe='PocketPCRemote.exe';UpdateExe='PocketPCRemoteUpdate.exe';Notices='ThirdParty-Licenses.zip';Guide='Readme.txt';RuntimeExe='Runtime-PocketPCRemote.exe';RuntimeUpdate='Runtime-PocketPCRemoteUpdate.exe'}
foreach($id in $map.Keys){
 & (Join-Path $env:SystemRoot 'System32\expand.exe') $cab ('-F:'+$id) $dest | Out-Null
 if($LASTEXITCODE -ne 0){throw ('Cannot extract CAB member '+$id)}
 [IO.File]::Move((Join-Path $dest $id),(Join-Path $dest $map[$id]))
}
$files=@(Get-ChildItem -LiteralPath $dest -Recurse -File)
$names=@('PocketPCRemote.exe','PocketPCRemoteUpdate.exe','Readme.txt','ThirdParty-Licenses.zip','Runtime-PocketPCRemote.exe','Runtime-PocketPCRemoteUpdate.exe')
if((($files.Name|Sort-Object) -join ',') -ne (($names|Sort-Object) -join ',')){throw 'MSI file list mismatch'}
foreach($pair in @(@('PocketPCRemote.exe',$ServerSha256),@('PocketPCRemoteUpdate.exe',$UpdaterSha256),@('Runtime-PocketPCRemote.exe',$ServerSha256),@('Runtime-PocketPCRemoteUpdate.exe',$UpdaterSha256))){$actual=@($files|Where-Object Name -eq $pair[0]);if($actual.Count -ne 1 -or (Get-FileHash -LiteralPath $actual[0].FullName).Hash -ne $pair[1]){throw 'Binary digest mismatch'}}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$notices=@($files|Where-Object Name -eq 'ThirdParty-Licenses.zip')
$zip=[IO.Compression.ZipFile]::OpenRead($notices[0].FullName);try{
 $z=@($zip.Entries|ForEach-Object {$_.FullName.Replace('\','/')})
 if(!($z -contains 'toolchain-runtime/Rust-standard-library-COPYRIGHT.html') -or !($z -contains 'toolchain-runtime/LLVM-LICENSE.txt') -or !($z -contains 'toolchain-runtime/COPYING.MinGW-w64-runtime.txt')){throw 'Missing audited runtime notices'}
 if($SensorSha256){
   foreach($required in @('hardware-readers/IntelMSR/COPYING','hardware-readers/IntelMSR/IntelMSR.p','hardware-readers/LibreHardwareMonitor-0.9.6-LICENSE','hardware-readers/SENSOR-SOURCES.md')){if($z -notcontains $required){throw ('Missing hardware notice: '+$required)}}
   if(@($z|Where-Object {$_ -like 'hardware-readers/IntelMSR/include/*.inc'}).Count -lt 7){throw 'Incomplete embedded module corresponding sources'}
 }
}finally{$zip.Dispose()}
[pscustomobject]@{Version=$Version;SetupBytes=(Get-Item -LiteralPath $Setup).Length;SetupSha256=(Get-FileHash $Setup).Hash;MsiSha256=(Get-FileHash $msi).Hash;SensorSha256=$hash;ReadOnlyMsiDatabase=$true;MsiExecuted=$false}
# Remove only these named artifacts and empty directories inside our freshly created verification root.
foreach($x in $files){if(!$x.FullName.StartsWith($dest+'\',[StringComparison]::OrdinalIgnoreCase) -or $x.Name -notin $names){throw 'Unexpected path during verified cleanup'};[IO.File]::Delete($x.FullName)}
$dirs=@(Get-ChildItem -LiteralPath $dest -Directory -Recurse|Sort-Object {$_.FullName.Length} -Descending);foreach($d in $dirs){if(!$d.FullName.StartsWith($dest+'\',[StringComparison]::OrdinalIgnoreCase) -or ($d.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Invalid extraction folder'};[IO.Directory]::Delete($d.FullName,$false)}
[IO.Directory]::Delete($dest,$false);[IO.File]::Delete($cab);[IO.File]::Delete($msi);[IO.Directory]::Delete($work,$false)