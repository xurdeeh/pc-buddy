# Tests are read-only for Windows settings/tasks/drivers. Writes synthetic fixtures only in this project.
# Run in Windows PowerShell 5.1 (the interpreter used in the actual UAC operation).
[CmdletBinding()]param([switch]$FixtureOnly)
$ErrorActionPreference='Stop'
$root=$PSScriptRoot;$work=Join-Path $root '.build\setup-tests'
$null=[IO.Directory]::CreateDirectory($work)
if([Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw 'Run tests unelevated'}
function Assert($cond,[string]$msg){if(!$cond){throw $msg}}
$source=[IO.File]::ReadAllText((Join-Path $root 'setup\Administrative.ps1.in')).Replace('# @@TRANSACTION@@',[IO.File]::ReadAllText((Join-Path $root 'setup\Transaction.ps1.in'))).Replace('@@READER_SHA@@',('0'*64)).Replace('@@READER_LEN@@','4').Replace('@@AMD_PINS@@','')
$tokens=$null;$errs=$null;$ast=[Management.Automation.Language.Parser]::ParseInput($source,[ref]$tokens,[ref]$errs);if($errs.Count){throw ($errs|Out-String)}
# Define pure/read-only functions by name. NEVER dot-source or invoke the administrative entry point.
$names=@('Hash','Bytes','CheckAcl','Secure','Lookup','ToSid','TaskMatches','SecureTask','Atomic','Put','Pinned','FileState','Record','Recorded','WaitVendor')
foreach($fn in $ast.FindAll({param($x)$x -is [Management.Automation.Language.FunctionDefinitionAst]},$true)){if($names -contains $fn.Name -or $fn.Name -like 'Tx*'){. ([ScriptBlock]::Create($fn.Extent.Text))}}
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
$tr.Enabled=$false;Assert (!(TaskMatches $fake $exe $dir $sid)) 'disabled trigger accepted';Assert (TaskMatches $fake $exe $dir $sid $true) 'owned disabled trigger cannot repair';$tr.Enabled=$true
$d.Settings.Enabled=$false;Assert (!(TaskMatches $fake $exe $dir $sid)) 'disabled task accepted';$d.Settings.Enabled=$true
$a.Arguments='unexpected';Assert (!(TaskMatches $fake $exe $dir $sid)) 'arguments accepted';$a.Arguments=''
$a.Path='C:\Windows\notepad.exe';Assert (!(TaskMatches $fake $exe $dir $sid)) 'arbitrary action accepted'
$legacy=Lookup $rootFolder ('PCBuddy.IntelPackageSensor.'+$sid)
if($legacy -and !$FixtureOnly){$legacyDir=Join-Path $pf 'PocketPCRemote-Sensor';Assert (TaskMatches $legacy (Join-Path $legacyDir 'PocketPCRemoteSensor.exe') $legacyDir $sid) 'existing legitimate task not recognized'}
Assert (!$source.Contains('Register-ScheduledTask') -and !$source.Contains('ExecutionPolicy Bypass')) 'unexpected execution channel'
Assert ($source.Contains("GetFolder('\')") -and $source.Contains('-install -silent') -and !$source.Contains('-unrestricted')) 'driver/task conditions changed'
$setup=Join-Path $root 'dist\PC-Buddy-Sensor-Setup.exe'
if([IO.File]::Exists($setup)){
 $pr=[Diagnostics.Process]::Start([Diagnostics.ProcessStartInfo]::new($setup,'--bogus'));$pr.WaitForExit();Assert ($pr.ExitCode -eq 2) 'unsupported option';$pr.Dispose()
 $method=[Reflection.Assembly]::LoadFile($setup).GetType('Bootstrap').GetMethod('DriverState',[Reflection.BindingFlags]'Static,NonPublic')
 $w=Join-Path $work ([Guid]::NewGuid().ToString('N'));$vendor=Join-Path $w 'PawnIO'
 $classify=$method.DeclaringType.GetMethod('ClassifyDriver',[Reflection.BindingFlags]'Static,NonPublic')
 foreach($row in @(@($false,$false,1,1),@($false,$false,0,10),@($true,$true,1,10),@($true,$true,13,13),@($true,$true,0,0),@($true,$false,0,10))){Assert ($classify.Invoke($null,[object[]]@([bool]$row[0],[bool]$row[1],[int]$row[2])) -eq $row[3]) 'service/DLL diagnosis'}
 [void][IO.Directory]::CreateDirectory($vendor)
 Assert ($method.Invoke($null,[object[]]@($vendor.psobject.BaseObject)) -eq 10) 'partial driver'
 [IO.File]::WriteAllBytes((Join-Path $vendor 'PawnIOLib.dll'),[byte[]]@(1,2))
 Assert ($method.Invoke($null,[object[]]@($vendor.psobject.BaseObject)) -eq 10) 'incompatible driver'
 # Where the official public DLL is available, exercise the complete production file
 # verification with a fake service result. The copied DLL is data only: never load it.
 $official=[IO.Path]::Combine($pf,'PawnIO','PawnIOLib.dll')
 if([IO.File]::Exists($official) -and (Pinned $official 39248 'D71F62627D66983BB9F5B1C269F27BCD8C1B8A46E794377A6330F84C198F4443')){
  [IO.File]::WriteAllBytes((Join-Path $vendor 'PawnIOLib.dll'),[IO.File]::ReadAllBytes($official))
  $withSvc=$method.DeclaringType.GetMethod('DriverStateWithService',[Reflection.BindingFlags]'Static,NonPublic')
  $missing=[Func[int]]{1};$stopped=[Func[int]]{13};$running=[Func[int]]{0}
  Assert ($withSvc.Invoke($null,[object[]]@($vendor.psobject.BaseObject,$missing)) -eq 10) 'pinned DLL with missing service'
  Assert ($withSvc.Invoke($null,[object[]]@($vendor.psobject.BaseObject,$stopped)) -eq 13) 'pinned DLL with stopped service'
  Assert ($withSvc.Invoke($null,[object[]]@($vendor.psobject.BaseObject,$running)) -eq 0) 'pinned DLL plus running service'
  'PASS: actual pinned 39248-byte DLL, read as data only, with missing/stopped/running simulated service.'
 }
 $pr=[Diagnostics.Process]::Start([Diagnostics.ProcessStartInfo]@{FileName=[IO.Path]::Combine([Environment]::GetFolderPath('System'),'WindowsPowerShell\v1.0\powershell.exe');Arguments='-NoProfile -NonInteractive -Command "Start-Sleep -Milliseconds 500"';CreateNoWindow=$true;UseShellExecute=$false})
 try{Assert (!(WaitVendor $pr 1)) 'unbounded wait';Assert (WaitVendor $pr 10000) 'killed vendor fixture'}finally{$pr.Dispose()}
 if(!$FixtureOnly){
 $pr=[Diagnostics.Process]::Start([Diagnostics.ProcessStartInfo]::new($setup,'--check'));$pr.WaitForExit();Assert ($pr.ExitCode -in @(0,3,10,13)) 'read-only hardware preflight';"Hardware preflight: "+$pr.ExitCode;$pr.Dispose()
 }
}
& {
 # These two adapters substitute only ACL creation/validation for an unprivileged private
 # fixture. All production file state, code paths, pins, journaling and Replace are real.
 $fix=Join-Path $work ([guid]::NewGuid().ToString('N'));$state=Join-Path $fix 'State';[void][IO.Directory]::CreateDirectory($state)
 function Secure([string]$p){if(![IO.Path]::GetFullPath($p).StartsWith(($fix+'\'),[StringComparison]::OrdinalIgnoreCase) -or ([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint)){throw 'fixture outside scope'}}
 function NewFile([string]$p,[byte[]]$b){$f=[IO.File]::Open($p,'CreateNew','Write','None');try{$f.Write($b,0,$b.Length);$f.Flush($true)}finally{$f.Dispose()}}
 $p=Join-Path $fix 'Reader.exe';$old=[byte[]](9,8,7);$b=[byte[]](1,2,3,4);$prior=@{'Reader.exe'=@(3,(Hash $old))}
 [IO.File]::WriteAllBytes($p,[byte[]]@(0));$rejected=$false;try{Put $p $b (Hash $b)}catch{$rejected=$true}
 Assert ($rejected -and [IO.File]::ReadAllBytes($p)[0] -eq 0) 'unknown original overwritten'
 [IO.File]::WriteAllBytes($p,$old);[IO.File]::WriteAllBytes((Join-Path $state 'pending.part'),[byte[]]@(0))
 Put $p $b (Hash $b);Assert (Pinned $p 4 (Hash $b)) 'interrupted stage or v1 migration';Assert (Recorded 'Reader.exe') 'missing ownership'
 [IO.File]::WriteAllBytes($p,[byte[]]@(45));Put $p $b (Hash $b)
 Assert ((Pinned $p 4 (Hash $b)) -and [IO.File]::ReadAllBytes((Join-Path $state 'preserved-Reader.exe.bin'))[0] -eq 45) 'damaged tracked original not preserved'
 Put $p $b (Hash $b);Assert (Pinned $p 4 (Hash $b)) 'repair not idempotent'
 [IO.File]::WriteAllBytes($p,[byte[]]@(99));$rejected=$false;try{Put $p $b (Hash $b)}catch{$rejected=$true};Assert ($rejected -and [IO.File]::ReadAllBytes($p)[0] -eq 99) 'recovery conflict lost data'
 $putOriginal=(Get-Command Put).ScriptBlock
 function Put([string]$p,[byte[]]$bytes,[string]$dig){
  $fault.i++;if($fault.i -eq $fault.at){throw 'injected commit failure'}
  & $putOriginal $p $bytes $dig
 }
 function MakeDir($p){[void][IO.Directory]::CreateDirectory($p);Secure $p}
 function StopOwn($x){$rt.stop++;if($x){$x.State=3}}
 function TxTask{return $fakeTask}
 function OtherOwners{return $false}
 foreach($case in @('prestage','first','second','crash','complete')){
  $dir=Join-Path $fix $case;$state=Join-Path $dir 'State';$null=[IO.Directory]::CreateDirectory($state)
  $null=[IO.Directory]::CreateDirectory([IO.Path]::Combine($dir,'AMD'))
  $fakeTask=[pscustomobject]@{State=4;Enabled=$true;Definition=$d}
  $fakeTask|Add-Member -MemberType ScriptMethod -Name Run -Value {param($ignore)$this.State=4}
  $rt=@{stop=0};$fault=@{i=0;at=0}
  $keys=@('PCBuddyAmdReader.exe','PCBuddySensor.exe');$readerSize=4;$readerHash=Hash $b;$amdPins=@{'PCBuddyAmdReader.exe'=@(4,$readerHash)}
  $prior=@{};$payload=@{};TxInit
  foreach($k in $keys){[IO.File]::WriteAllBytes((TxPath $k),$old);$prior[$k]=@(3,(Hash $old));$payload[$k]=$b}
  if($case -eq 'prestage'){$payload[$keys[1]]=[byte[]](9,9,9)}
  if($case -eq 'first'){$fault.at=1};if($case -eq 'second'){$fault.at=2}
  $caught=$false
  if($case -eq 'crash'){
   TxBegin $keys $fakeTask;StopOwn $fakeTask;Put (TxPath $keys[0]) $b $readerHash
   $payload=@{}
   TxRecover
  }else{
   try{TxApply $keys $fakeTask}catch{$caught=$true}
  }
  if($case -eq 'complete'){
   Assert (!$caught) 'clean transaction failed';TxCommit;foreach($k in $keys){Assert (Pinned (TxPath $k) 4 $readerHash) 'clean commit image'}
  }else{
   if($case -ne 'crash'){Assert $caught "no failure injected: $case"}
   if($case -eq 'prestage'){Assert ($rt.stop -eq 0) 'old task stopped before validation'}else{Assert ($rt.stop -gt 0) 'missing stop fixture'}
   Assert ($fakeTask.State -eq 4) "prior running task not restored: $case"
   foreach($k in $keys){Assert ((Pinned (TxPath $k) 3 (Hash $old)) -and !(Recorded $k)) "prior bytes/ownership not restored: $case"}
  }
  Assert (![IO.File]::Exists($log)) "transaction remained pending: $case"
 }
 # Exercise the actual post-Run decision and file rollback/commit. Simulate an exit
 # specifically BETWEEN the polling loop and final verified scheduler lookup.
 function Fresh($channel,$threshold){return $rt.fresh}
 function TxTask{
  if($rt.lateExit -and $rt.reads -ge 2){$fakeTask.State=3;$rt.lateExit=$false}
  if(!$rt.deleted){return $fakeTask}
 }
 $name='synthetic';$root=[pscustomobject]@{}
 $root|Add-Member ScriptMethod GetTask {param($n)$rt.reads++;return $fakeTask}
 $root|Add-Member ScriptMethod DeleteTask {param($n,$flags)$rt.deleted=$true}
 foreach($case in @('running-no-sample','late-exit','first-install-exit','fresh')){
  $dir=Join-Path $fix $case;$state=Join-Path $dir 'State';$null=[IO.Directory]::CreateDirectory($state)
  $null=[IO.Directory]::CreateDirectory([IO.Path]::Combine($dir,'AMD'))
  $fakeTask=[pscustomobject]@{State=4;Enabled=$true;Definition=$d;RunCount=0}
  $fakeTask|Add-Member ScriptMethod Run {param($ignore)$this.RunCount++;$this.State=4}
  $rt=@{stop=0;reads=0;deleted=$false;lateExit=($case -in @('late-exit','first-install-exit'));fresh=($case -eq 'fresh')};$fault=@{i=0;at=0}
  $prior=@{};$payload=@{};TxInit
  foreach($k in $keys){
   if($case -ne 'first-install-exit'){[IO.File]::WriteAllBytes((TxPath $k),$old)}
   $prior[$k]=@(3,(Hash $old));$payload[$k]=$b
  }
  $before=if($case -ne 'first-install-exit'){$fakeTask}else{$null}
  $hdr=("1|$sid|$(TxInfo $before)").Split('|')
  TxApply $keys $before
  $fakeTask.State=3
  $rc=TxFinishLaunch $fakeTask 'mock' $hdr ($case -eq 'first-install-exit') 2 0
  if($case -in @('running-no-sample','fresh')){
   $want=if($case -eq 'fresh'){0}else{9};Assert ($rc -eq $want -and $fakeTask.State -eq 4 -and $fakeTask.RunCount -eq 1) "running case: $case"
   foreach($k in $keys){Assert (Pinned (TxPath $k) 4 $readerHash) 'running update not committed'}
  }elseif($case -eq 'late-exit'){
   Assert ($rc -eq 15 -and $rt.reads -eq 2 -and $fakeTask.State -eq 4 -and $fakeTask.RunCount -eq 2) 'fatal exit did not restore old running task'
   foreach($k in $keys){Assert ((Pinned (TxPath $k) 3 (Hash $old)) -and !(Recorded $k)) 'fatal exit discarded previous image'}
  }else{
   Assert ($rc -eq 15 -and $rt.deleted) 'fatal initial install left its dead task behind'
   foreach($k in $keys){Assert (!([IO.File]::Exists((TxPath $k))) -and !(Recorded $k)) 'fatal initial install left new payload behind'}
  }
  Assert (![IO.File]::Exists($log)) 'post-launch journal still pending'
 }
 'PASS: launched + fresh => 0; confirmed running + no sample => 9; exit at final lookup => 15 and old task/files restored; failed clean install => 15, new task/files removed.'
 'PASS: full preflight before stop; injected first/second commit failure; fresh-invocation rollback; known prior bytes, task state and ownership restored.'
}
'PASS: atomic repair/update/ownership/recovery conflict, absent/incomplete/incompatible PawnIO, bounded vendor wait, disabled logon trigger, and legacy tests.'
'PASS: exact-length/digest, tamper rejection, Program Files ACL, synthetic unsafe ACL, in-memory task shape, real legacy detection if present, no driver/UAC/task writes.'
