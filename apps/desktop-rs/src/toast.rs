//! Карточка в правом нижнем углу: «готово» и «не вышло».
//!
//! # Почему своё окно, а не системное уведомление
//!
//! Системный «тост» Windows требует, чтобы программа была зарегистрирована в
//! системе под своим именем (AUMID), и живёт по чужим правилам: свой звук,
//! своя очередь, свой центр уведомлений, где он ляжет рядом с сообщением о
//! скидках. Нам нужно другое — сказать одну фразу про одно действие и уйти.
//! Маленькое окно без рамки делает ровно это, выглядит как остальная
//! программа и не зависит ни от какой регистрации.
//!
//! # Чего оно не делает
//!
//! Не забирает фокус. Человек в этот момент печатает письмо, и карточка,
//! перехватившая клавиатуру, — это опечатка в чужом тексте по нашей вине.
//! Не показывается в панели задач и не переключается по Alt-Tab: это сообщение,
//! а не окно, между которыми ходят.
//!
//! # Разметка внутри
//!
//! Своя, а не страница сервиса. Уведомление должно появиться мгновенно и тогда,
//! когда сеть лежит, — именно про неудачу связи оно чаще всего и сообщает.
//! Страница, которую надо сначала загрузить, в этот момент не загрузится.

use crate::errand::{Report, State};

/// Ширина и высота карточки в логических точках.
///
/// Высота зависит от содержимого: карточка без кнопок ниже, с двумя — выше.
/// Считаем здесь, а не подгоняем по месту: окно создаётся сразу нужного
/// размера, и подгонка после показа выглядела бы как дёрганье.
pub fn size(report: &Report) -> (f64, f64) {
    let buttons = 1 + usize::from(!report.link.is_empty());
    let _ = buttons;
    let tall = matches!(report.state, State::Failed) || !report.error.is_empty();
    (380.0, if tall { 148.0 } else { 128.0 })
}

/// Где кончается рабочий стол.
///
/// Не размер экрана: под панелью задач карточка была бы наполовину не видна, и
/// тем вернее, чем крупнее у человека масштаб. Windows знает точный ответ и
/// отдаёт его одним вызовом.
#[cfg(windows)]
pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};

    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: отдаём системе указатель на живую структуру нужного размера —
    // ровно то, что описано у `SPI_GETWORKAREA`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut r as *mut RECT as *mut core::ffi::c_void,
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    Some((r.left, r.top, r.right, r.bottom))
}

#[cfg(not(windows))]
pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    None
}

/// Снимает с окна всё, что рисует поверх него система.
///
/// Окно без рамки — это про заголовок, а не про рамку целиком: Windows 11
/// продолжает обводить его линией цвета оформления и скруглять углы по-своему.
/// На карточке, которая сама себе рисует и скругление, и тень, это выходит
/// двойным контуром: синяя рамка снаружи, наше скругление внутри, а между ними
/// щель. Просим систему не трогать ни то ни другое.
#[cfg(windows)]
pub fn undress(handle: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    };

    /// «Рамки нет вовсе» — так это записано у Microsoft.
    const NO_BORDER: u32 = 0xFFFF_FFFE;
    let hwnd = handle as HWND;

    // SAFETY: и то и другое — четырёхбайтовое значение, и размер сообщаем
    // честно; окно живо, пока живо всё, что его держит.
    unsafe {
        let none = NO_BORDER;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &none as *const u32 as *const core::ffi::c_void,
            4,
        );
        let square = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &square as *const _ as *const core::ffi::c_void,
            4,
        );
    }
}

#[cfg(not(windows))]
pub fn undress(_handle: isize) {}

/// Через сколько карточка уходит сама.
///
/// Удача — семь секунд: сообщение прочитано боковым зрением, и держать его
/// дольше значит мешать. Неудача — полминуты: её надо успеть прочесть и понять,
/// а исчезнувшая ошибка равна ошибке, которой не было.
pub fn linger(report: &Report) -> std::time::Duration {
    let bad = matches!(report.state, State::Failed) || !report.error.is_empty();
    std::time::Duration::from_secs(if bad { 30 } else { 7 })
}

/// Разметка карточки целиком.
pub fn page(report: &Report) -> String {
    let bad = matches!(report.state, State::Failed);
    let warn = !bad && !report.error.is_empty();

    let title = if bad {
        "Не отправилось".to_string()
    } else if report.link.is_empty() {
        "Готово".to_string()
    } else {
        "Ссылка готова".to_string()
    };

    let note = if bad {
        report.error.clone()
    } else if warn {
        report.error.clone()
    } else {
        let what = format!("«{}»", report.name);
        if report.folder && report.total > 1 {
            format!("{what} в облаке · {} {}", report.total, files_word(report.total))
        } else {
            format!("{what} в облаке")
        }
    };

    // Открываем не сам файл, а папку, где он теперь лежит: вопрос, который
    // возникает после «готово», — «а где оно?».
    let at = report
        .target
        .rsplit_once('/')
        .map(|(head, _)| head.to_string())
        .unwrap_or_default();

    let copy_button = if report.link.is_empty() {
        String::new()
    } else {
        r#"<button id="copy">Копировать ссылку</button>"#.to_string()
    };

    format!(
        r##"<!doctype html>
<html lang="ru"><meta charset="utf-8">
<style>
  :root {{ color-scheme: dark }}
  * {{ margin:0; padding:0; box-sizing:border-box }}
  html, body {{ height:100%; overflow:hidden }}
  body {{
    font: 13px/1.45 "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif;
    background: transparent; color:#e8eaed;
    user-select:none; -webkit-user-select:none;
  }}
  .card {{
    height:100%; display:flex; gap:12px; padding:14px 14px 12px;
    background:#1b1e23; border:1px solid #2c3038; border-radius:12px;
    box-shadow:0 14px 34px rgba(0,0,0,.5);
    animation: rise .2s cubic-bezier(.2,.8,.2,1);
  }}
  @keyframes rise {{ from {{ opacity:0; transform:translateY(12px) }} }}
  .mark {{
    width:34px; height:34px; flex:none; border-radius:9px;
    display:grid; place-items:center; background:#1c3a66; color:#7fb0ff;
  }}
  .mark.bad {{ background:#452021; color:#ff8f8f }}
  .mark.warn {{ background:#453a1c; color:#f2c14e }}
  .body {{ flex:1; min-width:0; display:flex; flex-direction:column }}
  .title {{ font-weight:600; font-size:13.5px; letter-spacing:-.01em }}
  .note {{
    color:#9aa0a6; margin-top:2px; flex:1;
    display:-webkit-box; -webkit-line-clamp:2; -webkit-box-orient:vertical;
    overflow:hidden;
  }}
  .row {{ display:flex; gap:7px; margin-top:9px }}
  button {{
    font:inherit; color:#e8eaed; background:#282c33; border:1px solid #363b44;
    border-radius:7px; padding:5px 11px; cursor:pointer; white-space:nowrap;
  }}
  button:hover {{ background:#31363e }}
  button.go {{ background:#2f6fed; border-color:#2f6fed; color:#fff }}
  button.go:hover {{ background:#4180f5 }}
  .shut {{
    position:fixed; top:9px; right:9px; width:24px; height:24px; padding:0;
    border:0; background:transparent; color:#7b8189; border-radius:6px;
    font-size:15px; line-height:22px;
  }}
  .shut:hover {{ background:#282c33; color:#e8eaed }}
</style>
<div class="card">
  <div class="mark {mark}">{glyph}</div>
  <div class="body">
    <div class="title">{title}</div>
    <div class="note">{note}</div>
    <div class="row">
      <button class="go" id="open">{open_label}</button>
      {copy_button}
    </div>
  </div>
</div>
<button class="shut" id="shut" title="Закрыть">✕</button>
<script>
  const post = (m) => window.ipc.postMessage(typeof m === 'string' ? m : JSON.stringify(m));
  const AT = {at};
  const LINK = {link};
  const LINGER = {linger};

  /*
    Окно показывается не раньше, чем здесь появилось что показывать.

    WebView2 поднимается своим ходом — секунду, а на занятой машине и три. Пока
    он поднимается, окно, показанное сразу, стоит в углу белым прямоугольником.
  */
  post('shown');

  /*
    Часы отсчитываются здесь, а не в программе, и по двум причинам.

    Первая: только здесь видно, когда карточка в самом деле появилась на
    экране. Вторая: на неё может смотреть мышь — а сообщение, исчезающее
    из-под курсора, который к нему тянется, это худший вид спешки.
  */
  let clock = setTimeout(() => post('close'), LINGER);
  document.addEventListener('mouseenter', () => clearTimeout(clock), true);
  document.addEventListener('mouseleave', () => {{
    clock = setTimeout(() => post('close'), 2500);
  }}, true);

  document.getElementById('shut').onclick = () => post('close');
  document.getElementById('open').onclick = () => post({{ id: 0, cmd: 'toast.open', args: {{ at: AT }} }});

  const copy = document.getElementById('copy');
  if (copy) copy.onclick = async () => {{
    /*
      Два способа положить в буфер, и второй — не перестраховка.

      Современный работает только в защищённом окружении, а эта страница живёт
      по внутреннему адресу окна, и в части сборок WebView2 он таковым не
      считается. Старый способ некрасив, но работает везде.
    */
    let ok = false;
    try {{ await navigator.clipboard.writeText(LINK); ok = true; }} catch (e) {{}}
    if (!ok) {{
      const box = document.createElement('textarea');
      box.value = LINK;
      box.style.position = 'fixed';
      box.style.opacity = '0';
      document.body.appendChild(box);
      box.select();
      try {{ ok = document.execCommand('copy'); }} catch (e) {{}}
      box.remove();
    }}
    copy.textContent = ok ? 'Скопировано' : 'Не вышло скопировать';
    copy.disabled = true;
  }};
</script>
</html>"##,
        mark = if bad {
            "bad"
        } else if warn {
            "warn"
        } else {
            ""
        },
        glyph = if bad || warn { ALERT } else { CHECK },
        title = escape(&title),
        note = escape(&note),
        open_label = if report.link.is_empty() {
            "Показать"
        } else {
            "Открыть"
        },
        copy_button = copy_button,
        at = json(&at),
        link = json(&report.link),
        linger = linger(report).as_millis(),
    )
}

const CHECK: &str = r#"<svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#;
const ALERT: &str = r#"<svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8v5"/><path d="M12 17h.01"/><circle cx="12" cy="12" r="9"/></svg>"#;

/// Строка как литерал JavaScript. Через JSON, а не склейкой кавычек: в именах
/// файлов бывают и кавычки, и обратные косые, и перевод строки.
fn json(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Текст, который попадёт в разметку.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn files_word(n: usize) -> &'static str {
    let hundred = n % 100;
    let ten = n % 10;
    if (11..=14).contains(&hundred) {
        "файлов"
    } else if ten == 1 {
        "файл"
    } else if (2..=4).contains(&ten) {
        "файла"
    } else {
        "файлов"
    }
}
