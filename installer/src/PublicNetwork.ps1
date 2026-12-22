# Pure discovery: no writes, socket, elevation, firewall, or profile changes.
function Read-ConnectedNetworkId([guid]$adapter){
 $api=[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime]
 $profiles=@($api::GetConnectionProfiles() | Where-Object {
  $_.NetworkAdapter -and $_.NetworkAdapter.NetworkAdapterId -eq $adapter -and
   $_.GetNetworkConnectivityLevel().ToString() -ne 'None'
 })
 if($profiles.Count -ne 1){throw 'Ambiguous connected profile'}
 return [guid]$profiles[0].NetworkAdapter.NetworkItem.NetworkId
}
function Read-PublicNetwork {
 $found=@()
 foreach($nic in @(Get-NetAdapter -Physical | Where-Object {$_.Status -eq 'Up'})){
  $config=Get-NetIPConfiguration -InterfaceIndex $nic.ifIndex
  if(@($config.IPv4DefaultGateway | Where-Object {$_}).Count -gt 0){$found+=@(@{nic=$nic;config=$config})}
 }
 if($found.Count -ne 1){throw 'No unique routed physical interface'}
 $n=$found[0].nic;$c=$found[0].config
 if([int]$n.InterfaceType -ne 6 -or !$n.HardwareInterface -or $n.Virtual -or !$n.Name -or $n.Name -match '[\[\]*?\x00-\x1f]'){throw 'Not physical Ethernet'}
 $profile=@(Get-NetConnectionProfile -InterfaceIndex $n.ifIndex)
 if($profile.Count -ne 1 -or $profile[0].NetworkCategory.ToString() -ne 'Public'){throw 'Not a public profile'}
 $addr=@($c.IPv4Address | Where-Object {$_.AddressState -eq 'Preferred'});$gw=@($c.IPv4DefaultGateway)
 if($addr.Count -ne 1 -or $gw.Count -ne 1){throw 'Ambiguous IPv4 configuration'}
 $ip=[Net.IPAddress]::Parse($addr[0].IPAddress);$router=[Net.IPAddress]::Parse($gw[0].NextHop);$bits=[int]$addr[0].PrefixLength
 $b=$ip.GetAddressBytes();$g=$router.GetAddressBytes()
 if($b.Length -ne 4 -or $g.Length -ne 4 -or $bits -lt 16 -or $bits -gt 30 -or $ip.Equals($router) -or !($b[0] -eq 10 -or ($b[0] -eq 172 -and $b[1] -in (16..31)) -or ($b[0] -eq 192 -and $b[1] -eq 168))){throw 'Unsupported subnet'}
 $net=[byte[]]@(0,0,0,0);$mask=[byte[]]@(0,0,0,0);$bcast=[byte[]]@(0,0,0,0)
 for($i=0;$i -lt 4;$i++){
  $k=[Math]::Max(0,[Math]::Min(8,$bits-8*$i));$mask[$i]=(255 -shl (8-$k)) -band 255
  $net[$i]=$mask[$i] -band $b[$i];if(($g[$i] -band $mask[$i]) -ne $net[$i]){throw 'Off-link gateway'}
  $bcast[$i]=$net[$i] -bor (255 -bxor $mask[$i])
 }
 $base=([Net.IPAddress]::new($net)).ToString();$end=([Net.IPAddress]::new($bcast)).ToString()
 if($ip.ToString() -in @($base,$end) -or $router.ToString() -in @($base,$end)){throw 'Invalid host/gateway'}
 $adapter=[guid]$n.InterfaceGuid;$id=Read-ConnectedNetworkId $adapter
 if($adapter -eq [guid]::Empty -or $id -eq [guid]::Empty){throw 'Missing network identity'}
 $cidr=$base+'/'+$bits
 [pscustomobject]@{Scope=($adapter.ToString('N')+':'+$id.ToString('N')+':'+$cidr+':'+$router.ToString());Ip=$ip.ToString();Cidr=$cidr;Dotted=($base+'/'+([Net.IPAddress]::new($mask)).ToString());Alias=$n.Name;Label=[string]$profile[0].Name}
}
