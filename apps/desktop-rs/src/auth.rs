//! Вход через настоящий браузер, а не через окно программы.
//!
//! Форма пароля внутри безрамочного окна без адресной строки выглядит ровно
//! так, как выглядит то, чему пароль доверять нельзя, — и выглядит правильно:
//! проверить, что это действительно наш сайт, там нечем. Поэтому вход уходит в
//! браузер, где есть адрес, замок и уже сохранённые пароли, а программа ждёт,
//! когда ей вернут готовый пропуск.
//!
//! Возврат — через закуток на localhost. Программа поднимает слушателя на
//! случайном порту, передаёт номер порта странице входа, и та по завершении
//! возвращает одноразовый код. Программа обменивает его с собственным PKCE
//! verifier, который браузеру не передаётся. Ни своей схемы `cuddrive://`, ни
//! опроса сервера: обе стороны на одной машине, и разговор между ними никуда
//! из неё не выходит.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use sha2::{Digest, Sha256};

/// Сколько ждём человека в браузере, прежде чем перестать.
///
/// Пять минут: успеть найти вкладку, вспомнить пароль, пройти двухфакторную
/// проверку. Меньше — и мы отменим то, что человек как раз доделывает; больше —
/// и забытый слушатель висит на порту до конца сеанса.
const WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// Как часто проверяем, не попросили ли нас перестать ждать.
///
/// Ждать приходится и в `accept`, а он блокирующий: без такого шага отмена
/// подействует только со следующим заходом в браузер.
const POLL: std::time::Duration = std::time::Duration::from_millis(50);

#[derive(serde::Deserialize)]
pub struct Grant {
    pub token: String,
    pub email: String,
}

/// State and PKCE need OS cryptographic randomness, not a hash-table seed.
fn fresh_secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(algorithm: *mut std::ffi::c_void, out: *mut u8, len: u32, flags: u32) -> i32;
        }
        let status = unsafe {
            BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, 0x2)
        };
        if status != 0 {
            return Err("не удалось создать защищённый код входа".into());
        }
    }
    #[cfg(not(windows))]
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|e| format!("не удалось создать защищённый код входа: {e}"))?;

    let mut hex = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

fn pkce_challenge(verifier: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let digest = Sha256::digest(verifier.as_bytes());
    let mut out = String::with_capacity(43);
    for chunk in digest.chunks(3) {
        let word = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[((word >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((word >> 12) & 63) as usize] as char);
        if chunk.len() > 1 { out.push(ALPHABET[((word >> 6) & 63) as usize] as char); }
        if chunk.len() > 2 { out.push(ALPHABET[(word & 63) as usize] as char); }
    }
    out
}

pub fn native_token(token: &str) -> bool {
    let parts: Vec<_> = token.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| {
        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    })
}

fn redeem(api: &str, code: &str, state: &str, verifier: &str) -> Result<Grant, String> {
    let mut response = ureq::post(&format!("{}/v1/auth/desktop/redeem", api.trim_end_matches('/')))
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .max_redirects(0)
        .build()
        .send_json(serde_json::json!({ "code": code, "state": state, "codeVerifier": verifier }))
        .map_err(|_| "не удалось завершить вход — начните его заново из программы".to_string())?;
    if !response.status().is_success() {
        return Err("сервер не завершил вход — попробуйте ещё раз".into());
    }
    let grant: Grant = response.body_mut().read_json()
        .map_err(|_| "сервер не передал пропуск".to_string())?;
    if !native_token(&grant.token) {
        return Err("сервер не передал пропуск".into());
    }
    Ok(grant)
}

/// Поднимает слушателя и отдаёт `(порт, state, challenge)` для браузера.
///
/// Ждёт в отдельном потоке: окно в это время должно оставаться живым — человек
/// вправе передумать, свернуть программу или закрыть её вовсе. Передумать можно
/// и про сам вход: `cancel` взводится кнопкой «Отменить вход», и ожидание
/// заканчивается сразу, не досиживая до таймаута.
pub fn listen(
    done: Sender<Result<Grant, String>>,
    cancel: Arc<AtomicBool>,
    api: String,
) -> Result<(u16, String, String), String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("не удалось открыть порт для возврата: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("не удалось узнать порт: {e}"))?
        .port();

    listener
        .set_nonblocking(true)
        .map_err(|e| format!("не удалось настроить ожидание: {e}"))?;

    let state = fresh_secret()?;
    let verifier = fresh_secret()?;
    let challenge = pkce_challenge(&verifier);
    let expected = state.clone();

    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + WAIT;

        loop {
            if cancel.load(Ordering::Acquire) {
                let _ = done.send(Err("вход отменён".into()));
                return;
            }
            if std::time::Instant::now() > deadline {
                let _ = done.send(Err("Вход не завершён — попробуйте ещё раз".into()));
                return;
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    // Слушатель неблокирующий, а принятый поток — обычный:
                    // `handle` читает из него строку и не должен гоняться с
                    // `WouldBlock`. На Windows режим наследуется от слушателя,
                    // поэтому выставляем явно, а не полагаемся на поведение.
                    stream.set_nonblocking(false).ok();
                    stream
                        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                        .ok();
                    if let Some(result) = handle(stream, &expected, &api, &verifier) {
                        let _ = done.send(if cancel.load(Ordering::Acquire) {
                            Err("вход отменён".into())
                        } else { result });
                        return;
                    }
                    // Не тот запрос — браузер иногда сам стучится за иконкой,
                    // или пришёл запрос с чужой меткой `state`. Ждём дальше.
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(POLL);
                }
                Err(e) => {
                    let _ = done.send(Err(format!("не дождались браузера: {e}")));
                    return;
                }
            }
        }
    });

    Ok((port, state, challenge))
}

/// A loopback code is useful only together with this listener's private verifier.
fn handle(mut stream: TcpStream, expected_state: &str, api: &str, verifier: &str) -> Option<Result<Grant, String>> {
    let mut line = String::new();
    BufReader::new(&stream).take(8192).read_line(&mut line).ok()?;

    let mut request = line.split_whitespace();
    let method = request.next()?;
    let target = request.next()?;
    if method != "GET" || target.split('?').next() != Some("/") {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return None;
    }
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");

    let mut code = None;
    let mut problem = None;
    let mut state = None;
    let mut invalid = false;
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else { continue };
        match k {
            "code" => { invalid |= code.is_some(); code = Some(percent_decode(v)); }
            "error" => { invalid |= problem.is_some(); problem = Some(percent_decode(v)); }
            "state" => { invalid |= state.is_some(); state = Some(percent_decode(v)); }
            "token" => invalid = true,
            _ => {}
        }
    }

    if !invalid && code.is_none() && problem.is_none() {
        // Совсем посторонний запрос. Отвечаем коротко и ждём настоящий.
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return None;
    }

    if invalid || state.as_deref() != Some(expected_state) || (code.is_some() && problem.is_some()) {
        // Чужой или устаревший возврат не должен подменять или срывать текущий вход.
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        return None;
    }

    let result = match code {
        Some(code) => redeem(api, &code, expected_state, verifier),
        None => Err(problem.unwrap_or_else(|| "вход не завершён".into())),
    };
    let body = page(result.is_ok());
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .as_bytes(),
    );
    let _ = stream.flush();

    Some(result)
}

/// Что человек видит в браузере после возврата.
///
/// Своя разметка, а не редирект на сайт: вкладку сейчас закроют, и грузить ради
/// двух секунд целую страницу приложения незачем. Тёмная и светлая тема — из
/// системной настройки, чтобы вспышка белого не била по глазам вечером.
fn page(good: bool) -> String {
    let (title, text) = if good {
        ("Готово", "Возвращайтесь в программу — она уже открыта.")
    } else {
        ("Вход не завершён", "Попробуйте ещё раз из программы.")
    };
    format!(
        r#"<!doctype html><html lang="ru"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>CudBox — {title}</title>
<style>
  :root {{ color-scheme: light dark; --bg:#f6f4f1; --fg:#1c1a17; --dim:#6b665f; }}
  @media (prefers-color-scheme: dark) {{ :root {{ --bg:#171513; --fg:#f4f1ed; --dim:#a49d94; }} }}
  html,body {{ height:100%; margin:0; }}
  body {{ display:grid; place-items:center; background:var(--bg); color:var(--fg);
         font:16px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif; text-align:center; padding:24px; }}
  h1 {{ font-size:22px; margin:0 0 8px; }}
  p {{ margin:0; color:var(--dim); }}
</style>
<h1>{title}</h1><p>{text}</p>
<script>setTimeout(() => window.close(), 1200)</script>
</html>"#
    )
}

/// Ровно столько разбора адреса, сколько нужно одному параметру.
fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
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
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api_reply(token: &str) -> (String, std::sync::mpsc::Receiver<serde_json::Value>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = token.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("POST /v1/auth/desktop/redeem "));
            let mut length = 0;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" { break; }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse::<usize>().unwrap();
                }
            }
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            tx.send(serde_json::from_slice(&bytes).unwrap()).unwrap();
            let body = serde_json::json!({ "token": token, "email": "test@example.invalid" }).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        (format!("http://127.0.0.1:{port}"), rx)
    }

    fn callback(port: u16, query: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        write!(stream, "GET /?{query} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn listen_verifies_state_and_redeems_code_with_private_pkce() {
        let (api, request) = api_reply("header.payload.signature");
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (port, state, challenge) = listen(tx, cancel, api).expect("listener binds");
        assert!(callback(port, "code=secret&state=wrongstate123456").starts_with("HTTP/1.1 400"));
        assert!(callback(port, "code=secret").starts_with("HTTP/1.1 400"));
        assert!(callback(port, &format!("token=__cuddrive_cookie_session__&state={state}")).starts_with("HTTP/1.1 400"));
        assert!(request.try_recv().is_err(), "invalid callbacks must not redeem");
        let response = callback(port, &format!("code=opaque_code&state={state}"));
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.contains("Cache-Control: no-store"));
        let posted = request.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(posted["code"], "opaque_code");
        assert_eq!(posted["state"], state);
        let verifier = posted["codeVerifier"].as_str().unwrap();
        assert_eq!(verifier.len(), 64);
        assert_ne!(verifier, state);
        assert_eq!(pkce_challenge(verifier), challenge);
        let grant = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap().ok().unwrap();
        assert_eq!(grant.token, "header.payload.signature");
        assert_eq!(grant.email, "test@example.invalid");
    }

    #[test]
    fn pkce_matches_rfc7636() {
        assert_eq!(pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn native_credentials_never_accept_browser_markers() {
        assert!(!native_token("__cuddrive_cookie_session__"));
        assert!(!native_token(""));
        assert!(!native_token("a..b"));
        assert!(!native_token("a.b.c\r\n"));
        assert!(native_token("header.payload.signature"));
        let (api, request) = api_reply("__cuddrive_cookie_session__");
        assert!(redeem(&api, "code", "state", "verifier").is_err());
        request.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn cancellation_stops_listener() {
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        listen(tx, cancel.clone(), "http://127.0.0.1:1".into()).unwrap();
        cancel.store(true, Ordering::Release);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap().is_err());
    }

    #[test]
    fn state_and_verifier_use_independent_os_randomness() {
        let a = fresh_secret().unwrap();
        let b = fresh_secret().unwrap();
        assert_eq!(a.len(), 64);
        assert_eq!(b.len(), 64);
        assert_ne!(a, b);
    }
}
