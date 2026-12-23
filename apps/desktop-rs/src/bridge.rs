//! Что программа умеет такого, чего не умеет вкладка браузера.
//!
//! Это и есть причина, по которой она существует. Окно вокруг сайта не нужно
//! никому: браузер уже есть, и он лучше. Нужна программа, которая умеет
//! дотянуться до того, куда странице ходу нет, — до дисков, до проводника, до
//! системных окон выбора файлов и до входа через настоящий браузер.
//!
//! Всё общение — пары «запрос-ответ» с номером. Страница зовёт `cuddrive.call`,
//! получает обещание; Rust делает работу и возвращает результат по тому же
//! номеру. Односторонние команды окна (свернуть, закрыть) остались как были:
//! у них нет ответа, и заворачивать их в тот же механизм значит усложнять
//! ради единообразия.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Что пришло со страницы.
#[derive(Debug, Deserialize)]
pub struct Call {
    pub id: u64,
    pub cmd: String,
    #[serde(default)]
    pub args: serde_json::Value,
}

/// Одна запись в каталоге на компьютере.
#[derive(Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    /// `dir` или `file`. Ссылки разворачиваются в то, на что указывают.
    pub kind: &'static str,
    pub size: u64,
    /// Изменён, в миллисекундах эпохи. `0`, если система не сказала.
    pub modified: u64,
    /// Скрытые не прячем, а помечаем: решает страница, а не мы.
    pub hidden: bool,
}

/// Диск или раздел, как его показывает проводник.
#[derive(Debug, Serialize)]
pub struct Drive {
    pub path: String,
    pub label: String,
}

/// Пользовательские папки, с которых начинают почти всегда.
#[derive(Debug, Serialize)]
pub struct Place {
    pub id: &'static str,
    pub label: &'static str,
    pub path: String,
}

/// Содержимое каталога.
///
/// Папки идут первыми, затем файлы, и внутри каждой группы — по имени без учёта
/// регистра. Тот же порядок, что в проводнике: программа, которая раскладывает
/// файлы иначе, чем система, заставляет искать глазами то, что человек уже
/// умеет находить.
pub fn list_dir(path: &str) -> Result<Vec<Entry>, String> {
    let dir = Path::new(path);
    if !dir.is_dir() {
        return Err(format!("«{path}» — не папка"));
    }

    let mut out = Vec::new();
    let read = std::fs::read_dir(dir).map_err(|e| format!("не удалось открыть: {e}"))?;

    for item in read.flatten() {
        // Права на отдельный файл могут не дать даже метаданных — такую строку
        // пропускаем, а не роняем весь список: одна закрытая папка в
        // «Программах» не должна прятать остальные сто.
        let Ok(meta) = item.metadata() else { continue };
        let name = item.file_name().to_string_lossy().to_string();
        let full = item.path();

        out.push(Entry {
            hidden: name.starts_with('.') || is_hidden(&meta),
            kind: if meta.is_dir() { "dir" } else { "file" },
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            path: full.to_string_lossy().to_string(),
            name,
        });
    }

    out.sort_by(|a, b| match (a.kind, b.kind) {
        ("dir", "file") => std::cmp::Ordering::Less,
        ("file", "dir") => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
    Ok(out)
}

#[cfg(windows)]
fn is_hidden(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Какие буквы дисков есть в системе.
///
/// Перебором от A до Z, а не через API тома: способ грубый, но он не требует
/// ни одной внешней зависимости и отвечает ровно на тот вопрос, который задаёт
/// страница, — «что показать в списке слева».
#[cfg(windows)]
pub fn drives() -> Vec<Drive> {
    let mut out = Vec::new();
    for letter in b'A'..=b'Z' {
        let path = format!("{}:\\", letter as char);
        if Path::new(&path).is_dir() {
            out.push(Drive {
                label: format!("Диск ({}:)", letter as char),
                path,
            });
        }
    }
    out
}

#[cfg(not(windows))]
pub fn drives() -> Vec<Drive> {
    vec![Drive {
        path: "/".into(),
        label: "Корень".into(),
    }]
}

/// Откуда человек начинает: рабочий стол, документы, загрузки, картинки.
pub fn places() -> Vec<Place> {
    let mut out = Vec::new();
    let mut add = |id: &'static str, label: &'static str, p: Option<PathBuf>| {
        if let Some(p) = p {
            if p.is_dir() {
                out.push(Place {
                    id,
                    label,
                    path: p.to_string_lossy().to_string(),
                });
            }
        }
    };
    add("desktop", "Рабочий стол", dirs::desktop_dir());
    add("downloads", "Загрузки", dirs::download_dir());
    add("documents", "Документы", dirs::document_dir());
    add("pictures", "Изображения", dirs::picture_dir());
    add("videos", "Видео", dirs::video_dir());
    add("home", "Профиль", dirs::home_dir());
    out
}

/// Показать файл в проводнике — не открыть, а именно показать, выделенным.
///
/// Разные глаголы: «открыть» отдаёт файл программе по умолчанию, а «показать»
/// отвечает на вопрос «где это лежит», который и возникает, когда смотрят на
/// список путей.
#[cfg(windows)]
pub fn reveal(path: &str) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg(format!("/select,{path}"))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("не удалось открыть проводник: {e}"))
}

#[cfg(not(windows))]
pub fn reveal(path: &str) -> Result<(), String> {
    let dir = Path::new(path).parent().unwrap_or(Path::new("/"));
    open_external(&dir.to_string_lossy())
}

/// Отдать ссылку системе — тому браузеру, который человек выбрал сам.
///
/// Внутри окна такие ссылки открывать нельзя: вход через чужой сайт в
/// безрамочном окне без адресной строки выглядит ровно как то, чему нельзя
/// доверять пароль, — и совершенно правильно выглядит.
#[cfg(windows)]
pub fn open_external(url: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    /*
      Не через `cmd /C start`, и это не придирка.

      `cmd.exe` разбирает свою строку сам: `&`, `|`, `^` и `%ПЕРЕМЕННАЯ%` в ней
      значат команды, а не текст. Адрес сюда приходит со страницы, то есть
      снаружи, и «открыть ссылку» превращалось в «выполнить всё, что в ней
      написано после амперсанда». Кавычки не спасают — cmd их снимает раньше,
      чем смотрит на метасимволы. `ShellExecuteW` открывает ссылку тем же
      способом, что и «Открыть» в проводнике, но без интерпретатора команд
      посередине.
    */
    let low = url.to_ascii_lowercase();
    if !(low.starts_with("http://") || low.starts_with("https://")) {
        /*
          Только веб, и только потому, что больше нам ничего не нужно.

          У Windows десятки схем, которые запускают программы: `ms-settings:`,
          `search-ms:`, `file:`. Отдать системе любую строку со страницы значит
          дать странице выбирать, какую программу открыть.
        */
        return Err("открываем только веб-ссылки".into());
    }

    let wide: Vec<u16> = std::ffi::OsStr::new(url)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let open: Vec<u16> = std::ffi::OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: обе строки живут до конца вызова и заканчиваются нулём — ровно
    // то, чего ждёт `ShellExecuteW`.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            open.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };

    // Значения до 32 включительно — это коды ошибок, а не описатели. Так это
    // и описано у Microsoft: успех начинается с 33.
    if (code as isize) <= 32 {
        return Err(format!("не удалось открыть браузер (код {})", code as isize));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn open_external(url: &str) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::process::Command::new(opener)
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("не удалось открыть браузер: {e}"))
}
