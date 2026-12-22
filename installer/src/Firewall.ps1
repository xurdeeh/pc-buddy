# Invoked only after an explicit opt-in and separate Windows UAC confirmation.
$ErrorActionPreference='Stop'
try {
 $env:PSModulePath=Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\Modules'
 $p=[IO.Path]::GetFullPath($Target)
 if([IO.Path]::GetFileName($p) -ne 'PocketPCRemote.exe' -or -not [IO.File]::Exists($p)){throw 'Invalid target'}
 if($p.StartsWith('\\') -or $p.Contains('"')){throw 'Invalid target path'}
 $nics=@(Get-NetAdapter -Physical | Where-Object {$_.Status -eq 'Up'})
 $found=@()
 foreach($nic in $nics){
   $cfg=Get-NetIPConfiguration -InterfaceIndex $nic.ifIndex
   if($null -eq $cfg.IPv4DefaultGateway){continue}
   $a=@($cfg.IPv4Address | Where-Object {$_.AddressState -eq 'Preferred' -and $_.IPAddress -match '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)'})
   if($a.Count -ne 1){continue}
   $found+=@([pscustomobject]@{nic=$nic;addr=$a[0];profile=(Get-NetConnectionProfile -InterfaceIndex $nic.ifIndex).NetworkCategory.ToString()})
 }
 if($found.Count -ne 1 -or $found[0].nic.Name -match '[\[\]*?]'){throw 'Ambiguous LAN network'}
 $f=$found[0];$ip=$f.addr.IPAddress;$bits=[int]$f.addr.PrefixLength
 # PC Buddy listens only on a trusted Private LAN. Never create or migrate a
 # public-profile rule, even if an old exact rule exists; leave legacy state untouched.
 if($f.profile -eq 'Public'){exit 12}
 if($bits -lt 16 -or $bits -gt 30 -or $f.profile -ne 'Private'){throw 'Unsupported network'}
 $oct=[Net.IPAddress]::Parse($ip).GetAddressBytes()
 for($i=0;$i -lt 4;$i++){$used=[Math]::Max(0,[Math]::Min(8,$bits-8*$i));$mask=if($used -eq 0){0}else{(0xff -shl (8-$used)) -band 0xff};$oct[$i]=$oct[$i] -band $mask}
 $network=([Net.IPAddress]::new($oct)).ToString();$cidr=$network+'/'+$bits
 $maskBytes=[byte[]]@(0,0,0,0);for($i=0;$i -lt 4;$i++){$used=[Math]::Max(0,[Math]::Min(8,$bits-8*$i));$maskBytes[$i]=(255 -shl (8-$used)) -band 255}
 $dotted=$network+'/'+([Net.IPAddress]::new($maskBytes)).ToString()
 $name='PocketPCRemote-Installed-LAN-'+([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($p.ToUpperInvariant()))).Replace('-','').Substring(0,16))
 function ExactRule($r,$program){
  if(!$r -or $r.Enabled -ne 'True' -or $r.Direction -ne 'Inbound' -or $r.Action -ne 'Allow' -or $r.Profile.ToString() -ne $f.profile -or $r.EdgeTraversalPolicy -ne 'Block'){return $false}
  $ap=$r|Get-NetFirewallApplicationFilter;$addr=$r|Get-NetFirewallAddressFilter;$port=$r|Get-NetFirewallPortFilter;$ifc=$r|Get-NetFirewallInterfaceFilter
  return ($ap.Program -eq $program -and (@($addr.LocalAddress) -join ',') -eq $ip -and (@($addr.RemoteAddress) -join ',') -in @($cidr,$dotted) -and (@($ifc.InterfaceAlias) -join ',') -eq $f.nic.Name -and $port.Protocol -eq 'TCP' -and (@($port.RemotePort) -join ',') -eq 'Any' -and (@($port.LocalPort) -join ',') -eq '47823')
 }
 # Repair only a private, persistent rule for THIS installation and physical interface.
 # A replaced or foreign rule must be inspected by the owner; never adopt it.
 function NarrowCidr([string]$local,[string]$range){
   if($local -notmatch '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)'){return $false}
   try{$l=[Net.IPAddress]::Parse($local);$parts=$range.Split('/');if($parts.Count -ne 2){return $false};$n=[Net.IPAddress]::Parse($parts[0]);$suffix=$parts[1]
    if($suffix.Contains('.')){$mask=([Net.IPAddress]::Parse($suffix).GetAddressBytes()|%{[Convert]::ToString($_,2).PadLeft(8,'0')}) -join '';if($mask -notmatch '^1{16,30}0+$'){return $false};$prefix=$mask.IndexOf('0')}else{$prefix=[int]$suffix}
    $ipb=$l.GetAddressBytes();$netb=$n.GetAddressBytes()
    if($prefix -lt 16 -or $prefix -gt 30 -or $ipb.Length -ne 4 -or $netb.Length -ne 4){return $false}
    for($i=0;$i -lt 4;$i++){$used=[Math]::Max(0,[Math]::Min(8,$prefix-8*$i));$m=(255 -shl (8-$used)) -band 255;if(($ipb[$i] -band $m) -ne $netb[$i]){return $false}};return $true
   }catch{return $false}
 }
 $ours=@(Get-NetFirewallRule -PolicyStore PersistentStore -Name $name -ErrorAction SilentlyContinue)
 if($ours.Count){
  if($ours.Count -ne 1 -or $ours[0].Group -cne 'PC Buddy LAN'){throw 'Not a managed rule'}
  $r=$ours[0];if(ExactRule $r $p){exit 0}
  if($f.profile -ne 'Private' -or $r.Profile.ToString() -ne 'Private' -or $r.Enabled -ne 'True' -or $r.Direction -ne 'Inbound' -or $r.Action -ne 'Allow' -or $r.EdgeTraversalPolicy -ne 'Block'){throw 'Foreign shape or non-private network'}
  $ap=$r|Get-NetFirewallApplicationFilter;$addr=$r|Get-NetFirewallAddressFilter;$port=$r|Get-NetFirewallPortFilter;$ifc=$r|Get-NetFirewallInterfaceFilter
  if($ap.Program -ne $p -or (@($ifc.InterfaceAlias) -join ',') -ne $f.nic.Name -or $port.Protocol -ne 'TCP' -or (@($port.LocalPort) -join ',') -ne '47823' -or (@($port.RemotePort) -join ',') -ne 'Any' -or !(NarrowCidr (@($addr.LocalAddress) -join ',') (@($addr.RemoteAddress) -join ','))){throw 'Foreign shape or broad addresses'}
  # One atomic filter operation. Never remove a rule or broaden profile/program/port.
  $addr|Set-NetFirewallAddressFilter -LocalAddress $ip -RemoteAddress $cidr -ErrorAction Stop|Out-Null
  $after=Get-NetFirewallRule -PolicyStore PersistentStore -Name $name -ErrorAction Stop
  if(!(ExactRule $after $p)){throw 'Updated rule did not match the requested LAN'};exit 0
 }
 New-NetFirewallRule -PolicyStore PersistentStore -Name $name -DisplayName 'PC Buddy: домашняя сеть (установленная версия)' -Group 'PC Buddy LAN' -Direction Inbound -Action Allow -Enabled True -Profile $f.profile -Program $p -Protocol TCP -LocalPort 47823 -LocalAddress $ip -RemoteAddress $cidr -InterfaceAlias $f.nic.Name -EdgeTraversalPolicy Block | Out-Null
 exit 0
} catch {Write-Verbose $_.Exception.Message;exit 1}
