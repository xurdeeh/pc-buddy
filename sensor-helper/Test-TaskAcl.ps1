# Pure descriptor regression; no scheduler service, UAC, actual task or driver.
$ErrorActionPreference='Stop'
$source=[IO.File]::ReadAllText((Join-Path $PSScriptRoot 'setup\Administrative.ps1.in'))
$tokens=$null;$errors=$null;$tree=[Management.Automation.Language.Parser]::ParseInput($source,[ref]$tokens,[ref]$errors)
$fn=$tree.Find({param($n)$n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -ceq 'SecureTask'},$true)
if(!$fn){throw 'Missing task ACL validator'}
. ([ScriptBlock]::Create($fn.Extent.Text))
$trusted=@('S-1-5-18','S-1-5-32-544','S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')
$sid='S-1-5-21-1-2-3-1001'
$task=[pscustomobject]@{Sddl=''}
$task|Add-Member -MemberType ScriptMethod -Name GetSecurityDescriptor -Value {param($ignore)$this.Sddl}
$prefix='O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)'
foreach($allowed in 'FR','FX','FRFX'){
 $task.Sddl=$prefix+'(A;;'+$allowed+';;;'+$sid+')';SecureTask $task
}
foreach($denied in 'FW','FA','0x2','0x4','0x10','0x40','0x100','0x10000','0x40000','0x80000','0x40000000','0x10000000'){
 $task.Sddl=$prefix+'(A;;'+$denied+';;;'+$sid+')';$failed=$false
 try{SecureTask $task}catch{if($_.Exception.Message -eq 'task writable'){$failed=$true}else{throw}}
 if(!$failed){throw ('Unsafe task access accepted: '+$denied)}
}
$task.Sddl='O:'+$sid+'G:BAD:P(A;;FRFX;;;'+$sid+')';$failed=$false
try{SecureTask $task}catch{if($_.Exception.Message -eq 'task owner'){$failed=$true}else{throw}}
if(!$failed){throw 'Untrusted task owner accepted'}
Write-Output 'PASS: read/run accepted; writes, deletion, ACL changes and foreign owners rejected'
