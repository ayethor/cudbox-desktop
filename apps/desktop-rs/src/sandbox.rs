//! Запуск незнакомой программы так, чтобы она не навредила.
//!
//! Задача честная и старая: человек скачал `.exe`, и запускать его страшно.
//! Ответов на неё ровно два разряда, и они не равны.
//!
//! **Слабые.** Запустить с урезанными правами (AppContainer, низкая
//! целостность, «запуск от гостя»). Всё это делит одно ядро с системой, и
//! любая дыра в ядре — а их находят каждый месяц — превращает ограничение в
//! формальность. Хуже того: половина обычных программ в таком виде просто не
//! работает, человек привыкает жать «всё равно запустить», и защита кончается.
//!
//! **Настоящий.** Отдельная машина. Windows Sandbox — это одноразовый
//! контейнер поверх Hyper-V: своё ядро, своя файловая система, свой реестр.
//! Закрыли окно — исчезло всё, что внутри происходило, включая то, что успело
//! записаться в автозагрузку. Граница проходит по гипервизору, а не по списку
//! разрешений, и это единственное, что стоит называть песочницей.
//!
//! Работает она на машине человека, а не у нас. Мы храним файлы; считать чужой
//! `.exe` на наших процессорах — это отдельный бизнес с отдельными рисками, и
//! мы в него не идём.
//!
//! # Как не задушить программу зависимостями
//!
//! Песочница — чистая Windows. В ней нет ни Visual C++ Runtime, ни .NET, ни
//! того, что программа привыкла находить рядом. Поэтому внутрь отдаётся не
//! один файл, а **вся папка, в которой он лежит**, — там обычно и есть
//! библиотеки, ресурсы и настройки. Отдаётся только на чтение: программа не
//! испортит оригинал, даже если захочет.
//!
//! А чтобы она могла писать рядом с собой — многие пишут, и без этого не
//! запускаются, — содержимое сначала копируется внутрь песочницы, и запуск
//! идёт уже из копии. Копия живёт ровно столько, сколько окно.
//!
//! # Что человек выбирает сам
//!
//! Сеть и видеоускоритель выключены по умолчанию, и это не перестраховка.
//! Сеть — то, ради чего вымогатель вообще запускается: без неё он не позвонит
//! домой и не выгрузит ничего. Проброс видеокарты — прямой канал к драйверу
//! хозяина, то есть самая короткая дорога наружу из всей затеи. Включить можно
//! оба, но осознанно и по одному.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Куда песочница кладёт то, что мы ей отдали.
///
/// Внутри всегда одна и та же учётная запись `WDAGUtilityAccount` — так
/// устроена сама Windows Sandbox, и путь предсказуем.
const INSIDE: &str = r"C:\Users\WDAGUtilityAccount\Desktop\CudDrive";
/// Куда содержимое копируется перед запуском, чтобы программа могла писать.
const WORK: &str = r"C:\Users\WDAGUtilityAccount\Desktop\Работа";

/// Чего человек хочет от этого запуска.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wish {
    /// Что запускаем. Полный путь к файлу на машине.
    pub path: String,
    /// Дать доступ в интернет.
    ///
    /// Выключено по умолчанию: сеть — то, ради чего вымогатель запускается.
    #[serde(default)]
    pub network: bool,
    /// Пробросить видеокарту.
    ///
    /// Выключено по умолчанию: это прямой канал к драйверу хозяина и самая
    /// короткая дорога наружу из всей затеи.
    #[serde(default)]
    pub gpu: bool,
    /// Отдать внутрь всю папку, а не один файл.
    ///
    /// Включено по умолчанию: рядом с программой лежат её библиотеки, и без
    /// них она не запустится вовсе.
    #[serde(default = "yes")]
    pub folder: bool,
}

fn yes() -> bool {
    true
}

/// Готова ли машина к песочнице — и если нет, то чего не хватает.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Readiness {
    /// Можно запускать прямо сейчас.
    pub ready: bool,
    /// Компонент включён и `WindowsSandbox.exe` на месте.
    pub installed: bool,
    /// Виртуализация работает. Без неё компонент не включится.
    pub virtualized: bool,
    /// Редакция Windows позволяет. Домашняя — нет, и это ограничение Microsoft.
    pub edition_ok: bool,
    /// Что сказать человеку, если запустить нельзя.
    pub why: String,
    /// Чем это чинится. Пусто — чинить нечего.
    pub fix: String,
}

pub fn readiness() -> Readiness {
    let installed = Path::new(&exe_path()).exists();
    let edition = edition();
    let edition_ok = !edition.to_lowercase().contains("home")
        && !edition.to_lowercase().contains("домашн");
    let virtualized = virtualized();

    let (why, fix) = if installed {
        (String::new(), String::new())
    } else if !edition_ok {
        (
            format!("Песочница есть в Windows Pro и Enterprise, а у вас {edition}."),
            String::new(),
        )
    } else if !virtualized {
        (
            "Виртуализация выключена — без неё песочница не заработает.".into(),
            "Включите виртуализацию (SVM или VT-x) в настройках материнской платы.".into(),
        )
    } else {
        (
            "Компонент «Песочница Windows» ещё не включён.".into(),
            // Дословно, чтобы можно было скопировать: включение требует прав
            // администратора и перезагрузки, и сделать это за человека
            // программа не вправе.
            "Запустите PowerShell от имени администратора и выполните:\n\
             Enable-WindowsOptionalFeature -Online -FeatureName \"Containers-DisposableClientVM\" -All\n\
             После этого нужна перезагрузка."
                .into(),
        )
    };

    Readiness {
        ready: installed,
        installed,
        virtualized,
        edition_ok,
        why,
        fix,
    }
}

fn exe_path() -> String {
    let root = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\WindowsSandbox.exe")
}

/// Есть ли под нами гипервизор.
///
/// Спрашиваем систему её же средствами. Разбирать `cpuid` из Rust было бы
/// точнее и совершенно бесполезно: включённой в прошивке виртуализации мало,
/// нужен ещё и работающий Hyper-V, а про это знает только Windows.
fn virtualized() -> bool {
    run_hidden(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_ComputerSystem).HypervisorPresent",
        ],
    )
    .map(|out| out.trim().eq_ignore_ascii_case("true"))
    .unwrap_or(false)
}

fn edition() -> String {
    run_hidden(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_OperatingSystem).Caption",
        ],
    )
    .map(|s| s.trim().to_string())
    .unwrap_or_else(|| "Windows".into())
}

/// Запускает программу и отдаёт её вывод, не мигая чёрным окном.
fn run_hidden(program: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    /// CREATE_NO_WINDOW: у нас окно без консоли, и вспышка чёрного
    /// прямоугольника посреди работы выглядит как сбой.
    const NO_WINDOW: u32 = 0x0800_0000;

    let out = std::process::Command::new(program)
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Собирает описание песочницы и запускает её.
///
/// Возвращает путь к собранному описанию — не ради красоты: человек вправе
/// посмотреть, что именно мы отдали внутрь, и это единственный способ
/// проверить нас, не веря на слово.
pub fn launch(wish: &Wish) -> Result<String, String> {
    let ready = readiness();
    if !ready.ready {
        return Err(if ready.why.is_empty() {
            "Песочница недоступна".into()
        } else {
            ready.why
        });
    }

    let target = PathBuf::from(&wish.path);
    if !target.exists() {
        return Err("Файла больше нет на месте".into());
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or("Не разобрали имя файла")?;

    // Отдаём папку целиком, если попросили: рядом с программой лежат её
    // библиотеки, и одного файла ей обычно не хватает.
    let host = if wish.folder {
        target
            .parent()
            .map(|p| p.to_path_buf())
            .ok_or("Не нашли папку, в которой лежит файл")?
    } else {
        target.clone()
    };

    let inner = if wish.folder {
        format!(r"{WORK}\{name}")
    } else {
        format!(r"{WORK}\{name}")
    };

    /*
      Внутри сначала копия, потом запуск.

      Папка проброшена только на чтение — оригинал программа испортить не
      должна. Но писать рядом с собой ей часто нужно (настройки, журналы,
      распаковка), и без этого она просто не стартует. Копия внутри песочницы
      снимает противоречие и исчезает вместе с окном.
    */
    let command = format!(
        "cmd.exe /c robocopy \"{INSIDE}\" \"{WORK}\" /E /NFL /NDL /NJH /NJS & start \"\" \"{inner}\""
    );

    let wsb = format!(
        r#"<Configuration>
  <VGpu>{gpu}</VGpu>
  <Networking>{net}</Networking>
  <MappedFolders>
    <MappedFolder>
      <HostFolder>{host}</HostFolder>
      <SandboxFolder>{INSIDE}</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>{command}</Command>
  </LogonCommand>
  <MemoryInMB>4096</MemoryInMB>
</Configuration>
"#,
        gpu = if wish.gpu { "Enable" } else { "Disable" },
        net = if wish.network { "Default" } else { "Disable" },
        host = escape(&host.to_string_lossy()),
        command = escape(&command),
    );

    // Описание пересоздаётся при каждом запуске, поэтому новым machines подходит
    // новое имя, а машинам с прошлой установки — старое: файл лежит рядом с
    // настройкой и человек мог открыть его руками.
    let file = crate::paths::app_dir().ok_or("Не нашлось, куда положить описание песочницы")?;
    std::fs::create_dir_all(&file).map_err(|e| format!("не удалось создать папку: {e}"))?;
    let file = file.join("sandbox.wsb");
    std::fs::write(&file, wsb).map_err(|e| format!("не удалось записать описание: {e}"))?;

    use std::os::windows::process::CommandExt;
    std::process::Command::new(exe_path())
        .arg(&file)
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| format!("песочница не запустилась: {e}"))?;

    Ok(file.to_string_lossy().to_string())
}

/// Экранирование для XML.
///
/// Своё, потому что случай ровно один — путь с амперсандом или кавычкой в
/// имени папки. Такие пути бывают, и без этого описание становится битым XML,
/// а песочница молча не открывается.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
