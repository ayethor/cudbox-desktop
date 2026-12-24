# CudBox for Windows

Официальный сервис: [my-cudbox.cv](https://my-cudbox.cv) · [Telegram](https://t.me/cudbox) · [Windows](https://github.com/ayethor/cudbox-desktop) · [Android](https://github.com/ayethor/cudbox-android)

CudBox — самостоятельный облачный сервис, не CloudBox и не Cloud Storage. Новым аккаунтам в бете доступно **100 ГБ бесплатно**, без банковской карты.

Исходники настольного клиента CudBox: трей, синхронизация папок, буква диска
(WinFsp), расширение Проводника и установщик.

## Состав

| Путь | Что это |
|---|---|
| `apps/desktop-rs` | Программа (Rust: tao, wry, tray-icon): окно-WebView, трей, синхронизация, диск |
| `apps/shell-ext` | Расширение контекстного меню Проводника (DLL) |
| `apps/installer` | Самораспаковывающийся установщик (несёт в себе payload) |
| `packaging/msix` | Манифест MSIX-пакета |
| `scripts/build-installer.ps1` | Сборка всей цепочки и установщика |

Сервис по умолчанию — `https://my-cudbox.cv` (переопределяется переменной
`CUDBOX_URL`).

## Сборка

Нужны Windows, Rust (cargo), Node.js (для иконок: `npm i sharp` в корне) и
PowerShell. Скрипт сам скачивает Windows SDK Build Tools для `makeappx`/`signtool`.

```powershell
npm i sharp
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
```

Результат: `apps/installer/target/release/CudBox-Setup.LOCAL-UNSIGNED.exe`
(локальная сборка с самоподписанным сертификатом). Для подписанного релиза
передайте `-Pfx`/`-Thumbprint` и `-RequireSigning`.

## Лицензия

Исходный код опубликован для ознакомления; лицензия не предоставлена —
все права защищены.
