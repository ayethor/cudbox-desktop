// Ship without a console window behind the app. In a debug build the console
// stays, because that is where the panics and the logs go.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod bridge;
mod chrome;
mod control;
mod drive;
mod engine;
mod errand;
mod paths;
mod sandbox;
mod session;
mod shell;
mod sync;
mod toast;
mod window_state;

use std::collections::HashMap;
use std::sync::OnceLock;

use tao::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
    window::{Icon, Window, WindowBuilder, WindowId},
};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    TrayIconBuilder, TrayIconEvent,
};
use wry::WebViewBuilder;

use engine::Engine;
use window_state::WindowState;

/*
  Где живёт сервис.

  Три уровня, от частного к общему:

   1. Переменная окружения при запуске. Так удобно посмотреть уже собранную
      программу на чужом стенде, ничего не пересобирая.
   2. То, с чем собрали. Стенд получает свой адрес одной переменной сборки.
   3. Адрес по умолчанию — и вот его-то и не было.

  Третьего уровня не существовало вовсе: собранная программа по умолчанию
  стучалась в `localhost:3000`. На моей машине это правда, у человека,
  скачавшего установщик, — пустота. Окно открывалось и оставалось белым, и
  выглядело это как сломанная программа, а не как ненастроенный адрес.

  Отладочная сборка по-прежнему смотрит на свой компьютер: там localhost и есть
  правильный ответ, а собранная под выпуск идёт на боевой.
*/
#[cfg(debug_assertions)]
const SERVICE: &str = "http://localhost:3000";
#[cfg(not(debug_assertions))]
const SERVICE: &str = "https://my-cudbox.cv";

fn service_url() -> String {
    if let Ok(given) = std::env::var("CUDBOX_URL").or_else(|_| std::env::var("CUDDRIVE_URL")) {
        let given = given.trim();
        if !given.is_empty() {
            return given.trim_end_matches('/').to_string();
        }
    }
    // `option_env!` читает переменную во время сборки, а не запуска: значение
    // попадает внутрь файла программы и не зависит от того, что у человека в
    // окружении.
    option_env!("CUDBOX_URL")
        .or(option_env!("CUDDRIVE_URL"))
        .unwrap_or(SERVICE)
        .trim_end_matches('/')
        .to_string()
}

/// The native verifier only goes to the configured API, never a callback URL.
fn auth_api_url(base: &str) -> String {
    if let Some(api) = std::env::var("CUDBOX_API_URL").ok()
        .or_else(|| std::env::var("CUDDRIVE_API_URL").ok())
        .or_else(|| option_env!("CUDBOX_API_URL").map(str::to_owned))
        .filter(|api| !api.trim().is_empty())
    {
        return api.trim().trim_end_matches('/').to_string();
    }
    #[cfg(debug_assertions)]
    if base.trim_end_matches('/') == SERVICE {
        return "http://127.0.0.1:4000".into();
    }
    base.trim_end_matches('/').to_string()
}

/// The bridge is exposed to the page loaded in the WebView. Do not let a link
/// navigate that same WebView to an arbitrary site: the new page would inherit
/// the IPC handler and could call `fs.read`, remember tokens, or mount drives.
fn service_navigation_allowed(url: &str) -> bool {
    let base = service_url();
    let base = base.trim_end_matches('/');
    url == base
        || url.starts_with(&format!("{base}/"))
        || url.starts_with(&format!("{base}?"))
        || url.starts_with(&format!("{base}#"))
}

fn external_url_allowed(raw: &str) -> bool {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return false;
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return false;
    }
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port.rsplit_once('@').map_or(host_port, |(_, h)| h);
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    if host == "winfsp.dev" || host == "www.winfsp.dev" {
        return true;
    }
    let service = service_url();
    let Some((_, service_rest)) = service.split_once("://") else {
        return false;
    };
    let service_host = service_rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit_once('@')
        .map_or(service_rest.split(['/', '?', '#']).next().unwrap_or(""), |(_, h)| h)
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == service_host
}

/// Ручка к циклу событий, доступная отовсюду.
///
/// Нужна ровно одному случаю: слушатель на localhost принимает «покажись» из
/// чужого процесса, а окно живёт в цикле и не пересекает границы потока.
/// Протаскивать ручку через слушатель, обработчик и разбор запроса — четыре
/// лишних параметра ради одного вызова.
static PROXY: OnceLock<EventLoopProxy<Command>> = OnceLock::new();

/// Флаг отмены у попытки входа, которая сейчас в полёте.
///
/// `None` — никто не ждёт. `Some(flag)` — ждёт именно этот заход: новый заход
/// ставит свой флаг, а прежний взводится, чтобы не осталось двух ожиданий на
/// один браузер.
static AUTH_CANCEL: std::sync::Mutex<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> =
    std::sync::Mutex::new(None);

/// Поднять окно, где бы его ни попросили.
pub fn show_window() {
    if let Some(proxy) = PROXY.get() {
        let _ = proxy.send_event(Command::Show);
    }
}

/// Открыть экран под просьбу из меню проводника.
pub fn open_with(verb: String, path: String) {
    if let Some(proxy) = PROXY.get() {
        let _ = proxy.send_event(Command::OpenWith { verb, path });
    }
}

/// Поручение закончилось.
///
/// Стучится исполнитель, который живёт своим потоком. Сам он показать ничего не
/// может: окна заводит только цикл событий, и только на своём потоке. Здесь и
/// решается, нужно ли уведомление, — решается там, где видно, осталось ли на
/// экране окно, которое об этом поручении и так расскажет.
pub fn errand_finished(id: u64) {
    if let Some(proxy) = PROXY.get() {
        let _ = proxy.send_event(Command::Errand { id });
    }
}

/// Четыре глагола, которыми безрамочное окно распоряжается через систему.
#[derive(Debug)]
enum Chrome {
    Minimize,
    ToggleMaximize,
    Close,
    Drag,
}

/// Что пришло в цикл событий.
///
/// Почти всё здесь помечено окном, из которого пришло, и это не формальность.
/// Окон теперь больше одного: главное живёт в трее неделями, а рядом с ним
/// открываются маленькие — по одному на действие из меню проводника. Команда
/// «закрыть» без имени окна закрыла бы не то: у главного крестик прячет, у
/// маленького — заканчивает.
#[derive(Debug)]
enum Command {
    /// Действие над окном, откуда пришло сообщение.
    Window { at: WindowId, what: Chrome },
    /// Показаться человеку: из трея, из второго запуска, из вкладки браузера.
    Show,
    /// Проводник попросил что-то сделать с файлом. Открывает мини-окно.
    OpenWith { verb: String, path: String },
    /// Выход по-настоящему. Только из меню в трее.
    Quit,
    /// Вызов со страницы, на который надо ответить по номеру.
    Call { at: WindowId, call: bridge::Call },
    /// Фоновое поручение закончилось — показать уведомление в углу.
    Errand { id: u64 },
    /// Карточка нарисовалась и готова показаться.
    ToastReady { at: WindowId },
    /// Открыть главное окно на нужном адресе — из уведомления.
    Goto { url: String },
    /// Браузер вернул пропуск — или сказал, что не вернёт.
    Signed {
        at: WindowId,
        id: u64,
        result: Result<String, String>,
    },
}

impl Command {
    fn parse(raw: &str, at: WindowId) -> Option<Self> {
        if raw == "shown" {
            return Some(Self::ToastReady { at });
        }
        let chrome = match raw {
            "minimize" => Some(Chrome::Minimize),
            "maximize" => Some(Chrome::ToggleMaximize),
            "close" => Some(Chrome::Close),
            "drag" => Some(Chrome::Drag),
            _ => None,
        };
        if let Some(what) = chrome {
            return Some(Self::Window { at, what });
        }
        // Всё остальное — это JSON с номером. Разбираем здесь, чтобы в цикл
        // событий приходило уже понятное сообщение, а не сырая строка.
        serde_json::from_str::<bridge::Call>(raw)
            .ok()
            .map(|call| Self::Call { at, call })
    }
}

fn main() -> wry::Result<()> {
    /*
    Одна программа на машину.

    Значок в трее живёт неделями, а ярлык на рабочем столе никуда не девается —
    второй запуск неизбежен. Две копии означали бы две очереди, два слежения за
    одними и теми же папками и каждый файл, отправленный дважды. Поэтому вторая
    копия просит первую показаться и уходит.
    */
    /*
    Запуск из меню проводника.

    Проводник зовёт нас с глаголом и путём. Заводить ради этого вторую копию
    программы бессмысленно: работающая уже вошла в аккаунт, уже следит за
    папками и уже знает, куда что класть. Поэтому просьба уезжает ей, а этот
    процесс кончается, не нарисовав ни одного окна.
    */
    let asked = from_explorer();

    let claimed = match control::claim() {
        control::Claim::Running(port) => {
            match &asked {
                Some((verb, path)) => control::ask_open(port, verb, path),
                None => control::wake(port),
            }
            return Ok(());
        }
        control::Claim::Mine(listener, port) => Some((listener, port)),
        control::Claim::NoPort => None,
    };

    /*
    Копирование заводится раньше окна, а не вместе с ним.

    Это и есть разница между синхронизацией и кнопкой «отправить». Движок живёт
    сам по себе: следит за папками силами системы, держит очередь и отправляет.
    Окно — способ на него посмотреть, а не условие его работы.
    */
    let saved_session = session::Session::load();
    if !saved_session.token.is_empty() && !auth::native_token(&saved_session.token) {
        session::Session::forget();
    }
    let engine = Engine::start();
    /*
    Исполнитель поручений поднимается вместе с движком и по той же причине.

    Отправка, начатая из мини-окна, не должна зависеть от того, открыто ли оно
    ещё: человек нажал «В облако» на папке в десять гигабайт и вправе закрыть
    окошко, а не сторожить его до конца.
    */
    errand::start(engine.clone());
    if let Some((listener, _port)) = claimed {
        control::serve(listener, engine.clone());
    }

    /*
    Пункт в меню проводника заводим при запуске, а не при установке.

    Программу переносят, обновляют и запускают с флешки; пункт, зовущий по
    старому пути, — это пункт, который молча не работает. Проверка дешёвая,
    а починка тихая: человек не должен узнавать о таком из собственной жалобы.
    */
    // Где мы лежим — записываем всегда: это читает библиотека верхнего меню,
    // а путь меняется при каждом переносе программы.
    shell::remember_self();
    if !shell::installed() {
        let _ = shell::install();
    }

    // Диск поднимаем сами, если человек попросил держать его поднятым.
    // Если же он вошёл, а диск ещё не настроен — настраиваем (rclone, ключ
    // только на файлы, настройка) и поднимаем: программу ставят ради диска.
    {
        let cfg = drive::Config::load();
        if cfg.enabled && cfg.ready() && !drive::mounted(&cfg.letter) {
            std::thread::spawn(move || {
                let _ = drive::mount(&cfg);
            });
        } else if !cfg.ready() {
            let session = session::Session::load();
            if session.live() {
                std::thread::spawn(move || {
                    if drive::auto_setup(&session).is_ok() {
                        let cfg = drive::Config::load();
                        if cfg.enabled && cfg.ready() && !drive::mounted(&cfg.letter) {
                            let _ = drive::mount(&cfg);
                        }
                    }
                });
            }
        }
    }

    /*
    Window commands travel to the event loop rather than being run where they
    arrive.

    The IPC callback fires on the webview's thread and has to be `'static`,
    while the window it would need to touch is owned by the loop and is neither
    `Clone` nor `Sync`. Handing the loop a message instead of a reference is the
    shape that actually type-checks, and it is also the correct one: every one
    of these ends in a call the windowing system expects on its own thread.
    */
    let event_loop = EventLoopBuilder::<Command>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let _ = PROXY.set(event_loop.create_proxy());
    let saved = WindowState::load();

    /*
    No decorations, and that is the whole point of building this rather than
    opening a browser.

    A title bar drawn by Windows is a strip of somebody else's grey above our
    own interface, with our colours below it and the system's above. Turning it
    off and drawing the bar inside the page means the window is ours edge to
    edge — and, because the page already knows the service's palette, it is the
    right colour in light and dark without being told twice.
    */
    let window = WindowBuilder::new()
        .with_title("CudBox")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(saved.width, saved.height))
        .with_min_inner_size(LogicalSize::new(880.0, 600.0))
        .with_window_icon(app_icon())
        .build(&event_loop)
        .expect("не удалось создать окно");

    if saved.maximized {
        window.set_maximized(true);
    }

    // Имя главного окна нужно раньше, чем появится его страница: сообщения от
    // неё помечаются именно им.
    let main_id = window.id();

    /*
    Значок в трее — единственная дверь обратно.

    Без него закрытие окна означало бы, что программа работает, а достать её
    нечем: ни в панели задач, ни в Alt-Tab её больше нет. Меню короткое
    намеренно — из трея делают три вещи, и «настройки» среди них нет, они в
    самой программе.
    */
    let menu = Menu::new();
    let open_item = MenuItem::new("Открыть CudBox", true, None);
    let sync_item = MenuItem::new("Копирование: …", true, None);
    let quit_item = MenuItem::new("Выйти", true, None);
    let _ = menu.append_items(&[
        &open_item,
        &sync_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ]);

    let open_id = open_item.id().clone();
    let sync_id = sync_item.id().clone();
    let quit_id = quit_item.id().clone();

    let _tray = TrayIconBuilder::new()
        .with_tooltip("CudBox — копия ваших папок в облаке")
        .with_menu(Box::new(menu))
        .with_icon(tray_icon())
        .build()
        .ok();

    /*
    События меню приходят в свой канал, а не в наш цикл.

    Опрашивать его таймером значило бы будить программу несколько раз в секунду
    всё время, пока она висит в трее, — ровно та трата чужой батареи, ради
    избавления от которой фоновый режим и затевался. Обработчик пересылает
    событие в цикл сам, и в тишине не происходит ничего.
    */
    {
        let proxy = event_loop.create_proxy();
        let engine = engine.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if event.id == open_id {
                let _ = proxy.send_event(Command::Show);
            } else if event.id == sync_id {
                let on = engine.config().enabled;
                engine.edit(|cfg| cfg.enabled = !on);
                engine.nudge(engine::Nudge::RescanAll);
            } else if event.id == quit_id {
                let _ = proxy.send_event(Command::Quit);
            }
        }));
    }

    {
        let proxy = event_loop.create_proxy();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            // Двойной щелчок по значку — то же, что «Открыть». Так устроено у
            // всего, что живёт в трее, и человек пробует это первым.
            if let TrayIconEvent::DoubleClick { .. } = event {
                let _ = proxy.send_event(Command::Show);
            }
        }));
    }

    let webview = WebViewBuilder::new()
        .with_url(service_url())
        /*
        The service is told it is inside the program.

        Both a flag and a user agent, because they answer different questions:
        the flag is what the page reads to draw its own window chrome, and the
        user agent is what the server reads — for metrics, and for a download
        page that should stop offering the app to somebody already running it.
        */
        .with_user_agent(&format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) CudBoxDesktop/{}",
            env!("CARGO_PKG_VERSION")
        ))
        .with_navigation_handler(|url| service_navigation_allowed(&url))
        .with_initialization_script(chrome::BOOTSTRAP)
        .with_ipc_handler(move |req| {
            if let Some(cmd) = Command::parse(req.body().as_str(), main_id) {
                let _ = proxy.send_event(cmd);
            }
        })
        .build(&window)?;

    // Держим внутри цикла: через него уходят ответы на вызовы страницы, и он
    // же не должен быть выброшен как неиспользуемая привязка сразу после
    // создания.
    let webview = webview;
    let reply_proxy = event_loop.create_proxy();
    let loop_engine = engine.clone();

    /*
    Маленькие окна для действий из меню проводника.

    Их может быть несколько сразу: человек вправе отправить одну папку и тут же
    попросить ссылку на другую. Живут они ровно до своего крестика — состояния,
    которое стоило бы пережить закрытие, у них нет.

    Держим и окно, и страницу: уронив окно, мы закроем и то и другое, а это
    ровно то, что нужно при закрытии.
    */
    let mut minis: HashMap<WindowId, (Window, wry::WebView)> = HashMap::new();

    /*
    Уведомления в правом нижнем углу.

    Отдельно от маленьких окон, потому что ведут себя иначе: не берут фокус, не
    показываются в панели задач, уходят сами по времени и складываются стопкой,
    если их несколько. Общего у них с окнами только то, что и то и другое — окно.
    */
    let mut toasts: HashMap<WindowId, (Window, wry::WebView)> = HashMap::new();

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        // Подпись в меню трея — единственное место, где видно состояние, когда
        // окна нет. Обновляем при каждом пробуждении: это дешевле, чем таймер,
        // и точнее, чем «когда вспомним».
        sync_item.set_text(if loop_engine.config().enabled {
            "Копирование: включено"
        } else {
            "Копирование: выключено"
        });

        match event {
            Event::UserEvent(cmd) => match cmd {
                /*
                Что делать с окном — зависит от того, какое это окно.

                У главного крестик прячет: программа продолжает копировать
                файлы и живёт в трее. У маленького прятать нечего — оно
                заводится под одно действие и вместе с ним кончается.
                */
                Command::Window { at, what } if at == main_id => match what {
                    Chrome::Minimize => window.set_minimized(true),
                    Chrome::ToggleMaximize => window.set_maximized(!window.is_maximized()),
                    Chrome::Close => {
                        WindowState::from(&window).save();
                        window.set_visible(false);
                    }
                    // Перетаскивание отдаётся системе, а не считается по
                    // смещениям мыши: иначе оно проигрывает прилипанию к краям,
                    // нескольким мониторам и разным масштабам на них.
                    Chrome::Drag => {
                        let _ = window.drag_window();
                    }
                },

                Command::Window { at, what } => match what {
                    Chrome::Close => {
                        // Уронили — значит закрыли: окно и его страница
                        // уходят вместе. Крестик уведомления приходит сюда же.
                        minis.remove(&at);
                        toasts.remove(&at);
                    }
                    Chrome::Minimize => {
                        if let Some((w, _)) = minis.get(&at) {
                            w.set_minimized(true);
                        }
                    }
                    Chrome::ToggleMaximize => {
                        // Маленькое окно не разворачивают: оно ровно того
                        // размера, который нужен одному действию.
                    }
                    Chrome::Drag => {
                        if let Some((w, _)) = minis.get(&at) {
                            let _ = w.drag_window();
                        }
                    }
                },

                Command::Show => {
                    window.set_visible(true);
                    if window.is_minimized() {
                        window.set_minimized(false);
                    }
                    window.set_focus();
                }

                /*
                Просьба из проводника открывает своё маленькое окно.

                Не главное. Человек щёлкнул по файлу в проводнике и ждёт
                короткого разговора про этот файл — а получал целую программу
                поверх всего, с рельсом, поиском и своим диском. Это как если
                бы на вопрос «куда положить?» открывали файловый менеджер.

                Окно рождается под одно действие и с ним же кончается.
                */
                Command::OpenWith { verb, path } => {
                    match open_mini(target, &verb, &path) {
                        Some((w, v)) => {
                            minis.insert(w.id(), (w, v));
                        }
                        None => {
                            // Не вышло завести окно — лучше показать главное,
                            // чем не показать ничего: человек уже щёлкнул.
                            window.set_visible(true);
                            window.set_focus();
                        }
                    }
                }

                Command::Quit => {
                    WindowState::from(&window).save();
                    errand::stop();
                    loop_engine.nudge(engine::Nudge::Stop);
                    *control_flow = ControlFlow::Exit;
                }

                /*
                Поручение закончилось.

                Уведомление показываем не всегда, и это важнее, чем кажется.
                Если окно, из которого попросили, ещё открыто — оно уже
                показывает и полосу, и итог. Всплывшая рядом карточка о том же
                самом не сообщает ничего нового, а место занимает и внимание
                отнимает.
                */
                Command::Errand { id } => {
                    let watched = errand::asked_by(id)
                        .map(|w| minis.contains_key(&w))
                        .unwrap_or(false);
                    if !watched {
                        if let Some(report) = errand::report(id) {
                            if let Some((w, v)) = open_toast(target, &report, toasts.len()) {
                                toasts.insert(w.id(), (w, v));
                            }
                        }
                    }
                }

                /*
                  Карточка показывается не в тот миг, когда заведено окно.

                  WebView2 поднимается своим ходом — секунду, а на занятой
                  машине и три. Показанное сразу окно эту секунду стоит белым
                  прямоугольником в углу, а часы, отмеряющие ему семь секунд,
                  успевают потратить половину на пустоту. Поэтому окно ждёт,
                  пока страница скажет, что нарисовалась.
                */
                Command::ToastReady { at } => {
                    if let Some((w, _)) = toasts.get(&at) {
                        w.set_visible(true);
                    }
                }

                Command::Goto { url } => {
                    let _ = webview.load_url(&url);
                    window.set_visible(true);
                    if window.is_minimized() {
                        window.set_minimized(false);
                    }
                    window.set_focus();
                }

                Command::Call { at, call } => {
                    let id = call.id;
                    // Вход отвечает не здесь: он ждёт человека в браузере, и
                    // ответ придёт отдельным сообщением, когда тот вернётся.
                    if let Some(out) = run(&call, &reply_proxy, &loop_engine, at) {
                        let page = if at == main_id {
                            Some(&webview)
                        } else {
                            minis
                                .get(&at)
                                .or_else(|| toasts.get(&at))
                                .map(|(_, v)| v)
                        };
                        if let Some(page) = page {
                            answer(page, id, out);
                        }
                    }
                }

                Command::Signed { at, id, result } => {
                    let page = if at == main_id {
                        Some(&webview)
                    } else {
                        minis.get(&at).map(|(_, v)| v)
                    };
                    if let Some(page) = page {
                        answer(page, id, result.map(serde_json::Value::String));
                    }
                }
            },

            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                window_id,
                ..
            } => {
                if window_id == main_id {
                    WindowState::from(&window).save();
                    window.set_visible(false);
                } else {
                    minis.remove(&window_id);
                    toasts.remove(&window_id);
                }
            }

            // Size is saved as it changes rather than only on exit: a program
            // that is killed, crashes, or goes down with the machine should
            // still open where it was left.
            Event::WindowEvent {
                event: WindowEvent::Resized(_) | WindowEvent::Moved(_),
                window_id,
                ..
            } if window_id == main_id => WindowState::from(&window).save(),

            _ => {}
        }
    });
}

/// Заводит маленькое окно под одно действие из меню проводника.
///
/// Размер выбран под содержимое, а не наугад: внутри выбор места — список
/// пространств, крошки и десяток папок. Меньше — и список пришлось бы крутить с
/// первой же строки; больше — и окно начинает выглядеть как программа, которой
/// оно не является.
///
/// Без рамки, как и главное: свою полосу с заголовком и крестиком рисует сама
/// страница, и она одного цвета с содержимым, а не серая полоска сверху.
///
/// Не разворачивается и почти не тянется. Это разговор на одну реплику, а не
/// рабочее место.
fn open_mini(
    target: &EventLoopWindowTarget<Command>,
    verb: &str,
    path: &str,
) -> Option<(Window, wry::WebView)> {
    let window = WindowBuilder::new()
        .with_title("CudBox")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(520.0, 620.0))
        .with_min_inner_size(LogicalSize::new(420.0, 460.0))
        .with_maximizable(false)
        .with_window_icon(app_icon())
        // Поверх остальных: человек только что щёлкнул в проводнике и ждёт
        // ответа здесь, а не под чужими окнами.
        .with_always_on_top(true)
        .build(target)
        .ok()?;

    let url = format!(
        "{}/shell?do={}&path={}",
        service_url().trim_end_matches('/'),
        urlencode(verb),
        urlencode(path)
    );

    let id = window.id();
    let proxy = PROXY.get()?.clone();

    let webview = WebViewBuilder::new()
        .with_url(&url)
        .with_user_agent(&format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) CudBoxDesktop/{}",
            env!("CARGO_PKG_VERSION")
        ))
        .with_navigation_handler(|url| service_navigation_allowed(&url))
        .with_initialization_script(chrome::BOOTSTRAP)
        .with_ipc_handler(move |req| {
            if let Some(cmd) = Command::parse(req.body().as_str(), id) {
                let _ = proxy.send_event(cmd);
            }
        })
        .build(&window)
        .ok()?;

    Some((window, webview))
}

/// Заводит карточку в правом нижнем углу.
///
/// Стопкой: если поручений закончилось несколько разом, вторая карточка встаёт
/// над первой, а не поверх неё. Складывать их вниз некуда — там край экрана.
///
/// Размер и место считаются в настоящих точках экрана, а не в логических.
/// Работа идёт от рабочего стола, который система отдаёт в настоящих, и
/// смешивать две системы координат в одном вычитании — верный способ промазать
/// ровно на масштаб.
fn open_toast(
    target: &EventLoopWindowTarget<Command>,
    report: &errand::Report,
    stacked: usize,
) -> Option<(Window, wry::WebView)> {
    const MARGIN: f64 = 14.0;
    const GAP: f64 = 10.0;

    let scale = target
        .primary_monitor()
        .map(|m| m.scale_factor())
        .unwrap_or(1.0);
    let (w, h) = toast::size(report);
    let (pw, ph) = (w * scale, h * scale);

    let (_, _, right, bottom) = toast::work_area().unwrap_or_else(|| {
        // Рабочего стола не спросили — считаем от монитора и оставляем под
        // панель задач столько, сколько она занимает по умолчанию. Плохо, но
        // лучше, чем карточка, наполовину ушедшая под неё.
        let size = target
            .primary_monitor()
            .map(|m| m.size())
            .unwrap_or(PhysicalSize::new(1920, 1080));
        (0, 0, size.width as i32, size.height as i32 - (48.0 * scale) as i32)
    });

    let x = right as f64 - pw - MARGIN * scale;
    let y = bottom as f64 - ph - MARGIN * scale - stacked as f64 * (ph + GAP * scale);

    let window = WindowBuilder::new()
        .with_title("CudBox")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(w, h))
        .with_position(PhysicalPosition::new(x, y))
        .with_resizable(false)
        .with_maximizable(false)
        .with_minimizable(false)
        .with_always_on_top(true)
        // Скруглённые углы рисует сама страница, а под ними должен быть стол,
        // а не чёрные треугольники.
        .with_transparent(true)
        // Фокус не забираем. Человек в этот момент печатает письмо, и
        // карточка, перехватившая клавиатуру, — это опечатка в чужом тексте по
        // нашей вине.
        .with_focused(false)
        // Показывается не сразу — см. `Command::ToastReady`.
        .with_visible(false)
        .build(target)
        .ok()?;

    // В панели задач и в Alt-Tab уведомлению не место: это сообщение, а не
    // окно, между которыми ходят.
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        let _ = window.set_skip_taskbar(true);
        // И заодно снимаем системную рамку со скруглением: карточка рисует их
        // сама, а две рамки одна поверх другой — это щель между ними.
        toast::undress(window.hwnd() as isize);
    }

    let id = window.id();
    let proxy = PROXY.get()?.clone();

    let webview = WebViewBuilder::new()
        .with_html(toast::page(report))
        .with_transparent(true)
        .with_ipc_handler(move |req| {
            if let Some(cmd) = Command::parse(req.body().as_str(), id) {
                let _ = proxy.send_event(cmd);
            }
        })
        .build(&window)
        .ok()?;

    /*
      Подстраховка на случай, если страница не заговорит.

      Ждать её молча значило бы завести невидимое окно навсегда: разметка
      сломалась — уведомления просто нет, и никто об этом не узнает. Полторы
      секунды достаточно, чтобы обычно успела сказать она сама.
    */
    {
        let proxy = PROXY.get()?.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let _ = proxy.send_event(Command::ToastReady { at: id });
        });
    }

    // Уходит карточка по своим часам, изнутри страницы: только там видно,
    // когда она в самом деле появилась на экране, и только там знают, что на
    // неё сейчас смотрит мышь.
    Some((window, webview))
}

/// С чем нас позвал проводник.
///
/// Три глагола и путь. Разбираем руками, а не библиотекой разбора аргументов:
/// набор закрытый, растить его некуда, и целая библиотека ради двух строк —
/// это зависимость, которую потом обновляют из-за чужих уязвимостей.
fn from_explorer() -> Option<(String, String)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verb = args.first()?.strip_prefix("--")?;
    /*
      Список глаголов — один на всю программу, и разойтись ему нельзя.

      Он уже разошёлся: «В облако» появилось в меню проводника, а здесь его не
      добавили. Программа не узнавала слово, молча считала запуск обычным и
      просто показывала окно на той странице, где его оставили. Снаружи это
      выглядело так, будто пункт открывает «Диск Z».

      Незнакомый глагол теперь тоже не молчит — он не станет мини-окном, но и
      не притворится обычным запуском.
    */
    if !matches!(verb, "upload" | "send" | "sync" | "sandbox") {
        return None;
    }
    let path = args.get(1)?.trim_matches('"').to_string();
    if path.is_empty() {
        return None;
    }
    Some((verb.to_string(), path))
}

/// Процентное кодирование для адреса страницы.
///
/// В путях бывают пробелы, кириллица и решётки; без кодирования страница
/// получает обрезанный путь и не находит файл, о котором её спросили.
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

/// Знак программы для окна и панели задач.
///
/// Собирается заранее из `apps/dashboard/public/icon.svg` — тем же скриптом,
/// что и значок внутри самого файла программы. Один источник: знак,
/// нарисованный второй раз руками, расходится с первым при первой же правке.
fn app_icon() -> Option<Icon> {
    Icon::from_rgba(include_bytes!("../assets/icon-64.rgba").to_vec(), 64, 64).ok()
}

/// Тот же знак, но для трея, где 64 точки превращаются в кашу.
fn tray_icon() -> tray_icon::Icon {
    tray_icon::Icon::from_rgba(include_bytes!("../assets/icon-32.rgba").to_vec(), 32, 32)
        .expect("значок для трея не собрался")
}

/// Возвращает результат вызова обратно в страницу по его номеру.
///
/// Значение уезжает как JSON, а не как набор аргументов: так строка с кавычками
/// в имени файла — а такие имена бывают — не ломает вызов, в который её
/// подставили.
fn answer(webview: &wry::WebView, id: u64, out: Result<serde_json::Value, String>) {
    let (ok, payload) = match out {
        Ok(value) => (true, value),
        Err(why) => (false, serde_json::Value::String(why)),
    };
    let script = format!(
        "window.__cuddriveReply && window.__cuddriveReply({id}, {ok}, {})",
        serde_json::to_string(&payload).unwrap_or_else(|_| "null".into())
    );
    let _ = webview.evaluate_script(&script);
}

fn run(
    call: &bridge::Call,
    proxy: &EventLoopProxy<Command>,
    engine: &Engine,
    // Кому отвечать, когда ответ придёт не сразу: вход через браузер и
    // скачивание помощника отвечают через минуты, и к тому времени окон может
    // быть несколько.
    at: WindowId,
) -> Option<Result<serde_json::Value, String>> {
    use serde_json::json;

    let arg = |key: &str| -> Option<String> {
        call.args
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    let flag = |key: &str| -> bool {
        call.args
            .get(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    };
    let status = || serde_json::to_value(engine.status()).unwrap_or(json!(null));

    Some(match call.cmd.as_str() {
        "app.info" => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
        })),

        /*
        Страница отдаёт программе пропуск.

        Без него фонового копирования не существует: отправлять некому. Второй
        способ входа заводить нельзя — тогда на вопрос «кто вошёл» появятся два
        разных ответа, и однажды они разойдутся.
        */
        "app.remember" => match (arg("token"), arg("api")) {
            (Some(token), Some(api)) if auth::native_token(&token) => {
                engine.remember(token, api, arg("email").unwrap_or_default());
                // Вошедшему диску не нужно ждать страницы «Диск»: настраиваем и
                // поднимаем его в фоне, если ещё не настроен.
                let session = session::Session::load();
                std::thread::spawn(move || {
                    if drive::auto_setup(&session).is_ok() {
                        let cfg = drive::Config::load();
                        if cfg.enabled && cfg.ready() && !drive::mounted(&cfg.letter) {
                            let _ = drive::mount(&cfg);
                        }
                    }
                });
                Ok(json!(true))
            }
            _ => Err("пропуск не передали".into()),
        },

        "app.forget" => {
            session::Session::forget();
            engine.remember(String::new(), String::new(), String::new());
            Ok(json!(true))
        }

        // Системные окна выбора. Модальные, и это правильно: пока человек
        // выбирает файл, окну программы делать нечего.
        "pick.files" => Ok(json!(rfd::FileDialog::new()
            .set_title("Что отправить в облако")
            .pick_files()
            .unwrap_or_default()
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<_>>())),

        "pick.folder" => Ok(json!(rfd::FileDialog::new()
            .set_title("Какую папку отправить")
            .pick_folder()
            .map(|p| p.to_string_lossy().to_string()))),

        "fs.drives" => Ok(json!(bridge::drives())),
        "fs.places" => Ok(json!(bridge::places())),

        "fs.list" => match arg("path") {
            Some(path) => bridge::list_dir(&path).map(|rows| json!(rows)),
            None => Err("не сказано, какую папку открыть".into()),
        },

        "fs.read" => match arg("path") {
            Some(path) => {
                // The bridge returns base64, so one byte becomes roughly 1.33
                // bytes plus a second copy in WebView2. Refuse very large
                // reads here instead of allowing a page bug or compromised
                // remote UI to exhaust the desktop process.
                const MAX_BRIDGE_READ: u64 = 64 * 1024 * 1024;
                let meta = match std::fs::metadata(&path) {
                    Ok(meta) => meta,
                    Err(e) => return Some(Err(format!("не удалось узнать размер файла: {e}"))),
                };
                if !meta.is_file() {
                    return Some(Err("читать можно только файл".into()));
                }
                if meta.len() > MAX_BRIDGE_READ {
                    return Some(Err(format!(
                        "файл слишком велик для окна (максимум {} МБ)",
                        MAX_BRIDGE_READ / 1024 / 1024
                    )));
                }
                std::fs::read(&path)
                    .map(|bytes| json!(base64(&bytes)))
                    .map_err(|e| format!("не удалось прочитать файл: {e}"))
            }
            None => Err("не сказано, какой файл читать".into()),
        },

        "fs.reveal" => match arg("path") {
            Some(path) => bridge::reveal(&path).map(|_| json!(true)),
            None => Err("не сказано, что показывать".into()),
        },

        "open.external" => match arg("url") {
            // Only the service and the one documented driver download leave
            // the app. Arbitrary HTTPS would still let a compromised page
            // launch arbitrary browser destinations.
            Some(url) if external_url_allowed(&url) => {
                bridge::open_external(&url).map(|_| json!(true))
            }
            Some(_) => Err("такую ссылку программа не открывает".into()),
            None => Err("не сказано, что открывать".into()),
        },

        "auth.begin" => {
            let base = arg("base").unwrap_or_else(service_url);
            if !service_navigation_allowed(base.trim_end_matches('/')) {
                return Some(Err("вход можно начать только на адресе сервиса".into()));
            }
            let id = call.id;
            let sender = proxy.clone();
            let (tx, rx) = std::sync::mpsc::channel();

            // Новый заход прежде всего гасит старый: два ожидания на один
            // браузер — это два окна, и какое из них подхватит пропуск,
            // зависит от того, кто первым стукнется в порт.
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            {
                let mut slot = AUTH_CANCEL.lock().unwrap();
                if let Some(previous) = slot.take() {
                    previous.store(true, std::sync::atomic::Ordering::Release);
                }
                *slot = Some(cancel.clone());
            }

            let api = auth_api_url(&base);
            let auth_engine = engine.clone();
            match auth::listen(tx, cancel.clone(), api.clone()) {
                Ok((port, state, challenge)) => {
                    let browser_cancel = cancel.clone();
                    // Ответ придёт из потока ожидания: цикл событий держать
                    // нельзя, иначе окно перестанет отзываться на всё, включая
                    // «закрыть».
                    std::thread::spawn(move || {
                        let result = rx.recv().unwrap_or_else(|_| Err("вход прервался".into()));
                        let result = result.and_then(|grant| {
                            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                                return Err("вход отменён".into());
                            }
                            auth_engine.remember(grant.token.clone(), api, grant.email);
                            Ok(grant.token)
                        });
                        // Слот чистим только если там всё ещё наша отмена:
                        // к этому моменту человек мог уже начать новый вход.
                        {
                            let mut slot = AUTH_CANCEL.lock().unwrap();
                            let ours = slot
                                .as_ref()
                                .map(|current| std::sync::Arc::ptr_eq(current, &cancel))
                                .unwrap_or(false);
                            if ours {
                                slot.take();
                            }
                        }
                        let _ = sender.send_event(Command::Signed { at, id, result });
                    });

                    let url = format!("{}/app-auth?port={}&state={}&code_challenge={}&code_challenge_method=S256", base.trim_end_matches('/'), port, state, challenge);
                    match bridge::open_external(&url) {
                        Ok(()) => return None,
                        Err(e) => {
                            browser_cancel.store(true, std::sync::atomic::Ordering::Release);
                            Err(e)
                        }
                    }
                }
                Err(e) => Err(e),
            }
        }

        // «Отменить вход» в окне программы. Отвечает, был ли кто-то в полёте:
        // нажатие на уже закончившийся вход — не ошибка, а опоздавшее «не надо».
        "auth.cancel" => {
            let flag = AUTH_CANCEL.lock().unwrap().clone();
            match flag {
                Some(flag) => {
                    flag.store(true, std::sync::atomic::Ordering::Release);
                    Ok(json!(true))
                }
                None => Ok(json!(false)),
            }
        }

        /* ------------------------------------------------- синхронизация -- */
        //
        // Всё здесь возвращает одно и то же — полное состояние движка. Не из
        // лени: страница, получающая после каждого действия новую правду
        // целиком, не может разойтись с программой. Ответы вида «готово»
        // заставили бы её достраивать состояние самой, а достроенное однажды
        // окажется неверным.
        "sync.status" => Ok(status()),

        "sync.enable" => {
            let on = flag("enabled");
            engine.edit(|cfg| cfg.enabled = on);
            engine.nudge(engine::Nudge::RescanAll);
            Ok(status())
        }

        /*
          Только выбор папки, без добавления.

          Дальше страница спросит, **куда** она поедет — в какое пространство
          и в какую папку облака — и позовёт `sync.add`. Раньше папка попадала
          в список сразу и начинала копироваться в личный диск ещё до того,
          как человек успел сказать, что копия нужна команде.
        */
        "sync.pick" => match rfd::FileDialog::new()
            .set_title("Какую папку хранить в облаке")
            .pick_folder()
        {
            Some(dir) => {
                let path = dir.to_string_lossy().to_string();
                let label = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                Ok(json!({ "path": path, "label": label }))
            }
            None => Ok(json!(null)),
        },

        "sync.add" => match arg("path") {
            Some(path) => {
                let label = arg("label").unwrap_or_else(|| path.clone());
                control::add_folder(
                    engine,
                    path,
                    label,
                    arg("target").unwrap_or_default(),
                    arg("workspace").unwrap_or_default(),
                );
                Ok(status())
            }
            None => Err("не сказано, какую папку".into()),
        },

        "sync.toggle" => match arg("path") {
            Some(path) => {
                let on = flag("enabled");
                engine.edit(|cfg| {
                    if let Some(f) = cfg.folders.iter_mut().find(|f| f.path == path) {
                        f.enabled = on;
                    }
                });
                engine.nudge(engine::Nudge::RescanAll);
                Ok(status())
            }
            None => Err("не сказано, какую папку".into()),
        },

        "sync.remove" => match arg("path") {
            Some(path) => {
                engine.edit(|cfg| {
                    cfg.folders.retain(|f| f.path != path);
                    cfg.forget(&path);
                });
                Ok(status())
            }
            None => Err("не сказано, какую папку".into()),
        },

        "sync.rescan" => {
            engine.nudge(engine::Nudge::RescanAll);
            Ok(status())
        }

        /* ---------------------------------------------------- поручения -- */

        /*
          Отправка, которая переживает окно.

          Страница отдаёт сюда путь и место назначения и сразу получает номер.
          Дальше она вправе следить за ним, пока открыта, — или закрыться, и
          это ничего не изменит. До этого файлы читала и слала сама страница,
          и её закрытие обрывало отправку на середине.
        */
        "errand.start" => match serde_json::from_value::<errand::Wish>(call.args.clone()) {
            // Окно запоминаем: по нему потом решают, показывать ли карточку в
            // углу. Открытое окно расскажет об итоге само.
            Ok(wish) => errand::submit(wish, Some(at)).map(|id| json!({ "id": id })),
            Err(e) => Err(format!("не разобрали, что отправлять: {e}")),
        },

        "errand.status" => match call.args.get("id").and_then(|v| v.as_u64()) {
            Some(id) => match errand::report(id) {
                Some(r) => Ok(serde_json::to_value(r).unwrap_or(json!(null))),
                None => Err("такого поручения нет".into()),
            },
            None => Ok(json!(errand::afoot())),
        },

        /* -------------------------------------------------- уведомления -- */

        // Карточка в углу умеет ровно одно, кроме «закрыть»: показать, куда
        // всё легло. Больше ей уметь нечего — это сообщение, а не программа.
        "toast.open" => {
            let folder = arg("at").unwrap_or_default();
            let url = if folder.is_empty() {
                format!("{}/files", service_url().trim_end_matches('/'))
            } else {
                format!(
                    "{}/files?at={}",
                    service_url().trim_end_matches('/'),
                    urlencode(&folder)
                )
            };
            let _ = proxy.send_event(Command::Goto { url });
            // Свою работу карточка сделала — дальше она только загораживает.
            let _ = proxy.send_event(Command::Window {
                at,
                what: Chrome::Close,
            });
            Ok(json!(true))
        }

        /* ----------------------------------------------------- песочница -- */

        "sandbox.ready" => Ok(serde_json::to_value(sandbox::readiness()).unwrap_or(json!(null))),

        "sandbox.run" => match serde_json::from_value::<sandbox::Wish>(call.args.clone()) {
            Ok(wish) => sandbox::launch(&wish).map(|file| json!({ "config": file })),
            Err(e) => Err(format!("не разобрали, что запускать: {e}")),
        },

        /* --------------------------------------------------------- диск -- */

        "drive.status" => {
            let cfg = drive::Config::load();
            Ok(serde_json::to_value(drive::status(&cfg)).unwrap_or(json!(null)))
        }

        // Помощника тянем в своём потоке: пятнадцать мегабайт по медленной
        // сети — это минуты, и держать на них окно нельзя.
        "drive.fetch" => {
            let sender = proxy.clone();
            let id = call.id;
            std::thread::spawn(move || {
                let out = drive::fetch_rclone()
                    .map(|_| "готово".to_string())
                    .map_err(|e| e);
                let _ = sender.send_event(Command::Signed { at, id, result: out });
            });
            return None;
        }

        "drive.save" => match serde_json::from_value::<drive::Config>(call.args.clone()) {
            Ok(incoming) => {
                // Дописываем поверх сохранённого: страница не знает секрета и
                // присылает пустые поля доступа, а записав их как есть, мы
                // отобрали бы у диска ключ.
                let mut cfg = drive::Config::load();
                cfg.merge(incoming);
                cfg.save()
                    .map(|_| serde_json::to_value(drive::status(&cfg)).unwrap_or(json!(null)))
            }
            Err(e) => Err(format!("настройка диска не разобралась: {e}")),
        },

        "drive.mount" => {
            let cfg = drive::Config::load();
            drive::mount(&cfg).map(|_| {
                // Даём драйверу мгновение показать букву: спросить сразу —
                // значит получить «не поднят» и нарисовать это человеку.
                std::thread::sleep(std::time::Duration::from_millis(1200));
                serde_json::to_value(drive::status(&cfg)).unwrap_or(json!(null))
            })
        }

        "drive.unmount" => drive::unmount().map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(600));
            let cfg = drive::Config::load();
            serde_json::to_value(drive::status(&cfg)).unwrap_or(json!(null))
        }),

        /* ------------------------------------------------------ проводник -- */

        "shell.state" => Ok(json!({ "installed": shell::installed() })),

        "shell.set" => {
            let on = flag("enabled");
            let out = if on { shell::install() } else { shell::uninstall() };
            out.map(|_| json!({ "installed": shell::installed() }))
        }

        other => Err(format!("программа не умеет «{other}»")),
    })
}

/// Кодирование в base64 — ровно столько, сколько нужно одному вызову.
///
/// Файл едет в страницу текстом, потому что мост между Rust и WebView2 умеет
/// только строки. Тянуть ради этого зависимость не стоит: таблица и три сдвига
/// занимают меньше места, чем строка в списке пакетов.
fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(A[(n >> 18 & 63) as usize] as char);
        out.push(A[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            A[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            A[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
