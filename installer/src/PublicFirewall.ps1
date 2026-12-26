# Production invokes this only with installer-supplied values after the unchecked opt-in.
function Confirm-PublicPath($path,$sid) {
 $trusted=@(([Security.Principal.SecurityIdentifier]::new($sid)).Value,'S-1-5-18','S-1-5-32-544','S-1-3-0','S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')
 $item=[IO.FileInfo]::new($path);$leaf=$true;$dest=$item.Directory.FullName
 while($null -ne $item){
  $acl=Get-Acl -LiteralPath $item.FullName
  if($acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin $trusted){throw 'Untrusted owner'}
  $bits=0x100d0040
  if($leaf -or $item.FullName -ieq $dest){$bits=$bits -bor 0x40000116}
  foreach($ace in $acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])){
   if($ace.AccessControlType -eq 'Allow' -and !($ace.PropagationFlags -band 2) -and $ace.IdentityReference.Value -notin $trusted -and (([int]$ace.FileSystemRights) -band $bits)){throw 'Replaceable public target'}
  }
  if($leaf){$leaf=$false;$item=$item.Directory}else{$item=$item.Parent}
 }
}
function Set-VerifiedPublicRule($path,$scope,$ip,$sid,[scriptblock]$ready,[switch]$Dynamic) {
 Confirm-PublicPath $path $sid
 function Current {
  $now=Read-PublicNetwork
  if($now.Scope -cne $scope -or $now.Ip -cne $ip){throw 'Network changed'}
  return $now
 }
 $f=Current
 # Explicit opt-in only. Each policy has a distinct identity. Never adopt or widen a /32 rule.
 $group='PC Buddy Public Ethernet';$prefix='PocketPCRemote-Approved-Ethernet-';$key=$scope+"|"+$ip
 $locals=@($ip);$local=$ip;$title='PC Buddy: trusted home Ethernet (Public)'
 if($Dynamic){
  $group='PC Buddy DHCP Ethernet';$prefix='PocketPCRemote-DHCP-Ethernet-';$key=$scope
  $locals=@($f.Cidr,$f.Dotted);$local=$f.Cidr;$title='PC Buddy: trusted home DHCP Ethernet (Public)'
 }
 $sha=[Security.Cryptography.SHA256]::Create()
 try{$id=[BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($path.ToUpperInvariant()+"|"+$key))).Replace('-','')}finally{$sha.Dispose()}
 $name=$prefix+$id
 function Exact($r){
  if(!$r -or $r.Name -cne $name -or $r.Group -cne $group -or $r.Enabled -ne 'True' -or $r.Direction -ne 'Inbound' -or $r.Action -ne 'Allow' -or $r.Profile.ToString() -ne 'Public' -or $r.EdgeTraversalPolicy -ne 'Block'){return $false}
  $ap=@($r|Get-NetFirewallApplicationFilter);$a=@($r|Get-NetFirewallAddressFilter);$p=@($r|Get-NetFirewallPortFilter);$i=@($r|Get-NetFirewallInterfaceFilter)
  return ($ap.Count -eq 1 -and $a.Count -eq 1 -and $p.Count -eq 1 -and $i.Count -eq 1 -and $ap[0].Program -ieq $path -and (@($a[0].LocalAddress) -join ',') -cin $locals -and (@($a[0].RemoteAddress) -join ',') -in @($f.Cidr,$f.Dotted) -and (@($i[0].InterfaceAlias) -join ',') -ieq $f.Alias -and $p[0].Protocol -eq 'TCP' -and (@($p[0].LocalPort) -join ',') -eq '47823' -and (@($p[0].RemotePort) -join ',') -eq 'Any')
 }
 $created=$null;$committed=$false
 try{
  $old=@(Get-NetFirewallRule -PolicyStore PersistentStore -Name $name -ErrorAction SilentlyContinue)
  if($old.Count -gt 1 -or ($old.Count -eq 1 -and !(Exact $old[0]))){throw 'Unmanaged rule'}
  if(!$old.Count){
   $f=Current
   $created=New-NetFirewallRule -PolicyStore PersistentStore -Name $name -DisplayName $title -Group $group -Direction Inbound -Action Allow -Enabled True -Profile Public -Program $path -Protocol TCP -LocalPort 47823 -LocalAddress $local -RemoteAddress $f.Cidr -InterfaceAlias $f.Alias -EdgeTraversalPolicy Block -ErrorAction Stop
  }
  foreach($store in @('PersistentStore','ActiveStore')){
   $rules=@(Get-NetFirewallRule -PolicyStore $store -Name $name -ErrorAction Stop)
   if($rules.Count -ne 1 -or !(Exact $rules[0])){throw 'Rule not confirmed'}
  }
  $after=Current;if($after.Alias -ine $f.Alias){throw 'Interface changed'}
  $committed=[bool](& $ready)
  if(!$committed){throw 'User grant not committed'}
 }finally{
  if(!$committed -and $null -ne $created){
   $ours=@(Get-NetFirewallRule -PolicyStore PersistentStore -Name $name -ErrorAction SilentlyContinue)
   if($ours.Count -eq 1 -and $ours[0].InstanceID -and $ours[0].InstanceID -ceq $created.InstanceID -and (Exact $ours[0])){
    $ours[0]|Remove-NetFirewallRule -ErrorAction Stop
   }
  }
 }
}
