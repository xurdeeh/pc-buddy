[CmdletBinding()]
param(
 [string]$ServerExe,[string]$UpdaterExe,[string]$Icon,
 [string]$ProductName='PC Buddy',[string]$Version,
 [switch]$TestFixture,[string]$FixtureFamily,[string]$SensorSetup,[string]$SensorSha256,[switch]$PublicRelease,[switch]$SensorFixture,[string]$LicensesDir,[switch]$WithoutSensor,[string]$OutputDirectory
)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot;$src=Join-Path $PSScriptRoot 'src'
if(!$Version){$cargo=[IO.File]::ReadAllText((Join-Path $root 'server\Cargo.toml'));if($cargo -notmatch '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$'){throw 'Cannot determine package version'};$Version=$Matches[1]}
if(!$ServerExe){$ServerExe=Join-Path $root 'server\target\release\pocket-pc-remote.exe'}
if(!$UpdaterExe){$UpdaterExe=Join-Path $root 'server\target\release\PocketPCRemoteUpdate.exe'}
if(!$Icon){$Icon=Join-Path $root 'server\assets\signal.ico'}
if($Version -notmatch '^\d{1,3}\.\d{1,3}\.\d{1,4}$' -or $ProductName -notmatch '^[\p{L}\d][\p{L}\d _-]{1,39}$'){throw 'Invalid brand/version'}
$csc=Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$cab=Join-Path $env:SystemRoot 'System32\makecab.exe'
if($PublicRelease -and $TestFixture){throw 'Cannot package test payloads in a public release'}
if($PublicRelease -and $WithoutSensor){throw 'Public releases must include the verified optional CPU sensor setup; use a local build for a base-only package.'}
if($WithoutSensor -and ($SensorSetup -or $SensorSha256 -or $SensorFixture)){throw 'A base installer cannot include a sensor bootstrap'}
if($PublicRelease -and !$WithoutSensor -and !$SensorSetup){$SensorSetup=Join-Path $root 'sensor-helper\dist\PC-Buddy-Sensor-Setup.exe'}
if($SensorFixture -and !$TestFixture){throw 'Test sensor requires a fixture'}
$work=Join-Path (Join-Path $PSScriptRoot 'build') ([guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($work)|Out-Null
function Run($program,$argv){
 & $program @argv
 if($LASTEXITCODE -ne 0){throw "$([IO.Path]::GetFileName($program)) failed ($LASTEXITCODE)"}
}
function SaveUtf8($file,$value){[IO.File]::WriteAllText($file,$value,[Text.UTF8Encoding]::new($true))}
$localIcon=Join-Path $work 'App.ico'
if($TestFixture){
 Add-Type -AssemblyName System.Drawing
 $stream=[IO.File]::Open($localIcon,'CreateNew');try{[Drawing.SystemIcons]::Application.Save($stream)}finally{$stream.Dispose()}
 SaveUtf8 (Join-Path $work 'Fixture.cs') ('[assembly:System.Reflection.AssemblyVersion("'+ $Version +'.0")]internal static class Fixture { public static int Main(){return 0;} }')
 Run $csc @('/nologo','/target:winexe',"/out:$work\PocketPCRemote.exe","$work\Fixture.cs")
 SaveUtf8 (Join-Path $work 'HelperFixture.cs') ('[assembly:System.Reflection.AssemblyVersion("'+$Version+'.0")]internal static class Fixture { public static int Main(){return 0;} }')
 Run $csc @('/nologo','/target:winexe',"/out:$work\PocketPCRemoteUpdate.exe","$work\HelperFixture.cs")
}else{
 foreach($p in @($ServerExe,$UpdaterExe,$Icon)){if(!(Test-Path -LiteralPath $p -PathType Leaf)){throw "Release input missing: $p"}}
 $ver=[Diagnostics.FileVersionInfo]::GetVersionInfo((Resolve-Path -LiteralPath $ServerExe).Path)
 $serverVersion=('{0}.{1}.{2}' -f $ver.FileMajorPart,$ver.FileMinorPart,$ver.FileBuildPart)
 if($serverVersion -ne $Version){throw "MSI version $Version does not match Windows app $serverVersion"}
 $updaterInfo=[Diagnostics.FileVersionInfo]::GetVersionInfo((Resolve-Path -LiteralPath $UpdaterExe).Path)
 if(('{0}.{1}.{2}' -f $updaterInfo.FileMajorPart,$updaterInfo.FileMinorPart,$updaterInfo.FileBuildPart) -ne $Version){throw 'Updater PE version differs from chosen MSI version'}
 Copy-Item -LiteralPath $ServerExe -Destination (Join-Path $work 'PocketPCRemote.exe')
 Copy-Item -LiteralPath $UpdaterExe -Destination (Join-Path $work 'PocketPCRemoteUpdate.exe')
 Copy-Item -LiteralPath $Icon -Destination $localIcon
}
if($SensorFixture){
 $SensorSetup=Join-Path $work 'SensorFixture.exe'
 SaveUtf8 (Join-Path $work 'SensorFixture.cs') 'internal static class Fixture { public static int Main(string[] a){if(a.Length==0)return 0;if(a.Length==1&&a[0]=="--remove")return 0;return 2;} }'
 Run $csc @('/nologo','/target:winexe',"/out:$SensorSetup","$work\SensorFixture.cs")
 $SensorSha256=(Get-FileHash -LiteralPath $SensorSetup -Algorithm SHA256).Hash
}
$hasSensor=!([string]::IsNullOrWhiteSpace($SensorSetup))
if($hasSensor){
 if(!$SensorSha256 -or $SensorSha256 -notmatch '^[A-Fa-f0-9]{64}$' -or !(Test-Path -LiteralPath $SensorSetup -PathType Leaf)){throw 'Missing verified sensor bootstrap or expected SHA-256'}
 $sensorCopy=Join-Path $work 'SensorSetup.exe';Copy-Item -LiteralPath $SensorSetup -Destination $sensorCopy
 $SensorSha256=$SensorSha256.ToUpperInvariant()
 if((Get-FileHash -LiteralPath $sensorCopy -Algorithm SHA256).Hash -ne $SensorSha256){throw 'Sensor bootstrap hash mismatch'}
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
# Compress the authenticated application for read-only native network discovery before MSI.
$probe=Join-Path $work 'NetworkProbe.gz'
$input=[IO.File]::OpenRead((Join-Path $work 'PocketPCRemote.exe'))
try{$raw=[IO.File]::Open($probe,'CreateNew');try{$gzip=[IO.Compression.GZipStream]::new($raw,[IO.Compression.CompressionMode]::Compress,$true);try{$input.CopyTo($gzip)}finally{$gzip.Dispose()}}finally{$raw.Dispose()}}finally{$input.Dispose()}
if(!$LicensesDir){$LicensesDir=Join-Path $root 'server\licenses'}
$LicensesDir=(Resolve-Path -LiteralPath $LicensesDir).Path
if($PublicRelease -and $hasSensor -and !(Test-Path -LiteralPath (Join-Path $LicensesDir 'hardware-readers') -PathType Container)){throw 'Public sensor release needs audited hardware-readers notices.'}
if($PublicRelease -and !(Test-Path -LiteralPath (Join-Path $LicensesDir 'toolchain-runtime') -PathType Container)){throw 'Public release requires audited third-party notices, including toolchain-runtime.'}
foreach($entry in (Get-ChildItem -LiteralPath $LicensesDir -Recurse -Force)){if($entry.Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Unsafe linked entry in notices tree'}}
[IO.Compression.ZipFile]::CreateFromDirectory($LicensesDir,(Join-Path $work 'ThirdParty-Licenses.zip'),[IO.Compression.CompressionLevel]::Optimal,$false)
$guide=@"
$ProductName для Windows · $Version
Управляйте ПК с телефона.

Завершите прежнюю переносную версию через значок в трее → Выход. Запускайте новую версию из меню Пуск или выбранной папки (PocketPCRemote.exe). Закрытие окна крестиком оставляет пульт в трее.

Данные сопряжения хранятся отдельно в LocalAppData\PocketPCRemote; приложение сохраняет прежнюю пару, если не менялись адрес ПК и его учётная запись. Для автоподключения при смене IP на том же домашнем Ethernet обновите оба приложения и один раз сохраните новый QR. Установщик не удаляет ключи, настройки или ранее настроенный измеритель температуры. Если ключа нет или адрес изменился, подключите телефон по QR. Не передавайте код сопряжения другим.

Температура процессора доступна при наличии совместимого локального источника: прежнего датчика PC Buddy либо поддерживаемого работающего HWiNFO/Afterburner. На новом компьютере при отсутствии датчика выводится прочерк. Установщик не включает драйвер и не меняет службы или защиту Windows.

Основная программа работает без администратора. В Windows Параметры → Приложения → Установленные приложения выберите $ProductName для удаления. Личные настройки и измеритель температуры останутся.

Установщик позволяет необязательно добавить узкое правило для телефона (отдельный запрос UAC). Только текущий физический интерфейс, локальный IPv4 и его подсеть, порт TCP 47823 и установленный PocketPCRemote.exe; никакой настройки маршрутизатора. Общедоступный профиль по умолчанию закрыт. В доверенной домашней Ethernet-сети можно выбрать отдельный флажок для показанной сети (в том числе если пользователь выбрал общую родительскую папку). Только после UAC и проверки точного правила приложение запоминает эту сеть. Для этого профиля по умолчанию разрешён только текущий адрес ПК. Отдельная снятая по умолчанию галочка «Автоподключение при смене IP ПК» разрешает IP компьютера и телефона только из показанной подсети; доступ привязан к этой домашней сети и физическому Ethernet. При выборе режима по-прежнему нужны UAC и подтверждение узкого правила. Для частного профиля или без этой галочки смена IP может потребовать новой настройки. Чтобы отозвать доверие, запустите PocketPCRemote.exe --revoke-public-home и удалите соответствующее входящее правило группы PC Buddy Public Ethernet или PC Buddy DHCP Ethernet через wf.msc. Чтобы повторно настроить общедоступный Ethernet без переустановки, откройте сетевой режим соответствующего вашей версии полного установщика с параметром --repair-public-home. Если настройка отклонена, существующие правила не меняются. Если родительскую папку могут заменить другие пользователи, выбранная папка сохраняется, а рабочая копия размещается в защищённой личной папке LocalAppData\PCBuddyRuntime. Ярлыки, автозапуск и новое сетевое правило используют защищённую копию. Для такой установки используйте полный установщик для обновления обеих копий. Не запускайте непроверенные файлы из общей папки. После удаления приложения либо смены папки удалите его прежнее правило при наличии: Win+R → wf.msc → Правила для входящих подключений → «PC Buddy: домашняя сеть (установленная версия)», предварительно проверьте во вкладке Программы и службы старый полный путь. Не удаляйте правила для действующих установок. Автоматического удаления общесистемных правил при удалении программы без прав администратора нет.

Канал обновлений проверяет подпись выпуска. Если адрес не был встроен при сборке, разработчик указывает HTTPS-адрес публичного канала одной строкой в update-channel.txt рядом с приложением. При отсутствии адреса и подписанного релиза загрузка не производится. Следующий пакет появится после публикации подписанного релиза. Параметры публичного канала описаны в документации к обновлениям. Для обновления телефона с компьютера используйте ранее сопряжённое защищённое соединение.
"@
if($hasSensor){
 $guide=$guide.Replace('Установщик не включает драйвер и не меняет службы или защиту Windows.','Дополнительный датчик включается только по вашему выбору. Для отдельного системного компонента нужен UAC; при необходимости может потребоваться официальный подписанный PawnIO. Не отключайте защиту Windows. На неподдерживаемом оборудовании температура не подменяется выдуманным числом.')
 $guide+="\r\n\r\nПоддерживаются не все ПК: нужны совместимые аппаратные датчики одного Intel/AMD процессора, Windows x64 и разрешение политики безопасности. Для поддерживаемых AMD компонент может дополнительно загрузить проверенные библиотеки LibreHardwareMonitor 0.9.6. Физический AMD в проверке релиза не использовался. Если данных нет, отображается прочерк. Установка обновления основного EXE сама по себе не включает датчик."
 $guide+="\r\n\r\nЧтобы удалить дополнительный датчик отдельно, откройте мастер PC Buddy и нажмите «Удалить датчик…» или запустите тот же мастер с параметром --remove-sensor. Удаление PC Buddy через параметры Windows не удаляет общий драйвер PawnIO; дополнительный датчик настраивается и удаляется отдельно."
 $guide=$guide.Replace('\r\n',([Environment]::NewLine))
}
SaveUtf8 (Join-Path $work 'Readme.txt') $guide
$ddf=@"
.OPTION EXPLICIT
.Set Cabinet=ON
.Set Compress=ON
.Set CompressionType=MSZIP
.Set DiskDirectoryTemplate=.
.Set CabinetNameTemplate=payload.cab
.Set MaxDiskSize=0
.Set MaxCabinetSize=0
.Set RptFileName=build.rpt
.Set InfFileName=build.inf
"PocketPCRemote.exe" AppExe
"PocketPCRemoteUpdate.exe" UpdateExe
"ThirdParty-Licenses.zip" Notices
"Readme.txt" Guide
"PocketPCRemote.exe" RuntimeExe
"PocketPCRemoteUpdate.exe" RuntimeUpdate
"@
[IO.File]::WriteAllText((Join-Path $work 'payload.ddf'),$ddf,[Text.Encoding]::ASCII)
Push-Location $work
try{Run $cab @('/V0','/F','payload.ddf')}finally{Pop-Location}
$builder=Join-Path $src 'MsiBuilder.cs'
if($FixtureFamily){
 if(!$TestFixture -or $FixtureFamily -notmatch '^[a-z0-9-]{1,28}$'){throw 'Unique families are allowed only for isolated QA fixtures'}
 $b=[IO.File]::ReadAllText($builder).Replace('mode=="test"?"fixture/"','mode=="test"?"fixture/'+$FixtureFamily+'/"')
 $builder=Join-Path $work 'MsiBuilderQA.cs';SaveUtf8 $builder $b
}
Run $csc @('/nologo','/optimize+','/platform:x64',"/out:$work\MsiBuilder.exe",$builder)
$mode=if($TestFixture){'test'}else{'release'}
Run (Join-Path $work 'MsiBuilder.exe') @($work,$ProductName,$Version,$mode)
$hash=(Get-FileHash -LiteralPath (Join-Path $work 'Payload.msi') -Algorithm SHA256).Hash
$reg=if($TestFixture){'Software\PocketPCRemoteInstallerTest'}else{'Software\PocketPCRemote\Setup'}
$display=if($TestFixture){$ProductName+' QA'}else{$ProductName}
$brand='internal static class Brand { public const string Name="'+$display+'", Folder="'+$ProductName+'", Version="'+$Version+'", FileVersion="'+$Version+'.0", RegKey=@"'+$reg+'", Sha256="'+$hash+'"; public const bool Fixture='+$TestFixture.IsPresent.ToString().ToLowerInvariant()+'; }'
$mainSha=(Get-FileHash -LiteralPath (Join-Path $work 'PocketPCRemote.exe')).Hash;$helperSha=(Get-FileHash -LiteralPath (Join-Path $work 'PocketPCRemoteUpdate.exe')).Hash
$productCode=[IO.File]::ReadAllText((Join-Path $work 'product-code.txt')).Trim();[void][guid]::Parse($productCode)
$upgradeCode=((Get-Content -LiteralPath (Join-Path $work 'Property.idt') | Where-Object {$_ -match '^UpgradeCode\t'}) -split [char]9)[1]
$appComponent=((Get-Content -LiteralPath (Join-Path $work 'Component.idt') | Where-Object {$_ -match '^CAppExe\t'}) -split [char]9)[1]
[void][guid]::Parse($upgradeCode);[void][guid]::Parse($appComponent)
$brand=$brand.Replace('; public const bool Fixture','; public const string UpgradeCode="'+$upgradeCode+'", AppComponent="'+$appComponent+'", MainSha256="'+$mainSha+'", HelperSha256="'+$helperSha+'", ProductCode="'+$productCode+'"; public const bool Fixture')
if($hasSensor){$brand=$brand.Replace('; public const bool Fixture','; public const string SensorHash="'+$SensorSha256+'"; public const bool Fixture')}
SaveUtf8 (Join-Path $work 'Brand.cs') $brand
$name=($ProductName -replace '\s+','-')+'-Setup-'+$Version+'-x64-local'
if($PublicRelease){$name=($ProductName -replace '\s+','-')+'-Setup-'+$Version+'-x64'}
if($TestFixture){$name+='-QA'}
$out=Join-Path $work ($name+'.exe')
$xml=[IO.File]::ReadAllText((Join-Path $src 'app.manifest'));SaveUtf8 (Join-Path $work 'app.manifest') ($xml.Replace('VERSION_PLACEHOLDER',($Version+'.0')))
$compilerArgs=@('/nologo','/optimize+','/platform:x64','/target:winexe','/reference:System.Windows.Forms.dll','/reference:System.Drawing.dll',"/win32icon:$localIcon","/win32manifest:$work\app.manifest","/out:$out","/resource:$work\Payload.msi,Payload.msi","/resource:$work\NetworkProbe.gz,NetworkProbe.gz","/resource:$src\Firewall.ps1,Firewall.ps1","/resource:$src\FirewallPins.ps1,FirewallPins.ps1","/resource:$src\PublicNetwork.ps1,PublicNetwork.ps1","/resource:$src\PublicFirewall.ps1,PublicFirewall.ps1","/resource:$src\PublicFirewallEntry.ps1,PublicFirewallEntry.ps1","$work\Brand.cs","$src\Setup.cs","$src\Safety.cs")
if($hasSensor){$compilerArgs+=@('/define:SENSOR_ADDON',"/resource:$sensorCopy,SensorSetup.exe","$src\SensorAddon.cs")}
Run $csc $compilerArgs
if(!$TestFixture){
 if(!$OutputDirectory){$OutputDirectory=Join-Path $root 'dist'}
 $OutputDirectory=[IO.Path]::GetFullPath($OutputDirectory)
 [IO.Directory]::CreateDirectory($OutputDirectory)|Out-Null
 $dest=Join-Path $OutputDirectory ($name+'.exe')
 Copy-Item -LiteralPath $out -Destination $dest -Force
 Write-Output "INSTALLER=$dest"
}else{Write-Output "INSTALLER=$out"}
Write-Output "STAGE=$work"
Write-Output "SHA256=$((Get-FileHash -LiteralPath $out -Algorithm SHA256).Hash)"
