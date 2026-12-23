//! Как сервис в обычном браузере разговаривает с запущенной программой.
//!
//! Здесь чинится то, на что человек справедливо пожаловался: программа
//! запущена, а вкладка «Синхронизация» в браузере уверяет, что программы нет.
//! Иначе и быть не могло — у вкладки нет никакого способа заметить соседнее
//! окно. Внутри самой программы страница разговаривает с ней через мост, но
//! мост есть только там.
//!
//! Поэтому программа поднимает крошечный слушатель на `127.0.0.1`, а страница
//! стучится в него. Так же устроены Dropbox, Zoom и всё, у чего есть и сайт, и
//! программа: другого способа связать вкладку с процессом на той же машине
//! браузер не даёт.
//!
//! **Порт фиксированный, а не случайный.** Случайный пришлось бы где-то
//! записать, а вкладка не читает файлов. Берём первый свободный из короткого
//! ряда — страница перебирает тот же ряд.
//!
//! **Про безопасность прямо.** Слушатель открыт всему, что работает на этой
//! машине, поэтому:
//!
//!  - он **никогда** не отдаёт пропуск наружу — ни в одном ответе;
//!  - он принимает запрос только с известного нам адреса: `Origin` сверяется со
//!    списком. Чужой сайт подделать `Origin` не может — это заголовок, который
//!    ставит сам браузер, и в этом весь смысл проверки;
//!  - соседняя программа на той же машине `Origin` подделать может. Что она
//!    получит: список синхронизируемых папок и возможность выключить
//!    копирование. Неприятно, но не разрушительно, и это цена того, чтобы
//!    вкладка вообще работала. Файлы и пропуск так не достать.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};

use crate::engine::Engine;

/// Ряд портов, который перебирают обе стороны.
///
/// Четыре штуки: на машине может быть открыто несколько учётных записей
/// Windows, и у каждой своя программа со своим слушателем.
pub const PORTS: [u16; 4] = [45177, 45178, 45179, 45180];

/// Кому позволено разговаривать с программой.
///
/// Строгий список, а не «любой localhost»: на машине разработчика на localhost
/// живёт десяток чужих проектов, и ни одному из них тут делать нечего.
fn allowed(origin: &str) -> bool {
    const EXACT: [&str; 6] = [
        "http://localhost:3000",
        "http://127.0.0.1:3000",
        "https://my-cudbox.cv",
        "https://p01--cloudmi-console--zk4pyj7xd6rd.code.run",
        "https://app.cudbox.workers.dev",
        "https://app.mayner4onix.workers.dev",
    ];
    // Пустой `Origin` — это не браузер: так приходит `curl` и сама программа.
    // Запретить его нельзя (внутри программы страница ходит через мост, но
    // проверять свой же слушатель иногда полезно), поэтому пускаем только
    // читать — см. `mutating`.
    EXACT.contains(&origin)
}

/// Чем кончилась попытка занять порт.
pub enum Claim {
    /// Порт наш, программа первая.
    Mine(TcpListener, u16),
    /// Программа уже работает — вот на каком порту.
    Running(u16),
    /// Все порты заняты кем-то посторонним. Работаем без слушателя: окно
    /// программы разговаривает через мост и без него, страдает только вкладка
    /// в браузере — и об этом честнее промолчать, чем не запуститься вовсе.
    NoPort,
}

/// Занимает порт — или обнаруживает, что программа уже запущена.
///
/// Второй запуск неизбежен: значок в трее живёт неделями, а ярлык на рабочем
/// столе никуда не девается. Две копии — это две очереди, два слежения и
/// каждый файл, отправленный дважды. Поэтому вторая копия поднимает окно
/// первой и уходит.
pub fn claim() -> Claim {
    for port in PORTS {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => return Claim::Mine(listener, port),
            // Порт занят. Наш ли это сосед или чужая программа — выясняется
            // вопросом: чужая не ответит нашим состоянием.
            Err(_) if ours(port) => return Claim::Running(port),
            Err(_) => continue,
        }
    }
    Claim::NoPort
}

/// Наша ли программа сидит на этом порту.
fn ours(port: u16) -> bool {
    ask(port, "GET /status HTTP/1.1")
        .map(|body| body.contains("\"signedIn\""))
        .unwrap_or(false)
}

/// Просит уже запущенную копию показаться человеку.
pub fn wake(port: u16) {
    let _ = ask(port, "POST /show HTTP/1.1");
}

/// Передаёт работающей копии просьбу из меню проводника.
///
/// Путь уезжает в строке запроса, а не в теле: тело потребовало бы заголовков
/// и `Origin`, а этот запрос идёт не из браузера, а из соседнего процесса —
/// нашего же собственного, запущенного проводником секунду назад.
pub fn ask_open(port: u16, verb: &str, path: &str) {
    let line = format!(
        "POST /open-with?do={}&path={} HTTP/1.1",
        urlencode(verb),
        urlencode(path)
    );
    let _ = ask(port, &line);
}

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

/// Разбирает строку запроса в пары.
fn query(raw: &str) -> Vec<(String, String)> {
    raw.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.to_string(), urldecode(v)))
        .collect()
}

fn urldecode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn ask(port: u16, line: &str) -> Option<String> {
    let mut stream = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        std::time::Duration::from_millis(400),
    )
    .ok()?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_millis(800)))
        .ok()?;
    // Перевод строки собран из кода, а не написан буквой: в HTTP это именно
    // «возврат каретки и перевод строки», и редактор, который однажды
    // нормализует окончания строк в этом файле, тихо сломал бы протокол.
    let nl = "\r\n";
    stream
        .write_all(format!("{line}{nl}host: 127.0.0.1{nl}connection: close{nl}{nl}").as_bytes())
        .ok()?;
    let mut out = String::new();
    stream.read_to_string(&mut out).ok()?;
    Some(out)
}

/// Поднимает слушателя на уже занятом нами порту.
pub fn serve(listener: TcpListener, engine: Engine) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let engine = engine.clone();
            // Свой поток на запрос: запросы короткие, но «проверить заново»
            // ждёт обхода диска, и висеть на нём всем остальным незачем.
            std::thread::spawn(move || {
                let _ = handle(stream, &engine);
            });
        }
    });
}

struct Request {
    method: String,
    path: String,
    query: String,
    origin: String,
    body: String,
}

fn handle(mut stream: TcpStream, engine: &Engine) -> std::io::Result<()> {
    let Some(req) = read_request(&mut stream) else {
        return reply(&mut stream, 400, "", &json_error("не разобрали запрос"));
    };

    let origin_ok = allowed(&req.origin);
    let cors = if origin_ok { req.origin.as_str() } else { "" };

    // Предполётный запрос браузера. Отвечаем до всякой работы.
    if req.method == "OPTIONS" {
        return reply(&mut stream, if origin_ok { 204 } else { 403 }, cors, "");
    }

    /*
      Кто и что может.

      `/status` и `/show` открыты без `Origin`: первым проверяют, запущена ли
      программа, вторым второй запуск поднимает окно первого вместо того, чтобы
      завестись рядом. Ни то, ни другое ничего не меняет и ничего не раскрывает
      сверх факта «программа работает».

      Всё остальное меняет настройку, и туда пускаем только со своего сайта.
    */
    let open = matches!(req.path.as_str(), "/status" | "/show" | "/open-with");
    if !req.origin.is_empty() && !origin_ok {
        return reply(&mut stream, 403, "", &json_error("чужой адрес"));
    }
    if !open && req.origin.is_empty() {
        return reply(&mut stream, 403, "", &json_error("неизвестно, кто просит"));
    }

    let out: Result<String, String> = match (req.method.as_str(), req.path.as_str()) {
        // Живость и состояние — один и тот же ответ. Страница спрашивает его
        // и чтобы понять, запущена ли программа, и чтобы нарисовать экран:
        // два запроса вместо одного означали бы две разные правды.
        ("GET", "/status") => Ok(serde_json::to_string(&engine.status()).unwrap_or_default()),

        ("POST", "/enabled") => {
            let on = field_bool(&req.body, "enabled").unwrap_or(false);
            engine.edit(|cfg| cfg.enabled = on);
            engine.nudge(crate::engine::Nudge::RescanAll);
            Ok(serde_json::to_string(&engine.status()).unwrap_or_default())
        }

        /*
          Выбор папки — системным окном самой программы.

          Вкладка браузера такого окна открыть не может и не должна. Здесь
          только выбор: папка не добавляется, а возвращается странице. Потом
          человек говорит, **куда** она поедет — в какое пространство и в
          какую папку облака, — и лишь тогда приходит `/folders/add`.

          Разделено ровно поэтому: раньше папка попадала в список сразу и
          начинала копироваться в личный диск, ещё до того как человек успел
          сказать, что копия нужна команде.
        */
        ("POST", "/pick-folder") => match rfd::FileDialog::new()
            .set_title("Какую папку хранить в облаке")
            .pick_folder()
        {
            Some(dir) => {
                let path = dir.to_string_lossy().to_string();
                let label = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                Ok(serde_json::json!({ "path": path, "label": label }).to_string())
            }
            None => Ok("null".into()),
        },

        ("POST", "/folders/add") => match field(&req.body, "path") {
            Some(path) => {
                let label = field(&req.body, "label").unwrap_or_else(|| path.clone());
                let target = field(&req.body, "target").unwrap_or_default();
                let workspace = field(&req.body, "workspace").unwrap_or_default();
                Ok(add_folder(engine, path, label, target, workspace))
            }
            None => Err("не сказано, какую папку".into()),
        },

        ("POST", "/folders/toggle") => {
            let path = field(&req.body, "path").unwrap_or_default();
            let on = field_bool(&req.body, "enabled").unwrap_or(false);
            engine.edit(|cfg| {
                if let Some(f) = cfg.folders.iter_mut().find(|f| f.path == path) {
                    f.enabled = on;
                }
            });
            engine.nudge(crate::engine::Nudge::RescanAll);
            Ok(serde_json::to_string(&engine.status()).unwrap_or_default())
        }

        ("POST", "/folders/remove") => {
            let path = field(&req.body, "path").unwrap_or_default();
            engine.edit(|cfg| {
                cfg.folders.retain(|f| f.path != path);
                cfg.forget(&path);
            });
            Ok(serde_json::to_string(&engine.status()).unwrap_or_default())
        }

        ("POST", "/rescan") => {
            engine.nudge(crate::engine::Nudge::RescanAll);
            Ok(serde_json::to_string(&engine.status()).unwrap_or_default())
        }

        // Поднять окно программы: вкладка нажала «открыть в программе».
        ("POST", "/show") => {
            crate::show_window();
            Ok("{\"ok\":true}".into())
        }

        /*
          Просьба из меню проводника, переданная нашей же второй копией.

          Она приходит без `Origin` — и правильно: это не браузер, а процесс,
          запущенный проводником секунду назад. Опасного здесь нет: открыть
          свой же экран для файла, к которому у человека и так есть доступ.
        */
        ("POST", "/open-with") => {
            let pairs = query(&req.query);
            let take = |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            };
            crate::open_with(take("do"), take("path"));
            Ok("{\"ok\":true}".into())
        }

        _ => Err("нет такого".into()),
    };

    match out {
        Ok(body) => reply(&mut stream, 200, cors, &body),
        Err(why) => reply(&mut stream, 404, cors, &json_error(&why)),
    }
}

/// Заводит папку в списке и включает копирование.
///
/// Пустой `target` означает «по умолчанию» — папка с тем же именем внутри
/// «Компьютера». Пустое `workspace` — личный диск.
pub fn add_folder(
    engine: &Engine,
    path: String,
    label: String,
    target: String,
    workspace: String,
) -> String {
    engine.edit(|cfg| {
        if let Some(existing) = cfg.folders.iter_mut().find(|f| f.path == path) {
            // Ту же папку добавляют второй раз, когда хотят переложить её в
            // другое место. Заводить дубль значило бы отправлять всё дважды.
            existing.target = if target.trim().is_empty() {
                format!("{}/{label}", crate::sync::HOME)
            } else {
                target.trim_matches('/').to_string()
            };
            existing.workspace = workspace.clone();
            existing.enabled = true;
        } else {
            cfg.folders.push(crate::sync::Folder {
                target: if target.trim().is_empty() {
                    format!("{}/{label}", crate::sync::HOME)
                } else {
                    target.trim_matches('/').to_string()
                },
                path: path.clone(),
                label,
                workspace: workspace.clone(),
                enabled: true,
            });
        }
        // Добавили папку — значит копировать собирались. Требовать после
        // этого ещё и общий выключатель значит спрашивать дважды об одном.
        cfg.enabled = true;
    });
    engine.nudge(crate::engine::Nudge::RescanAll);
    serde_json::to_string(&engine.status()).unwrap_or_default()
}

/* ------------------------------------------------------------- разбор ----- */

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);

    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let full = parts.next()?.to_string();
    let (path, query) = match full.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (full, String::new()),
    };

    let mut origin = String::new();
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            break;
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "origin" => origin = value.trim().to_string(),
            "content-length" => length = value.trim().parse().unwrap_or(0),
            _ => {}
        }
    }

    // Предел на тело: сюда приходят пути и флаги, а не файлы.
    let mut body = String::new();
    if length > 0 && length < 64 * 1024 {
        let mut buf = vec![0u8; length];
        reader.read_exact(&mut buf).ok()?;
        body = String::from_utf8_lossy(&buf).to_string();
    }

    Some(Request {
        method,
        path,
        query,
        origin,
        body,
    })
}

/// Достаёт строковое поле из плоского JSON.
///
/// Без разбора всего документа: тела здесь — три поля, а `serde_json` уже
/// подключён и вызывается там, где действительно нужен.
fn field(body: &str, name: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value.get(name)?.as_str().map(|s| s.to_string())
}

fn field_bool(body: &str, name: &str) -> Option<bool> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value.get(name)?.as_bool()
}

fn json_error(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

fn reply(stream: &mut TcpStream, code: u16, origin: &str, body: &str) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Not Found",
    };

    let mut head = format!(
        "HTTP/1.1 {code} {reason}\r\n\
         content-type: application/json; charset=utf-8\r\n\
         content-length: {}\r\n\
         cache-control: no-store\r\n",
        body.len()
    );
    if !origin.is_empty() {
        head.push_str(&format!(
            "access-control-allow-origin: {origin}\r\n\
             access-control-allow-methods: GET, POST, OPTIONS\r\n\
             access-control-allow-headers: content-type\r\n\
             access-control-max-age: 600\r\n\
             access-control-allow-private-network: true\r\n\
             vary: origin\r\n"
        ));
    }
    head.push_str("connection: close\r\n\r\n");

    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}
