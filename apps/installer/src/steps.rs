//! Что установщик делает на самом деле.
//!
//! Ставим **под пользователя**, а не в `Program Files`, и это осознанно.
//! Установка в общую папку требует администратора, а администратор нужен ровно
//! одному шагу из шести — и то не всем. Просить его ради копирования двух
//! мегабайт значит с порога выглядеть программой, которая лезет глубже, чем ей
//! надо.
//!
//! Каждый шаг умеет отчитаться и умеет откатиться: удаление — это те же шаги,
//! пройденные в обратную сторону. Установщик, который умеет только ставить,
//! однажды оставляет после себя мусор, который не убрать.

use std::path::{Path, PathBuf};

use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

/// Как нас зовут в списке установленных программ и в реестре.
pub const APP: &str = "CudBox";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CudBox";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Что человек выбрал на первом экране.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
pub struct Wish {
    /// Ярлык на рабочем столе.
    pub desktop: bool,
    /// Запускать при входе в систему.
    ///
    /// Включено по умолчанию, и это не жадность до автозагрузки: без этого
    /// копирование папок начинается только когда человек сам откроет
    /// программу, то есть почти никогда.
    pub autostart: bool,
    /// Пункт в главном меню проводника Windows 11.
    ///
    /// Единственное, ради чего понадобится администратор — и только один раз,
    /// чтобы поверить нашей подписи. Отказ ничего не ломает: пункт останется в
    /// «Показать дополнительные параметры».
    pub menu: bool,
}

/// Куда ставим.
pub fn home() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from(r"C:\"))
        .join("Programs")
        .join(APP)
}

/* ------------------------------------------------------------ раскладка -- */

/// Кладёт файлы на диск.
///
/// Всё вложено в сам установщик: ни сети, ни распаковки архива, ни временных
/// папок. Установщик, который на середине лезет в интернет, — установщик,
/// который не работает в поезде и падает на корпоративном прокси.
pub fn lay_out(to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to.join("Assets"))
        .map_err(|e| format!("не удалось создать папку: {e}"))?;

    write(&to.join("cudbox.exe"), crate::PAYLOAD_EXE)?;
    write(&to.join("cudbox_shell.dll"), crate::PAYLOAD_DLL)?;
    write(&to.join("AppxManifest.xml"), crate::PAYLOAD_MANIFEST)?;
    write(&to.join("CudBox.msix"), crate::PAYLOAD_MSIX)?;
    write(&to.join("cudbox.cer"), crate::PAYLOAD_CERT)?;
    write(&to.join("Assets").join("Square44x44Logo.png"), crate::PAYLOAD_LOGO44)?;
    write(&to.join("Assets").join("Square150x150Logo.png"), crate::PAYLOAD_LOGO150)?;
    write(&to.join("Assets").join("StoreLogo.png"), crate::PAYLOAD_LOGO50)?;

    // Сам установщик кладём рядом: он же и удаляльщик, и без него удалить
    // программу было бы нечем.
    if let Ok(me) = std::env::current_exe() {
        let there = to.join("CudBox-Setup.exe");
        if me != there {
            std::fs::copy(&me, &there).map_err(|e| format!("не удалось положить рядом: {e}"))?;
        }
    }
    Ok(())
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes)
        .map_err(|e| format!("не удалось записать {}: {e}", path.display()))
}

/* -------------------------------------------------------------- ярлыки --- */

/// Заводит ярлык.
///
/// Через оболочку, а не своим форматом: `.lnk` — двоичный формат с полями,
/// которые Windows правит от версии к версии, и написанный руками он однажды
/// перестанет открываться. Просим то, что этим и занимается.
pub fn shortcut(link: &Path, target: &Path, comment: &str) -> Result<(), String> {
    if let Some(dir) = link.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    /*
      Апостроф в пути — не выдумка, а фамилия.

      Внутри одинарных кавычек PowerShell не разбирает ничего, кроме самого
      апострофа: он закрывает строку, и всё, что за ним, читается как код. У
      человека по фамилии O'Brien путь к профилю содержит апостроф, и установщик
      либо падал, либо выполнял кусок его собственного пути как команду.
      Удвоение — это и есть способ сказать «апостроф» внутри такой строки.
    */
    let quote = |s: String| s.replace('\'', "''");

    let script = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut('{}');          $s.TargetPath = '{}';          $s.WorkingDirectory = '{}';          $s.Description = '{}';          $s.Save()",
        quote(link.display().to_string()),
        quote(target.display().to_string()),
        quote(target.parent().map(|p| p.display().to_string()).unwrap_or_default()),
        quote(comment.to_string()),
    );

    run_hidden("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script])
        .map(|_| ())
        .ok_or_else(|| "не удалось создать ярлык".to_string())
}

pub fn start_menu() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_default()
        .join(r"Microsoft\Windows\Start Menu\Programs")
        .join(format!("{APP}.lnk"))
}

pub fn desktop_link() -> PathBuf {
    dirs::desktop_dir()
        .unwrap_or_default()
        .join(format!("{APP}.lnk"))
}

/* --------------------------------------------------------- автозагрузка -- */

pub fn autostart(on: bool, exe: &Path) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(RUN_KEY)
        .map_err(|e| format!("реестр не дался: {e}"))?;
    if on {
        // `--tray` просит программу подняться сразу в трей: при входе в систему
        // человек не звал окно, он звал копирование.
        key.set_value(APP, &format!("\"{}\" --tray", exe.display()))
            .map_err(|e| format!("не удалось записать автозапуск: {e}"))
    } else {
        let _ = key.delete_value(APP);
        Ok(())
    }
}

/* ------------------------------------------------ список программ Windows */

/// Заводит запись в «Установка и удаление программ».
///
/// Не формальность: программа, которой там нет, выглядит как то, что пролезло
/// мимо. И удалить её человек сможет только тем способом, который вспомнит.
pub fn register(to: &Path, version: &str) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(UNINSTALL_KEY)
        .map_err(|e| format!("реестр не дался: {e}"))?;

    let setup = to.join("CudBox-Setup.exe");
    let put = |name: &str, value: &str| key.set_value(name, &value.to_string());

    put("DisplayName", "CudBox").ok();
    put("DisplayVersion", version).ok();
    put("Publisher", "CudBox").ok();
    put("DisplayIcon", &to.join("cudbox.exe").display().to_string()).ok();
    put("InstallLocation", &to.display().to_string()).ok();
    put(
        "UninstallString",
        &format!("\"{}\" --uninstall", setup.display()),
    )
    .ok();
    key.set_value("NoModify", &1u32).ok();
    key.set_value("NoRepair", &1u32).ok();
    // Размер в килобайтах — его показывает список программ.
    let size = (crate::PAYLOAD_EXE.len() + crate::PAYLOAD_DLL.len()) as u32 / 1024;
    key.set_value("EstimatedSize", &size).ok();
    Ok(())
}

/* ------------------------------------------------- меню проводника ------- */

/// Ставит пункт в главное меню Windows 11.
///
/// Два шага, и только первый требует администратора. Сертификат у нас свой,
/// не купленный: подписать пакет он позволяет, а вот поверить этой подписи
/// система должна один раз и явно — это и есть тот самый запрос прав.
///
/// Отказ ничего не ломает. Пункт останется в «Показать дополнительные
/// параметры», куда программа пишет себя сама при каждом запуске.
pub fn menu(to: &Path) -> Result<(), String> {
    let cert = to.join("cudbox.cer");
    let msix = to.join("CudBox.msix");

    /*
      Права спрашиваем, только если они правда нужны.

      Сертификат вносится один раз на машину и остаётся там навсегда. При
      переустановке, обновлении или установке под второй учётной записью он уже
      на месте — а установщик всё равно поднимал запрос администратора и висел,
      пока человек не ответит. Просить права «на всякий случай» — самый быстрый
      способ приучить нажимать «да», не читая.
    */
    if !trusted(&cert) {
        let script = format!(
            "Import-Certificate -FilePath '{}' -CertStoreLocation 'Cert:\\LocalMachine\\TrustedPeople' | Out-Null",
            cert.display()
        );
        elevate(&script)?;
    }

    /*
      Прежнюю регистрацию снимаем, а не поверх кладём.

      Пакет разреженный: он помнит, где снаружи лежат файлы. При переустановке
      в другую папку номер версии остаётся тем же, и Windows считает, что
      обновлять нечего, — молча оставляя запись, которая показывает на прежнее
      место. Пункт меню после этого зовёт то, чего там уже нет.
    */
    let _ = run_hidden(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-AppxPackage -Name 'CudBox.ShellMenu' | Remove-AppxPackage; Get-AppxPackage -Name 'CudDrive.ShellMenu' | Remove-AppxPackage",
        ],
    );

    // Регистрация — уже под обычным пользователем: пакет наш и ставится нам.
    // Провал отдаёт stderr целиком: «не удалось зарегистрировать» без причины
    // — это сообщение, под которое человек ищет причину в коде, а причина
    // лежала в последней строке вывода PowerShell.
    let register = format!(
        "Add-AppxPackage -Path '{}' -ExternalLocation '{}' -ForceUpdateFromAnyVersion",
        msix.display(),
        to.display()
    );
    run_checked(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &register],
    )
    .map_err(|why| format!("не удалось зарегистрировать пункт меню: {why}"))?;
    Ok(())
}

/// Верит ли система нашей подписи уже сейчас.
///
/// Смотрим по отпечатку, а не по имени. Имя `CN=CudDrive` носит и наш
/// сертификат, и любой другой `CN=CudDrive`, выпущенный на другой машине
/// сборки: сверка по имени ответила бы «доверие уже есть» на чужой ключ,
/// импорт бы пропустили, и `Add-AppxPackage` упал бы на подписи, которую
/// система не верит, — с ошибкой без причины. Отпечаток отвечает честно:
/// доверие есть к этим байтам, или его нет.
fn trusted(cert: &Path) -> bool {
    let script = format!(
        "$ours = New-Object Security.Cryptography.X509Certificates.X509Certificate2 '{}'; \
         if (Get-ChildItem Cert:\\LocalMachine\\TrustedPeople -ErrorAction SilentlyContinue | \
         Where-Object {{ $_.Thumbprint -eq $ours.Thumbprint }}) {{ 'yes' }}",
        cert.display().to_string().replace('\'', "''")
    );
    run_hidden(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    )
    .map(|out| out.trim() == "yes")
    .unwrap_or(false)
}

/// Просит администратора выполнить одну команду.
fn elevate(script: &str) -> Result<(), String> {
    let outer = format!(
        "Start-Process powershell -Verb RunAs -Wait -ArgumentList '-NoProfile','-Command',\"{}\"",
        script.replace('"', "`\"")
    );
    run_hidden("powershell", &["-NoProfile", "-Command", &outer])
        .map(|_| ())
        .ok_or_else(|| "запрос прав отклонён".to_string())
}

/* ------------------------------------------------------------ удаление -- */

/// Убирает всё, что поставили. В обратном порядке и молча к тому, чего уже нет.
///
/// Первым делом уходит из папки, которую собирается стирать. Файл, который
/// выполняется, Windows удалить не даёт, а `remove_dir_all` — всё или ничего:
/// один занятый файл оставлял на диске всю папку целиком. Поэтому удаляльщик
/// переселяется во временную, оттуда зовёт себя заново и уже спокойно сносит
/// то место, где лежал.
/// Гасит только тот rclone, который подняла эта установка.
///
/// `taskkill /IM rclone.exe /F` сносит и чужие диски, и чужие синхронизации:
/// rclone — программа общего назначения, у человека он может держать совсем
/// другое. Настольная программа записывает номер своего дочернего процесса,
/// поэтому удаление останавливает ровно его — и только после проверки, что
/// под этим номером до сих пор rclone: Windows переиспользует PID, и без
/// проверки можно убить посторонний процесс.
///
/// Файлов с номером три: их писали разные версии клиента, и все три названия
/// каталога переживали переименование программы.
fn kill_our_rclone() {
    let Some(local) = dirs::data_local_dir() else { return };
    let candidates = [
        local.join("CloudMi").join("drive").join("rclone.pid"),
        local.join("cudbox").join("rclone.pid"),
        local.join("cuddrive").join("rclone.pid"),
        local.join("cloudmi").join("rclone.pid"),
    ];
    for file in candidates {
        let Ok(raw) = std::fs::read_to_string(&file) else { continue };
        let Ok(pid) = raw.trim().parse::<u32>() else {
            let _ = std::fs::remove_file(&file);
            continue;
        };
        if pid == 0 || !pid_is_rclone(pid) {
            let _ = std::fs::remove_file(&file);
            continue;
        }
        // Вежливо — чтобы rclone успел дописать кеш и отпустить том.
        let _ = run_hidden("taskkill", &["/PID", &pid.to_string()]);
        std::thread::sleep(std::time::Duration::from_millis(2500));
        if pid_is_rclone(pid) {
            let _ = run_hidden("taskkill", &["/PID", &pid.to_string(), "/F"]);
        }
        let _ = std::fs::remove_file(&file);
    }
}

fn pid_is_rclone(pid: u32) -> bool {
    match run_hidden(
        "tasklist",
        &["/FI", &format!("PID eq {pid}"), "/FI", "IMAGENAME eq rclone.exe", "/NH"],
    ) {
        Some(out) => out.to_lowercase().contains("rclone.exe"),
        None => false,
    }
}

/// Убирает следы прежнего имени CudDrive, чтобы после обновления в системе
/// не осталось двух программ с разными названиями и ярлыками.
pub fn retire_old() {
    let _ = run_hidden("taskkill", &["/IM", "cuddrive.exe", "/F"]);
    let _ = run_hidden("taskkill", &["/IM", "cloudmi.exe", "/F"]);
    kill_our_rclone();
    std::thread::sleep(std::time::Duration::from_millis(600));

    let _ = run_hidden(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-AppxPackage -Name 'CudDrive.ShellMenu' | Remove-AppxPackage",
        ],
    );

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey_with_flags(RUN_KEY, winreg::enums::KEY_ALL_ACCESS) {
        let _ = key.delete_value("CudDrive");
        let _ = key.delete_value("CloudMi");
    }
    let _ = hkcu.delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CudDrive");
    let _ = hkcu.delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CloudMi");
    for name in ["CudDrive", "CloudMi"] {
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\*\shell\{name}"));
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\Directory\shell\{name}"));
        let _ = hkcu.delete_subkey_all(format!(r"Software\{name}"));
    }

    for old in ["CudDrive", "CloudMi"] {
        let _ = std::fs::remove_file(
            dirs::data_dir()
                .unwrap_or_default()
                .join(r"Microsoft\Windows\Start Menu\Programs")
                .join(format!("{old}.lnk")),
        );
        let _ = std::fs::remove_file(
            dirs::desktop_dir()
                .unwrap_or_default()
                .join(format!("{old}.lnk")),
        );
        if let Some(local) = dirs::data_local_dir() {
            let _ = std::fs::remove_dir_all(local.join("Programs").join(old));
        }
    }
}

pub fn remove_all() -> Result<(), String> {
    let to = home();

    if let Ok(me) = std::env::current_exe() {
        let inside = me.parent().map(|p| p == to).unwrap_or(false);
        let already = std::env::args().any(|a| a == "--moved");
        if inside && !already {
            let away = std::env::temp_dir().join("CudBox-Uninstall.exe");
            std::fs::copy(&me, &away).map_err(|e| format!("не удалось отойти в сторону: {e}"))?;
            use std::os::windows::process::CommandExt;
            std::process::Command::new(&away)
                .args(["--uninstall", "--moved"])
                .creation_flags(0x0800_0000)
                .spawn()
                .map_err(|e| format!("не удалось перезапустить удаление: {e}"))?;
            return Ok(());
        }
        // Дошли сюда переселёнными — даём прежней копии закончиться.
        if already {
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
    }

    // Программу останавливаем до того, как трогать её файлы: занятый файл не
    // удаляется, и удаление тихо оставило бы половину.
    let _ = run_hidden("taskkill", &["/IM", "cudbox.exe", "/F"]);
    let _ = run_hidden("taskkill", &["/IM", "cuddrive.exe", "/F"]);
    kill_our_rclone();
    std::thread::sleep(std::time::Duration::from_millis(800));

    let _ = run_hidden(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-AppxPackage -Name 'CudBox.ShellMenu' | Remove-AppxPackage; Get-AppxPackage -Name 'CudDrive.ShellMenu' | Remove-AppxPackage",
        ],
    );

    /*
      Доверие из хранилища сертификатов снимаем следом за пакетом.

      Самоподписанный сертификат, импортированный в LocalMachine\TrustedPeople
      при установке, живёт на машине навсегда: без этого шага любой будущий
      MSIX, подписанным этим ключом, система сочтёт доверенным, даже когда от
      программы не осталось и следа. Комментарий в начале файла обещал, что
      каждый шаг умеет откатываться, — вот откат этого. Откажут в правах —
      удаление продолжится как прежде: машинное доверие сбрасывать силой
      установщик не вправе.
    */
    let cer = std::env::temp_dir().join("CudBox-uninstall.cer");
    if std::fs::write(&cer, crate::PAYLOAD_CERT).is_ok() {
        let script = format!(
            "$ours = New-Object Security.Cryptography.X509Certificates.X509Certificate2 '{}'; \
             Get-ChildItem Cert:\\LocalMachine\\TrustedPeople -ErrorAction SilentlyContinue | \
             Where-Object {{ $_.Thumbprint -eq $ours.Thumbprint }} | Remove-Item",
            cer.display().to_string().replace('\'', "''")
        );
        let _ = elevate(&script);
        let _ = std::fs::remove_file(&cer);
    }

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey_with_flags(RUN_KEY, winreg::enums::KEY_ALL_ACCESS) {
        let _ = key.delete_value(APP);
        let _ = key.delete_value("CudDrive");
        let _ = key.delete_value("CloudMi");
    }
    let _ = hkcu.delete_subkey_all(UNINSTALL_KEY);
    let _ = hkcu.delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CudDrive");
    let _ = hkcu.delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CloudMi");
    // Пункт в старом меню программа заводит сама — убираем его тем же ключом.
    for name in ["CudBox", "CudDrive", "CloudMi"] {
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\*\shell\{name}"));
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\Directory\shell\{name}"));
        let _ = hkcu.delete_subkey_all(format!(r"Software\{name}"));
    }

    let _ = std::fs::remove_file(start_menu());
    let _ = std::fs::remove_file(desktop_link());
    for old in ["CudDrive", "CloudMi"] {
        let _ = std::fs::remove_file(
            dirs::data_dir()
                .unwrap_or_default()
                .join(r"Microsoft\Windows\Start Menu\Programs")
                .join(format!("{old}.lnk")),
        );
        let _ = std::fs::remove_file(
            dirs::desktop_dir()
                .unwrap_or_default()
                .join(format!("{old}.lnk")),
        );
    }

    /*
      Настройки и пропуск оставляем.

      Их удаление — отдельное решение, которого человек не принимал: он снёс
      программу, а не отказался от аккаунта. Поставит обратно — папки
      синхронизации окажутся на месте, и это ровно то, чего он ждёт.
    */
    let _ = std::fs::remove_dir_all(&to);
    Ok(())
}

/* ------------------------------------------------------------ мелочёвка -- */

/// Запускает и ждёт, не мигая чёрным окном.
pub fn run_hidden(program: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    let out = std::process::Command::new(program)
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// То же, что `run_hidden`, но провал приносит причину, а не молчание.
fn run_checked(program: &str, args: &[&str]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    let out = std::process::Command::new(program)
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| format!("не удалось запустить {program}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("{program} завершился с кодом {:?}", out.status.code())
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}
