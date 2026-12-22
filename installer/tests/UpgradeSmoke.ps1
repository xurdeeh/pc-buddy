[CmdletBinding()]param([Parameter(Mandatory)][string]$Old,[Parameter(Mandatory)][string]$New,[ValidateSet('121','122')][string]$Series='121')
$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.Encoding]::UTF8
$st=[Reflection.BindingFlags]'Static,Public,NonPublic';$fl=[Reflection.BindingFlags]'Instance,Public,NonPublic'
function Fixture($path,$version,$id){
 $stage=[IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($path))
 if((Get-Content (Join-Path $stage 'product-code.txt') -Raw).Trim() -ne $id){throw 'Wrong test ProductCode'}
 $a=[Reflection.Assembly]::LoadFile((Resolve-Path -LiteralPath $path).Path);$b=$a.GetType('Brand')
 if(!$b.GetField('Fixture',$st).GetRawConstantValue() -or $b.GetField('Name',$st).GetRawConstantValue() -ne 'PC Buddy QA' -or $b.GetField('Version',$st).GetRawConstantValue() -ne $version){throw 'Not a verified test build'}
 $a
}
if($Series -eq '121'){$oldVersion='1.2.0';$newVersion='1.2.1'}else{$oldVersion='1.2.1';$newVersion='1.2.2'}
function FixtureProductCode($version){
 $h=[Security.Cryptography.SHA256]::Create()
 try{$full=$h.ComputeHash([Text.Encoding]::UTF8.GetBytes('private-pocket-pc-remote-installer-v1:fixture/upgrade'+$Series+'/product/'+$version))}
 finally{$h.Dispose()}
 $bytes=[byte[]]::new(16);[Array]::Copy($full,$bytes,16);[Guid]::new($bytes).ToString('B').ToUpperInvariant()
}
$id0=FixtureProductCode $oldVersion;$id1=FixtureProductCode $newVersion
$a0=Fixture $Old $oldVersion $id0;$a1=Fixture $New $newVersion $id1
$w0=$a0.GetType('Wizard');$w1=$a1.GetType('Wizard');$s1=$a1.GetType('Safety')
$reg='HKCU:\Software\PocketPCRemoteInstallerTest';$menu=Join-Path ([Environment]::GetFolderPath('Programs')) 'PC Buddy QA.lnk';$desktop=Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'PC Buddy QA.lnk'
foreach($p in @($reg,$menu,$desktop)){if(Test-Path -LiteralPath $p){throw 'Preexisting QA setup; refusing interference'}}
$msi=Join-Path $env:SystemRoot 'System32\msiexec.exe'
$installer=New-Object -ComObject WindowsInstaller.Installer
function State($id){$installer.GetType().InvokeMember('ProductState','GetProperty',$null,$installer,@([string]$id))}
foreach($id in @($id0,$id1)){if((State $id) -ne -1){throw 'Unexpected QA MSI present'}}
$base=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) ('PCBuddy-upgrade-test-'+[guid]::NewGuid().ToString('N'));$dir=Join-Path $base 'Custom\PC Buddy';if(Test-Path -LiteralPath $base){throw 'Directory exists'}
$exe=Join-Path $dir 'PocketPCRemote.exe';$ip='PocketPCRemote.exe';$hash0=(Get-FileHash -LiteralPath (Join-Path ([IO.Path]::GetDirectoryName($Old)) $ip)).Hash;$hash1=(Get-FileHash -LiteralPath (Join-Path ([IO.Path]::GetDirectoryName($New)) $ip)).Hash
if($hash0 -eq $hash1){throw 'Upgrade fixtures identical, not an actual change'}
try{
 $null=$w0.GetMethod('Install',$st).Invoke($null,[object[]]@([string]$dir,$true,$true));if((State $id0) -ne 5 -or (Get-FileHash -LiteralPath $exe).Hash -ne $hash0){throw 'Original QA install failed'}
 $canary=Join-Path $dir 'keep-me.txt';[IO.File]::WriteAllText($canary,'fixture user data')
 $expected='"'+$exe+'" --background';if((Get-ItemProperty $reg).TestRun -ne $expected -or !(Test-Path -LiteralPath $desktop)){throw 'Old features absent'}
 $form=[Activator]::CreateInstance($w1)
 try{
  $field=$w1.GetField('dest',$fl).GetValue($form);$c=$w1.GetField('desktop',$fl).GetValue($form);$s=$w1.GetField('startup',$fl).GetValue($form)
  if($Series -eq '122'){
    $sensor=$w1.GetField('sensor',$fl).GetValue($form);$remove=$w1.GetField('removeSensor',$fl).GetValue($form)
    if($sensor.Checked -or !$sensor.Enabled -or $remove.Text -ne 'Удалить датчик…' -or $a0.GetType('SensorAddon')){throw 'Scope regression: base addon should be absent, 1.2.2 opt-in should default off'}
  }
  if($field.Text -ne $dir -or !$field.ReadOnly -or !$c.Checked -or !$s.Checked){throw 'Upgrade did not preselect prior folder and options'}
 }finally{$form.Dispose()}
 $null=$w1.GetMethod('Install',$st).Invoke($null,[object[]]@([string]$dir,$true,$true))
 if((State $id1) -ne 5 -or (State $id0) -ne -1 -or (Get-FileHash -LiteralPath $exe).Hash -ne $hash1 -or (Get-ItemProperty $reg).TestRun -ne $expected -or ![IO.File]::Exists($desktop) -or ![IO.File]::Exists($menu) -or [IO.File]::ReadAllText($canary) -ne 'fixture user data'){throw 'Upgrade incomplete or preference/data lost'}
 "PASS: $oldVersion -> $newVersion major upgrade reuses locked custom folder; opt-in features preselected and kept; actual changed QA binary, single active ARP product and preserved canary."
}finally{
 foreach($id in @($id1,$id0)){if((State $id) -eq 5){$x=Start-Process -FilePath $msi -ArgumentList ('/x '+$id+' /qn /norestart') -WindowStyle Hidden -Wait -PassThru;if($x.ExitCode){throw 'QA uninstall failed'}}}
}
if(!(Test-Path -LiteralPath $canary) -or (Test-Path -LiteralPath $menu) -or (Test-Path -LiteralPath $desktop) -or (Test-Path -LiteralPath $reg)){throw 'Uninstall residue'}
[IO.File]::Delete($canary);[IO.Directory]::Delete($dir,$false);[IO.Directory]::Delete([IO.Path]::GetDirectoryName($dir),$false);[IO.Directory]::Delete($base,$false)
'PASS: cleanup removed only fixture records, files, shortcuts and temporary test directories.'