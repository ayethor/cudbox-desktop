# Собирает установщик CudBox одним файлом.
#
# Порядок такой:
#   1. собираются программа и библиотека меню;
#   2. собираются значки;
#   3. складывается тонкий пакет для верхнего меню Windows 11 — в нём только
#      манифест и логотипы: сами файлы живут снаружи, потому что пакет
#      разреженный;
#   4. пакет подписывается сертификатом и вкомпоновывается в установщик;
#   5. подписывается сам установщик — тот файл, который качает человек.
#
# Про сертификат. Покупной снимает предупреждение Windows о загрузке, и только
# он: у самоподписанного нет цепочки до доверенного корня, поэтому система его
# не опознаёт. По умолчанию, если покупной не передан, скрипт берёт
# самоподписанный — и называет результат CudBox-Setup.LOCAL-UNSIGNED.exe,
# чтобы такой файл нельзя было выложить по невнимательности. С -RequireSigning
# сборка без покупного сертификата падает нарочно.
#
# На выходе один .exe без зависимостей: ни сети, ни архива рядом.
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1 -Pfx cert.pfx -PfxPassword ... -RequireSigning

[CmdletBinding()]
param(
  # Оставлено для совместимости: пароль к выгруженному .pfx.
  [string]$Password = 'cuddrive-local',
  # Купленный сертификат. Либо указать его отпечаток в хранилище, либо сам .pfx.
  [string]$Thumbprint,
  [string]$Pfx,
  [string]$PfxPassword,
  # Собрать или молча сломаться. С ним сборка не идёт, если сертификат купной
  # не задан: цена ошибки здесь — файл без подписи у клиента, а не красный текст.
  [switch]$RequireSigning,
  # По умолчанию имя без версии: система помнит файл по имени, и номер версии
  # в имени обнуляет накопленную репутацию каждый релиз.
  [switch]$VersionedName,
  [string]$TimestampUrl = 'http://timestamp.digicert.com'
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..").Path

<#
  Внешние программы зовём через это, а не напрямую.

  PowerShell 5.1 считает любую строку, которую cargo написал в поток ошибок,
  настоящей ошибкой — а cargo пишет туда ход сборки. С $ErrorActionPreference =
  'Stop' сборка падала на первой же строчке «Finished». Правильная проверка у
  внешней программы одна: её код возврата.
#>
function Run($file, $arguments, $where) {
  Push-Location $where
  try {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    & $file @arguments 2>&1 | ForEach-Object { "$_" } | Out-Null
    $code = $LASTEXITCODE
    $ErrorActionPreference = $old
    if ($code -ne 0) { throw "$file $($arguments -join ' ') — код $code" }
  } finally {
    Pop-Location
  }
}

<#
  Версия, которой интересует не текст, а код возврата.

  Нужна, чтобы проверить подпись и не узнать о её отсутствии от заказчика.
#>
function RunCheck($file, $arguments, $where) {
  Push-Location $where
  try {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    & $file @arguments 2>&1 | ForEach-Object { "$_" } | Out-Null
    $ok = $LASTEXITCODE -eq 0
    $ErrorActionPreference = $old
    return $ok
  } finally {
    Pop-Location
  }
}
$work = Join-Path $env:LOCALAPPDATA 'CudDrive\build'
$payload = Join-Path $root 'apps\installer\payload'
New-Item -ItemType Directory -Force -Path $work, $payload, "$payload\Assets" | Out-Null

<#
  Проверка требования - до сборки, а не после.

  Сертификат известен уже здесь, а две сборки cargo ниже занимают минуты. Падать
  после них — значит потратить время и только потом сказать то же самое.
#>
if ($RequireSigning -and -not $Thumbprint -and -not $Pfx) {
  throw 'Купленный сертификат не задан. Передайте -Thumbprint или -Pfx.'
}

function Step($t) { Write-Host "== $t" -ForegroundColor Cyan }

# ------------------------------------------------------------- сборка -------
Step 'Собираем программу'
Run 'cargo' @('build', '--release') "$root\apps\desktop-rs"

Step 'Собираем значки и библиотеку меню'
Run 'node' @('scripts/build-menu-icons.mjs') $root
Run 'cargo' @('build', '--release') "$root\apps\shell-ext"

# ---------------------------------------------- тонкий пакет для меню -------
# Внутрь пакета кладём только манифест и логотипы. Программа и библиотека
# остаются снаружи: пакет разреженный, он регистрирует объявления, а не файлы.
Step 'Складываем пакет меню'
$slim = Join-Path $work 'slim'
Remove-Item $slim -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path "$slim\Assets" | Out-Null
Copy-Item "$root\packaging\msix\AppxManifest.xml" "$slim\AppxManifest.xml"

Run 'node' @('scripts/build-shell-menu.mjs') $root
Copy-Item "$root\apps\desktop-rs\target\menu\Assets\*" "$slim\Assets\" -Force

# ------------------------------------------- инструменты и сертификат -------
<#
  Инструменты кладём в простую временную папку, а не рядом с остальной сборкой.

  Выяснилось опытом: те же самые файлы, распакованные в
  %LOCALAPPDATA%\CudDrive\build\sdk, отказывались запускаться с ошибкой
  «side-by-side configuration is incorrect», а скопированные оттуда в %TEMP%
  работали. Побайтово одинаковые, дерево одинаковое — дело в самой папке.
  Разбираться в чужой беде дольше, чем обойти её одной строкой.
#>
$bin = Join-Path $env:TEMP 'cuddrive-sdk'
if (-not (Test-Path "$bin\makeappx.exe")) {
  Step 'Скачиваем инструменты упаковки Microsoft'
  $idx = Invoke-RestMethod 'https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.buildtools/index.json'
  $ver = ($idx.versions | Where-Object { $_ -notmatch '-' })[-1]
  Invoke-WebRequest "https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.buildtools/$ver/microsoft.windows.sdk.buildtools.$ver.nupkg" -OutFile "$work\buildtools.zip"
  Remove-Item "$work\sdk" -Recurse -Force -ErrorAction SilentlyContinue
  Expand-Archive "$work\buildtools.zip" -DestinationPath "$work\sdk" -Force
  $from = Get-ChildItem "$work\sdk\bin" -Directory | Sort-Object Name -Descending | Select-Object -First 1
  Remove-Item $bin -Recurse -Force -ErrorAction SilentlyContinue
  Copy-Item "$($from.FullName)\x64" $bin -Recurse -Force
  # Windows помечает скачанное как чужое, и подписывать таким нельзя.
  Get-ChildItem $bin -Recurse -File | Unblock-File
}

Step 'Готовим сертификат подписи'
<#
  Подпись снимает предупреждение Windows ровно настолько, насколько сертификат
  покупной. У самоподписанного нет цепочки до доверенного корня, и система о нём
  ничего не знает — поэтому он остаётся только для локальной сборки, а её
  результат получает метку в имени, чтобы его нельзя было отдать по ошибке.

  Раньше выбор был один: самоподписанный. Теперь купной можно передать, и он
  используется для всего сразу — и для пакета, и для самого установщика.
#>
if ($Pfx -and -not $Thumbprint) {
  $imported = Import-PfxCertificate -FilePath $Pfx -CertStoreLocation 'Cert:\CurrentUser\My' `
    -Password (ConvertTo-SecureString -String $PfxPassword -Force -AsPlainText)
  $Thumbprint = $imported.Thumbprint
}

$signer = $null
if ($Thumbprint) {
  $signer = Get-ChildItem Cert:\CurrentUser\My |
    Where-Object Thumbprint -eq $Thumbprint | Select-Object -First 1
  if (-not $signer) { throw "Сертификат $Thumbprint не найден в Cert:\CurrentUser\My" }
} else {
  $signer = Get-ChildItem Cert:\CurrentUser\My |
    Where-Object { $_.Subject -eq 'CN=CudDrive' -and $_.NotAfter -gt (Get-Date) } |
    Select-Object -First 1
  if (-not $signer) {
    $signer = New-SelfSignedCertificate -Type Custom -Subject 'CN=CudDrive' `
      -KeyUsage DigitalSignature -FriendlyName 'CudBox' `
      -CertStoreLocation 'Cert:\CurrentUser\My' `
      -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}Subject Type:End Entity') `
      -NotAfter (Get-Date).AddYears(5)
  }
}

# Самоподписанный отличается от покупного ровно одним: издатель совпадает с
# самой подписью, то есть цепочки нет.
$isReal = $signer.Issuer -ne $signer.Subject
if (-not $isReal -and $RequireSigning) {
  throw 'Купленный сертификат не задан. Передайте -Thumbprint или -Pfx.'
}
if ($isReal) {
  Write-Host "Подпись: покупной сертификат $($signer.Subject)" -ForegroundColor Green
} else {
  Write-Host 'Подпись: САМОПОДПИСАННЫЙ. Windows всё равно предупредит.' -ForegroundColor Yellow
}

# Метка времени обязательна. Без неё подпись перестаёт проверяться в день
# истечения сертификата — вместе с ней теряется и всё, что на ней набрано.
$sign = @('sign', '/fd', 'SHA256', '/td', 'SHA256')
if ($isReal) { $sign += @('/tr', $TimestampUrl) }

$pfx = Join-Path $work 'signer.pfx'
$secret = ConvertTo-SecureString -String $Password -Force -AsPlainText
Export-PfxCertificate -Cert "Cert:\CurrentUser\My\$($signer.Thumbprint)" -FilePath $pfx -Password $secret | Out-Null
# В начинку едет именно этот сертификат: им установщик вносит доверие в TrustedPeople.
Export-Certificate -Cert "Cert:\CurrentUser\My\$($signer.Thumbprint)" -FilePath "$payload\cuddrive.cer" | Out-Null
$signFile = $sign + @('/f', $pfx, '/p', $Password)

Step 'Подписываем пакет'
# Субъект обязан совпасть с Publisher в манифесте символ в символ.
$msix = Join-Path $work 'CudDrive.msix'
Remove-Item $msix -Force -ErrorAction SilentlyContinue
# /nv — без проверки: у разреженного пакета объявленной программы внутри нет
# по замыслу, а проверка требует, чтобы она лежала в самом пакете.
Run "$bin\makeappx.exe" @('pack', '/d', $slim, '/p', $msix, '/o', '/nv') $root
Run "$bin\signtool.exe" ($signFile + @($msix)) $root

# ---------------------------------------------------------- начинка ---------
Step 'Складываем начинку'
Copy-Item "$root\apps\desktop-rs\target\release\cuddrive.exe" "$payload\cuddrive.exe" -Force
Copy-Item "$root\apps\shell-ext\target\release\cuddrive_shell.dll" "$payload\cuddrive_shell.dll" -Force
Copy-Item "$root\packaging\msix\AppxManifest.xml" "$payload\AppxManifest.xml" -Force
Copy-Item $msix "$payload\CudDrive.msix" -Force
Copy-Item "$slim\Assets\*" "$payload\Assets\" -Force

Step 'Собираем установщик'
Run 'cargo' @('build', '--release') "$root\apps\installer"

$built = "$root\apps\installer\target\release\CudBox-Setup.exe"
if (-not (Test-Path $built)) { throw "Собранный установщик не найден: $built" }

<#
  Подписываем сам установщик — тот файл, который человек скачивает и запускает.

  Раньше подпись получал только вложенный пакет, а наружу уходил exe без
  подписи, и Windows предупреждала о нём при каждой загрузке. Доверие,
  которое установщик потом вносит в TrustedPeople, к этому предупреждению
  отношения не имеет: система выносит вердикт по файлу до запуска.
#>
Step 'Подписываем установщик'
Run "$bin\signtool.exe" ($signFile + @($built)) $root

if ($isReal) {
  # Проверка по системной политике. Самоподписанный здесь честно не проходит:
  # цепочки нет, и именно поэтому он годится только для локальной сборки.
  if (-not (RunCheck "$bin\signtool.exe" @('verify', '/pa', $built) $root)) {
    throw 'Подпись не прошла проверку. Наружу такой файл отдавать нельзя.'
  }
}

# Имя без версии копит репутацию: система помнит файл по имени и хэшу, поэтому
# номер версии в имени обнуляет всю накопленную историю каждый релиз.
$version = ''
if ($VersionedName) {
  $hit = Select-String -Path "$root\apps\desktop-rs\Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1
  if ($hit) { $version = '-' + $hit.Matches[0].Groups[1].Value }
}
$name = if ($isReal) { "CudBox-Setup$version.exe" } else { 'CudBox-Setup.LOCAL-UNSIGNED.exe' }
$final = "$root\apps\installer\target\release\$name"
if ($built -ne $final) { Move-Item $built $final -Force }

$sha = (Get-FileHash $final -Algorithm SHA256).Hash.ToLower()
$mb = [math]::Round((Get-Item $final).Length / 1MB, 2)
Write-Host "Готово: $final" -ForegroundColor Green
Write-Host "Размер: $mb МБ" -ForegroundColor Green
Write-Host "SHA-256: $sha" -ForegroundColor Green
if ($isReal) {
  Write-Host 'Подпись настоящая, метка времени вложена.' -ForegroundColor Green
  Write-Host 'Предупреждение об издателе уйдёт сразу. Предупреждение о редкой загрузке — по мере накопления репутации, это не лечится кодом.' -ForegroundColor DarkGray
  Write-Host 'Перед выкладкой сверьте SHA-256: отдавать нужно ровно этот файл.' -ForegroundColor DarkGray
} else {
  Write-Host 'НЕ ОТДАВАТЬ КЛИЕНТУ: подпись самоподписанная, Windows предупредит в любом случае.' -ForegroundColor Red
}
