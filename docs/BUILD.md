# Разработка PC Buddy

## Сборка из исходников

Из корня репозитория, в PowerShell. Для пользования готовыми файлами инструменты разработки **не нужны**.

**Windows.** Нужны Rust 1.100.1 x64, Visual Studio Build Tools с C++ и Windows SDK (включая `rc.exe`), а для установщика — штатные Windows PowerShell, .NET Framework 4.8, MakeCab и Windows Installer. Для MSVC открой Developer PowerShell x64, чтобы инструменты SDK были в PATH. Для сборки необязательного датчика также нужны цель Rust x86_64-pc-windows-gnu и совместимый MinGW-w64.

```powershell
powershell -NoProfile -File .\server\release\Build-Public.ps1 -Mode Local
if ($LASTEXITCODE) { throw 'Не удалось собрать Windows-приложение' }

# Чистая сборка необязательного датчика: загрузка закреплённых компонентов от производителей.
powershell -NoProfile -File .\sensor-helper\Build-Reader.ps1 -FetchModule -FetchProvider
if ($LASTEXITCODE) { throw 'Не удалось собрать измерители' }
powershell -NoProfile -File .\sensor-helper\Build-Setup.ps1
if ($LASTEXITCODE) { throw 'Не удалось собрать установщик датчика' }

New-Item -ItemType Directory -Force dist | Out-Null
$sensor = (Resolve-Path .\sensor-helper\dist\PC-Buddy-Sensor-Setup.exe).Path
$sensorHash = (Get-FileHash -LiteralPath $sensor -Algorithm SHA256).Hash
powershell -NoProfile -File .\installer\Build-Installer.ps1 -ProductName 'PC Buddy' -Version '1.2.8' -PublicRelease -SensorSetup $sensor -SensorSha256 $sensorHash -ServerExe .\server\target-public\release\pocket-pc-remote.exe -UpdaterExe .\server\target-public\release\PocketPCRemoteUpdate.exe -LicensesDir .\server\licenses
```

Этот пример собирает локальный кандидат с выключенным публичным каналом. Для официального Windows-комплекта перед упаковкой явно используйте `Build-Public.ps1 -Mode Official` и проверенный публичный ключ. Команда Cargo создаёт `pocket-pc-remote.exe` и `PocketPCRemoteUpdate.exe` в `server/target-public/release/`. Готовый установщик появится в `dist/`. Версия при упаковке должна совпадать с `server/Cargo.toml`.

**Android.** Нужны JDK 17, Gradle **8.10.2**, Android SDK Platform **35** и Build Tools **35.0.0**. Укажи `JAVA_HOME` и `ANDROID_HOME` на свои установленные инструменты или открой каталог `android/` как Gradle-проект в Android Studio.

```powershell
Push-Location android
.\gradlew.bat -PpcBuddyReleaseBase=disabled :app:assembleDebug :app:testDebugUnitTest
Pop-Location
```

Тестовый APK: `android/app/build/outputs/apk/debug/app-debug.apk`. Устанавливай его на отдельный тестовый телефон или эмулятор: debug-ключ не заменяет подпись официального APK. Для интеграционного dry-run с только что собранным Windows-сервером перед тестами можно задать:

```powershell
$env:POCKET_DRYRUN_EXE = (Resolve-Path .\server\target-public\release\pocket-pc-remote.exe).Path
$env:POCKET_DRYRUN_LOOPBACK = '1'
.\android\gradlew.bat --project-dir android -PpcBuddyReleaseBase=disabled :app:testDebugUnitTest
```

Этот тест работает через loopback в специальном режиме: он не выполняет реальные команды выключения, блокировки или изменения звука.

**Подпись Android APK для распространения.** У сопровождающего уже должно быть собственное хранилище с закрытым ключом. Для обновления установленной версии необходим тот же сертификат; новый ключ создавать или скачивать нельзя. Из корня репозитория:

```powershell
.\android\gradlew.bat --project-dir android "-PpcBuddyReleaseBase=https://github.com/xurdeeh/pc-buddy/releases/latest/download/" :app:assembleRelease
$buildTools = Join-Path $env:ANDROID_HOME 'build-tools\35.0.0'
$ks = Read-Host 'Путь к существующему хранилищу подписи APK'
$alias = Read-Host 'Псевдоним существующего ключа'
$apk = 'dist\PC-Buddy-Android-1.2.8.apk'
New-Item -ItemType Directory -Force dist | Out-Null
& "$buildTools\apksigner.bat" sign --ks "$ks" --ks-key-alias "$alias" --v4-signing-enabled false --out "$apk" 'android\app\build\outputs\apk\release\app-release-unsigned.apk'
if ($LASTEXITCODE) { throw 'APK не был подписан' }
& "$buildTools\apksigner.bat" verify --verbose --print-certs "$apk"
if ($LASTEXITCODE) { throw 'Подпись APK не прошла проверку' }
& "$buildTools\zipalign.exe" -c -p 4 "$apk"
```

`apksigner` спросит пароль интерактивно. Перед раздачей сравни SHA-256 **сертификата подписанта** с отпечатком предыдущего доверенного APK: оба должны совпадать. Это другая проверка, чем SHA-256 самого APK.

**Для сопровождающего релиза.** Для официального выпуска явно выбери режим канала. Локальная сборка по умолчанию не обращается к публичному каналу. Для этого репозитория: `https://github.com/xurdeeh/pc-buddy/releases/latest/download/`. Публичный канал передаёт одинаковые пакеты всем пользователям; настройки управления ПК не попадают в репозиторий. Закрытые ключи APK и издателя не входят в репозиторий. У Windows и Android должна совпадать версия выпуска, а Android `versionCode` должен увеличиваться.

## Локальная разработка и безопасная сборка

- Тестовый канал обновлений по умолчанию выключен. Для Windows используйте `Build-Public.ps1 -Mode Local`, для Android — `./gradlew -PpcBuddyReleaseBase=disabled :app:assembleDebug` (Windows: `gradlew.bat`). Не устанавливайте тестовые сборки на основной компьютер/телефон без резервной копии и отдельного решения.
- Официальная Windows-сборка производится только с явным `-Mode Official`. Для Android официальный канал тоже задаётся явно: `-PpcBuddyReleaseBase=https://github.com/xurdeeh/pc-buddy/releases/latest/download/`. Сборка не публикует релиз и не подписывает APK.
- Для стороннего форка используйте `-Mode Fork -UpdateBase <ваш HTTPS-канал>` с отдельным публичным ключом проверки релизов. Для Android дополнительно задайте `-PpcBuddyReleasePublicKey=<отдельный публичный ключ P-256>`. Не переносите в форк действующие закрытые ключи издателя.
- Rust 1.100.1 закреплён в `server/rust-toolchain.toml`, Cargo.lock обязателен. Для llvm-mingw при необходимости `-GnuSelfContained`. MSVC-сборка требует Developer PowerShell x64.
- Если меняются updater, MSI либо датчик, одного автообновления основного EXE может быть недостаточно. Полное обновление требует проверенного установщика и обычных подтверждений пользователя.
- Полную готовность новой сборки подтверждают отдельные тесты на чистой Windows и физических Android/CPU/GPU, не только эмуляция.
