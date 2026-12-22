# Windows PowerShell 5.1+ on Windows x64, or PowerShell 7. Run Build-Reader.ps1 first.
# Produces a standalone asInvoker setup. Does NOT request elevation, register a task or install a driver.
[CmdletBinding()]param()
$ErrorActionPreference='Stop'
$root=$PSScriptRoot;$dist=Join-Path $root 'dist';$build=Join-Path $root '.build\setup'
$null=[IO.Directory]::CreateDirectory($build);$null=[IO.Directory]::CreateDirectory($dist)
$reader=Get-Item -LiteralPath (Join-Path $dist 'PCBuddySensor.exe')
$amd=Get-Item -LiteralPath (Join-Path $dist 'PCBuddyAmdReader.exe')
function Pin($p){return (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash}
$amdEntries=@();$seen=@{}
foreach($line in [IO.File]::ReadAllLines((Join-Path $root 'vendor\amd-v0.9.6.tsv'))){
 if($line -notmatch '^([A-Za-z0-9._-]+\.dll)\t([1-9][0-9]{0,7})\t([A-Fa-f0-9]{64})$'){throw 'Invalid LHM manifest'}
 $name=$matches[1];$len=[int]$matches[2];$sha=$matches[3].ToUpperInvariant();if($seen.ContainsKey($name)){throw 'duplicate pin'};$seen[$name]=$true
 $amdEntries+="'$name'=@($len,'$sha')"
}
if($amdEntries.Length -ne 9 -or !$seen.ContainsKey('LibreHardwareMonitorLib.dll')){throw 'Wrong LHM dependency closure'}
$amdEntries+="'PCBuddyAmdReader.exe'=@($($amd.Length),'$(Pin $amd.FullName)')"
$source=[IO.File]::ReadAllText((Join-Path $root 'setup\Administrative.ps1.in')).Replace('# @@TRANSACTION@@',[IO.File]::ReadAllText((Join-Path $root 'setup\Transaction.ps1.in'))).Replace('@@READER_SHA@@',(Pin $reader.FullName)).Replace('@@READER_LEN@@',$reader.Length.ToString([Globalization.CultureInfo]::InvariantCulture)).Replace('@@AMD_PINS@@',($amdEntries -join ';'))
if($source.Contains('@@')){throw 'Unexpanded template'}
$errors=$null;$tokens=$null;$null=[Management.Automation.Language.Parser]::ParseInput($source,[ref]$tokens,[ref]$errors)
if($errors.Count){throw ($errors | Out-String)}
$admin=Join-Path $build 'Administrative.ps1';[IO.File]::WriteAllText($admin,$source,[Text.UTF8Encoding]::new($false))
$out=Join-Path $dist 'PC-Buddy-Sensor-Setup.exe'
$nt=[IO.Directory]::GetParent([Environment]::GetFolderPath([Environment+SpecialFolder]::System)).FullName
$csc=[IO.Path]::Combine($nt,'Microsoft.NET\Framework64\v4.0.30319\csc.exe')
if(![IO.File]::Exists($csc)){throw '.NET Framework 4.x x64 C# compiler not found'}
& $csc /nologo /target:winexe /platform:x64 /optimize+ /utf8output /codepage:65001 /reference:System.ServiceProcess.dll /reference:System.Windows.Forms.dll /reference:System.IO.Compression.dll "/win32manifest:$(Join-Path $root 'setup\asInvoker.manifest')" "/resource:$admin,Admin" "/resource:$($reader.FullName),Reader" "/resource:$($amd.FullName),AmdReader" "/out:$out" (Join-Path $root 'setup\Bootstrap.cs')
if($LASTEXITCODE -ne 0){throw 'Sensor bootstrap compilation failed'}
& (Join-Path $root 'Test-ReleasePrivacy.ps1')
Get-FileHash -LiteralPath $out -Algorithm SHA256
