//! Пропуск, которым программа отправляет файлы сама.
//!
//! Пока копию делала страница, пропуск был не нужен: он лежал у неё. Но копия,
//! которая делается только при открытом окне, — не копия, а кнопка. Чтобы
//! работать в фоне, программе нужен свой пропуск, и взять его неоткуда, кроме
//! как у страницы: заводить второй способ входа значит однажды получить два
//! разных ответа на вопрос, кто вошёл.
//!
//! Поэтому сервис при загрузке передаёт программе пропуск и адрес API —
//! `window.cuddrive.remember(...)`. Программа кладёт их рядом с настройкой и
//! пользуется, пока не протухнет.
//!
//! **Про хранение честно.** Файл лежит в профиле пользователя — там же, где
//! свои держат Dropbox, Slack и любая другая программа с фоновой работой.
//! Windows закрывает эту папку от других учётных записей, но не от программ,
//! запущенных под этой же. Шифровать его «для вида» смысла нет: ключ пришлось
//! бы положить рядом. Настоящий ответ — DPAPI, и он в списке дел; пока стоит
//! знать, что пропуск живёт тридцать дней и отзывается выходом из аккаунта.

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Session {
    /// Пропуск человека. Пустой — программа не вошла и ничего не отправляет.
    #[serde(default)]
    pub token: String,
    /// Адрес API. Хранится, потому что у разработки и у боевого сервера он
    /// разный, а программа не должна об этом догадываться.
    #[serde(default)]
    pub api: String,
    /// Кто вошёл — только чтобы показать в трее и на экране.
    #[serde(default)]
    pub email: String,
}

impl Session {
    pub fn load() -> Self {
        let Some(p) = path() else {
            return Self::default();
        };
        std::fs::read_to_string(p)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(p) = path() else {
            return Err("не нашлось, куда сохранить пропуск".into());
        };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("не удалось создать папку: {e}"))?;
        }
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&p, raw).map_err(|e| format!("не удалось сохранить пропуск: {e}"))
    }

    pub fn forget() {
        if let Some(p) = path() {
            let _ = std::fs::remove_file(p);
        }
    }

    pub fn live(&self) -> bool {
        !self.token.is_empty() && !self.api.is_empty()
    }
}

fn path() -> Option<std::path::PathBuf> {
    crate::paths::in_app_dir("session.json")
}
