# Fixture-only Windows PowerShell STA check. Never performs installation, discovery, network grants, or elevation.
[CmdletBinding()]param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
$a=[Reflection.Assembly]::LoadFile((Resolve-Path -LiteralPath $Setup).Path)
$flags=[Reflection.BindingFlags]'Public,NonPublic,Instance'
$stat=[Reflection.BindingFlags]'Public,NonPublic,Static'
$brand=$a.GetType('Brand');if(!$brand -or ![bool]$brand.GetField('Fixture',$stat).GetRawConstantValue()){throw 'QA setup required'}
$w=$a.GetType('Wizard');$homeType=$w.GetNestedType('PublicHome',[Reflection.BindingFlags]'NonPublic')
$packet='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:192.168.10.0/24:192.168.10.1 192.168.10.22 '
$candidateHome=$homeType.GetMethod('Parse',$stat).Invoke($null,@($packet));if(!$candidateHome){throw 'Fixture not parsed'}
$form=[Activator]::CreateInstance($w)
function Field($name){return $w.GetField($name,$flags).GetValue($form)}
try {
 $lan=Field 'lan';$dhcp=Field 'dhcp';$info=Field 'info';$install=Field 'install'
 if($dhcp.Checked -or $dhcp.Enabled -or $form.Controls.Contains($dhcp)){throw 'Must not offer DHCP before public discovery'}
 $w.GetField('visiblePublic',$flags).SetValue($form,$candidateHome)
 $w.GetMethod('ShowDhcpOption',$flags).Invoke($form,@($candidateHome))
 if($dhcp.Checked -or $dhcp.Enabled -or !$form.Controls.Contains($dhcp) -or $dhcp.Text -notmatch '192.168.10.0/24'){throw 'Dynamic consent not separately presented and default OFF'}
 foreach($c in $form.Controls){if($c -ne $dhcp -and $c.Bounds.IntersectsWith($dhcp.Bounds)){throw 'Overlapping controls in wizard'}}
 if($install.Bottom -gt $form.ClientSize.Height){throw 'Install button clipped'}
 $lan.Checked=$true;if(!$dhcp.Enabled -or $dhcp.Checked){throw 'Public /32 must not imply dynamic consent'}
 $dhcp.Checked=$true;if($info.Text -notmatch '192.168.10.0/24' -or $info.Text -notmatch 'TCP 47823'){throw 'Must disclose network bounds'}
 $lan.Checked=$false;if($dhcp.Enabled -or $dhcp.Checked){throw 'Revoked parent selection must cancel dynamic selection'}
 if($w.GetMethod('RepairPublicHome',$stat).Invoke($null,@()) -ne 13){throw 'Fixture must block live repair'}
 'PASS: dynamic network wizard defaults, consent transitions, exact scope disclosure, bounds and fixture repair gate.'
} finally {$form.Dispose()}
