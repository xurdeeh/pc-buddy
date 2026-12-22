[CmdletBinding()]param([Parameter(Mandatory)][string]$Fixture)
$ErrorActionPreference='Stop'
# Run inside inbox Windows PowerShell 5.1: wrapper targets .NET Framework, not .NET Core.
$asm=[Reflection.Assembly]::LoadFile((Resolve-Path -LiteralPath $Fixture).Path)
$flags=[Reflection.BindingFlags]'Static,Public,NonPublic'
$brand=$asm.GetType('Brand');if(!$brand.GetField('Fixture',$flags).GetRawConstantValue()){throw 'Refusing to install a non-fixture payload'}
if($brand.GetField('Name',$flags).GetRawConstantValue() -ne 'PC Buddy QA'){throw 'Not a smoke product'}
$w=$asm.GetType('Wizard');$checked=$w.GetMethod('CheckedDir',$flags)
$install=$w.GetMethod('Install',$flags);$smokeCode='{88B469BE-26EF-DDA8-F94A-E2A5C381FAC0}'
if((Get-Content (Join-Path ([IO.Path]::GetDirectoryName($Fixture)) 'product-code.txt') -Raw).Trim() -ne $smokeCode){throw 'Wrong test product'}
$base=[Environment]::GetFolderPath('LocalApplicationData')
$parent=Join-Path $base ('PCBuddy QA smoke '+[guid]::NewGuid().ToString('N'))
if(Test-Path -LiteralPath $parent){throw 'Collision'}
$menu=Join-Path ([Environment]::GetFolderPath('Programs')) 'PC Buddy QA.lnk'
$desktop=Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'PC Buddy QA.lnk'
$reg='HKCU:\Software\PocketPCRemoteInstallerTest'
foreach($p in @($reg,$menu,$desktop)){if(Test-Path -LiteralPath $p){throw "Existing fixture or shortcut: $p"}}
[void][IO.Directory]::CreateDirectory($parent)
[IO.File]::WriteAllText((Join-Path $parent 'existing-parent-content.txt'),'must not change')
$target=$checked.Invoke($null,[object[]]@([string]$parent,$null))
if($target -ne (Join-Path $parent 'PC Buddy')){throw 'Wrong parent mapping'}
$resolve=$w.GetMethod('SelectedTarget',$flags)
$drive=[IO.Path]::GetPathRoot($parent)
if($resolve.Invoke($null,[object[]]@([string]$drive,$null)) -ne (Join-Path $drive 'PC Buddy')){throw 'Root not accepted'}
if($resolve.Invoke($null,[object[]]@([string]$target,$null)) -ne $target){throw 'Doubled PC Buddy'}
$other=Join-Path $parent 'empty'
[void][IO.Directory]::CreateDirectory($other)
if($checked.Invoke($null,[object[]]@([string]$other,$null)) -ne (Join-Path $other 'PC Buddy')){throw 'Empty parent failed'}
[IO.Directory]::Delete($other,$false)
[void][IO.Directory]::CreateDirectory($target)
if($checked.Invoke($null,[object[]]@([string]$parent,$null)) -ne $target){throw 'Existing empty final folder failed'}
$collision=Join-Path $target 'do-not-touch.txt'
[IO.File]::WriteAllText($collision,'unrelated')
$blocked=$false
try{[void]$checked.Invoke($null,[object[]]@([string]$parent,$null))}catch{$blocked=$true}
if(!$blocked -or [IO.File]::ReadAllText($collision) -ne 'unrelated'){throw 'Collision not preserved'}
if($checked.Invoke($null,[object[]]@([string]$target,[string]$target)) -ne $target){throw 'Managed existing path should be retained'}
$oldCustom=Join-Path $parent 'My Previous Folder'
if($checked.Invoke($null,[object[]]@([string]$oldCustom,[string]$oldCustom)) -ne $oldCustom){throw 'Legacy managed path was changed'}
[IO.File]::Delete($collision);[IO.Directory]::Delete($target,$false)
foreach($bad in @('\\localhost\share','relative\x')){
 $refused=$false;try{[void]$checked.Invoke($null,[object[]]@([string]$bad,$null))}catch{$refused=$true}
 if(!$refused){throw 'Bad target accepted'}
}
Write-Output 'PASS: nonempty parent and drive root resolve to child PC Buddy; no double nesting; empty folder; unrelated collision refused; old managed folder preserved.'

$ok=$false
try {
 $null=$install.Invoke($null,[object[]]@([string]$target,$true,$true));$ok=$true
 foreach($file in @('PocketPCRemote.exe','PocketPCRemoteUpdate.exe','Readme.txt','ThirdParty-Licenses.zip')){
  if(!(Test-Path -LiteralPath (Join-Path $target $file))){throw 'Missing file'}
 }
 if(!(Test-Path -LiteralPath $menu) -or !(Test-Path -LiteralPath $desktop)){throw 'Missing shortcuts'}
 $val=Get-ItemProperty $reg
 if($val.TestRun -ne ('"'+(Join-Path $target 'PocketPCRemote.exe')+'" --background')){throw 'Wrong startup path'}
 if(!(Get-Acl -LiteralPath $target).AreAccessRulesProtected){throw 'Folder ACL not isolated'}
 [IO.File]::WriteAllText((Join-Path $target 'keep-me.txt'),'qa fixture, must survive removal')
 [IO.File]::WriteAllText((Join-Path $target 'PocketPCRemote.previous-1.0.0-test.exe'),'owned rollback fixture')
 Write-Output 'PASS: actual setup install entry; custom folder with spaces; protected ACL; both executables; both shortcuts; optional startup → quoted correct exe.'
} catch {throw $_.Exception.GetBaseException()} finally {
 if($ok -or (Test-Path -LiteralPath $reg)){
  $proc=Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\msiexec.exe') -ArgumentList ('/x '+$smokeCode+' /qn /norestart') -WindowStyle Hidden -PassThru -Wait
  if($proc.ExitCode -ne 0){throw "Fixture uninstall failed: $($proc.ExitCode)"}
 }
}
foreach($p in @($reg,$menu,$desktop,(Join-Path $target 'PocketPCRemote.exe'),(Join-Path $target 'PocketPCRemote.previous-1.0.0-test.exe'))){if(Test-Path -LiteralPath $p){throw "Leftover: $p"}}
if(!(Test-Path (Join-Path $target 'keep-me.txt'))){throw 'Uninstaller deleted unrelated data'}
[IO.File]::Delete((Join-Path $target 'keep-me.txt'))
[IO.Directory]::Delete($target,$false)
if([IO.File]::ReadAllText((Join-Path $parent 'existing-parent-content.txt')) -ne 'must not change'){throw 'Parent was overwritten'};[IO.File]::Delete((Join-Path $parent 'existing-parent-content.txt'));[IO.Directory]::Delete($parent,$false)
Write-Output 'PASS: OS uninstall removes application and generated rollback, preserves unrelated user files.'
