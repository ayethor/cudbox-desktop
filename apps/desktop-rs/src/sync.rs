//! Что синхронизируется и что с прошлого раза изменилось.
//!
//! Здесь только состояние и обход диска. Отправкой, слежением за папками и
//! очередью занимается [`crate::engine`] — разделено потому, что это состояние
//! читают из трёх мест сразу (окно, значок в трее, страница в чужом браузере),
//! а отправляет один поток, и смешивать их в одном файле значит однажды
//! запутаться, кто чем владеет.
//!
//! Это не диск Z. Диск Z — обратное направление: облако притворяется диском, а
//! файлы живут на сервере. Здесь файлы живут на компьютере, работают с ними
//! обычными программами, а копия уходит наверх.
//!
//! И это не зеркало. Удалили файл у себя — из облака он не исчезает. Копия,
//! пропадающая вслед за оригиналом, не копия, а второй способ потерять то же
//! самое.
//!
//! Отпечаток отправленного — размер и время изменения, как у любого средства
//! резервного копирования. Хеш содержимого честнее, но читать ради него каждый
//! файл целиком на каждой проверке дороже, чем изредка отправить лишний.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Сколько файлов набираем за один обход.
///
/// Не предел синхронизации, а предел одной порции: очередь отправляется и
/// набирается заново. Сто тысяч строк разом — это несколько мегабайт в памяти
/// и заметная пауза, во время которой программа ничего не делает.
const WALK_LIMIT: usize = 5000;

/// Насколько большой файл программа отправляет за один раз.
///
/// Файл читается в память целиком, поэтому предел есть. Он щедрее прежнего
/// втрое: раньше содержимое ехало в облако через страницу и через мост в
/// base64, и сотня мегабайт превращалась в сто тридцать мегабайт текста.
/// Теперь отправляет сама программа, и в память попадают ровно те байты,
/// которые лежат на диске.
///
/// Молча пропустить файл крупнее — худшее из возможного: человек уверен, что
/// копия есть, а её нет. Поэтому такие файлы не выбрасываются из обхода, а
/// возвращаются отдельным списком и называются на экране поимённо.
pub const MAX_FILE: u64 = 300 * 1024 * 1024;

/// Куда в облаке по умолчанию складываются копии с компьютера.
///
/// Отдельная папка, а не корень диска: иначе резервная копия рабочего стола
/// перемешивается с тем, что человек положил в облако руками, и разобрать
/// потом, что откуда, невозможно.
pub const HOME: &str = "Компьютер";

/// Настройка синхронизации целиком.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Общий выключатель. Выключенная синхронизация помнит папки: включить
    /// обратно — одно нажатие, а не выбирать всё заново.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// Путь на диске → отпечаток последней удачной отправки.
    #[serde(default)]
    pub sent: HashMap<String, Stamp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Folder {
    pub path: String,
    /// Как папка называется в облаке.
    pub label: String,
    /// Полный путь в облаке. Хранится, а не вычисляется: человек вправе
    /// положить папку не в «Компьютер», и это его решение должно пережить
    /// переименование чего угодно.
    #[serde(default)]
    pub target: String,
    /// В какое пространство едет копия. Пусто — личный диск.
    ///
    /// Раньше копия всегда ложилась на личный диск, и на то была причина:
    /// ноутбук принадлежит человеку, а не команде, и тратить общую квоту на
    /// него никто не соглашался. Но для студии всё наоборот — папка проекта
    /// должна уезжать туда, где её увидят остальные, иначе программа для
    /// команды бесполезна.
    ///
    /// Ответ не в запрете, а в том, чтобы спросить: пространство выбирают
    /// в тот же момент, что и папку в облаке, глядя на список своих команд.
    /// Молчаливого «куда-нибудь» здесь нет.
    #[serde(default)]
    pub workspace: String,
    /// Свой выключатель у каждой папки — рядом с общим.
    ///
    /// Общий отвечает на вопрос «работает ли копирование вообще», этот — «а эту
    /// папку сейчас копируем?». Без второго единственный способ временно
    /// исключить одну папку из шести — убрать её и добавлять заново, потеряв
    /// отметки об отправленном и отправив всё по второму разу.
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

impl Folder {
    /// Это один файл, а не папка.
    ///
    /// Из меню проводника синхронизацию просят и для отдельного файла — для
    /// договора, который правят неделю, или для сметы. Раньше такая запись
    /// попадала в список и молча ничего не делала: обход начинался с
    /// `read_dir`, а у файла его нет.
    pub fn is_file(&self) -> bool {
        std::path::Path::new(&self.path).is_file()
    }

    /// Путь в облаке — с оглядкой на старую настройку, где его не было.
    pub fn target_or_default(&self) -> String {
        if self.target.trim().is_empty() {
            format!("{HOME}/{}", self.label)
        } else {
            self.target.trim_matches('/').to_string()
        }
    }

    /// Работает ли эта папка сейчас — с учётом общего выключателя.
    pub fn live(&self, cfg: &Config) -> bool {
        cfg.enabled && self.enabled
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub modified: u64,
}

impl Stamp {
    pub fn of(meta: &std::fs::Metadata) -> Self {
        Stamp {
            size: meta.len(),
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0),
        }
    }
}

/// Один файл, который надо отправить.
#[derive(Debug, Clone, Serialize)]
pub struct Pending {
    /// Где лежит на компьютере.
    pub path: String,
    /// Куда ляжет в облаке — полным путём.
    pub target: String,
    /// В какое пространство. Пусто — личный диск.
    ///
    /// Едет вместе с файлом, а не берётся при отправке из настройки: между
    /// попаданием в очередь и отправкой человек вправе переложить папку в
    /// другое пространство, и файл, уехавший по новому адресу с половиной
    /// соседей по старому, — худшее из возможного.
    pub workspace: String,
    pub size: u64,
    pub modified: u64,
}

/// Файл, который нашёлся, но отправлен быть не может.
#[derive(Debug, Clone, Serialize)]
pub struct Oversize {
    pub path: String,
    pub target: String,
    pub size: u64,
}

/// Итог обхода: и то, что поедет, и то, что не поедет.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Scan {
    pub files: Vec<Pending>,
    /// Слишком крупные для одной отправки. Названы, а не спрятаны.
    pub oversize: Vec<Oversize>,
    /// Обход упёрся в предел: показано не всё, остальное придёт следующей
    /// порцией. Сказано вслух, чтобы пустая очередь потом не удивляла.
    pub capped: bool,
    pub limit: u64,
}

fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("CudDrive").join("sync.json"))
}

impl Config {
    pub fn load() -> Self {
        let Some(p) = config_path() else {
            return Self::default();
        };
        std::fs::read_to_string(p)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(p) = config_path() else {
            return Err("не нашлось, куда сохранить настройку".into());
        };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("не удалось создать папку: {e}"))?;
        }
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&p, raw).map_err(|e| format!("не удалось сохранить: {e}"))
    }

    /// Отметить файл отправленным.
    pub fn mark(&mut self, path: &str, stamp: Stamp) {
        self.sent.insert(path.to_string(), stamp);
    }

    /// Забыть отметки внутри папки — при её снятии со слежения.
    ///
    /// Иначе отметки от снятых папок копятся в файле настройки годами и
    /// однажды делают его тяжелее всего, что он описывает.
    pub fn forget(&mut self, root: &str) {
        self.sent.retain(|k, _| !k.starts_with(root));
    }
}

/// Что изменилось с прошлого раза во всех включённых папках.
pub fn pending(cfg: &Config) -> Scan {
    let mut out = Scan {
        limit: MAX_FILE,
        ..Scan::default()
    };
    for folder in &cfg.folders {
        if !folder.live(cfg) {
            continue;
        }
        let root = PathBuf::from(&folder.path);

        // Один файл — не обход, а проверка одной строчки.
        if folder.is_file() {
            check_one(&root, folder, cfg, &mut out);
            continue;
        }

        walk(
            &root,
            &folder.target_or_default(),
            &folder.workspace,
            &root,
            cfg,
            &mut out,
        );
        if out.files.len() >= WALK_LIMIT {
            break;
        }
    }
    out.capped = out.files.len() >= WALK_LIMIT;
    out
}

/// Куда в облаке ляжет один конкретный файл — и подлежит ли он отправке вообще.
///
/// Нужна, когда об изменении сообщила система: у нас на руках один путь, а не
/// список, и обходить ради него всю папку заново было бы расточительно.
pub fn place(cfg: &Config, path: &Path) -> Option<(Folder, String)> {
    let text = path.to_string_lossy().to_string();
    let folder = cfg
        .folders
        .iter()
        .filter(|f| f.live(cfg))
        // Самая длинная подходящая папка: вложенные папки в списке — не ошибка
        // человека, и файл должен ехать в ту, что ближе к нему.
        .filter(|f| text.starts_with(&f.path))
        .max_by_key(|f| f.path.len())?
        .clone();

    // Запись про один файл: путь совпал целиком, считать вложенность не от чего.
    if folder.is_file() {
        let target = folder.target_or_default();
        return Some((folder, target));
    }

    let root = PathBuf::from(&folder.path);
    let rel = path
        .strip_prefix(&root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    if rel.is_empty() || rel.split('/').any(skip) {
        return None;
    }
    let target = format!("{}/{rel}", folder.target_or_default());
    Some((folder, target))
}

/// Проверяет один файл, добавленный в список сам по себе.
///
/// Целью служит сам путь в облаке: у одиночного файла нет папки, от которой
/// считать вложенность, и «Компьютер/смета.txt» здесь — конечный адрес, а не
/// начало дерева.
fn check_one(path: &Path, folder: &Folder, cfg: &Config, out: &mut Scan) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let stamp = Stamp::of(&meta);
    let key = path.to_string_lossy().to_string();
    if cfg.sent.get(&key) == Some(&stamp) {
        return;
    }

    let target = folder.target_or_default();

    if stamp.size > MAX_FILE {
        out.oversize.push(Oversize {
            path: key,
            target,
            size: stamp.size,
        });
        return;
    }

    out.files.push(Pending {
        target,
        path: key,
        workspace: folder.workspace.clone(),
        size: stamp.size,
        modified: stamp.modified,
    });
}

fn walk(
    dir: &Path,
    target_root: &str,
    workspace: &str,
    root: &Path,
    cfg: &Config,
    out: &mut Scan,
) {
    if out.files.len() >= WALK_LIMIT {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };

    for item in read.flatten() {
        if out.files.len() >= WALK_LIMIT {
            return;
        }
        let Ok(meta) = item.metadata() else { continue };
        let path = item.path();
        let name = item.file_name().to_string_lossy().to_string();

        // Служебное и временное не отправляем: папки сборки, кеши и мусор
        // системы весят больше самих файлов и меняются каждую секунду.
        if skip(&name) {
            continue;
        }

        if meta.is_dir() {
            walk(&path, target_root, workspace, root, cfg, out);
            continue;
        }

        let stamp = Stamp::of(&meta);
        let key = path.to_string_lossy().to_string();
        if cfg.sent.get(&key) == Some(&stamp) {
            continue;
        }

        // Путь в облаке строится от корня папки, чтобы дерево приехало как
        // есть, а не рассыпалось в один список.
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let target = format!("{target_root}/{rel}");

        if stamp.size > MAX_FILE {
            out.oversize.push(Oversize {
                path: key,
                target,
                size: stamp.size,
            });
            continue;
        }

        out.files.push(Pending {
            target,
            path: key,
            workspace: workspace.to_string(),
            size: stamp.size,
            modified: stamp.modified,
        });
    }
}

/// Что не отправляем никогда.
pub fn skip(name: &str) -> bool {
    const NEVER: [&str; 14] = [
        "node_modules",
        "target",
        ".git",
        ".next",
        "__pycache__",
        "$RECYCLE.BIN",
        "System Volume Information",
        "Thumbs.db",
        "desktop.ini",
        ".DS_Store",
        "AppData",
        "venv",
        ".venv",
        ".cache",
    ];
    NEVER.contains(&name)
        || name.ends_with(".tmp")
        || name.ends_with(".crdownload")
        || name.ends_with(".partial")
        // Word и Excel держат рядом с документом скрытый файл блокировки и
        // переписывают его при каждом нажатии клавиши.
        || name.starts_with("~$")
}
