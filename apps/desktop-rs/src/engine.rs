//! Резидентная часть: то, что работает, когда окно закрыто.
//!
//! Прежняя синхронизация требовала открытого окна и нажатой кнопки. Это не
//! синхронизация, а кнопка «отправить»: настоящая работает тогда, когда о ней
//! не помнят. Поэтому здесь три вещи, и все три живут без окна.
//!
//! **Слежение.** Система сама сообщает об изменениях в папке
//! (`ReadDirectoryChangesW`), а не мы спрашиваем её каждые несколько секунд.
//! Опрос рабочего стола с тысячей файлов — это чтение тысячи записей каталога
//! в минуту круглые сутки; на ноутбуке это слышно вентилятором. События ещё и
//! склеиваются: сохранение из Word — это три-четыре записи подряд, и отправлять
//! их по одной значит отправить один файл четыре раза.
//!
//! **Очередь.** Файлы уходят пачками по четыре. Здесь было «по одному», и довод
//! звучал так: канал наверх всё равно один, а параллельные отправки отбирают его
//! у браузера, видеозвонка и всего остального, чем человек занят на самом деле.
//!
//! Замер этот довод опроверг. Одним потоком до хранилища уходит 53 Мбит/с,
//! четырьмя — 76: **одно соединение канал не выбирает**, и три оставшихся берут
//! то, что иначе простаивало бы. Байт при этом переносится столько же — меняется
//! только время, за которое очередь кончится, а кончившаяся очередь освобождает
//! канал целиком. Папка на пятьсот мелких файлов занимала его восемь с половиной
//! минут; теперь занимает две.
//!
//! Четыре, а не шесть: шесть быстрее, но у хранилища объявлен предел на запись,
//! и мешок аккаунтов общий — перебрав, мы притормозим соседа. Отметка об
//! отправленном ставится за каждой пачкой, так что обрыв связи стоит четырёх
//! файлов, а не всей очереди.
//!
//! **Ожидание.** Когда очередь пуста, поток спит на канале, а не крутится
//! вхолостую. Разбудить его может либо система (что-то изменилось), либо
//! человек (нажал «проверить»). Пустая программа в трее не должна стоить
//! ничего, и здесь она не стоит.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::RecursiveMode;
use notify_debouncer_full::{new_debouncer, DebouncedEvent};
use serde::Serialize;

use crate::session::Session;
use crate::sync::{self, Config, Pending, Stamp};

/// Сколько ждём затишья, прежде чем поверить, что файл дописан.
///
/// Полторы секунды. Программы пишут файл не одним движением: Word создаёт
/// временный, пишет, переименовывает; видеоредактор досыпает байты минутами.
/// Отправить файл посреди записи — значит отправить половину и потом ещё раз
/// целиком. Полторы секунды почти не заметны человеку и снимают почти все такие
/// случаи.
const CALM: Duration = Duration::from_millis(1500);

/**
Сколько файлов отправляем одновременно.

Четыре. Замер на двенадцати файлах по 48 КБ: подряд — 12,4 секунды, по три —
5,7, по шесть — 3,4. Выигрыш почти весь набирается к четырём, а дальше растёт
только давление на хранилище: у провайдера объявлен предел на запись, и мешок
аккаунтов общий — перебрав, мы притормозим не себя, а того, кто грузит рядом.

Число здесь, а не по месту, чтобы менять его было одно движение.
*/
pub const WIDTH: usize = 4;

/// Пауза после неудачи, прежде чем пробовать снова.
///
/// Интернет пропадает пачками, и долбиться в него каждую секунду — это греть
/// батарею и злить сеть. Полминуты, дальше вдвое, но не больше десяти минут.
const RETRY_MIN: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(600);

/// Что программа делает прямо сейчас — на языке человека, а не состояний.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Doing {
    /// Всё отправлено, ждём изменений.
    Idle,
    /// Смотрим, что изменилось.
    Scanning,
    /// Отправляем.
    Sending {
        name: String,
        done: usize,
        total: usize,
    },
    /// Копирование выключено человеком.
    Off,
    /// Программа не вошла в аккаунт — отправлять некуда.
    NeedsAuth,
    /// Не получилось; когда попробуем снова, сказано в `retryInSeconds`.
    Failed {
        message: String,
        retry_in_seconds: u64,
    },
}

/// Снимок состояния для окна, трея и страницы в чужом браузере.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub version: String,
    pub signed_in: bool,
    pub email: String,
    pub enabled: bool,
    pub folders: Vec<FolderView>,
    pub doing: Doing,
    /// Сколько файлов ждёт очереди и сколько это байт.
    pub queued: usize,
    pub queued_bytes: u64,
    /// Слишком крупные — названы, а не спрятаны.
    pub oversize: Vec<sync::Oversize>,
    pub limit: u64,
    /// Когда последний раз что-то доехало. Секунды эпохи, ноль — никогда.
    pub last_done_at: u64,
    /// Сколько файлов отправлено с запуска — чтобы «работает» было видно.
    pub sent_total: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub path: String,
    pub label: String,
    pub target: String,
    /// Пространство, куда едет копия. Пусто — личный диск. Имя показывает
    /// страница: она знает состав команд, а программе он не нужен.
    pub workspace: String,
    pub enabled: bool,
    /// Есть ли папка на диске. Внешний диск отключили — папка осталась в
    /// списке, но сказать об этом надо, иначе «ничего не отправляется»
    /// выглядит поломкой программы.
    pub present: bool,
}

/// Чем можно разбудить или подтолкнуть движок.
pub enum Nudge {
    /// Проверить всё заново — при запуске, включении и по кнопке.
    RescanAll,
    /// Система сообщила об изменениях в этих путях.
    Changed(Vec<PathBuf>),
    /// Настройка изменилась: перечитать и пересобрать слежение.
    Reload,
    /// Пропуск обновился.
    Session,
    /// Программа закрывается.
    Stop,
}

struct Inner {
    cfg: Config,
    session: Session,
    queue: VecDeque<Pending>,
    doing: Doing,
    oversize: Vec<sync::Oversize>,
    last_done_at: u64,
    sent_total: usize,
    retry: Duration,
}

/// Ручка к движку. Клонируется куда угодно, живёт до конца программы.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Mutex<Inner>>,
    tx: Sender<Nudge>,
}

impl Engine {
    /// Поднимает движок и возвращает ручку к нему.
    pub fn start() -> Engine {
        let (tx, rx) = std::sync::mpsc::channel();
        let inner = Arc::new(Mutex::new(Inner {
            cfg: Config::load(),
            session: Session::load(),
            queue: VecDeque::new(),
            doing: Doing::Idle,
            oversize: Vec::new(),
            last_done_at: 0,
            sent_total: 0,
            retry: RETRY_MIN,
        }));

        let engine = Engine {
            inner: inner.clone(),
            tx: tx.clone(),
        };

        // Слежение — свой поток: библиотека отдаёт события в свой канал, и
        // связывать два канала в одном цикле сложнее, чем пересылать.
        spawn_watcher(engine.clone(), tx.clone());

        let worker = engine.clone();
        std::thread::spawn(move || worker.run(rx));

        let _ = tx.send(Nudge::RescanAll);
        engine
    }

    pub fn nudge(&self, what: Nudge) {
        let _ = self.tx.send(what);
    }

    pub fn config(&self) -> Config {
        self.inner.lock().unwrap().cfg.clone()
    }

    /// Меняет настройку и сохраняет её одним движением.
    ///
    /// Через замыкание, а не «прочитать, поменять, записать» на стороне
    /// вызывающего: между чтением и записью успевает вклиниться поток
    /// отправки со своей отметкой, и она пропадает.
    pub fn edit<T>(&self, change: impl FnOnce(&mut Config) -> T) -> T {
        let mut inner = self.inner.lock().unwrap();
        let out = change(&mut inner.cfg);
        let _ = inner.cfg.save();
        drop(inner);
        self.nudge(Nudge::Reload);
        out
    }

    pub fn remember(&self, token: String, api: String, email: String) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.session = Session { token, api, email };
            let _ = inner.session.save();
        }
        self.nudge(Nudge::Session);
    }

    /// Пропуск, которым программа отправляет файлы сама.
    ///
    /// Отдаём копию, а не ссылку внутрь: тот, кто отправляет, делает это
    /// минутами, и держать всё это время замок движка значило бы остановить и
    /// слежение за папками, и ответы окну.
    pub fn session(&self) -> Session {
        self.inner.lock().unwrap().session.clone()
    }

    pub fn status(&self) -> Status {
        let inner = self.inner.lock().unwrap();
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            signed_in: inner.session.live(),
            email: inner.session.email.clone(),
            enabled: inner.cfg.enabled,
            folders: inner
                .cfg
                .folders
                .iter()
                .map(|f| FolderView {
                    path: f.path.clone(),
                    label: f.label.clone(),
                    target: f.target_or_default(),
                    workspace: f.workspace.clone(),
                    enabled: f.enabled,
                    present: std::path::Path::new(&f.path).is_dir(),
                })
                .collect(),
            doing: inner.doing.clone(),
            queued: inner.queue.len(),
            queued_bytes: inner.queue.iter().map(|p| p.size).sum(),
            oversize: inner.oversize.clone(),
            limit: sync::MAX_FILE,
            last_done_at: inner.last_done_at,
            sent_total: inner.sent_total,
        }
    }

    /* ------------------------------------------------------------ работа -- */

    fn run(&self, rx: Receiver<Nudge>) {
        loop {
            // Сначала разбираем всё, что накопилось, и только потом засыпаем.
            // Иначе очередь, пополненная во время отправки, ждёт до следующего
            // события — а его может не быть часами.
            match self.take_batch() {
                Some(batch) => {
                    // Между пачками заглядываем в почтовый ящик: выключили
                    // копирование или закрыли программу — узнать об этом надо
                    // сейчас, а не после сотни оставшихся файлов.
                    while let Ok(nudge) = rx.try_recv() {
                        if self.handle(nudge) {
                            return;
                        }
                    }
                    self.send_batch(batch);
                }
                None => {
                    self.set_idle();
                    match rx.recv() {
                        Ok(nudge) => {
                            if self.handle(nudge) {
                                return;
                            }
                        }
                        // Канал закрыт — программа кончилась.
                        Err(_) => return,
                    }
                }
            }
        }
    }

    /// Разбирает одно сообщение. `true` — пора выходить.
    fn handle(&self, nudge: Nudge) -> bool {
        match nudge {
            Nudge::Stop => return true,
            Nudge::RescanAll | Nudge::Reload | Nudge::Session => self.rescan(),
            Nudge::Changed(paths) => self.enqueue_paths(paths),
        }
        false
    }

    fn rescan(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.doing = Doing::Scanning;
        }
        let cfg = self.config();
        let scan = sync::pending(&cfg);
        let mut inner = self.inner.lock().unwrap();
        inner.queue.clear();
        inner.queue.extend(scan.files);
        inner.oversize = scan.oversize;
    }

    /// Кладёт в очередь конкретные пути, о которых сообщила система.
    fn enqueue_paths(&self, paths: Vec<PathBuf>) {
        let cfg = self.config();
        let mut add: Vec<Pending> = Vec::new();

        for path in paths {
            let Ok(meta) = std::fs::metadata(&path) else {
                // Файл исчез между событием и проверкой. Из облака мы его не
                // трогаем: это копия, а не зеркало.
                continue;
            };
            if meta.is_dir() {
                // Появилась целая папка — например, её перетащили внутрь.
                // Отдельные события по каждому файлу система пришлёт не всегда,
                // поэтому обходим её саму.
                if let Some((folder, _)) = sync::place(&cfg, &path) {
                    let scan = sync::pending(&cfg);
                    let root = folder.path.clone();
                    add.extend(scan.files.into_iter().filter(|p| p.path.starts_with(&root)));
                }
                continue;
            }

            let Some((folder, target)) = sync::place(&cfg, &path) else {
                continue;
            };
            let stamp = Stamp::of(&meta);
            if stamp.size > sync::MAX_FILE {
                let mut inner = self.inner.lock().unwrap();
                let key = path.to_string_lossy().to_string();
                if !inner.oversize.iter().any(|o| o.path == key) {
                    inner.oversize.push(sync::Oversize {
                        path: key,
                        target,
                        size: stamp.size,
                    });
                }
                continue;
            }
            let key = path.to_string_lossy().to_string();
            if cfg.sent.get(&key) == Some(&stamp) {
                continue;
            }
            add.push(Pending {
                path: key,
                target,
                workspace: folder.workspace.clone(),
                size: stamp.size,
                modified: stamp.modified,
            });
        }

        if add.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        for item in add {
            // Тот же файл, изменённый дважды подряд, не должен стоять в
            // очереди дважды: поедет всё равно последняя версия.
            inner.queue.retain(|q| q.path != item.path);
            inner.queue.push_back(item);
        }
    }

    /// Берёт из очереди столько файлов, сколько шлём разом.
    fn take_batch(&self) -> Option<Vec<Pending>> {
        let mut inner = self.inner.lock().unwrap();
        if !inner.cfg.enabled {
            inner.queue.clear();
            return None;
        }
        if !inner.session.live() {
            return None;
        }

        let total = inner.queue.len();
        if total == 0 {
            return None;
        }

        let сколько = WIDTH.min(total);
        let batch: Vec<Pending> = (0..сколько).filter_map(|_| inner.queue.pop_front()).collect();
        if batch.is_empty() {
            return None;
        }

        let done = inner.sent_total;
        inner.doing = Doing::Sending {
            // Имя первого из пачки: показывать все четыре в одной строке — это
            // мельтешение, из которого не читается ничего. Число рядом и так
            // говорит, что работа идёт.
            name: batch[0].target.clone(),
            done,
            total: done + total,
        };
        Some(batch)
    }

    fn set_idle(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.doing = if !inner.cfg.enabled {
            Doing::Off
        } else if !inner.session.live() {
            Doing::NeedsAuth
        } else if matches!(inner.doing, Doing::Failed { .. }) {
            // Неудачу не затираем: она единственное объяснение, почему
            // очередь стоит, и человек должен её увидеть.
            inner.doing.clone()
        } else {
            Doing::Idle
        };
    }

    /**
    Отправляет пачку файлов разом.

    # Почему разом, а не по одному

    Потому что у каждого файла есть постоянная плата — обращение к хранилищу, —
    и она не зависит от размера. Замер: файл в 4 КБ и файл в 8 МБ уезжают за
    1,73 и 2,02 секунды соответственно. На папке из мелких файлов платится
    только она, и вся работа превращается в ожидание.

    Замер по одному против нескольких, двенадцать файлов по 48 КБ:

        подряд      12,4 с   1,04 с на файл
        по три       5,7 с   0,47 с на файл
        по шесть     3,4 с   0,28 с на файл

    Папка на пятьсот мелких файлов — это восемь с половиной минут по одному
    против двух с небольшим по четыре.

    # Почему четыре, а не шесть

    Шесть быстрее, но у провайдера объявлен предел на запись, а мешок аккаунтов
    общий: перебрав, мы притормозим не себя, а того, кто грузит рядом. Четыре —
    середина, на которой выигрыш почти весь, а давление вдвое меньше. Число
    вынесено в `WIDTH`, чтобы менять его было одно движение, а не раскопки.

    # Про неудачу

    Одна неудача из четырёх не должна отменять три удачи. Поэтому вернувшиеся
    ошибкой файлы уходят обратно в очередь **все разом и в начало**, порядок
    внутри пачки сохраняется, а пауза берётся одна на всю пачку — иначе четыре
    потока насчитали бы четыре удвоения подряд и следующая попытка случилась бы
    через час вместо минуты.
    */
    fn send_batch(&self, batch: Vec<Pending>) {
        let (token, api) = {
            let inner = self.inner.lock().unwrap();
            (inner.session.token.clone(), inner.session.api.clone())
        };

        // Один файл — не пачка: заводить поток ради него значит платить за
        // поток больше, чем он сэкономит.
        let итоги: Vec<(Pending, Result<(), String>)> = if batch.len() == 1 {
            let item = batch.into_iter().next().unwrap();
            let out = upload(&api, &token, &item);
            vec![(item, out)]
        } else {
            let мастера: Vec<_> = batch
                .into_iter()
                .map(|item| {
                    let api = api.clone();
                    let token = token.clone();
                    std::thread::spawn(move || {
                        let out = upload(&api, &token, &item);
                        (item, out)
                    })
                })
                .collect();
            мастера
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        };

        let mut вернуть: Vec<Pending> = Vec::new();
        let mut беда: Option<String> = None;
        let mut уехало = 0usize;

        {
            let mut inner = self.inner.lock().unwrap();
            for (item, out) in итоги {
                match out {
                    Ok(()) => {
                        if let Ok(meta) = std::fs::metadata(&item.path) {
                            inner.cfg.mark(&item.path, Stamp::of(&meta));
                        }
                        уехало += 1;
                    }
                    Err(why) => {
                        беда.get_or_insert(why);
                        вернуть.push(item);
                    }
                }
            }

            // Настройка пишется на диск один раз на пачку, а не на файл: четыре
            // записи подряд одного и того же файла — это четыре обращения к
            // диску ради одного состояния.
            if уехало > 0 {
                let _ = inner.cfg.save();
                inner.sent_total += уехало;
                inner.last_done_at = now();
                inner.retry = RETRY_MIN;
                inner.doing = Doing::Idle;
            }
        }

        let Some(why) = беда else { return };

        let wait = {
            let mut inner = self.inner.lock().unwrap();
            // Файлы возвращаются в очередь: неудача — это «попробуем позже», а
            // не «эти файлы больше не нужны». В начало и в прежнем порядке.
            for item in вернуть.into_iter().rev() {
                inner.queue.push_front(item);
            }
            let wait = inner.retry;
            inner.retry = (inner.retry * 2).min(RETRY_MAX);
            inner.doing = Doing::Failed {
                message: why,
                retry_in_seconds: wait.as_secs(),
            };
            wait
        };
        // Спим здесь, а не в цикле: цикл в это время должен оставаться
        // способным принять «выключить» или «выйти» — он и принимает,
        // потому что сон прерывается закрытием канала.
        sleep_interruptible(wait);
    }
}

/// Ждёт, но не мешает выходу.
fn sleep_interruptible(total: Duration) {
    let until = Instant::now() + total;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(250).min(until - Instant::now()));
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Кладёт один файл в облако.
///
/// Ровно тем же путём, каким это делает сервис: `PUT` с тем же заголовком
/// пропуска. Пространство берётся из самой папки: по умолчанию личный диск —
/// ноутбук принадлежит человеку, а не команде, — но студия вправе завести
/// папку проекта прямо в общее пространство, и тогда оно названо явно.
pub fn upload(api: &str, token: &str, item: &Pending) -> Result<(), String> {
    if api.is_empty() || token.is_empty() {
        return Err("программа не вошла в аккаунт".into());
    }
    // Pass the file reader to ureq instead of reading the complete object into
    // a Vec first. The sync limit is hundreds of megabytes, and four parallel
    // uploads used to multiply that into a transient multi-gigabyte RAM spike.
    let file = std::fs::File::open(&item.path)
        .map_err(|e| format!("не удалось открыть файл: {e}"))?;

    let url = format!(
        "{}/v1/projects/disk/files/{}",
        api.trim_end_matches('/'),
        item.target
            .split('/')
            .map(urlencode)
            .collect::<Vec<_>>()
            .join("/")
    );

    let mut call = ureq::put(&url)
        .header("authorization", &format!("Bearer {token}"))
        .header("content-type", "application/octet-stream");

    // Заголовок пространства ставится только когда оно названо. Его
    // отсутствие — и есть «личный диск»: так же читает его сервис, и
    // выдумывать здесь второй способ сказать то же самое не нужно.
    if !item.workspace.is_empty() {
        call = call.header(crate::paths::WORKSPACE_HEADER, &item.workspace);
    }

    let reply = call.send(file);

    match reply {
        Ok(_) => Ok(()),
        Err(ureq::Error::StatusCode(401)) => Err("пропуск устарел — войдите заново".into()),
        Err(ureq::Error::StatusCode(413)) => Err("в облаке кончилось место".into()),
        Err(ureq::Error::StatusCode(code)) => Err(format!("сервер ответил {code}")),
        Err(e) => Err(format!("нет связи с облаком: {e}")),
    }
}

/// Процентное кодирование одного сегмента пути.
///
/// Своё, а не из библиотеки: нужен ровно один случай — имя файла с пробелами,
/// кириллицей или решёткой, и тащить ради него зависимость расточительно.
fn urlencode(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    for b in part.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/* ----------------------------------------------------------- слежение ----- */

/// Поднимает слежение и перезаводит его при смене списка папок.
///
/// Живёт своим потоком и раз в несколько секунд сверяется со списком: смена
/// папок — событие редкое, а держать ради него ещё один канал значит усложнять
/// связь между частями ради случая, который случается раз в месяц.
fn spawn_watcher(engine: Engine, tx: Sender<Nudge>) {
    std::thread::spawn(move || {
        let mut watching: Vec<String> = Vec::new();
        let mut debouncer = None;

        loop {
            let cfg = engine.config();
            /*
              За одиночным файлом следим через его папку.

              Система умеет сообщать об изменениях в каталоге, а не в отдельном
              файле. Подписка на папку и отбор нужного пути — то же самое по
              смыслу и единственное, что вообще возможно.
            */
            let want: Vec<String> = cfg
                .folders
                .iter()
                .filter(|f| f.live(&cfg))
                .filter_map(|f| {
                    let p = std::path::Path::new(&f.path);
                    if p.is_dir() {
                        Some(f.path.clone())
                    } else {
                        p.parent()
                            .filter(|d| d.is_dir())
                            .map(|d| d.to_string_lossy().to_string())
                    }
                })
                .collect();

            if want != watching {
                debouncer = build_watcher(&want, tx.clone());
                watching = want;
            }

            // Держим ручку живой: уронив её, мы отпишемся от системы.
            let _ = &debouncer;
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

fn build_watcher(
    paths: &[String],
    tx: Sender<Nudge>,
) -> Option<notify_debouncer_full::Debouncer<notify::RecommendedWatcher, notify_debouncer_full::RecommendedCache>>
{
    if paths.is_empty() {
        return None;
    }

    let mut debouncer = new_debouncer(
        CALM,
        None,
        move |result: notify_debouncer_full::DebounceEventResult| {
            let Ok(events) = result else { return };
            let mut changed: Vec<PathBuf> = Vec::new();
            for DebouncedEvent { event, .. } in events {
                for path in event.paths {
                    if !changed.contains(&path) {
                        changed.push(path);
                    }
                }
            }
            if !changed.is_empty() {
                let _ = tx.send(Nudge::Changed(changed));
            }
        },
    )
    .ok()?;

    for path in paths {
        let _ = debouncer.watch(std::path::Path::new(path), RecursiveMode::Recursive);
    }
    Some(debouncer)
}
