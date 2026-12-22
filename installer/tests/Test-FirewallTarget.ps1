# Windows-only. No UAC, actual network discovery, MSI, or firewall changes.
[CmdletBinding()]param()
$ErrorActionPreference='Stop'
$VerbosePreference='Continue'
$root=[IO.Path]::Combine([IO.Path]::GetTempPath(),('pcbuddy-fw-guard-'+[guid]::NewGuid().ToString('N')))
$owned=$false;$linkCreated=$false
$fw=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\src\Firewall.ps1')).Path
. (Join-Path $PSScriptRoot '..\src\FirewallPins.ps1')
$dir=Join-Path $root 'folder with spaces'
$file=Join-Path $dir 'PocketPCRemote.exe';$wrong=Join-Path $dir 'Other.exe'
$link=Join-Path $root 'alias'
$guardTestState=@{reads=0;locked=$false;checks=0}
# A valid identity may reach network selection; return Public to stop there.
function Get-NetAdapter {param([switch]$Physical)
 $guardTestState.reads++
 $guardTestState.locked=$false
 try{$probe=[IO.File]::Open($Target,[IO.FileMode]::Open,[IO.FileAccess]::Write,[IO.FileShare]::ReadWrite);$probe.Dispose()}
 catch [IO.IOException]{if(($_.Exception.HResult -band 0xffff) -ne 32){throw};$guardTestState.locked=$true}
 [pscustomobject]@{Status='Up';Name='FixtureNIC';ifIndex=77}
}
function Get-NetIPConfiguration {param($InterfaceIndex)
 [pscustomobject]@{IPv4DefaultGateway='fixture';IPv4Address=@([pscustomobject]@{AddressState='Preferred';IPAddress='192.168.10.22';PrefixLength=24})}
}
function Get-NetConnectionProfile {param($InterfaceIndex) [pscustomobject]@{NetworkCategory='Public'}}
$forbidden=@('Get-NetFirewallRule','Get-NetFirewallApplicationFilter','Get-NetFirewallAddressFilter','Get-NetFirewallPortFilter','Get-NetFirewallInterfaceFilter','Set-NetFirewallAddressFilter','New-NetFirewallRule')
$allowed=@('Get-NetAdapter','Get-NetIPConfiguration','Get-NetConnectionProfile')+$forbidden
$ast=[System.Management.Automation.Language.Parser]::ParseFile($fw,[ref]$null,[ref]$null)
foreach($node in $ast.FindAll({param($n)$n -is [System.Management.Automation.Language.CommandAst]},$true)){
 $c=$node.GetCommandName();if($c -match '^[^-]+-Net' -and $c -notin $allowed){throw ('Unmocked network operation '+$c)}
}
foreach($c in $forbidden){Set-Item -Path ('function:'+$c) -Value {throw 'Firewall provider must not be called by target fixtures'}}
function Check($condition,$name){if(!$condition){throw ('FAILED: '+$name)};$guardTestState.checks++;Write-Output ('PASS '+$name)}
function Case([string]$name,$Target,$ExpectedSha256,$expected,$reads){
 $before=$guardTestState.reads
 & $fw
 Check ($LASTEXITCODE -eq $expected -and ($guardTestState.reads-$before) -eq $reads) ($name+" [exit="+$LASTEXITCODE+"; networkReads="+($guardTestState.reads-$before)+"]")
}
try{
 if([IO.Directory]::Exists($root)){throw 'Temp collision'}
 [void][IO.Directory]::CreateDirectory($root);$owned=$true
 [void][IO.Directory]::CreateDirectory($dir)
 [IO.File]::WriteAllText($file,'non-executable fixture for SHA-256 verification')
 [IO.File]::Copy($file,$wrong)
 $digest=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
 $PSModuleAutoloadingPreference='None'
 Case 'canonical path and matching digest reach mocked Public network' $file $digest 12 1
 Check $guardTestState.locked 'main executable held read-only during network selection'
 $probe=[IO.File]::Open($file,[IO.FileMode]::Open,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None);$probe.Dispose()
 Check $true 'target pin released after Public early exit'
 Case 'lowercase digest is equivalent' $file $digest.ToLowerInvariant() 12 1
 Case 'digest mismatch refused before network discovery' $file ('0'*64) 1 0
 Case 'missing digest refused' $file $null 1 0
 Case 'malformed digest refused' $file ('Z'*64) 1 0
 Case 'newline-suffixed digest refused' $file ($digest+[char]10) 1 0
 Case 'different executable name refused despite matching contents' $wrong $digest 1 0
 Case 'noncanonical components refused' ($dir+'\..\'+[IO.Path]::GetFileName($dir)+'\PocketPCRemote.exe') $digest 1 0
 Case 'relative path refused' 'PocketPCRemote.exe' $digest 1 0
 Case 'device namespace refused' ('\\?\'+$file) $digest 1 0
 Case 'UNC path refused' '\\example.invalid\test\PocketPCRemote.exe' $digest 1 0
 Case 'alternate stream syntax refused' ($file+':data') $digest 1 0
 # Both target and the junction below are owned disposable fixture directories.
 [void](New-Item -ItemType Junction -Path $link -Target $dir);$linkCreated=$true
 Case 'junction ancestor refused before network discovery' (Join-Path $link 'PocketPCRemote.exe') $digest 1 0
 Write-Output ("PASS total: "+$guardTestState.checks)
}finally{
 if($owned){
  if($linkCreated){[IO.Directory]::Delete($link,$false)}
  if([IO.File]::Exists($wrong)){[IO.File]::Delete($wrong)}
  if([IO.File]::Exists($file)){[IO.File]::Delete($file)}
  if([IO.Directory]::Exists($dir)){[IO.Directory]::Delete($dir,$false)}
  [IO.Directory]::Delete($root,$false)
 }
}

