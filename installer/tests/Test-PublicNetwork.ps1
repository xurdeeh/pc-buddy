# Mock-only: no real adapters, COM/WinRT, firewall calls, IPC, or install.
$ErrorActionPreference='Stop'
$root=Join-Path $PSScriptRoot '..\src'
. (Join-Path $root 'PublicNetwork.ps1')
. (Join-Path $root 'PublicFirewall.ps1')
$allowed=@('Get-NetAdapter','Get-NetIPConfiguration','Get-NetConnectionProfile','Get-NetFirewallRule','Get-NetFirewallApplicationFilter','Get-NetFirewallAddressFilter','Get-NetFirewallPortFilter','Get-NetFirewallInterfaceFilter','New-NetFirewallRule','Remove-NetFirewallRule')
foreach($name in @('PublicNetwork.ps1','PublicFirewall.ps1','PublicFirewallEntry.ps1')){
 $ast=[Management.Automation.Language.Parser]::ParseFile((Join-Path $root $name),[ref]$null,[ref]$null)
 foreach($n in $ast.FindAll({param($n)$n -is [Management.Automation.Language.CommandAst]},$true)){
  $cmd=$n.GetCommandName();if($cmd -match '^[^-]+-Net' -and $cmd -notin $allowed){throw ('Unmocked network cmdlet: '+$cmd)}
 }
}
$PSModuleAutoLoadingPreference='None'
$path='C:\Fixture\PC Buddy\PocketPCRemote.exe';$scope='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:192.168.10.0/24:192.168.10.1';$ip='192.168.10.22'
$t=@{tests=0;rule=$null;creates=0;deletes=0;reads=0;grant=0;profile='Public';it=6;gateway='192.168.10.1';address=$ip;label='Home';netId=[guid]'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb';adId=[guid]'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa';bits=24;duplicate=$false;virtual=$false;hardware=$true;changeAt=0;protected=$true;shadowActive=$false}
function Reset-Fixture {$t.rule=$null;$t.creates=0;$t.deletes=0;$t.reads=0;$t.grant=0;$t.changeAt=0;$t.shadowActive=$false}
function Read-ConnectedNetworkId($adapter){return $t.netId}
function Get-NetAdapter {param([switch]$Physical)
 $t.reads++;$n=[pscustomobject]@{Status='Up';Name='Fixture Ethernet';ifIndex=77;HardwareInterface=$t.hardware;InterfaceType=$t.it;Virtual=$t.virtual;InterfaceGuid=$t.adId}
 $n;if($t.duplicate){$n}
}
function Get-NetIPConfiguration {param($InterfaceIndex)
 $ip2=if($t.changeAt -ne 0 -and $t.reads -ge $t.changeAt){'192.168.10.99'}else{$t.address}
 [pscustomobject]@{IPv4Address=@([pscustomobject]@{AddressState='Preferred';IPAddress=$ip2;PrefixLength=$t.bits});IPv4DefaultGateway=@([pscustomobject]@{NextHop=$t.gateway})}
}
function Get-NetConnectionProfile {param($InterfaceIndex) [pscustomobject]@{NetworkCategory=$t.profile;Name=$t.label}}
function Confirm-PublicPath($path,$sid){if(!$t.protected){throw 'Unprotected path'}}
function Get-NetFirewallRule {param($PolicyStore,$Name,$ErrorAction) if($null -ne $t.rule -and $t.rule.Name -ceq $Name){if($t.shadowActive -and $PolicyStore -eq 'ActiveStore'){$active=$t.rule.PSObject.Copy();$active.LocalAddress='Any';return $active};$t.rule}}
function New-NetFirewallRule {param($PolicyStore,$Name,$DisplayName,$Group,$Direction,$Action,$Enabled,$Profile,$Program,$Protocol,$LocalPort,$LocalAddress,$RemoteAddress,$InterfaceAlias,$EdgeTraversalPolicy,$ErrorAction)
 $t.creates++;$fields=@{};foreach($k in $PSBoundParameters.Keys){$fields[$k]=$PSBoundParameters[$k]};$fields.InstanceID=$Name;$t.rule=[pscustomobject]$fields;$t.rule
}
function Get-NetFirewallApplicationFilter {process{[pscustomobject]@{Program=$_.Program}}}
function Get-NetFirewallAddressFilter {process{[pscustomobject]@{LocalAddress=$_.LocalAddress;RemoteAddress=$_.RemoteAddress}}}
function Get-NetFirewallInterfaceFilter {process{[pscustomobject]@{InterfaceAlias=$_.InterfaceAlias}}}
function Get-NetFirewallPortFilter {process{[pscustomobject]@{LocalPort=$_.LocalPort;RemotePort='Any';Protocol=$_.Protocol}}}
function Remove-NetFirewallRule {param($ErrorAction) process{if($_.Name -cne $t.rule.Name){throw 'Wrong deleted rule'};$t.deletes++;$t.rule=$null}}
function Check([bool]$ok,$test){if(!$ok){throw ('FAIL: '+$test)};$t.tests++;('PASS: '+$test)}
function Attempt($sc,$local,$accept){try{Set-VerifiedPublicRule $path $sc $local 'S-1-5-21-99' {$t.grant++;return $accept};return $true}catch{return $false}}
$n=Read-PublicNetwork
Check ($n.Scope -ceq $scope -and $n.Ip -ceq $ip -and $n.Dotted -ceq '192.168.10.0/255.255.255.0') 'network identity is canonical and includes both GUIDs, subnet, gateway'
foreach($case in @(@('profile','Private'),@('profile','DomainAuthenticated'),@('it',71),@('virtual',$true),@('hardware',$false),@('duplicate',$true),@('gateway','192.168.1.1'),@('gateway',$ip),@('gateway','192.168.10.0'),@('address','192.168.10.255'),@('bits',15),@('bits',31),@('netId',[guid]::Empty),@('adId',[guid]::Empty))){
 $key=$case[0];$old=$t[$key];$t[$key]=$case[1];$failed=$false;try{$null=Read-PublicNetwork}catch{$failed=$true};$t[$key]=$old
 Check $failed ('unsupported/ambiguous state rejected: '+$key)
}
Reset-Fixture
Check (!(Attempt '' $ip $true) -and $t.creates -eq 0 -and $t.grant -eq 0) 'absent explicit scope rejected'
Check (!(Attempt ($scope.Replace('bbb','ccc')) $ip $true) -and $t.creates -eq 0) 'different network GUID rejected'
Check (!(Attempt $scope '192.168.10.99' $true) -and $t.creates -eq 0) 'different local IP rejected'
$t.protected=$false;Check (!(Attempt $scope $ip $true) -and $t.creates -eq 0) 'replaceable EXE never gains a persistent Public rule';$t.protected=$true
Check ((Attempt $scope $ip $true) -and $t.creates -eq 1 -and $t.grant -eq 1) 'exact readback precedes user grant'
$r=$t.rule
Check ($r.Name.StartsWith('PocketPCRemote-Approved-Ethernet-') -and $r.Group -ceq 'PC Buddy Public Ethernet' -and $r.Profile -ceq 'Public' -and $r.Direction -ceq 'Inbound' -and $r.Action -ceq 'Allow' -and $r.Enabled -ceq 'True' -and $r.Program -ceq $path -and $r.Protocol -ceq 'TCP' -and $r.LocalPort -eq 47823 -and $r.InterfaceAlias -ceq 'Fixture Ethernet' -and $r.LocalAddress -ceq $ip -and $r.RemoteAddress -ceq '192.168.10.0/24' -and $r.EdgeTraversalPolicy -ceq 'Block') 'new rule has separate name/group and exact filters'
Check ((Attempt $scope $ip $true) -and $t.creates -eq 1 -and $t.deletes -eq 0) 'matching pre-existing rule reused without mutation'
Check (!(Attempt $scope $ip $false) -and $t.deletes -eq 0) 'failed grant preserves exact pre-existing rule'
$r.Group='Foreign';Check (!(Attempt $scope $ip $true) -and $t.deletes -eq 0 -and $t.creates -eq 1) 'foreign same-name rule never adopted, updated or removed'
$r.Group='PC Buddy Public Ethernet';$r.RemoteAddress='Any';Check (!(Attempt $scope $ip $true) -and $t.deletes -eq 0 -and $t.creates -eq 1) 'broad same-name rule never adopted, updated or removed'
Reset-Fixture;Check (!(Attempt $scope $ip $false) -and $t.creates -eq 1 -and $t.deletes -eq 1 -and $null -eq $t.rule) 'grant rejection rolls back only this new exact rule'
Reset-Fixture;$t.changeAt=2;Check (!(Attempt $scope $ip $true) -and $t.creates -eq 0 -and $t.grant -eq 0) 'network change before create makes no changes'
Reset-Fixture;$t.changeAt=3;Check (!(Attempt $scope $ip $true) -and $t.creates -eq 1 -and $t.deletes -eq 1 -and $t.grant -eq 0) 'network change after create rolls back before recording trust'
function Attempt-Dynamic($sc,$local,$accept){try{Set-VerifiedPublicRule $path $sc $local 'S-1-5-21-99' {$t.grant++;return $accept} -Dynamic;return $true}catch{return $false}}
Reset-Fixture;$t.address=$ip
Check ((Attempt-Dynamic $scope $ip $true) -and $t.creates -eq 1 -and $t.grant -eq 1) 'scope-bound DHCP permission requires complete successful grant'
$d=$t.rule
Check ($d.Group -ceq 'PC Buddy DHCP Ethernet' -and $d.Name.StartsWith('PocketPCRemote-DHCP-Ethernet-') -and $d.Name -cne $r.Name -and $d.Profile -ceq 'Public' -and $d.Direction -ceq 'Inbound' -and $d.Action -ceq 'Allow' -and $d.Enabled -ceq 'True' -and $d.Program -ceq $path -and $d.Protocol -ceq 'TCP' -and $d.LocalPort -eq 47823 -and $d.InterfaceAlias -ceq 'Fixture Ethernet' -and $d.LocalAddress -ceq $n.Cidr -and $d.RemoteAddress -ceq $n.Cidr -and $d.EdgeTraversalPolicy -ceq 'Block') 'dynamic grant uses distinct rule with exact local and remote CIDR and ordinary restrictions'
$t.address='192.168.10.23'
Check ((Attempt-Dynamic $scope $t.address $true) -and $t.creates -eq 1 -and $t.deletes -eq 0) 'same home new DHCP address reuses exact dynamic rule'
Check (!(Attempt-Dynamic $scope $ip $true) -and $t.creates -eq 1) 'stale address from consent screen rejected even for dynamic rule'
$t.address=$ip
Check (!(Attempt-Dynamic $scope.Replace('bbb','ccc') $ip $true) -and $t.creates -eq 1) 'new network identity cannot inherit dynamic rule'
foreach($field in @('LocalAddress','RemoteAddress','InterfaceAlias','Group','Program','Profile','LocalPort','EdgeTraversalPolicy')) {
 $old=$d.$field;$d.$field='Any';Check (!(Attempt-Dynamic $scope $ip $true) -and $t.creates -eq 1 -and $t.deletes -eq 0) ('foreign or wider dynamic rule rejected: '+$field);$d.$field=$old
}
Check (!(Attempt-Dynamic $scope $ip $false) -and $t.deletes -eq 0) 'cancel leaves exact existing dynamic rule intact'
Reset-Fixture;Check (!(Attempt-Dynamic $scope $ip $false) -and $t.creates -eq 1 -and $t.deletes -eq 1) 'cancel rolls back only newly created dynamic rule'
Reset-Fixture;$t.changeAt=3;Check (!(Attempt-Dynamic $scope $ip $true) -and $t.grant -eq 0 -and $t.deletes -eq 1) 'DHCP changes during dynamic grant abort before commit and roll back'
Reset-Fixture;$t.shadowActive=$true;Check (!(Attempt-Dynamic $scope $ip $true) -and $t.grant -eq 0 -and $t.creates -eq 1 -and $t.deletes -eq 1) 'broader ActiveStore filter cannot grant and triggers rollback'
"PASS total: "+$t.tests
