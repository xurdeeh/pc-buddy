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
 if($bits -lt 16 -or $bits -gt 30 -or $f.profile -notin @('Public','Private')){throw 'Unsupported network'}
 $oct=[Net.IPAddress]::Parse($ip).GetAddressBytes()
 for($i=0;$i -lt 4;$i++){$used=[Math]::Max(0,[Math]::Min(8,$bits-8*$i));$mask=if($used -eq 0){0}else{(0xff -shl (8-$used)) -band 0xff};$oct[$i]=$oct[$i] -band $mask}
 $cidr=([Net.IPAddress]::new($oct)).ToString()+'/'+$bits
 $name='PocketPCRemote-Installed-LAN-'+([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($p.ToUpperInvariant()))).Replace('-','').Substring(0,16))
 function ExactRule($r,$program){
  if(!$r -or $r.Enabled -ne 'True' -or $r.Direction -ne 'Inbound' -or $r.Action -ne 'Allow' -or $r.Profile.ToString() -ne $f.profile -or $r.EdgeTraversalPolicy -ne 'Block'){return $false}
  $ap=$r|Get-NetFirewallApplicationFilter;$addr=$r|Get-NetFirewallAddressFilter;$port=$r|Get-NetFirewallPortFilter;$ifc=$r|Get-NetFirewallInterfaceFilter
  return ($ap.Program -eq $program -and (@($addr.LocalAddress) -join ',') -eq $ip -and (@($addr.RemoteAddress) -join ',') -in @($cidr,$(if($bits -eq 24){$cidr.Replace('/24','/255.255.255.0')}else{$cidr})) -and (@($ifc.InterfaceAlias) -join ',') -eq $f.nic.Name -and $port.Protocol -eq 'TCP' -and (@($port.LocalPort) -join ',') -eq '47823')
 }
 $ours=Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue
 if($ours){if(ExactRule $ours $p){exit 0};throw 'Existing rule differs; refusing to alter it'}
 if($f.profile -eq 'Public'){
   $old=Get-NetFirewallRule -Name 'PocketPCRemote-LAN-47823' -ErrorAction SilentlyContinue
   $oldProgram=if($old){($old|Get-NetFirewallApplicationFilter).Program}else{''}; if(!$oldProgram -or ![IO.Path]::IsPathRooted($oldProgram) -or [IO.Path]::GetFileName($oldProgram) -ne 'PocketPCRemote.exe' -or !(ExactRule $old $oldProgram)){throw 'Public profile without a matching tightly scoped legacy rule'}
 }
 New-NetFirewallRule -Name $name -DisplayName 'PC Buddy: домашняя сеть (установленная версия)' -Group 'PC Buddy LAN' -Direction Inbound -Action Allow -Enabled True -Profile $f.profile -Program $p -Protocol TCP -LocalPort 47823 -LocalAddress $ip -RemoteAddress $cidr -InterfaceAlias $f.nic.Name -EdgeTraversalPolicy Block | Out-Null
 exit 0
} catch {exit 1}
