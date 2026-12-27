// crates/arcanaglyph-core/src/error.rs

use serde::Serialize;
use thiserror::Error;

/// Ошибки ядра ArcanaGlyph
#[derive(Debug, Error)]
pub enum ArcanaError {
    #[error("Ошибка аудиоустройства: {0}")]
    AudioDevice(String),

    #[error("Ошибка аудиопотока: {0}")]
    AudioStream(String),

    #[error("Ошибка загрузки модели: {0}")]
    ModelLoad(String),

    #[error("Ошибка распознавателя: {0}")]
    Recognizer(String),

    #[error("Ошибка сети: {0}")]
    Network(String),

    #[error("Ошибка симуляции ввода: {0}")]
    InputSimulation(String),

    #[error("Ошибка базы данных: {0}")]
    Database(String),

    #[error("Ошибка конфигурации: {0}")]
    Config(String),

    #[error("Внутренняя ошибка: {0}")]
    Internal(String),

    #[error("Движок '{0}' не включён в эту сборку")]
    EngineNotAvailable(String),

    /// Транскрибация прервана пользователем (через `Transcriber::cancel()`).
    /// Не ошибка по сути; UI должен скрыть сообщение об ошибке и просто вернуться
    /// в idle-состояние.
    #[error("Транскрибация отменена")]
    Cancelled,
}

/// Текст ошибки отмены — единый источник для `from_arcana` и разбора `from_message`.
const CANCELLED_MESSAGE: &str = "Транскрибация отменена";

/// Сериализуемая ошибка для отправки во frontend через Tauri-events.
/// Отделена от внутреннего `ArcanaError`, чтобы:
///   - frontend получал стабильный JSON-контракт (`{ kind, message, hint? }`),
///     а не строку Display-форматтера, которая может меняться;
///   - можно было добавить `hint` с пользовательской подсказкой без рисков
///     загрязнить логи (`tracing::error!` логирует ArcanaError как есть);
///   - для одной `ModelLoad`-ветки внутри Rust можно выделить отдельные kind
///     для UI (например DiskSpace для «No space left on device»).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub kind: ApiErrorKind,
    pub message: String,
    /// Подсказка пользователю «что делать» (например «освободите место на диске»).
    /// `None` для технических ошибок (`Internal`) и для `Cancelled` — UI вообще
    /// не показывает тост для пользователя сам нажал «Стоп».
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Классификация ошибки скачивания модели для `ApiError` и ограниченного
/// fallback'а моделей. Отделяет транспортную сетевую ошибку (повторяем/подсказка
/// про интернет/VPN) от постоянной недоступности источника (HTTP 404/410).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelDownloadErrorKind {
    /// Транспортная сетевая ошибка: соединение, DNS, TLS, таймаут.
    Network,
    /// Источник модели постоянно недоступен (HTTP 404/410).
    PermanentUnavailable,
    /// Сервер ответил иной HTTP-ошибкой (кроме 404/410).
    HttpStatus,
    /// Недостаточно места на диске.
    DiskSpace,
    /// Скачанный файл повреждён или не прошёл проверку размера.
    Corrupted,
    /// Прочая ошибка скачивания/распаковки.
    Other,
}

/// Категория ошибки — стабильный enum для frontend-side маппинга в иконку/CTA.
/// `camelCase` для удобства JS-кода (`err.kind === 'audioDevice'`).
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ApiErrorKind {
    AudioDevice,
    AudioStream,
    ModelLoad,
    /// Подкатегория `ModelLoad` для случая «No space left on device» — это самый
    /// частый failure mode на N5095 / маленьких SSD. Маппится из ArcanaError::ModelLoad
    /// через substring `"No space left"`. Грубо, но 95% Linux-кейсов покрывает.
    DiskSpace,
    Network,
    InputSimulation,
    EngineNotAvailable,
    Cancelled,
    Internal,
}

/// Платформо-зависимая подсказка для ошибок аудиоустройства. На Linux — pavucontrol,
/// на Windows/macOS — системные настройки звука (показывать «pavucontrol» на Windows
/// бессмысленно и сбивает с толку).
fn audio_device_hint() -> String {
    #[cfg(target_os = "windows")]
    {
        "Проверьте устройство записи: Параметры Windows → Система → Звук → Ввод; \
         и разрешите доступ к микрофону (Конфиденциальность → Микрофон)."
            .to_string()
    }
    #[cfg(target_os = "macos")]
    {
        "Проверьте микрофон: Системные настройки → Звук → Вход; и разрешите доступ \
         к микрофону в разделе Конфиденциальность."
            .to_string()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "Проверьте микрофон в pavucontrol → Input Devices.".to_string()
    }
}

impl ApiError {
    /// Классифицирует ошибку загрузки модели по тексту в подкатегорию для UI.
    /// ORT/whisper.cpp кладут «No space left on device» и «expected N tensors, got M»
    /// как substring в наш `msg` — выделяем из общего `ModelLoad` отдельный
    /// `DiskSpace` (частый failure mode на маленьких SSD) и кейс «повреждённый файл».
    fn model_load_error(msg: &str) -> Self {
        let message = msg.to_string();
        if msg.contains("No space left") {
            Self {
                kind: ApiErrorKind::DiskSpace,
                message,
                hint: Some("Освободите ≥ 2 ГБ на диске и повторите загрузку.".into()),
            }
        } else if msg.contains("expected") && msg.contains("tensors") {
            Self {
                kind: ApiErrorKind::ModelLoad,
                message,
                hint: Some("Файл модели повреждён. Удалите её в Settings → Models и скачайте заново.".into()),
            }
        } else {
            Self {
                kind: ApiErrorKind::ModelLoad,
                message,
                hint: Some("Не удалось загрузить модель. Проверьте логи в терминале.".into()),
            }
        }
    }

    /// Создаёт ApiError из внутренней `ArcanaError`. Мост между core-типом и
    /// сериализуемым типом для UI. Hint выбирается per-variant — пользователю
    /// предлагается конкретное действие («проверьте микрофон в pavucontrol»,
    /// «освободите ≥ 2 ГБ» и т.п.).
    pub fn from_arcana(err: &ArcanaError) -> Self {
        match err {
            ArcanaError::AudioDevice(msg) => Self {
                kind: ApiErrorKind::AudioDevice,
                message: msg.clone(),
                hint: Some(audio_device_hint()),
            },
            ArcanaError::AudioStream(msg) => Self {
                kind: ApiErrorKind::AudioStream,
                message: msg.clone(),
                hint: Some("Закройте другие записывающие программы (Zoom, OBS, браузерные звонки).".into()),
            },
            ArcanaError::ModelLoad(msg) => Self::model_load_error(msg),
            ArcanaError::Recognizer(msg) => Self {
                kind: ApiErrorKind::Internal,
                message: msg.clone(),
                hint: None,
            },
            ArcanaError::Network(msg) => Self {
                kind: ApiErrorKind::Network,
                message: msg.clone(),
                hint: Some("Проверьте интернет-соединение.".into()),
            },
            ArcanaError::InputSimulation(msg) => Self {
                kind: ApiErrorKind::InputSimulation,
                message: msg.clone(),
                hint: Some("На Wayland нажмите «Дать разрешение» в баннере.".into()),
            },
            ArcanaError::Database(msg) | ArcanaError::Config(msg) | ArcanaError::Internal(msg) => Self {
                kind: ApiErrorKind::Internal,
                message: msg.clone(),
                hint: None,
            },
            ArcanaError::EngineNotAvailable(engine) => Self {
                kind: ApiErrorKind::EngineNotAvailable,
                message: format!("Движок '{}' не включён в эту сборку", engine),
                hint: Some("Выберите другой движок в Settings → Engines.".into()),
            },
            ArcanaError::Cancelled => Self {
                kind: ApiErrorKind::Cancelled,
                message: CANCELLED_MESSAGE.into(),
                hint: None,
            },
        }
    }

    /// Строит пользовательскую ошибку загрузки модели по классифицированной
    /// категории: понятный русский текст и подсказка «что делать». Сырой URL и
    /// английский текст reqwest сюда НЕ попадают — технические детали пишет
    /// вызывающий код в лог.
    pub fn from_model_download(kind: ModelDownloadErrorKind) -> Self {
        match kind {
            ModelDownloadErrorKind::Network => Self {
                kind: ApiErrorKind::Network,
                message: "Не удалось скачать модель".into(),
                hint: Some("Проверьте интернет или VPN и повторите загрузку.".into()),
            },
            ModelDownloadErrorKind::PermanentUnavailable => Self {
                kind: ApiErrorKind::ModelLoad,
                message: "Модель недоступна на сервере".into(),
                hint: Some("Выберите другую модель в Settings → Models или повторите позже.".into()),
            },
            ModelDownloadErrorKind::HttpStatus => Self {
                kind: ApiErrorKind::ModelLoad,
                message: "Сервер вернул ошибку при скачивании модели".into(),
                hint: Some("Повторите загрузку позже.".into()),
            },
            ModelDownloadErrorKind::DiskSpace => Self {
                kind: ApiErrorKind::DiskSpace,
                message: "Недостаточно места на диске для загрузки модели".into(),
                hint: Some("Освободите ≥ 2 ГБ на диске и повторите загрузку.".into()),
            },
            ModelDownloadErrorKind::Corrupted => Self {
                kind: ApiErrorKind::ModelLoad,
                message: "Файл модели повреждён или скачан не полностью".into(),
                hint: Some(
                    "Повторите загрузку. Если ошибка повторится, удалите модель в Settings → Models и скачайте заново."
                        .into(),
                ),
            },
            ModelDownloadErrorKind::Other => Self {
                kind: ApiErrorKind::ModelLoad,
                message: "Не удалось загрузить модель".into(),
                hint: Some("Проверьте логи в терминале.".into()),
            },
        }
    }

    /// Конверсия из произвольной строки ошибки — fallback когда у нас нет
    /// `ArcanaError` (например error был сконвертирован в String до того
    /// как мы дошли до `EngineEvent::Error`). Парсит префикс Display-форматтера
    /// `ArcanaError` (`«Ошибка аудиоустройства: ...»`, и т.п.) и выбирает kind.
    /// Не идеально, но покрывает существующий код где `e.to_string()` уже сделан.
    pub fn from_message(msg: &str) -> Self {
        // Парсим по префиксу Display-форматтера `ArcanaError`. Если строка пришла
        // не от ArcanaError (произвольный код) — попадает в `Internal`.
        if let Some(rest) = msg.strip_prefix("Ошибка аудиоустройства: ") {
            return Self::from_arcana(&ArcanaError::AudioDevice(rest.into()));
        }
        if let Some(rest) = msg.strip_prefix("Ошибка аудиопотока: ") {
            return Self::from_arcana(&ArcanaError::AudioStream(rest.into()));
        }
        if let Some(rest) = msg.strip_prefix("Ошибка загрузки модели: ") {
            return Self::from_arcana(&ArcanaError::ModelLoad(rest.into()));
        }
        if let Some(rest) = msg.strip_prefix("Ошибка сети: ") {
            return Self::from_arcana(&ArcanaError::Network(rest.into()));
        }
        if let Some(rest) = msg.strip_prefix("Ошибка симуляции ввода: ") {
            return Self::from_arcana(&ArcanaError::InputSimulation(rest.into()));
        }
        if msg == CANCELLED_MESSAGE {
            return Self::from_arcana(&ArcanaError::Cancelled);
        }
        // Микрофон не захватил речь / общие ошибки от audio::record_and_transcribe —
        // это тоже AudioDevice, но без префикса (приходит как просто string).
        if msg.contains("Микрофон") || msg.contains("микрофон") {
            return Self {
                kind: ApiErrorKind::AudioDevice,
                message: msg.into(),
                hint: Some(audio_device_hint()),
            };
        }
        Self {
            kind: ApiErrorKind::Internal,
            message: msg.into(),
            hint: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_from_arcana_maps_kind_and_message() {
        // Прямые варианты: kind проставляется, message переносится дословно.
        let e = ApiError::from_arcana(&ArcanaError::AudioDevice("нет устройства".into()));
        assert_eq!(e.kind, ApiErrorKind::AudioDevice);
        assert_eq!(e.message, "нет устройства");
        assert!(e.hint.is_some());

        let e = ApiError::from_arcana(&ArcanaError::Network("timeout".into()));
        assert_eq!(e.kind, ApiErrorKind::Network);
        assert_eq!(e.message, "timeout");

        let e = ApiError::from_arcana(&ArcanaError::InputSimulation("portal".into()));
        assert_eq!(e.kind, ApiErrorKind::InputSimulation);
    }

    #[test]
    fn test_from_arcana_modelload_disk_space_subcategory() {
        // «No space left» внутри ModelLoad → выделенный kind DiskSpace.
        let e = ApiError::from_arcana(&ArcanaError::ModelLoad("write failed: No space left on device".into()));
        assert_eq!(e.kind, ApiErrorKind::DiskSpace);
        assert!(e.hint.as_deref().unwrap().contains("2 ГБ"));

        // «expected N tensors» → ModelLoad с подсказкой про повреждённый файл.
        let e = ApiError::from_arcana(&ArcanaError::ModelLoad("expected 5 tensors, got 3".into()));
        assert_eq!(e.kind, ApiErrorKind::ModelLoad);

        // Прочий текст ModelLoad → общий ModelLoad-hint.
        let e = ApiError::from_arcana(&ArcanaError::ModelLoad("broken".into()));
        assert_eq!(e.kind, ApiErrorKind::ModelLoad);
    }

    #[test]
    fn test_from_arcana_internal_variants_have_no_hint() {
        // Database/Config/Internal/Recognizer → Internal без подсказки.
        for err in [
            ArcanaError::Database("db".into()),
            ArcanaError::Config("cfg".into()),
            ArcanaError::Internal("oops".into()),
        ] {
            let e = ApiError::from_arcana(&err);
            assert_eq!(e.kind, ApiErrorKind::Internal);
            assert!(e.hint.is_none());
        }
        let e = ApiError::from_arcana(&ArcanaError::Recognizer("rec".into()));
        assert_eq!(e.kind, ApiErrorKind::Internal);

        // Cancelled — отдельный kind, фиксированное сообщение, без hint.
        let e = ApiError::from_arcana(&ArcanaError::Cancelled);
        assert_eq!(e.kind, ApiErrorKind::Cancelled);
        assert_eq!(e.message, "Транскрибация отменена");
        assert!(e.hint.is_none());

        // EngineNotAvailable — имя движка попадает в сообщение.
        let e = ApiError::from_arcana(&ArcanaError::EngineNotAvailable("qwen3asr".into()));
        assert_eq!(e.kind, ApiErrorKind::EngineNotAvailable);
        assert!(e.message.contains("qwen3asr"));
    }

    #[test]
    fn test_from_message_parses_display_prefixes() {
        // Префикс Display-форматтера ArcanaError → правильный kind, message без префикса.
        let e = ApiError::from_message("Ошибка аудиоустройства: мик занят");
        assert_eq!(e.kind, ApiErrorKind::AudioDevice);
        assert_eq!(e.message, "мик занят");

        let e = ApiError::from_message("Ошибка сети: 503");
        assert_eq!(e.kind, ApiErrorKind::Network);
        assert_eq!(e.message, "503");

        // ModelLoad-префикс + «No space left» → DiskSpace (двойной проход через from_arcana).
        let e = ApiError::from_message("Ошибка загрузки модели: No space left on device");
        assert_eq!(e.kind, ApiErrorKind::DiskSpace);

        let e = ApiError::from_message("Транскрибация отменена");
        assert_eq!(e.kind, ApiErrorKind::Cancelled);
    }

    #[test]
    fn test_from_model_download_classifies_kinds_and_hints() {
        // Сетевая ошибка → kind network, подсказка про интернет или VPN,
        // в основном сообщении нет сырого URL/английского текста reqwest.
        let e = ApiError::from_model_download(ModelDownloadErrorKind::Network);
        assert_eq!(e.kind, ApiErrorKind::Network);
        assert_eq!(e.message, "Не удалось скачать модель");
        assert!(e.hint.as_deref().unwrap().contains("интернет"));
        assert!(e.hint.as_deref().unwrap().contains("VPN"));
        assert!(!e.message.contains("http"));

        // Постоянная недоступность (404/410) → ModelLoad с понятной подсказкой.
        let e = ApiError::from_model_download(ModelDownloadErrorKind::PermanentUnavailable);
        assert_eq!(e.kind, ApiErrorKind::ModelLoad);
        assert!(e.message.contains("недоступна"));

        // Ошибка HTTP-статуса сервера и повреждённый файл → ModelLoad.
        assert_eq!(
            ApiError::from_model_download(ModelDownloadErrorKind::HttpStatus).kind,
            ApiErrorKind::ModelLoad
        );
        assert_eq!(
            ApiError::from_model_download(ModelDownloadErrorKind::Corrupted).kind,
            ApiErrorKind::ModelLoad
        );

        // Диск → DiskSpace с подсказкой про 2 ГБ.
        let e = ApiError::from_model_download(ModelDownloadErrorKind::DiskSpace);
        assert_eq!(e.kind, ApiErrorKind::DiskSpace);
        assert!(e.hint.as_deref().unwrap().contains("2 ГБ"));

        // Прочее → ModelLoad.
        assert_eq!(
            ApiError::from_model_download(ModelDownloadErrorKind::Other).kind,
            ApiErrorKind::ModelLoad
        );
    }

    #[test]
    fn test_from_message_microphone_substring_and_fallback() {
        // Строка без префикса, но со словом «микрофон» → AudioDevice.
        let e = ApiError::from_message("Микрофон не захватил речь");
        assert_eq!(e.kind, ApiErrorKind::AudioDevice);
        assert!(e.hint.is_some());

        // Произвольная строка → Internal без подсказки.
        let e = ApiError::from_message("что-то пошло не так");
        assert_eq!(e.kind, ApiErrorKind::Internal);
        assert!(e.hint.is_none());
        assert_eq!(e.message, "что-то пошло не так");
    }
}
