// Без консоли за спиной: установщик — это окно, а не команда.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod steps;
mod ui;

use std::collections::HashMap;

use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Icon, WindowBuilder},
};
use wry::WebViewBuilder;

/*
  Всё, что мы ставим, лежит внутри самого установщика.

  Ни сети, ни архива рядом, ни временных папок. Установщик, который на середине
  лезет в интернет, не работает в поезде, спотыкается о корпоративный прокси и
  однажды скачивает не то. Два мегабайта того стоят.
*/
pub const PAYLOAD_EXE: &[u8] = include_bytes!("../payload/cudbox.exe");
pub const PAYLOAD_DLL: &[u8] = include_bytes!("../payload/cudbox_shell.dll");
pub const PAYLOAD_MANIFEST: &[u8] = include_bytes!("../payload/AppxManifest.xml");
pub const PAYLOAD_MSIX: &[u8] = include_bytes!("../payload/CudBox.msix");
pub const PAYLOAD_CERT: &[u8] = include_bytes!("../payload/cudbox.cer");
pub const PAYLOAD_LOGO44: &[u8] = include_bytes!("../payload/Assets/Square44x44Logo.png");
pub const PAYLOAD_LOGO150: &[u8] = include_bytes!("../payload/Assets/Square150x150Logo.png");
pub const PAYLOAD_LOGO50: &[u8] = include_bytes!("../payload/Assets/StoreLogo.png");

/// Знак для окна установщика — тот же, что у программы.
const ICON_RGBA: &[u8] = include_bytes!("../../desktop-rs/assets/icon-64.rgba");
/// Он же для картинки на самом экране.
const ICON_PNG: &[u8] = include_bytes!("../payload/Assets/Square150x150Logo.png");

#[derive(Debug)]
enum Command {
    Close,
    Install(steps::Wish),
    Launch,
    /// Ход установки: что показать на экране.
    Progress(String),
    Done(String),
    Failed(String),
}

fn main() -> wry::Result<()> {
    /*
      Удаление — тот же файл с другим доводом.

      Отдельный `uninstall.exe` пришлось бы собирать, подписывать и класть
      рядом, а он делает ровно обратное тому, что уже написано здесь. Список
      программ Windows зовёт нас именно так.
    */
    if std::env::args().any(|a| a == "--uninstall") {
        let _ = steps::remove_all();
        return Ok(());
    }

    // Тихая установка: `CudBox-Setup.exe --install` (и `--no-menu`, чтобы не
    // поднимать запрос администратора ради пункта меню).
    if std::env::args().any(|a| a == "--install") {
        let wish = steps::Wish {
            desktop: false,
            autostart: true,
            menu: !std::env::args().any(|a| a == "--no-menu"),
        };
        steps::retire_old();
        let to = steps::home();
        if let Err(why) = steps::lay_out(&to) {
            eprintln!("{why}");
            std::process::exit(1);
        }
        let exe = to.join("cudbox.exe");
        let _ = steps::shortcut(&steps::start_menu(), &exe, "Облако, которое Windows видит как диск");
        let _ = steps::autostart(wish.autostart, &exe);
        let _ = steps::register(&to, env!("CARGO_PKG_VERSION"));
        if wish.menu {
            let _ = steps::menu(&to);
        }
        return Ok(());
    }

    let event_loop = EventLoopBuilder::<Command>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Установка CudBox")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(560.0, 640.0))
        .with_resizable(false)
        .with_window_icon(Icon::from_rgba(ICON_RGBA.to_vec(), 64, 64).ok())
        .build(&event_loop)
        .expect("не удалось создать окно");

    // Знак подставляем в разметку картинкой прямо в тексте: отдельный файл
    // рядом с установщиком — это файл, который можно потерять.
    let page = ui::PAGE.replace(
        "ICON_DATA",
        &format!("data:image/png;base64,{}", base64(ICON_PNG)),
    );

    let webview = WebViewBuilder::new()
        .with_html(&page)
        .with_initialization_script(ui::BRIDGE)
        .with_ipc_handler(move |req| {
            let raw = req.body().as_str();
            if raw == "close" {
                let _ = proxy.send_event(Command::Close);
                return;
            }
            let Ok(call) = serde_json::from_str::<serde_json::Value>(raw) else {
                return;
            };
            match call.get("cmd").and_then(|c| c.as_str()) {
                Some("launch") => {
                    let _ = proxy.send_event(Command::Launch);
                }
                Some("install") => {
                    let wish: steps::Wish =
                        serde_json::from_value(call.get("args").cloned().unwrap_or_default())
                            .unwrap_or(steps::Wish {
                                desktop: false,
                                autostart: true,
                                menu: true,
                            });
                    let _ = proxy.send_event(Command::Install(wish));
                }
                _ => {}
            }
        })
        .build(&window)?;

    // Где будем жить и сколько весим — говорим сразу, не дожидаясь вопроса.
    let weight = (PAYLOAD_EXE.len() + PAYLOAD_DLL.len()) as f64 / 1_048_576.0;
    let _ = webview.evaluate_script(&format!(
        "window.setup.where({}, {})",
        json(&steps::home().display().to_string()),
        json(&format!("{weight:.1} МБ")),
    ));

    let worker = event_loop.create_proxy();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(cmd) => match cmd {
                Command::Close => *control_flow = ControlFlow::Exit,

                Command::Launch => {
                    let exe = steps::home().join("cudbox.exe");
                    let _ = std::process::Command::new(exe).spawn();
                    *control_flow = ControlFlow::Exit;
                }

                /*
                  Ставим в отдельном потоке.

                  Шаги ходят к оболочке и ждут администратора — минуты. Делать
                  это в потоке окна значит подвесить само окно: человек увидит
                  «программа не отвечает» ровно тогда, когда мы просим у него
                  права.
                */
                Command::Install(wish) => {
                    let say = worker.clone();
                    std::thread::spawn(move || install(wish, say));
                }

                Command::Progress(js) | Command::Done(js) | Command::Failed(js) => {
                    let _ = webview.evaluate_script(&js);
                }
            },

            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,

            _ => {}
        }
    });
}

/// Сама установка. Шаг за шагом, с отчётом после каждого.
fn install(wish: steps::Wish, say: tao::event_loop::EventLoopProxy<Command>) {
    let mut state: HashMap<&str, &str> = HashMap::new();
    let to = steps::home();
    let exe = to.join("cudbox.exe");

    let tell = |state: &HashMap<&str, &str>, note: &str| {
        let js = format!(
            "window.setup.step({}, {})",
            serde_json::to_string(state).unwrap_or_else(|_| "{}".into()),
            json(note),
        );
        let _ = say.send_event(Command::Progress(js));
    };

    // --- файлы -------------------------------------------------------------
    state.insert("files", "now");
    tell(&state, "Убираем прежнюю версию…");
    steps::retire_old();
    tell(&state, "Кладём программу на диск…");
    if let Err(why) = steps::lay_out(&to) {
        state.insert("files", "bad");
        tell(&state, "");
        let _ = say.send_event(Command::Failed(format!(
            "window.setup.fail({})",
            json(&why)
        )));
        return;
    }
    state.insert("files", "done");

    // --- ярлыки ------------------------------------------------------------
    state.insert("links", "now");
    tell(&state, "Заводим ярлыки…");
    let _ = steps::shortcut(&steps::start_menu(), &exe, "Облако, которое Windows считает диском");
    if wish.desktop {
        let _ = steps::shortcut(&steps::desktop_link(), &exe, "CudBox");
    }
    state.insert("links", "done");

    // --- автозапуск --------------------------------------------------------
    state.insert("auto", "now");
    tell(&state, "");
    let _ = steps::autostart(wish.autostart, &exe);
    state.insert("auto", if wish.autostart { "done" } else { "skip" });

    // --- список программ ---------------------------------------------------
    state.insert("list", "now");
    tell(&state, "");
    let _ = steps::register(&to, env!("CARGO_PKG_VERSION"));
    state.insert("list", "done");

    // --- меню проводника ---------------------------------------------------
    if wish.menu {
        state.insert("menu", "now");
        tell(&state, "Просим права: системе нужно поверить нашей подписи…");
        match steps::menu(&to) {
            Ok(()) => {
                state.insert("menu", "done");
            }
            Err(_) => {
                /*
                  Отказ здесь — не поломка установки.

                  Пункт останется в «Показать дополнительные параметры», куда
                  программа пишет себя сама при каждом запуске. Красный крест на
                  этом шаге напугал бы человека сильнее, чем стоит правда.
                */
                state.insert("menu", "skip");
            }
        }
    } else {
        state.insert("menu", "skip");
    }

    tell(&state, "");
    let skipped = state.get("menu") == Some(&"skip") && wish.menu;
    let last = if skipped {
        "Готово. Пункт в главном меню проводника не добавлен — он остался в «Показать дополнительные параметры»."
    } else {
        "Готово. CudBox установлен."
    };
    let _ = say.send_event(Command::Done(format!(
        "window.setup.ready({})",
        json(last)
    )));
}

/// Строка для вставки в JavaScript — через сериализатор, а не кавычками.
fn json(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

/// Base64 — ровно для одной картинки в разметке.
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
