[CmdletBinding()]param([Parameter(Mandatory)][string]$Setup,[Parameter(Mandatory)][string]$Version,[Parameter(Mandatory)][string]$ServerSha256,[Parameter(Mandatory)][string]$UpdaterSha256,[string]$SensorSha256)
$ErrorActionPreference='Stop'
# Verify only an installer from your own authenticated release build; do not run unknown downloaded EXEs.
foreach($h in @($ServerSha256,$UpdaterSha256,$SensorSha256)|Where-Object {$_}){if($h -notmatch '^[A-Fa-f0-9]{64}$'){throw 'Expected SHA-256 digest'}}
$Setup=(Resolve-Path -LiteralPath $Setup).Path
if([IO.Path]::GetFileName($Setup) -ne ('PC-Buddy-Setup-'+$Version+'-x64.exe')){throw 'Wrong public filename'}
$work=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) ('PCBuddy-release-verify-'+[guid]::NewGuid().ToString('N'))
if(Test-Path -LiteralPath $work){throw 'Temp collision'}
[void][IO.Directory]::CreateDirectory($work)
$a=[Reflection.Assembly]::Load([IO.File]::ReadAllBytes($Setup));$st=[Reflection.BindingFlags]'Static,NonPublic,Public';$b=$a.GetType('Brand')
if(!$b -or $b.GetField('Fixture',$st).GetRawConstantValue() -or $b.GetField('Version',$st).GetRawConstantValue() -ne $Version){throw 'Wrong product metadata'}
$expected='Firewall.ps1,Payload.msi';$hash='not included';$hashField=$b.GetField('SensorHash',$st)
if($SensorSha256){
 $expected+=',SensorSetup.exe'
 if(!$hashField -or $hashField.GetRawConstantValue() -ne $SensorSha256){throw 'Wrong sensor pin'}
 $f=$a.GetManifestResourceStream('SensorSetup.exe');try{$sha=[Security.Cryptography.SHA256]::Create();try{$hash=[BitConverter]::ToString($sha.ComputeHash($f)).Replace('-','')}finally{$sha.Dispose()}}finally{$f.Dispose()};if($hash -ne $SensorSha256){throw 'Sensor bootstrap mismatch'}
}elseif($hashField -or $a.GetType('SensorAddon')){throw 'Unexpected sensor code in base product'}
if((@($a.GetManifestResourceNames()|Sort-Object) -join ',') -ne $expected){throw 'Unexpected/missing embedded resources'}
$msi=Join-Path $work 'Payload.msi';$p=Start-Process -FilePath $Setup -ArgumentList ('--extract-msi "'+$msi+'"') -WindowStyle Hidden -Wait -PassThru;if($p.ExitCode -or (Get-FileHash $msi).Hash -ne $b.GetField('Sha256',$st).GetRawConstantValue()){throw 'Payload mismatch'}
$dest=Join-Path $work 'extract';[void][IO.Directory]::CreateDirectory($dest)
$m=Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\msiexec.exe') -ArgumentList ('/a "'+$msi+'" /qn /norestart TARGETDIR="'+$dest+'"') -WindowStyle Hidden -Wait -PassThru;if($m.ExitCode){throw 'MSI administrative extraction failed'}
$files=@(Get-ChildItem -LiteralPath $dest -Recurse -File)
$names=@('Payload.msi','PocketPCRemote.exe','PocketPCRemoteUpdate.exe','Readme.txt','ThirdParty-Licenses.zip')
if((($files.Name|Sort-Object) -join ',') -ne (($names|Sort-Object) -join ',')){throw 'MSI file list mismatch'}
foreach($pair in @(@('PocketPCRemote.exe',$ServerSha256),@('PocketPCRemoteUpdate.exe',$UpdaterSha256))){$actual=@($files|Where-Object Name -eq $pair[0]);if($actual.Count -ne 1 -or (Get-FileHash -LiteralPath $actual[0].FullName).Hash -ne $pair[1]){throw 'Binary digest mismatch'}}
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
[pscustomobject]@{Version=$Version;SetupBytes=(Get-Item -LiteralPath $Setup).Length;SetupSha256=(Get-FileHash $Setup).Hash;MsiSha256=(Get-FileHash $msi).Hash;SensorSha256=$hash;AdministrativeExtractOnly=$true}
# Remove only these named artifacts and empty directories inside our freshly created verification root.
foreach($x in $files){if(!$x.FullName.StartsWith($dest+'\',[StringComparison]::OrdinalIgnoreCase) -or $x.Name -notin $names){throw 'Unexpected path during verified cleanup'};[IO.File]::Delete($x.FullName)}
$dirs=@(Get-ChildItem -LiteralPath $dest -Directory -Recurse|Sort-Object {$_.FullName.Length} -Descending);foreach($d in $dirs){if(!$d.FullName.StartsWith($dest+'\',[StringComparison]::OrdinalIgnoreCase) -or ($d.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Invalid extraction folder'};[IO.Directory]::Delete($d.FullName,$false)}
[IO.Directory]::Delete($dest,$false);[IO.File]::Delete($msi);[IO.Directory]::Delete($work,$false)