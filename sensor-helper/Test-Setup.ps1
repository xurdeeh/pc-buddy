# Tests are read-only for Windows settings/tasks/drivers. Writes synthetic fixtures only in this project.
# Run in Windows PowerShell 5.1 (the interpreter used in the actual UAC operation).
[CmdletBinding()]param()
$ErrorActionPreference='Stop'
$root=$PSScriptRoot;$work=Join-Path $root '.build\setup-tests'
$null=[IO.Directory]::CreateDirectory($work)
if([Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw 'Run tests unelevated'}
function Assert($cond,[string]$msg){if(!$cond){throw $msg}}
$source=[IO.File]::ReadAllText((Join-Path $root 'setup\Administrative.ps1.in')).Replace('@@READER_SHA@@',('0'*64)).Replace('@@READER_LEN@@','4').Replace('@@AMD_PINS@@','')
$tokens=$null;$errs=$null;$ast=[Management.Automation.Language.Parser]::ParseInput($source,[ref]$tokens,[ref]$errs);if($errs.Count){throw ($errs|Out-String)}
# Define pure/read-only functions by name. NEVER dot-source or invoke the administrative entry point.
$names=@('Hash','Bytes','CheckAcl','Secure','Lookup','ToSid','TaskMatches','SecureTask')
foreach($fn in $ast.FindAll({param($x)$x -is [Management.Automation.Language.FunctionDefinitionAst]},$true)){if($names -contains $fn.Name){. ([ScriptBlock]::Create($fn.Extent.Text))}}
$trusted=@('S-1-5-18','S-1-5-32-544','S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')
$p=Join-Path $work 'synthetic.bin';[IO.File]::WriteAllBytes($p,[byte[]]@(1,2,3,4));$digest=Hash ([IO.File]::ReadAllBytes($p))
Assert ((Bytes $p 4 $digest).Length -eq 4) 'digest'
foreach($x in @(0,3,5,10000001)){ $refused=$false;try{$null=Bytes $p $x $digest}catch{$refused=$true};Assert $refused 'invalid size accepted' }
$refused=$false;try{$null=Bytes $p 4 ('0'*64)}catch{$refused=$true};Assert $refused 'altered payload accepted'
$pf=[Environment]::GetFolderPath([Environment+SpecialFolder]::ProgramFiles);Secure $pf
$bad=[Security.AccessControl.DirectorySecurity]::new();$bad.SetSecurityDescriptorSddlForm('O:BAG:BAD:P(A;;FA;;;BA)(A;;FA;;;BU)')
$refused=$false;try{CheckAcl $bad}catch{$refused=$true};Assert $refused 'user-writable directory accepted'
$good=[Security.AccessControl.DirectorySecurity]::new();$good.SetSecurityDescriptorSddlForm('O:BAG:BAD:P(A;;FA;;;BA)(A;;FRFX;;;BU)');CheckAcl $good
$svc=[Activator]::CreateInstance([type]::GetTypeFromCLSID([guid]'0F87369F-A4E5-4CFC-BD3E-73E6154572DD'));$svc.Connect()
$rootFolder=$svc.GetFolder('\');$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
Assert ($null -eq (Lookup $rootFolder ('PCBuddy.CpuSensor.QA-Not-Existing-'+[guid]::NewGuid().ToString('N')))) 'handling missing task'
$d=$svc.NewTask(0);$d.Principal.UserId=$sid;$d.Principal.LogonType=3;$d.Principal.RunLevel=1;$tr=$d.Triggers.Create(9);$tr.UserId=$sid
$exe=Join-Path $pf 'PC Buddy Sensors\PCBuddySensor.exe';$dir=[IO.Path]::GetDirectoryName($exe)
$a=$d.Actions.Create(0);$a.Path=$exe;$a.WorkingDirectory=$dir;$fake=[PSCustomObject]@{Definition=$d}
Assert (TaskMatches $fake $exe $dir $sid) 'canonical task'
$a.Arguments='unexpected';Assert (!(TaskMatches $fake $exe $dir $sid)) 'arguments accepted';$a.Arguments=''
$a.Path='C:\Windows\notepad.exe';Assert (!(TaskMatches $fake $exe $dir $sid)) 'arbitrary action accepted'
$legacy=Lookup $rootFolder ('PCBuddy.IntelPackageSensor.'+$sid)
if($legacy){$legacyDir=Join-Path $pf 'PocketPCRemote-Sensor';Assert (TaskMatches $legacy (Join-Path $legacyDir 'PocketPCRemoteSensor.exe') $legacyDir $sid) 'existing legitimate task not recognized'}
Assert (!$source.Contains('Register-ScheduledTask') -and !$source.Contains('ExecutionPolicy Bypass')) 'unexpected execution channel'
Assert ($source.Contains("GetFolder('\')") -and $source.Contains('-install -silent') -and !$source.Contains('-unrestricted')) 'driver/task conditions changed'
$setup=Join-Path $root 'dist\PC-Buddy-Sensor-Setup.exe'
if([IO.File]::Exists($setup)){
 $pr=[Diagnostics.Process]::Start([Diagnostics.ProcessStartInfo]::new($setup,'--bogus'));$pr.WaitForExit();Assert ($pr.ExitCode -eq 2) 'unsupported option';$pr.Dispose()
 $pr=[Diagnostics.Process]::Start([Diagnostics.ProcessStartInfo]::new($setup,'--check'));$pr.WaitForExit();Assert ($pr.ExitCode -in @(0,3)) 'read-only hardware preflight';"Hardware preflight: "+$pr.ExitCode;$pr.Dispose()
}
'PASS: exact-length/digest, tamper rejection, Program Files ACL, synthetic unsafe ACL, in-memory task shape, real legacy detection if present, no driver/UAC/task writes.'
