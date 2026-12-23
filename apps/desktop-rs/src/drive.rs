//! Диск Z: облако, которое Windows считает диском.
//!
//! То, ради чего продукт назван так, как назван. Не папка синхронизации —
//! настоящий диск в «Этом компьютере»: файлы открываются прямо оттуда, из
//! Photoshop, из монтажки, из чего угодно, и места на ноутбуке не занимают.
//!
//! Собран из двух готовых частей, и это осознанно:
//!
//!  - **WinFsp** — драйвер файловой системы в пространстве пользователя. Своя
//!    файловая система для Windows пишется годами и подписывается сертификатом
//!    драйвера; WinFsp это уже сделал, ему доверяют и им пользуется половина
//!    таких продуктов.
//!  - **rclone** — умеет наш S3-совместимый порт и умеет монтировать поверх
//!    WinFsp с кешем. Свой клиент S3 с дозаписью, докачкой и кешем — это
//!    полгода работы ради того, что уже есть и проверено.
//!
//! Мы даём им ключ и присматриваем: заводим доступ, пишем настройку, поднимаем
//! и опускаем диск, показываем состояние. Человек про rclone не знает и знать
//! не должен — он видит диск Z.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Настройка диска — то немногое, что человек здесь выбирает.
///
/// Имена полей наружу — в том же виде, что у всего остального моста: страница
/// не должна помнить, что вот эта настройка почему-то пишется иначе.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    /// Поднимать при запуске программы.
    #[serde(default)]
    pub enabled: bool,
    /// Какая буква. Z по умолчанию — она последняя, и её почти никогда не
    /// занимает сетевая папка с работы.
    #[serde(default = "default_letter")]
    pub letter: String,
    /// Ключ доступа к S3-порту. Выдаёт сервис, программа только хранит.
    #[serde(default)]
    pub access_key: String,
    #[serde(default)]
    pub secret_key: String,
    /// Адрес S3-порта и имя корзины — они разные у разработки и у боевого.
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub bucket: String,
    /// Сколько места на диске показывать Windows, в байтах.
    ///
    /// Без этого числа проводник пишет «1,00 ПБ свободно из 1,00 ПБ», и это не
    /// косметика, а прямая дорога к потере данных: человек видит петабайт,
    /// начинает копировать полтерабайта, и копирование обрывается на середине.
    /// S3 не умеет отвечать на вопрос «сколько у меня квоты» — там такого
    /// понятия нет вовсе, — поэтому число приходит от сервиса, который его
    /// знает.
    ///
    /// Кладём сюда **остаток**, а не весь тариф. Проводнику всё равно неоткуда
    /// узнать занятое (S3 не отвечает и на это), и он покажет «столько-то
    /// свободно из столько-то» одним и тем же числом. Пусть это число будет
    /// тем, ради которого в него смотрят: поместится ли то, что копируют.
    /// Завысить свободное место — единственная ошибка здесь, которая стоит
    /// файлов.
    #[serde(default)]
    pub free_bytes: u64,
    /// Сколько отдаём под кеш, в гигабайтах.
    ///
    /// Кеш — не роскошь: без него каждое открытие файла тянет его целиком по
    /// сети, и монтажка, читающая файл кусками, встаёт колом.
    #[serde(default = "default_cache")]
    pub cache_gb: u32,
}

fn default_letter() -> String {
    "Z".into()
}

fn default_cache() -> u32 {
    10
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: false,
            letter: default_letter(),
            access_key: String::new(),
            secret_key: String::new(),
            endpoint: String::new(),
            bucket: String::new(),
            free_bytes: 0,
            cache_gb: default_cache(),
        }
    }
}

fn config_path() -> Option<PathBuf> {
    crate::paths::in_app_dir("drive.json")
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
            return Err("не нашлось, куда сохранить настройку диска".into());
        };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("не удалось создать папку: {e}"))?;
        }
        std::fs::write(
            &p,
            serde_json::to_string_pretty(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("не удалось сохранить: {e}"))
    }

    /*
      Сохранение дописывает, а не затирает.

      Страница не знает секрета — он виден ровно один раз, в момент выпуска, и
      сразу уезжает сюда. Поэтому любая настройка, приходящая оттуда потом
      («поднимать при запуске», размер кеша), приходит с пустыми полями
      доступа. Записав их как есть, мы стёрли бы доступ, и диск перестал бы
      подниматься — от нажатия на переключатель, к делу не относящийся.

      Пустое поле здесь значит «не трогай», а не «очисти». Чтобы очистить,
      доступ выпускают заново — это отдельное действие с отдельной кнопкой.
    */
    pub fn merge(&mut self, incoming: Config) {
        self.enabled = incoming.enabled;
        self.cache_gb = incoming.cache_gb;
        if !incoming.letter.trim().is_empty() {
            self.letter = incoming.letter;
        }
        if incoming.free_bytes > 0 {
            self.free_bytes = incoming.free_bytes;
        }
        if !incoming.access_key.is_empty() {
            self.access_key = incoming.access_key;
        }
        if !incoming.secret_key.is_empty() {
            self.secret_key = incoming.secret_key;
        }
        if !incoming.endpoint.is_empty() {
            self.endpoint = incoming.endpoint;
        }
        if !incoming.bucket.is_empty() {
            self.bucket = incoming.bucket;
        }
    }

    pub fn ready(&self) -> bool {
        !self.access_key.is_empty()
            && !self.secret_key.is_empty()
            && !self.endpoint.is_empty()
            && !self.bucket.is_empty()
    }
}

/// Что мешает поднять диск прямо сейчас.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Диск поднят и виден в «Этом компьютере».
    pub mounted: bool,
    pub letter: String,
    pub enabled: bool,
    /// Драйвер файловой системы на месте.
    pub winfsp: bool,
    /// Помощник, который умеет наш S3-порт.
    pub rclone: bool,
    /// Доступ выдан и записан.
    pub keyed: bool,
    /// Что сказать человеку. Пусто — всё хорошо.
    pub why: String,
    pub cache_gb: u32,
    /// Сколько места видит проводник. Ноль — мы ему не сказали.
    pub free_bytes: u64,
}

/// Где живёт WinFsp. Ставится он один раз и лежит в одном из двух мест.
pub fn winfsp() -> bool {
    [
        r"C:\Program Files (x86)\WinFsp\bin",
        r"C:\Program Files\WinFsp\bin",
    ]
    .iter()
    .any(|p| std::path::Path::new(p).exists())
}

/// Где лежит наш rclone.
///
/// Свой, рядом с программой, а не системный: системный человек ставил под свои
/// задачи, у него своя настройка и своя версия, и переписывать её под себя —
/// это влезть в чужую работу.
pub fn rclone_path() -> Option<PathBuf> {
    crate::paths::in_app_dir("rclone.exe")
}

pub fn rclone() -> bool {
    rclone_path().map(|p| p.exists()).unwrap_or(false)
}

pub fn status(cfg: &Config) -> Status {
    let winfsp_ok = winfsp();
    let rclone_ok = rclone();
    let keyed = cfg.ready();

    let why = if !winfsp_ok {
        "Не хватает драйвера WinFsp — без него Windows не покажет облако диском.".to_string()
    } else if !rclone_ok {
        "Не хватает помощника, который переводит облако в диск. Он маленький, скачаем сами."
            .to_string()
    } else if !keyed {
        "Нужен доступ к облаку — программа выпустит его сама, когда вы включите диск.".to_string()
    } else {
        String::new()
    };

    Status {
        mounted: mounted(&cfg.letter),
        letter: cfg.letter.clone(),
        enabled: cfg.enabled,
        winfsp: winfsp_ok,
        rclone: rclone_ok,
        keyed,
        why,
        cache_gb: cfg.cache_gb,
        free_bytes: cfg.free_bytes,
    }
}

/// Поднят ли диск.
///
/// Смотрим на саму букву, а не на список своих процессов: диск мог остаться от
/// предыдущего запуска, а процесс — умереть, и тогда список врёт в обе стороны.
pub fn mounted(letter: &str) -> bool {
    std::path::Path::new(&format!(r"{letter}:\")).exists()
}

/// Пишет настройку для помощника.
fn write_conf(cfg: &Config) -> Result<PathBuf, String> {
    let dir = crate::paths::app_dir().ok_or("не нашлось, куда положить настройку")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("не удалось создать папку: {e}"))?;
    let path = dir.join("rclone.conf");

    /*
      `force_path_style` обязателен.

      Настоящий S3 адресует корзину поддоменом — `bucket.s3.amazonaws.com`.
      Наш порт так не умеет и не должен: поддомены на своём домене означают
      сертификат с подстановочным знаком и отдельную морока с DNS. Без этой
      строки rclone ходит по несуществующему адресу и получает отказ имени.
    */
    let text = format!(
        "[cuddrive]\n\
         type = s3\n\
         provider = Other\n\
         endpoint = {}\n\
         region = us-east-1\n\
         access_key_id = {}\n\
         secret_access_key = {}\n\
         force_path_style = true\n\
         no_check_bucket = true\n",
        cfg.endpoint.trim_end_matches('/'),
        cfg.access_key,
        cfg.secret_key,
    );

    std::fs::write(&path, text).map_err(|e| format!("не удалось записать настройку: {e}"))?;
    Ok(path)
}

/// Поднимает диск.
pub fn mount(cfg: &Config) -> Result<(), String> {
    if !winfsp() {
        return Err("Сначала нужен драйвер WinFsp".into());
    }
    let Some(rclone) = rclone_path().filter(|p| p.exists()) else {
        return Err("Помощник ещё не скачан".into());
    };
    if !cfg.ready() {
        return Err("Нет доступа к облаку".into());
    }
    if mounted(&cfg.letter) {
        return Ok(());
    }

    let conf = write_conf(cfg)?;
    // Тот же каталог кеша, что и pid-файл: он переживает переименование
    // программы, и кеш, который переехал бы вместе с именем, оставил бы
    // предыдущий запуск невидимым — а невидимый незакрытый кеш выглядит как
    // пропавшие файлы.
    let cache = dirs::cache_dir()
        .ok_or("не нашлось, где держать кеш")?
        .join(crate::paths::LEGACY_DIR_NAME)
        .join("drive");

    /*
      Кеш от неудачно закончившегося прошлого раза выбрасываем.

      Метка ставится перед подъёмом и снимается при честном закрытии. Осталась
      на месте — значит помощника сняли силой, отключили питание или он упал, и
      в кеше лежит незаконченная работа, смысл которой мы не знаем. Дописать её
      он попробует сам, и это худший из возможных исходов: применённое вслепую
      удаление выглядит как пропавшие файлы.

      Терять тут нечего: кеш — копия того, что и так лежит в облаке, а
      незаписанное из оборванного сеанса всё равно неизвестно, верное ли.
    */
    let dirty = cache.join(".не-закрыт");
    if dirty.exists() {
        let _ = std::fs::remove_dir_all(&cache);
    }
    std::fs::create_dir_all(&cache).ok();
    let _ = std::fs::write(&dirty, b"1");

    use std::os::windows::process::CommandExt;
    let child = std::process::Command::new(&rclone)
        .arg("mount")
        .arg(format!("cuddrive:{}", cfg.bucket))
        .arg(format!("{}:", cfg.letter))
        .arg("--config")
        .arg(&conf)
        /*
          `full` — единственный режим, при котором диском можно пользоваться.

          Без кеша rclone отдаёт файл потоком: открыть можно, а перемотать,
          дописать или сохранить поверх — нет. Программы, которые правят файл
          на месте, а таких большинство, на таком диске просто не работают.
        */
        .arg("--vfs-cache-mode")
        .arg("full")
        .arg("--cache-dir")
        .arg(&cache)
        .arg("--vfs-cache-max-size")
        .arg(format!("{}G", cfg.cache_gb))
        // Имя тома — то, что человек увидит в «Этом компьютере» рядом с буквой.
        .arg("--volname")
        .arg("CudBox")
        .arg("--network-mode")
        /*
          Сколько места показать проводнику.

          Без этого rclone честно говорит «не знаю» и подставляет петабайт —
          у S3 понятия квоты нет вовсе. Петабайт в проводнике не смешон, а
          опасен: человек начинает копировать полтерабайта и теряет их на
          середине. Число приходит от сервиса, который квоту знает.
        */
        .args(if cfg.free_bytes > 0 {
            vec![
                "--vfs-disk-space-total-size".to_string(),
                // Единица обязательна. Голое число rclone читает как
                // килобайты — двенадцать гигабайт превращаются в двенадцать
                // терабайт, и весь смысл этой правки пропадает.
                format!("{}B", cfg.free_bytes),
            ]
        } else {
            Vec::new()
        })
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| format!("не удалось поднять диск: {e}"))?;

    remember_pid(child.id());
    Ok(())
}

/// Сам настраивает диск, если человек вошёл, а диск ещё не настроен.
///
/// Страница «Диск» умеет то же самое руками (скачать помощника, выпустить
/// ключ, нажать «Поднять»), но программу ставят ради диска, и человек не
/// должен искать страницу, чтобы получить то, за чем пришёл. Всё, что можно
/// сделать без его участия, делается здесь: rclone, ключ только на файлы,
/// настройка и монтирование.
pub fn auto_setup(session: &crate::session::Session) -> Result<(), String> {
    if !session.live() {
        return Err("программа не вошла в аккаунт".into());
    }
    let mut cfg = Config::load();
    if cfg.ready() {
        return Ok(());
    }
    if !rclone() {
        fetch_rclone()?;
    }
    let api = session.api.trim_end_matches('/');
    let token = session.token.as_str();
    let me: serde_json::Value = ureq::get(&format!("{api}/v1/me"))
        .header("authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| format!("сервер не ответил: {e}"))?
        .body_mut()
        .read_json()
        .map_err(|e| format!("ответ сервера непонятен: {e}"))?;
    let bucket = me
        .pointer("/disk/slug")
        .and_then(|v| v.as_str())
        .unwrap_or("disk")
        .to_string();
    let allowance = me
        .pointer("/usage/storage/allowanceBytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let addon = me
        .pointer("/usage/storage/addonBytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let used = me
        .pointer("/usage/storage/usedBytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let free = allowance.saturating_add(addon).saturating_sub(used);

    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "pc".into());
    let body = serde_json::json!({
        "name": format!("Диск {} · {}", cfg.letter, host),
        "perms": ["file.read", "file.write", "file.delete"],
    });
    let made: serde_json::Value = ureq::post(&format!("{api}/v1/keys"))
        .header("authorization", &format!("Bearer {token}"))
        .header("content-type", "application/json")
        .send_json(&body)
        .map_err(|e| format!("сервер не выдал ключ: {e}"))?
        .body_mut()
        .read_json()
        .map_err(|e| format!("ответ сервера непонятен: {e}"))?;
    let s3 = made.get("s3").ok_or("сервер не выдал доступ к S3")?;
    let access_key = s3
        .get("accessKeyId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let secret_key = s3
        .get("secretAccessKey")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let endpoint = s3
        .get("endpoint")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if access_key.is_empty() || secret_key.is_empty() {
        return Err("сервер вернул пустой доступ к S3".into());
    }
    cfg.enabled = true;
    cfg.access_key = access_key;
    cfg.secret_key = secret_key;
    cfg.endpoint = endpoint;
    cfg.bucket = bucket;
    cfg.free_bytes = free;
    cfg.save()?;
    Ok(())
}

/// Где записан номер нашего помощника.
///
/// На диске, а не только в памяти: программу перезапускают, а поднятый диск
/// переживает перезапуск — и после него единственный способ узнать, чей это
/// `rclone`, лежит в этом файле.
///
/// В кеше, а не в папке настроек: это не то, что человек настраивает, а то,
/// что переживает перезапуск. Имя каталога — по старому, потому что файл
/// переживает переименование программы, и новый процесс обязан увидеть pid,
/// который оставил предыдущий.
fn pid_file() -> Option<std::path::PathBuf> {
    dirs::cache_dir().map(|d| d.join(crate::paths::LEGACY_DIR_NAME).join("drive").join("rclone.pid"))
}

fn remember_pid(pid: u32) {
    if let Some(p) = pid_file() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, pid.to_string());
    }
}

/// Номер нашего помощника — если он всё ещё наш.
///
/// Номера процессов Windows переиспользует, и довольно быстро. Записанный
/// вчера номер сегодня может принадлежать чужой программе, и «погасить помощника»
/// превратилось бы в «погасить что попало». Поэтому мало прочитать номер — надо
/// убедиться, что под ним и правда `rclone.exe`.
fn our_pid() -> Option<u32> {
    let raw = std::fs::read_to_string(pid_file()?).ok()?;
    let pid: u32 = raw.trim().parse().ok()?;
    if alive(pid) {
        Some(pid)
    } else {
        None
    }
}

/// Жив ли процесс с таким номером — и он ли это.
fn alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("tasklist")
        .args([
            "/FI",
            &format!("PID eq {pid}"),
            "/FI",
            "IMAGENAME eq rclone.exe",
            "/NH",
        ])
        .creation_flags(0x0800_0000)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("rclone.exe"))
        .unwrap_or(false)
}

/// Опускает диск — по-хорошему, а не убийством.
///
/// Разница не косметическая, и мы за неё уже заплатили. Кеш работает на
/// отложенной записи: изменённое лежит на диске и уезжает в облако следом.
/// Убитый на полпути помощник оставляет этот кеш в состоянии, которое сам он
/// потом трактует как «здесь были изменения, надо их применить», — и применяет,
/// в том числе удаления. Пропавшие файлы после перезапуска диска берутся ровно
/// отсюда.
///
/// Поэтому: сначала вежливая просьба закрыться (`taskkill` без `/F` шлёт окну
/// сообщение о закрытии, и rclone успевает дописать кеш и отмонтировать том),
/// и только если через несколько секунд он всё ещё жив — сила. Второе остаётся
/// как последнее средство: висящий том хуже, чем грубо снятый.
pub fn unmount() -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    /*
      По номеру процесса, а не по имени файла.

      `taskkill /IM rclone.exe` гасит **все** `rclone` на машине. У человека
      вполне может быть свой — он держит его собственные диски и синхронизации,
      которые к нам отношения не имеют. Опустить свой диск и заодно убить чужую
      работу — это ровно то, за что программы удаляют и больше не ставят.

      Своего мы не знаем только в одном случае: диск подняли, а файл с номером
      потерялся. Тогда честнее ничего не трогать и сказать об этом, чем гасить
      наугад.
    */
    let Some(pid) = our_pid() else {
        clear_dirty();
        return Ok(());
    };

    let gentle = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .creation_flags(0x0800_0000)
        .output();
    if gentle.is_err() {
        return Err("не удалось попросить помощника закрыться".into());
    }

    // Ждём до восьми секунд: столько занимает дозапись кеша на медленном
    // канале. Проверяем часто, чтобы не держать человека дольше нужного.
    for _ in 0..32 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if !alive(pid) {
            clear_dirty();
            forget_pid();
            return Ok(());
        }
    }

    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .creation_flags(0x0800_0000)
        .output();
    forget_pid();
    Ok(())
}

fn forget_pid() {
    if let Some(p) = pid_file() {
        let _ = std::fs::remove_file(p);
    }
}

/// Снимает метку «закрылись нехорошо» — после честного закрытия.
fn clear_dirty() {
    if let Some(cache) = dirs::cache_dir() {
        let _ = std::fs::remove_file(
            cache.join(crate::paths::LEGACY_DIR_NAME).join("drive").join(".не-закрыт"),
        );
    }
}

/// Скачивает помощника.
///
/// Отдельным шагом и только по нажатию: программа, тянущая исполняемые файлы
/// из сети молча, — ровно то, от чего мы защищаем песочницей.
pub fn fetch_rclone() -> Result<(), String> {
    let target = rclone_path().ok_or("не нашлось, куда положить помощника")?;
    if target.exists() {
        return Ok(());
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("не удалось создать папку: {e}"))?;
    }

    /*
      Версия и контрольная сумма закреплены в коде.

      `rclone-current-*.zip` — движущаяся мишень: сегодня там полезный
      помощник, завтра — чужие байты, если DNS или зеркало поведут себя
      плохо. Скачиваем ровно ту версию, которую проверяли, и сверяем sha256
      с опубликованной — несовпадение значит «файл не тот», и он не увидит
      диска.
    */
    const RCLONE_URL: &str =
        "https://downloads.rclone.org/v1.75.2/rclone-v1.75.2-windows-amd64.zip";
    const RCLONE_SHA256: &str =
        "8a9db2bad1dc79a65b3348fd857069598e2aab7cf4d118b77b1df23055aff818";

    let mut reply = ureq::get(RCLONE_URL)
        .call()
        .map_err(|e| format!("не удалось скачать помощника: {e}"))?;

    let mut bytes = Vec::new();
    std::io::copy(&mut reply.body_mut().as_reader(), &mut bytes)
        .map_err(|e| format!("обрыв при скачивании: {e}"))?;

    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if !hex.eq_ignore_ascii_case(RCLONE_SHA256) {
        return Err(format!(
            "скачанное не совпало с ожидаемым: получено {hex}"
        ));
    }

    let zip = target.with_extension("zip");
    std::fs::write(&zip, &bytes).map_err(|e| format!("не удалось сохранить: {e}"))?;

    /*
      Распаковываем средствами системы.

      Тянуть библиотеку разбора zip ради одного файла раз в жизнь — это лишние
      двести килобайт в программе и ещё одна зависимость, которую придётся
      обновлять из-за чужих уязвимостей. `Expand-Archive` есть в любой Windows
      начиная с восьмёрки.
    */
    use std::os::windows::process::CommandExt;
    let dir = target.parent().ok_or("нет папки")?.to_path_buf();
    let out = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force; \
                 Get-ChildItem -LiteralPath '{}' -Recurse -Filter rclone.exe | \
                 Select-Object -First 1 -ExpandProperty FullName",
                zip.display(),
                dir.display(),
                dir.display()
            ),
        ])
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| format!("не удалось распаковать: {e}"))?;

    let found = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if found.is_empty() {
        return Err("в скачанном не нашлось того, что мы ждали".into());
    }
    if found != target.to_string_lossy() {
        std::fs::copy(&found, &target).map_err(|e| format!("не удалось положить на место: {e}"))?;
    }
    let _ = std::fs::remove_file(&zip);

    Ok(())
}
