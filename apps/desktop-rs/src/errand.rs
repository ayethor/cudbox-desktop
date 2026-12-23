//! Поручения — работа, которая переживает окно, из которого её попросили.
//!
//! # Зачем
//!
//! Мини-окно из меню проводника задумано как разговор на одну реплику: «куда
//! положить?» — «вот сюда». Но за этой репликой стоит отправка, а папка бывает
//! на десять гигабайт, и человек оказывался заперт в окне размером с открытку,
//! глядя на «Отправляем…». Закрыть его значило оборвать отправку на середине:
//! файлы читала и слала сама страница, а страница живёт ровно столько, сколько
//! окно.
//!
//! Здесь эта работа отделена от окна. Окно говорит, что и куда, — и свободно.
//! Дальше делает программа, которая всё равно висит в трее неделями, а когда
//! закончит, скажет об этом сама.
//!
//! # Почему не через движок копирования
//!
//! Соблазн был: там уже есть очередь, отправка и повторы. Но движок отвечает на
//! другой вопрос — «держать эту папку в облаке постоянно», — и всё внутри него
//! этому подчинено: он помнит отпечатки отправленного, чтобы не слать дважды,
//! и снимает их, когда папку убирают из синхронизации. Разовая отправка,
//! записанная в ту же память, сделала бы файл «уже отправленным» навсегда:
//! человек меняет его на диске, а копия в облаке не обновляется, потому что
//! когда-то он один раз выбрал «В облако».
//!
//! Поэтому очередь своя. Общее с движком — способ класть файл на сервер, и он
//! именно общий, а не переписанный рядом.
//!
//! # Порядок, а не гонка
//!
//! Поручения выполняются по одному. Две большие папки, отправленные разом,
//! поделили бы канал пополам и обе шли бы вдвое дольше; кроме того, у нас есть
//! постоянная плата за файл (обращение к хранилищу), и параллельность её не
//! убирает. Один поток, очередь, честный порядок.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tao::window::WindowId;

use crate::engine::{self, Engine};
use crate::sync::{self, Pending};

/// Сколько законченных поручений помним.
///
/// Список нужен, чтобы окно, вернувшееся через минуту, нашло свой результат, а
/// не пустоту. Держать их все незачем: это не журнал.
const REMEMBER: usize = 40;

/// О чём просят.
#[derive(Debug, Clone, Deserialize)]
pub struct Wish {
    /// Что отправляем — файл или папка, решаем сами по диску.
    pub path: String,
    /// В какое пространство. Пусто — личный диск.
    #[serde(default)]
    pub workspace: String,
    /// Куда в облаке, без имени самого файла. Пусто — корень.
    #[serde(default)]
    pub prefix: String,
    /// Нужна ли в конце ссылка. Это и есть разница между «В облако» и
    /// «Переслать ссылкой»: файл едет одинаково, а дверь наружу открывается
    /// только когда её просили.
    #[serde(default)]
    pub link: bool,
}

/// Как идут дела. Одно слово, потому что читает его страница.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// Ждёт своей очереди.
    Waiting,
    /// Считаем, из чего состоит папка.
    Looking,
    /// Отправляем.
    Going,
    Done,
    Failed,
}

/// Что показать про поручение — окну, которое его ждёт, или уведомлению.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub id: u64,
    /// Имя того, что отправляем, — так его назвал человек в проводнике.
    pub name: String,
    pub state: State,
    /// Папка это была или один файл. Меняет и текст, и ссылку.
    pub folder: bool,
    pub done: usize,
    pub total: usize,
    /// Отправлено байт из скольких. Проценты по файлам врут, когда среди
    /// сотни мелких лежит один на гигабайт.
    pub sent: u64,
    pub bytes: u64,
    /// Куда легло в облаке — полным путём, без имени пространства.
    pub target: String,
    pub workspace: String,
    /// Ссылка, если её просили и она получилась.
    pub link: String,
    /// Почему не вышло. Пусто, пока не случилось.
    pub error: String,
    /// Что именно шлём прямо сейчас — для строки под полосой.
    pub current: String,
}

struct Job {
    report: Report,
    wish: Wish,
    /// Окно, попросившее об этом. Нужно ровно для одного решения: показывать
    /// ли уведомление в углу. Если окно ещё открыто, оно скажет само, и
    /// второе сообщение о том же было бы шумом.
    from: Option<WindowId>,
}

struct Desk {
    jobs: Mutex<Inner>,
    wake: Condvar,
}

struct Inner {
    next: u64,
    queue: VecDeque<u64>,
    all: Vec<Job>,
    stop: bool,
}

static DESK: OnceLock<Arc<Desk>> = OnceLock::new();

/// Поднимает исполнителя. Зовётся один раз при запуске программы.
pub fn start(engine: Engine) {
    let desk = Arc::new(Desk {
        jobs: Mutex::new(Inner {
            next: 1,
            queue: VecDeque::new(),
            all: Vec::new(),
            stop: false,
        }),
        wake: Condvar::new(),
    });
    let _ = DESK.set(desk.clone());

    std::thread::Builder::new()
        .name("errands".into())
        .spawn(move || work(desk, engine))
        .ok();
}

/// Принимает поручение и сразу возвращает его номер.
///
/// Ничего не ждёт: в этом весь смысл. Страница получает номер и вправе тут же
/// закрыться — или следить за ним, пока открыта.
pub fn submit(wish: Wish, from: Option<WindowId>) -> Result<u64, String> {
    let Some(desk) = DESK.get() else {
        return Err("исполнитель не запущен".into());
    };
    let path = Path::new(&wish.path);
    if !path.exists() {
        return Err(format!("«{}» больше нет на диске", wish.path));
    }
    let folder = path.is_dir();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| wish.path.clone());

    let target = if wish.prefix.is_empty() {
        name.clone()
    } else {
        format!("{}/{}", wish.prefix.trim_end_matches('/'), name)
    };

    let mut inner = desk.jobs.lock().unwrap();
    let id = inner.next;
    inner.next += 1;
    inner.all.push(Job {
        report: Report {
            id,
            name,
            state: State::Waiting,
            folder,
            done: 0,
            total: 0,
            sent: 0,
            bytes: 0,
            target,
            workspace: wish.workspace.clone(),
            link: String::new(),
            error: String::new(),
            current: String::new(),
        },
        wish,
        from,
    });
    inner.queue.push_back(id);
    // Забываем старое только среди законченного: очередь трогать нельзя.
    forget_old(&mut inner);
    drop(inner);

    desk.wake.notify_all();
    Ok(id)
}

/// Как дела у одного поручения.
pub fn report(id: u64) -> Option<Report> {
    let desk = DESK.get()?;
    let inner = desk.jobs.lock().unwrap();
    inner
        .all
        .iter()
        .find(|j| j.report.id == id)
        .map(|j| j.report.clone())
}

/// Кто просил об этом поручении. Читает цикл событий, когда решает, показывать
/// ли уведомление.
pub fn asked_by(id: u64) -> Option<WindowId> {
    let desk = DESK.get()?;
    let inner = desk.jobs.lock().unwrap();
    inner
        .all
        .iter()
        .find(|j| j.report.id == id)
        .and_then(|j| j.from)
}

/// Все незаконченные — чтобы главное окно могло показать, что происходит.
pub fn afoot() -> Vec<Report> {
    let Some(desk) = DESK.get() else {
        return Vec::new();
    };
    let inner = desk.jobs.lock().unwrap();
    inner
        .all
        .iter()
        .filter(|j| !matches!(j.report.state, State::Done | State::Failed))
        .map(|j| j.report.clone())
        .collect()
}

/// Программа закрывается.
pub fn stop() {
    if let Some(desk) = DESK.get() {
        desk.jobs.lock().unwrap().stop = true;
        desk.wake.notify_all();
    }
}

fn forget_old(inner: &mut Inner) {
    let finished = inner
        .all
        .iter()
        .filter(|j| matches!(j.report.state, State::Done | State::Failed))
        .count();
    if finished <= REMEMBER {
        return;
    }
    let mut drop_left = finished - REMEMBER;
    inner.all.retain(|j| {
        let old = matches!(j.report.state, State::Done | State::Failed);
        if old && drop_left > 0 {
            drop_left -= 1;
            return false;
        }
        true
    });
}

/* ------------------------------------------------------------- работа ----- */

fn work(desk: Arc<Desk>, engine: Engine) {
    loop {
        let id = {
            let mut inner = desk.jobs.lock().unwrap();
            loop {
                if inner.stop {
                    return;
                }
                if let Some(id) = inner.queue.pop_front() {
                    break id;
                }
                inner = desk.wake.wait(inner).unwrap();
            }
        };

        run_one(&desk, &engine, id);

        // Цикл событий узнаёт о конце сам: у него окна, и только он вправе их
        // заводить. Мы лишь стучимся.
        crate::errand_finished(id);
    }
}

fn run_one(desk: &Arc<Desk>, engine: &Engine, id: u64) {
    let (wish, folder) = {
        let mut inner = desk.jobs.lock().unwrap();
        let Some(job) = inner.all.iter_mut().find(|j| j.report.id == id) else {
            return;
        };
        job.report.state = State::Looking;
        (job.wish.clone(), job.report.folder)
    };

    let target_root = {
        let inner = desk.jobs.lock().unwrap();
        inner
            .all
            .iter()
            .find(|j| j.report.id == id)
            .map(|j| j.report.target.clone())
            .unwrap_or_default()
    };

    /*
      Сначала пересчитываем, потом отправляем.

      Полоса, которая не знает своей длины, — это не полоса, а бегущая строка:
      она успокаивает, но не отвечает на единственный вопрос, который человек
      задаёт большой папке, — «сколько ещё ждать». Обход диска стоит секунды
      даже на десятках тысяч файлов, и эта секунда окупается.
    */
    let mut queue: Vec<Pending> = Vec::new();
    let mut too_big: Vec<String> = Vec::new();
    if folder {
        gather(
            Path::new(&wish.path),
            Path::new(&wish.path),
            &target_root,
            &wish.workspace,
            &mut queue,
            &mut too_big,
        );
    } else if let Ok(meta) = std::fs::metadata(&wish.path) {
        if meta.len() > sync::MAX_FILE {
            too_big.push(wish.path.clone());
        } else {
            queue.push(Pending {
                path: wish.path.clone(),
                target: target_root.clone(),
                workspace: wish.workspace.clone(),
                size: meta.len(),
                modified: 0,
            });
        }
    }

    let bytes: u64 = queue.iter().map(|p| p.size).sum();
    {
        let mut inner = desk.jobs.lock().unwrap();
        if let Some(job) = inner.all.iter_mut().find(|j| j.report.id == id) {
            job.report.total = queue.len();
            job.report.bytes = bytes;
            job.report.state = State::Going;
        }
    }

    if queue.is_empty() {
        let why = if too_big.is_empty() {
            "внутри нечего отправлять".to_string()
        } else {
            format!(
                "не отправить: {} — крупнее {} МБ",
                short(&too_big[0]),
                sync::MAX_FILE / 1024 / 1024
            )
        };
        finish(desk, id, Err(why));
        return;
    }

    let session = engine.session();
    if !session.live() {
        finish(desk, id, Err("программа не вошла в аккаунт".into()));
        return;
    }

    /*
      Файлы уходят пачками по четыре, а не по одному.

      Причина та же, что и у копирования папок: у каждого файла есть постоянная
      плата за обращение к хранилищу, и на мелких платится только она. Замер на
      двенадцати файлах по 48 КБ — подряд 12,4 секунды, по четыре около пяти.
      Человек, нажавший «В облако» на папке со снимками, ждёт эти минуты вживую.

      Ширина та же самая, что у движка, и берётся оттуда же: два числа для
      одного и того же однажды разойдутся, и объяснить, почему папка из меню
      грузится не так, как папка из синхронизации, будет нечем.
    */
    for (начало, кусок) in queue.chunks(engine::WIDTH).enumerate() {
        {
            let mut inner = desk.jobs.lock().unwrap();
            if inner.stop {
                return;
            }
            if let Some(job) = inner.all.iter_mut().find(|j| j.report.id == id) {
                job.report.done = начало * engine::WIDTH;
                job.report.current = short(&кусок[0].path);
            }
        }

        /*
          Одна попытка на файл, и это осознанно.

          Движок копирования повторяет вечно, потому что его дело — держать
          папку в облаке, и оборванная сеть там не отменяет задачу. Здесь
          человек нажал кнопку и ждёт ответа: молча висеть десять минут в
          повторах и не сказать ничего — хуже, чем честно сообщить, что не
          вышло. Он нажмёт ещё раз, и уже отправленное не поедет дважды.
        */
        let мастера: Vec<_> = кусок
            .iter()
            .map(|item| {
                let api = session.api.clone();
                let token = session.token.clone();
                let item = item.clone();
                std::thread::spawn(move || {
                    let out = engine::upload(&api, &token, &item);
                    (item, out)
                })
            })
            .collect();

        let mut уехало = 0u64;
        let mut беда: Option<String> = None;
        for h in мастера {
            let Ok((item, out)) = h.join() else { continue };
            match out {
                Ok(()) => уехало += item.size,
                // Называем первый сорвавшийся файл, а не последний: человек
                // читает одну строку, и полезнее та, с которой всё началось.
                Err(why) => {
                    беда.get_or_insert(format!("{}: {why}", short(&item.path)));
                }
            }
        }

        {
            let mut inner = desk.jobs.lock().unwrap();
            if let Some(job) = inner.all.iter_mut().find(|j| j.report.id == id) {
                job.report.sent += уехало;
                job.report.done = (начало * engine::WIDTH + кусок.len()).min(job.report.total);
            }
        }

        if let Some(why) = беда {
            finish(desk, id, Err(why));
            return;
        }
    }

    // Ссылку просят не всегда, и лишних мы не делаем: каждая — открытая дверь,
    // за которой потом надо следить.
    let link = if wish.link {
        match share(&session.api, &session.token, &target_root, folder, &wish.workspace) {
            Ok(url) => url,
            // Файлы доехали — это главное, и называть отправку неудачной из-за
            // ссылки нечестно. Скажем о ней отдельно.
            Err(why) => {
                finish_with_link(desk, id, String::new(), Some(format!("файлы в облаке, но ссылка не вышла: {why}")));
                return;
            }
        }
    } else {
        String::new()
    };

    finish_with_link(desk, id, link, None);
}

fn finish(desk: &Arc<Desk>, id: u64, out: Result<(), String>) {
    let mut inner = desk.jobs.lock().unwrap();
    if let Some(job) = inner.all.iter_mut().find(|j| j.report.id == id) {
        match out {
            Ok(()) => job.report.state = State::Done,
            Err(why) => {
                job.report.state = State::Failed;
                job.report.error = why;
            }
        }
        job.report.current = String::new();
    }
}

fn finish_with_link(desk: &Arc<Desk>, id: u64, link: String, warn: Option<String>) {
    let mut inner = desk.jobs.lock().unwrap();
    if let Some(job) = inner.all.iter_mut().find(|j| j.report.id == id) {
        job.report.state = State::Done;
        job.report.link = link;
        job.report.current = String::new();
        if let Some(w) = warn {
            job.report.error = w;
        }
    }
}

/// Собирает список файлов внутри папки.
///
/// Отдельный обход, а не тот, что у движка: у движка на каждом файле стоит
/// вопрос «а не отправляли ли мы это уже», и ответ он берёт из памяти
/// синхронизации. Здесь такого вопроса нет — человек только что попросил
/// отправить это целиком.
fn gather(
    dir: &Path,
    root: &Path,
    target_root: &str,
    workspace: &str,
    out: &mut Vec<Pending>,
    too_big: &mut Vec<String>,
) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for item in read.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        let name = item.file_name().to_string_lossy().to_string();
        if sync::skip(&name) {
            continue;
        }
        let path = item.path();
        if meta.is_dir() {
            gather(&path, root, target_root, workspace, out, too_big);
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if meta.len() > sync::MAX_FILE {
            too_big.push(path.to_string_lossy().to_string());
            continue;
        }
        out.push(Pending {
            target: format!("{target_root}/{rel}"),
            path: path.to_string_lossy().to_string(),
            workspace: workspace.to_string(),
            size: meta.len(),
            modified: 0,
        });
    }
}

/// Просит у сервера ссылку на то, что только что уехало.
///
/// Тридцать дней — то же значение, что и на странице, и по той же причине:
/// ссылку делают, чтобы отдать сегодня, а живущая вечно через год оказывается
/// забытой дверью в чужие файлы.
fn share(
    api: &str,
    token: &str,
    target: &str,
    folder: bool,
    workspace: &str,
) -> Result<String, String> {
    let name = target.rsplit('/').next().unwrap_or(target).to_string();
    // Завершающая косая — это и есть «ссылка на папку»: по ней сервер отличает
    // её от ссылки на файл.
    let path = if folder {
        format!("{target}/")
    } else {
        target.to_string()
    };

    let body = serde_json::json!({
        "projectSlug": "disk",
        "path": path,
        "title": name,
        "days": 30,
    });

    let mut call = ureq::post(&format!("{}/v1/shares", api.trim_end_matches('/')))
        .header("authorization", &format!("Bearer {token}"))
        .header("content-type", "application/json");
    if !workspace.is_empty() {
        call = call.header(crate::paths::WORKSPACE_HEADER, workspace);
    }

    let mut reply = call
        .send_json(&body)
        .map_err(|e| format!("сервер не дал ссылку: {e}"))?;
    let out: serde_json::Value = reply
        .body_mut()
        .read_json()
        .map_err(|e| format!("ответ сервера непонятен: {e}"))?;

    out.get("share")
        .and_then(|s| s.get("url"))
        .and_then(|u| u.as_str())
        .map(str::to_string)
        .ok_or_else(|| "в ответе сервера нет адреса ссылки".to_string())
}

/// Имя файла без пути — для строки, которую читает человек.
fn short(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}
