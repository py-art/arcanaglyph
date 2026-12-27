// crates/arcanaglyph-core/src/config.rs

use crate::error::ArcanaError;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Движок транскрибации.
///
/// Все варианты присутствуют всегда — это нужно, чтобы persisted JSON в SQLite
/// не ломался у пользователей, которые ранее выбирали Vosk/Whisper, при последующей
/// сборке без соответствующего cargo feature. Доступность движка в текущей сборке
/// проверяется через [`TranscriberType::is_compiled_in`].
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TranscriberType {
    /// Vosk — быстрый, потоковый, менее точный
    Vosk,
    /// Whisper — медленнее, значительно точнее
    Whisper,
    /// GigaAM v3 E2E CTC — точный для русского (ONNX, SberDevices), быстрый CTC-декод.
    GigaAm,
    /// GigaAM v3 E2E RNN-T — точнее CTC (WER ~8.4% vs ~9.2%), но тяжелее
    /// (encoder+decoder+joint, greedy-декод). Предыдущая дефолтная модель.
    #[serde(rename = "gigaam-rnnt")]
    GigaAmRnnt,
    /// GigaAM v4 E2E CTC — ru+en (ONNX, SberDevices), быстрый CTC-декод.
    #[serde(rename = "gigaam-v4-ctc")]
    GigaAmV4Ctc,
    /// GigaAM v4 E2E RNN-T — ru+en (ONNX, SberDevices), encoder+decoder+joint,
    /// greedy-декод. Дефолтная модель для новых установок.
    #[default]
    #[serde(rename = "gigaam-v4-rnnt")]
    GigaAmV4Rnnt,
    /// Qwen3-ASR — мультиязычный (ONNX, Alibaba)
    Qwen3Asr,
}

impl TranscriberType {
    /// Строковые id движков (UI / persistence) — единый источник для `as_str`
    /// и `from_id`, чтобы прямой и обратный маппинг не разъезжались.
    const VOSK_ID: &str = "vosk";
    const WHISPER_ID: &str = "whisper";
    const GIGAAM_ID: &str = "gigaam";
    const GIGAAM_RNNT_ID: &str = "gigaam-rnnt";
    const GIGAAM_V4_CTC_ID: &str = "gigaam-v4-ctc";
    const GIGAAM_V4_RNNT_ID: &str = "gigaam-v4-rnnt";
    const QWEN3ASR_ID: &str = "qwen3asr";

    /// Включён ли этот движок в текущую сборку через cargo feature.
    /// GigaAM считается включённым при ЛЮБОМ из двух ort-backend'ов (`gigaam` с
    /// download-binaries или `gigaam-system-ort` с load-dynamic) — различие в способе
    /// доставки libonnxruntime для UI не важно, важен только сам движок GigaAM.
    pub const fn is_compiled_in(&self) -> bool {
        match self {
            Self::Vosk => cfg!(feature = "vosk"),
            Self::Whisper => cfg!(feature = "whisper"),
            Self::GigaAm | Self::GigaAmRnnt | Self::GigaAmV4Ctc | Self::GigaAmV4Rnnt => {
                cfg!(feature = "gigaam") || cfg!(feature = "gigaam-system-ort")
            }
            Self::Qwen3Asr => cfg!(feature = "qwen3asr"),
        }
    }

    /// Список движков, скомпилированных в текущую сборку.
    /// Используется фронтендом для отрисовки disabled-пунктов в dropdown'е.
    /// Порядок — как в UI-реестре моделей: RNN-T v3 (дефолт) идёт перед CTC,
    /// а новые v4-варианты добавлены в конец, чтобы не менять порядок fallback'а.
    pub fn compiled_engines() -> Vec<TranscriberType> {
        [
            Self::Vosk,
            Self::Whisper,
            Self::GigaAmRnnt,
            Self::GigaAm,
            Self::Qwen3Asr,
            Self::GigaAmV4Rnnt,
            Self::GigaAmV4Ctc,
        ]
        .into_iter()
        .filter(Self::is_compiled_in)
        .collect()
    }

    /// Строковое представление для UI / persistence.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Vosk => Self::VOSK_ID,
            Self::Whisper => Self::WHISPER_ID,
            Self::GigaAm => Self::GIGAAM_ID,
            Self::GigaAmRnnt => Self::GIGAAM_RNNT_ID,
            Self::GigaAmV4Ctc => Self::GIGAAM_V4_CTC_ID,
            Self::GigaAmV4Rnnt => Self::GIGAAM_V4_RNNT_ID,
            Self::Qwen3Asr => Self::QWEN3ASR_ID,
        }
    }

    /// Парсинг строкового id (обратное к `as_str`) в тип. Неизвестное → None.
    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            Self::VOSK_ID => Some(Self::Vosk),
            Self::WHISPER_ID => Some(Self::Whisper),
            Self::GIGAAM_ID => Some(Self::GigaAm),
            Self::GIGAAM_RNNT_ID => Some(Self::GigaAmRnnt),
            Self::GIGAAM_V4_CTC_ID => Some(Self::GigaAmV4Ctc),
            Self::GIGAAM_V4_RNNT_ID => Some(Self::GigaAmV4Rnnt),
            Self::QWEN3ASR_ID => Some(Self::Qwen3Asr),
            _ => None,
        }
    }
}

/// Конфигурация ядра ArcanaGlyph
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreConfig {
    /// Движок транскрибации: vosk, whisper
    #[serde(default)]
    pub transcriber: TranscriberType,
    /// Путь к Vosk-модели (для transcriber = "vosk")
    pub model_path: PathBuf,
    /// Путь к Whisper-модели в формате ggml (для transcriber = "whisper")
    /// Доступные модели (скачать с HuggingFace ggerganov/whisper.cpp):
    ///   ggml-large-v3-turbo.bin  — лучший баланс скорости/качества (~1.5 ГБ)
    ///   ggml-large-v3.bin        — максимальное качество, медленнее (~3 ГБ)
    ///   ggml-medium.bin          — средний вариант (~1.5 ГБ)
    ///   ggml-small.bin           — быстрый, менее точный (~500 МБ)
    #[serde(default = "default_whisper_model_path")]
    pub whisper_model_path: PathBuf,
    /// Частота дискретизации аудио (Гц)
    pub sample_rate: u32,
    /// Таймаут тишины (секунды): если нет новых слов столько времени — запись автоматически останавливается
    pub max_record_secs: u64,
    /// Автоматически вставлять распознанный текст в активное окно
    pub auto_type: bool,
    /// Горячая клавиша для триггера (формат Tauri: "Super+Alt+Control+Space")
    pub hotkey: String,
    /// Горячая клавиша для паузы (формат Tauri, пустая строка = не задана)
    #[serde(default)]
    pub hotkey_pause: String,
    /// Режим отладки: выводить промежуточные результаты распознавания в терминал
    pub debug: bool,
    /// Путь к директории GigaAM-модели (для transcriber = "gigaam")
    /// Директория должна содержать v3_e2e_ctc.int8.onnx и v3_e2e_ctc_vocab.txt
    #[serde(default = "default_gigaam_model_path")]
    pub gigaam_model_path: PathBuf,
    /// Путь к директории GigaAM RNN-T (для transcriber = "gigaam-rnnt")
    /// Директория: v3_e2e_rnnt_{encoder,decoder,joint}.int8.onnx + v3_e2e_rnnt_vocab.txt
    #[serde(default = "default_gigaam_rnnt_model_path")]
    pub gigaam_rnnt_model_path: PathBuf,
    /// Путь к директории GigaAM v4 E2E CTC (для transcriber = "gigaam-v4-ctc")
    /// Директория: v4_ctc.int8.onnx + v4_ctc_e2e_vocab.txt
    #[serde(default = "default_gigaam_v4_ctc_model_path")]
    pub gigaam_v4_ctc_model_path: PathBuf,
    /// Путь к директории GigaAM v4 E2E RNN-T (для transcriber = "gigaam-v4-rnnt")
    /// Директория: v4_rnnt_encoder.int8.onnx + v4_rnnt_e2e_decoder.int8.onnx +
    /// v4_rnnt_e2e_joint.int8.onnx + v4_rnnt_e2e_vocab.txt
    #[serde(default = "default_gigaam_v4_rnnt_model_path")]
    pub gigaam_v4_rnnt_model_path: PathBuf,
    /// Путь к директории Qwen3-ASR (для transcriber = "qwen3asr")
    /// Директория: onnx_models/ (4 onnx файла + embed_tokens.bin) + tokenizer.json
    #[serde(default = "default_qwen3asr_model_path")]
    pub qwen3asr_model_path: PathBuf,
    /// Авто-стоп записи при тишине после речи
    #[serde(default = "default_true")]
    pub vad_enabled: bool,
    /// Секунды тишины после речи для авто-стопа (если vad_enabled)
    #[serde(default = "default_vad_silence_secs")]
    pub vad_silence_secs: u64,
    /// Удалять слова-паразиты из транскрибации (э, э-э, ээ, эм, мм)
    #[serde(default = "default_true")]
    pub remove_fillers: bool,
    /// Программное усиление микрофона (fallback для устройств без override).
    /// 1.0 = без усиления, 2.0 = +6 дБ, 5.0 = +14 дБ.
    /// Применяется к сэмплам с saturation (clip на ±32767). Работает на любой ОС.
    #[serde(default = "default_mic_gain")]
    pub mic_gain: f32,
    /// Per-device override для усиления микрофона.
    /// Ключ — имя устройства как возвращает `cpal::Device::name()` (например "default",
    /// "Anker SoundCore Headset Mono", "HDA Intel PCH ALC269VC Analog Mono").
    /// Значение — gain для этого устройства. Если устройства нет в map — берётся
    /// глобальный `mic_gain` (выше). Пользователь настраивает gain для текущего
    /// активного микрофона; смена мика в системе → подхватывается соответствующий gain.
    #[serde(default)]
    pub mic_gain_per_device: HashMap<String, f32>,
    /// Срок хранения записей в часах (0 = хранить вечно)
    #[serde(default = "default_retention_hours")]
    pub retention_hours: u64,
    /// Автозапуск при входе в систему
    #[serde(default)]
    pub autostart: bool,
    /// Запускать в свёрнутом виде (сразу в трей)
    #[serde(default)]
    pub start_minimized: bool,
    /// Модели для предзагрузки при старте (помимо основной)
    #[serde(default)]
    pub preload_models: Vec<TranscriberType>,
    /// Показывать плавающий виджет записи поверх всех окон
    #[serde(default = "default_true")]
    pub show_widget: bool,
    /// Логическая позиция виджета на экране: top-left/top-center/top-right,
    /// middle-left/middle-center/middle-right, bottom-left/bottom-center/bottom-right.
    /// Любое невалидное значение трактуется как `bottom-center`. На Wayland mutter
    /// может проигнорировать выбор — это ожидаемое поведение протокола.
    #[serde(default = "default_widget_position")]
    pub widget_position: String,
    /// Показывать иконку в системном трее
    #[serde(default = "default_true")]
    pub show_tray: bool,
    /// Базовый путь к директории моделей
    #[serde(default = "default_models_dir")]
    pub models_base_dir: PathBuf,
    /// Выбранный пользователем период фильтра на странице истории (секунды, 0 = все записи)
    #[serde(default = "default_history_filter_secs")]
    pub history_filter_secs: u64,
    /// Язык интерфейса: "ru" или "en" (пустая строка = авто по локали системы)
    #[serde(default)]
    pub language: String,
    /// Через сколько минут простоя выгружать неактивную модель из пула
    /// (0 = никогда). Активная модель никогда не выгружается. При следующем
    /// использовании выгруженная модель будет загружена заново (~2-5с для
    /// GigaAM, ~10с для Qwen3-ASR). Полезно для систем с малой RAM.
    #[serde(default)]
    pub model_unload_after_minutes: u64,
}

fn default_models_dir() -> PathBuf {
    CoreConfig::models_dir().unwrap_or_else(|| {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("models")
    })
}

/// Имена директорий/файлов моделей по умолчанию — единый источник, чтобы
/// `default_*_model_path()` и `CoreConfig::default()` не разъезжались.
const VOSK_MODEL_DIR: &str = "vosk-model-ru-0.42";
const WHISPER_MODEL_FILE: &str = "ggml-large-v3-turbo.bin";
const QWEN3ASR_MODEL_DIR: &str = "qwen3-asr-0.6b";
const GIGAAM_CTC_MODEL_DIR: &str = "gigaam-v3-e2e-ctc";
const GIGAAM_RNNT_MODEL_DIR: &str = "gigaam-v3-e2e-rnnt";
const GIGAAM_V4_CTC_MODEL_DIR: &str = "gigaam-v4-e2e-ctc";
const GIGAAM_V4_RNNT_MODEL_DIR: &str = "gigaam-v4-e2e-rnnt";

/// Путь к элементу модели в базовой директории моделей: единая точка сборки
/// для всех `default_*_model_path()`, чтобы база (с fallback) резолвилась одинаково.
fn default_model_path(segment: &str) -> PathBuf {
    default_models_dir().join(segment)
}

fn default_whisper_model_path() -> PathBuf {
    default_model_path(WHISPER_MODEL_FILE)
}

fn default_qwen3asr_model_path() -> PathBuf {
    default_model_path(QWEN3ASR_MODEL_DIR)
}

fn default_gigaam_model_path() -> PathBuf {
    default_model_path(GIGAAM_CTC_MODEL_DIR)
}

fn default_gigaam_rnnt_model_path() -> PathBuf {
    default_model_path(GIGAAM_RNNT_MODEL_DIR)
}

fn default_gigaam_v4_ctc_model_path() -> PathBuf {
    default_model_path(GIGAAM_V4_CTC_MODEL_DIR)
}

fn default_gigaam_v4_rnnt_model_path() -> PathBuf {
    default_model_path(GIGAAM_V4_RNNT_MODEL_DIR)
}

fn default_true() -> bool {
    true
}

fn default_vad_silence_secs() -> u64 {
    DEFAULT_VAD_SILENCE_SECS
}

/// Дефолт позиции виджета записи (используется и в serde-default, и в `Default`).
const DEFAULT_WIDGET_POSITION: &str = "bottom-center";
/// Дефолтная частота дискретизации аудио, Гц.
const DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Дефолтный максимум длительности одной записи, секунды.
const DEFAULT_MAX_RECORD_SECS: u64 = 20;
/// Дефолт VAD: авто-стоп после стольких секунд тишины (после обнаруженной речи).
const DEFAULT_VAD_SILENCE_SECS: u64 = 15;
/// Дефолт retention истории записей, часы (0 = хранить вечно).
const DEFAULT_RETENTION_HOURS: u64 = 24;
/// Дефолт окна дедупа записей в истории, секунды (86400 = сутки).
const DEFAULT_HISTORY_FILTER_SECS: u64 = 86_400;

fn default_retention_hours() -> u64 {
    DEFAULT_RETENTION_HOURS
}

fn default_history_filter_secs() -> u64 {
    DEFAULT_HISTORY_FILTER_SECS
}

fn default_mic_gain() -> f32 {
    1.0
}

fn default_widget_position() -> String {
    DEFAULT_WIDGET_POSITION.to_string()
}

/// Размеры окна виджета записи в логических пикселях. Единый источник: создание окна
/// (`app_setup::build_recording_widget`) и расчёт его позиции (`widget_position_xy`) —
/// значения ОБЯЗАНЫ совпадать, иначе позиция разъедется с реальным окном.
pub const WIDGET_WIDTH: f64 = 220.0;
/// Высота окна виджета записи, логические пиксели (парная к `WIDGET_WIDTH`,
/// общий комментарий выше).
pub const WIDGET_HEIGHT: f64 = 40.0;

/// Параметры расчёта позиции виджета записи на экране.
///
/// Все размеры — в логических пикселях (т.е. уже поделены на scale_factor).
pub struct WidgetPosition<'a> {
    /// Логическое имя позиции: `"top-left"`, `"middle-center"`, `"bottom-right"` и т.п.
    /// Любое невалидное значение → fallback на bottom-center.
    pub pos: &'a str,
    /// Ширина экрана, логические пиксели.
    pub screen_w: f64,
    /// Высота экрана, логические пиксели.
    pub screen_h: f64,
    /// Ширина окна виджета, логические пиксели.
    pub widget_w: f64,
    /// Высота окна виджета, логические пиксели.
    pub widget_h: f64,
}

/// Вычисляет (x, y) позиции виджета записи на экране по [`WidgetPosition`].
///
/// MARGIN/TOP_OFFSET/BOTTOM_OFFSET подобраны эмпирически: 24px от боковых краёв
/// (визуально не «впритык»), 48px от верха (учитывает GNOME top-bar), 60px от низа
/// (учитывает GNOME-Shell dock / taskbar).
pub fn widget_position_xy(request: WidgetPosition<'_>) -> (f64, f64) {
    const MARGIN: f64 = 24.0;
    const TOP_OFFSET: f64 = 48.0;
    const BOTTOM_OFFSET: f64 = 60.0;
    let WidgetPosition {
        pos,
        screen_w,
        screen_h,
        widget_w,
        widget_h,
    } = request;
    let x_left = MARGIN;
    let x_center = (screen_w - widget_w) / 2.0;
    let x_right = screen_w - widget_w - MARGIN;
    let y_top = TOP_OFFSET;
    let y_mid = (screen_h - widget_h) / 2.0;
    let y_bot = screen_h - widget_h - BOTTOM_OFFSET;
    match pos {
        "top-left" => (x_left, y_top),
        "top-center" => (x_center, y_top),
        "top-right" => (x_right, y_top),
        "middle-left" => (x_left, y_mid),
        "middle-center" => (x_center, y_mid),
        "middle-right" => (x_right, y_mid),
        "bottom-left" => (x_left, y_bot),
        "bottom-right" => (x_right, y_bot),
        _ => (x_center, y_bot),
    }
}

impl Default for CoreConfig {
    fn default() -> Self {
        let models = default_models_dir();
        let model_path = models.join(VOSK_MODEL_DIR);
        let whisper_model_path = models.join(WHISPER_MODEL_FILE);
        let qwen3asr_model_path = models.join(QWEN3ASR_MODEL_DIR);
        let gigaam_model_path = models.join(GIGAAM_CTC_MODEL_DIR);
        let gigaam_rnnt_model_path = models.join(GIGAAM_RNNT_MODEL_DIR);
        let gigaam_v4_ctc_model_path = models.join(GIGAAM_V4_CTC_MODEL_DIR);
        let gigaam_v4_rnnt_model_path = models.join(GIGAAM_V4_RNNT_MODEL_DIR);

        Self {
            transcriber: TranscriberType::GigaAmV4Rnnt,
            model_path,
            whisper_model_path,
            gigaam_model_path,
            gigaam_rnnt_model_path,
            gigaam_v4_ctc_model_path,
            gigaam_v4_rnnt_model_path,
            qwen3asr_model_path,
            sample_rate: DEFAULT_SAMPLE_RATE,
            max_record_secs: DEFAULT_MAX_RECORD_SECS,
            auto_type: true,
            hotkey: "Control+`".to_string(),
            hotkey_pause: "Control+Shift+`".to_string(),
            debug: false,
            vad_enabled: true,
            vad_silence_secs: DEFAULT_VAD_SILENCE_SECS,
            remove_fillers: true,
            mic_gain: 1.0,
            mic_gain_per_device: HashMap::new(),
            retention_hours: DEFAULT_RETENTION_HOURS,
            autostart: false,
            start_minimized: false,
            preload_models: vec![],
            show_widget: true,
            widget_position: DEFAULT_WIDGET_POSITION.to_string(),
            show_tray: true,
            models_base_dir: models,
            history_filter_secs: DEFAULT_HISTORY_FILTER_SECS,
            language: String::new(),
            model_unload_after_minutes: 0,
        }
    }
}

impl CoreConfig {
    /// Возвращает effective mic_gain для конкретного устройства.
    /// Если в `mic_gain_per_device` есть override для `device_name` — он используется,
    /// иначе возвращается глобальный `mic_gain`. Это позволяет настроить разное
    /// усиление для встроенного мика и подключаемых наушников.
    pub fn effective_gain(&self, device_name: &str) -> f32 {
        self.mic_gain_per_device
            .get(device_name)
            .copied()
            .unwrap_or(self.mic_gain)
    }

    /// Дефолтный конфиг для новых пользователей: движок GigaAM v4 RNN-T —
    /// точнее и поддерживает русский и английский (WER ~5.99% против ~9.51% у v3).
    /// При первом запуске модель (encoder/decoder/joint + словарь) скачивается
    /// автоматически. Имя функции оставлено для совместимости с прежними вызовами.
    pub fn default_gigaam_v4_rnnt() -> Self {
        Self {
            transcriber: TranscriberType::GigaAmV4Rnnt,
            ..Self::default()
        }
    }

    /// База `ProjectDirs` для всех путей приложения (`com.arcanaglyph.ArcanaGlyph`).
    /// `None`, если HOME/XDG-переменные недоступны. Единая точка — чтобы тройка
    /// идентификаторов не дублировалась и не рассинхронизировалась между путями.
    fn project_dirs() -> Option<ProjectDirs> {
        ProjectDirs::from("com", "arcanaglyph", "ArcanaGlyph")
    }

    /// Базовый каталог `ProjectDirs` → путь внутри него. Единая сборка для всех
    /// путей приложения: база (`config`/`cache`/`data`) и сегмент задаются здесь,
    /// а не повторяются в каждом `pub fn`.
    fn project_path(base: fn(&ProjectDirs) -> &Path, segment: &str) -> Option<PathBuf> {
        Self::project_dirs().map(|dirs| base(&dirs).join(segment))
    }

    /// Путь к конфигурационному файлу (legacy): ~/.config/arcanaglyph/config.toml
    pub fn config_path() -> Option<PathBuf> {
        Self::project_path(ProjectDirs::config_dir, "config.toml")
    }

    /// Путь к базе данных истории: ~/.config/arcanaglyph/history.db
    pub fn history_db_path() -> Option<PathBuf> {
        Self::project_path(ProjectDirs::config_dir, "history.db")
    }

    /// Директория кэша аудио: ~/.cache/arcanaglyph/audio/
    pub fn audio_cache_dir() -> Option<PathBuf> {
        Self::project_path(ProjectDirs::cache_dir, "audio")
    }

    /// Директория моделей: ~/.local/share/arcanaglyph/models/
    pub fn models_dir() -> Option<PathBuf> {
        Self::project_path(ProjectDirs::data_dir, "models")
    }

    /// Директория скриптов: ~/.config/arcanaglyph/scripts/
    pub fn scripts_dir() -> Option<PathBuf> {
        Self::project_path(ProjectDirs::config_dir, "scripts")
    }

    /// Путь к Unix-сокету IPC-триггера (Linux): ~/.config/arcanaglyph/trigger.sock
    /// Короткоживущий `arcanaglyph --trigger`, запущенный нативным GNOME-хоткеем,
    /// шлёт в него датаграмму и будит основной процесс. Заменяет прежний
    /// UDP :9002 + bash-скрипты ag-trigger/ag-pause с зависимостью от `nc`.
    #[cfg(target_os = "linux")]
    pub fn trigger_socket_path() -> Option<PathBuf> {
        Self::project_path(ProjectDirs::config_dir, "trigger.sock")
    }

    /// Директория логов: на Linux `~/.cache/arcanaglyph/logs/`, на Windows
    /// `%LOCALAPPDATA%\arcanaglyph\ArcanaGlyph\cache\logs\`. Критично для Windows:
    /// там приложение собрано с `windows_subsystem = "windows"` (нет консоли),
    /// поэтому stdout-логи теряются — единственный способ получить диагностику
    /// от пользователя без dev-окружения — писать их в файл.
    pub fn logs_dir() -> Option<PathBuf> {
        Self::project_path(ProjectDirs::cache_dir, "logs")
    }

    /// Имя файла модели для произвольного типа транскрайбера. Единый источник
    /// маппинга `TranscriberType → имя модели`: раньше этот `match` дублировался
    /// в `engine/mod.rs` (preload_model / update_config / build_pooled_transcriber).
    pub fn model_name_for(&self, t_type: &TranscriberType) -> String {
        let path = match t_type {
            TranscriberType::Vosk => &self.model_path,
            TranscriberType::Whisper => &self.whisper_model_path,
            TranscriberType::GigaAm => &self.gigaam_model_path,
            TranscriberType::GigaAmRnnt => &self.gigaam_rnnt_model_path,
            TranscriberType::GigaAmV4Ctc => &self.gigaam_v4_ctc_model_path,
            TranscriberType::GigaAmV4Rnnt => &self.gigaam_v4_rnnt_model_path,
            TranscriberType::Qwen3Asr => &self.qwen3asr_model_path,
        };
        path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            // fallback на строковый id движка — единый источник TranscriberType::as_str()
            .unwrap_or_else(|| t_type.as_str().to_string())
    }

    /// Название текущей модели (для записи в историю)
    pub fn transcriber_model_name(&self) -> String {
        self.model_name_for(&self.transcriber)
    }

    /// Тип транскрайбера как строка (единый источник — `TranscriberType::as_str()`).
    pub fn transcriber_type_str(&self) -> String {
        self.transcriber.as_str().to_string()
    }

    /// Загружает конфигурацию из SQLite БД. При первом запуске импортирует из config.toml если есть.
    pub fn load() -> Result<Self, ArcanaError> {
        let db_path =
            Self::history_db_path().ok_or_else(|| ArcanaError::Config("Не удалось определить путь к БД".into()))?;
        let audio_cache =
            Self::audio_cache_dir().ok_or_else(|| ArcanaError::Config("Не удалось определить путь к кэшу".into()))?;

        // Открываем БД (применяет миграции, создаёт таблицу settings)
        let db = crate::history::HistoryDB::new(&db_path, audio_cache)?;

        // Пробуем загрузить из SQLite
        if let Some(json_str) = db.get_setting("core_config") {
            let config: CoreConfig = serde_json::from_str(&json_str)
                .map_err(|e| ArcanaError::Config(format!("Ошибка парсинга конфига из БД: {}", e)))?;
            // DEBUG, а не INFO: load() вызывается на каждом тике фоновых задач
            // (LRU-sweeper раз в минуту) — на INFO это спамит лог в простое.
            tracing::debug!("Конфигурация загружена из БД");
            return Ok(config);
        }

        // Нет настроек в БД — пробуем импортировать из config.toml
        let config = Self::import_legacy_toml()?.unwrap_or_else(Self::default_gigaam_v4_rnnt);

        // Сохраняем в БД
        config.save()?;
        tracing::info!("Конфигурация сохранена в БД");

        Ok(config)
    }

    /// Импортирует конфиг из legacy config.toml, если файл существует, и удаляет его после импорта.
    ///
    /// Возвращает `None`, если путь к конфигу не определился или файла нет.
    fn import_legacy_toml() -> Result<Option<Self>, ArcanaError> {
        let Some(config_path) = Self::config_path() else {
            return Ok(None);
        };
        if !config_path.exists() {
            return Ok(None);
        }

        let content = std::fs::read_to_string(&config_path)
            .map_err(|e| ArcanaError::Config(format!("Не удалось прочитать {}: {}", config_path.display(), e)))?;
        let config: CoreConfig =
            toml::from_str(&content).map_err(|e| ArcanaError::Config(format!("Ошибка парсинга config.toml: {}", e)))?;

        tracing::info!("Импорт настроек из config.toml");
        if let Err(e) = std::fs::remove_file(&config_path) {
            tracing::warn!("Не удалось удалить {} после импорта: {}", config_path.display(), e);
        } else {
            tracing::info!("config.toml удалён после импорта в БД");
        }

        Ok(Some(config))
    }

    /// Сохраняет конфигурацию в SQLite БД
    pub fn save(&self) -> Result<(), ArcanaError> {
        let db_path =
            Self::history_db_path().ok_or_else(|| ArcanaError::Config("Не удалось определить путь к БД".into()))?;
        let audio_cache =
            Self::audio_cache_dir().ok_or_else(|| ArcanaError::Config("Не удалось определить путь к кэшу".into()))?;

        let db = crate::history::HistoryDB::new(&db_path, audio_cache)?;
        let json_str = serde_json::to_string(self)
            .map_err(|e| ArcanaError::Config(format!("Ошибка сериализации конфига: {}", e)))?;
        db.set_setting("core_config", &json_str)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_default_config_has_valid_values() {
        let config = CoreConfig::default();
        assert_eq!(config.transcriber, TranscriberType::GigaAmV4Rnnt);
        assert_eq!(config.sample_rate, 48000);
        assert_eq!(config.max_record_secs, 20);
        assert!(config.auto_type);
        assert!(!config.debug);
        assert_eq!(config.hotkey, "Control+`");
        assert!(config.model_path.ends_with("models/vosk-model-ru-0.42"));
        assert!(config.whisper_model_path.ends_with("models/ggml-large-v3-turbo.bin"));
        assert!(config.gigaam_model_path.ends_with("models/gigaam-v3-e2e-ctc"));
        assert!(config.gigaam_rnnt_model_path.ends_with("models/gigaam-v3-e2e-rnnt"));
        assert!(config.gigaam_v4_ctc_model_path.ends_with("models/gigaam-v4-e2e-ctc"));
        assert!(config.gigaam_v4_rnnt_model_path.ends_with("models/gigaam-v4-e2e-rnnt"));
    }

    #[test]
    fn test_default_model_is_gigaam_v4_rnnt() {
        // Дефолтный движок новых пользователей — GigaAM v4 RNN-T.
        let config = CoreConfig::default_gigaam_v4_rnnt();
        assert_eq!(config.transcriber, TranscriberType::GigaAmV4Rnnt);
        assert_eq!(config.transcriber.as_str(), "gigaam-v4-rnnt");
    }

    #[test]
    fn test_transcriber_type_from_id_roundtrips_with_as_str() {
        for t in [
            TranscriberType::Vosk,
            TranscriberType::Whisper,
            TranscriberType::GigaAm,
            TranscriberType::GigaAmRnnt,
            TranscriberType::GigaAmV4Ctc,
            TranscriberType::GigaAmV4Rnnt,
            TranscriberType::Qwen3Asr,
        ] {
            assert_eq!(
                TranscriberType::from_id(t.as_str()),
                Some(t.clone()),
                "round-trip {:?}",
                t
            );
        }
        assert_eq!(TranscriberType::from_id("unknown"), None);
        assert_eq!(TranscriberType::from_id(""), None);
    }

    #[test]
    fn test_model_name_for_maps_each_type_to_its_path_basename() {
        let config = CoreConfig {
            model_path: PathBuf::from("/models/vosk-model-ru-0.42"),
            whisper_model_path: PathBuf::from("/models/ggml-large-v3-turbo.bin"),
            gigaam_model_path: PathBuf::from("/models/gigaam-v3-e2e-ctc"),
            gigaam_rnnt_model_path: PathBuf::from("/models/gigaam-v3-e2e-rnnt"),
            gigaam_v4_ctc_model_path: PathBuf::from("/models/gigaam-v4-e2e-ctc"),
            gigaam_v4_rnnt_model_path: PathBuf::from("/models/gigaam-v4-e2e-rnnt"),
            qwen3asr_model_path: PathBuf::from("/models/qwen3-asr"),
            ..CoreConfig::default()
        };
        assert_eq!(config.model_name_for(&TranscriberType::Vosk), "vosk-model-ru-0.42");
        assert_eq!(
            config.model_name_for(&TranscriberType::Whisper),
            "ggml-large-v3-turbo.bin"
        );
        assert_eq!(config.model_name_for(&TranscriberType::GigaAm), "gigaam-v3-e2e-ctc");
        assert_eq!(
            config.model_name_for(&TranscriberType::GigaAmRnnt),
            "gigaam-v3-e2e-rnnt"
        );
        assert_eq!(
            config.model_name_for(&TranscriberType::GigaAmV4Ctc),
            "gigaam-v4-e2e-ctc"
        );
        assert_eq!(
            config.model_name_for(&TranscriberType::GigaAmV4Rnnt),
            "gigaam-v4-e2e-rnnt"
        );
        assert_eq!(config.model_name_for(&TranscriberType::Qwen3Asr), "qwen3-asr");
        // transcriber_model_name делегирует в model_name_for по активному типу.
        let active = CoreConfig {
            transcriber: TranscriberType::GigaAm,
            gigaam_model_path: PathBuf::from("/models/gigaam-v3-e2e-ctc"),
            ..CoreConfig::default()
        };
        assert_eq!(active.transcriber_model_name(), "gigaam-v3-e2e-ctc");
    }

    #[test]
    fn test_serialize_deserialize_roundtrip() {
        let config = CoreConfig::default();
        let toml_str = toml::to_string_pretty(&config).expect("Сериализация не должна падать");
        let restored: CoreConfig = toml::from_str(&toml_str).expect("Десериализация не должна падать");

        assert_eq!(config.sample_rate, restored.sample_rate);
        assert_eq!(config.max_record_secs, restored.max_record_secs);
        assert_eq!(config.auto_type, restored.auto_type);
        assert_eq!(config.hotkey, restored.hotkey);
    }

    #[test]
    fn test_deserialize_partial_config() {
        // Проверяем, что частичный TOML (без всех полей) даёт ошибку
        let partial_toml = r#"
sample_rate = 16000
auto_type = false
"#;
        let result: Result<CoreConfig, _> = toml::from_str(partial_toml);
        // Должна быть ошибка, т.к. не все поля указаны
        assert!(result.is_err());
    }

    #[test]
    fn test_save_and_load_to_temp_file() {
        let dir = std::env::temp_dir().join("arcanaglyph_test_config");
        let _ = std::fs::create_dir_all(&dir);
        let file_path = dir.join("test_config.toml");

        let config = CoreConfig {
            transcriber: TranscriberType::Vosk,
            model_path: PathBuf::from("/tmp/test-model"),
            whisper_model_path: PathBuf::from("/tmp/test-whisper-model"),
            gigaam_model_path: PathBuf::from("/tmp/test-gigaam-model"),
            gigaam_rnnt_model_path: PathBuf::from("/tmp/test-gigaam-rnnt-model"),
            gigaam_v4_ctc_model_path: PathBuf::from("/tmp/test-gigaam-v4-ctc-model"),
            gigaam_v4_rnnt_model_path: PathBuf::from("/tmp/test-gigaam-v4-rnnt-model"),
            qwen3asr_model_path: PathBuf::from("/tmp/test-qwen3asr-model"),
            sample_rate: 16000,
            max_record_secs: 30,
            auto_type: false,
            hotkey: "Ctrl+Shift+R".to_string(),
            hotkey_pause: String::new(),
            debug: false,
            vad_enabled: true,
            vad_silence_secs: DEFAULT_VAD_SILENCE_SECS,
            remove_fillers: true,
            mic_gain: 1.0,
            mic_gain_per_device: HashMap::new(),
            retention_hours: DEFAULT_RETENTION_HOURS,
            autostart: false,
            start_minimized: false,
            preload_models: vec![],
            show_widget: true,
            widget_position: "bottom-center".to_string(),
            show_tray: true,
            models_base_dir: PathBuf::from("/tmp/test-models"),
            history_filter_secs: DEFAULT_HISTORY_FILTER_SECS,
            language: String::new(),
            model_unload_after_minutes: 0,
        };

        let content = toml::to_string_pretty(&config).unwrap();
        let mut file = std::fs::File::create(&file_path).unwrap();
        file.write_all(content.as_bytes()).unwrap();

        let loaded_content = std::fs::read_to_string(&file_path).unwrap();
        let loaded: CoreConfig = toml::from_str(&loaded_content).unwrap();

        assert_eq!(loaded.sample_rate, 16000);
        assert_eq!(loaded.max_record_secs, 30);
        assert!(!loaded.auto_type);
        assert_eq!(loaded.hotkey, "Ctrl+Shift+R");
        assert_eq!(loaded.model_path, PathBuf::from("/tmp/test-model"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_config_path_returns_some() {
        // На большинстве систем config_path должен вернуть Some
        let path = CoreConfig::config_path();
        assert!(path.is_some());
        let path = path.unwrap();
        assert!(path.ends_with("config.toml"));
    }

    #[test]
    fn test_logs_dir_ends_with_logs() {
        // logs_dir должен вернуть Some на системах с доступным HOME/XDG и
        // оканчиваться на `logs` (под ним лежит arcanaglyph.log с ротацией).
        let dir = CoreConfig::logs_dir();
        assert!(dir.is_some());
        assert!(dir.unwrap().ends_with("logs"));
    }

    #[test]
    fn test_scripts_dir_ends_with_scripts() {
        // scripts_dir лежит под config_dir (~/.config/arcanaglyph/scripts).
        let dir = CoreConfig::scripts_dir();
        assert!(dir.is_some());
        let dir = dir.unwrap();
        assert!(dir.ends_with("scripts"));
        assert!(dir.parent().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_trigger_socket_path_ends_with_sock() {
        // Unix-сокет IPC-триггера — ~/.config/arcanaglyph/trigger.sock (только Linux).
        let path = CoreConfig::trigger_socket_path();
        assert!(path.is_some());
        assert!(path.unwrap().ends_with("trigger.sock"));
    }

    #[test]
    fn test_transcriber_as_str() {
        assert_eq!(TranscriberType::Vosk.as_str(), "vosk");
        assert_eq!(TranscriberType::Whisper.as_str(), "whisper");
        assert_eq!(TranscriberType::GigaAm.as_str(), "gigaam");
        assert_eq!(TranscriberType::GigaAmRnnt.as_str(), "gigaam-rnnt");
        assert_eq!(TranscriberType::GigaAmV4Ctc.as_str(), "gigaam-v4-ctc");
        assert_eq!(TranscriberType::GigaAmV4Rnnt.as_str(), "gigaam-v4-rnnt");
        assert_eq!(TranscriberType::Qwen3Asr.as_str(), "qwen3asr");
    }

    #[test]
    fn test_transcriber_serde_roundtrip_for_v4_ids() {
        // Persisted JSON в SQLite использует serde-имена: v4-варианты обязаны
        // сериализоваться в те же строковые id, что as_str/from_id.
        for (t, id) in [
            (TranscriberType::GigaAmV4Ctc, "gigaam-v4-ctc"),
            (TranscriberType::GigaAmV4Rnnt, "gigaam-v4-rnnt"),
        ] {
            let json = serde_json::to_string(&t).expect("сериализация типа");
            assert_eq!(json, format!("\"{id}\""));
            let back: TranscriberType = serde_json::from_str(&json).expect("десериализация типа");
            assert_eq!(back, t);
        }
    }

    #[test]
    fn test_gigaam_compiled_in_default() {
        // GigaAm включён во всех наших сборках (default feature `gigaam`).
        assert!(TranscriberType::GigaAm.is_compiled_in());
        assert!(TranscriberType::GigaAmRnnt.is_compiled_in());
        assert!(TranscriberType::GigaAmV4Ctc.is_compiled_in());
        assert!(TranscriberType::GigaAmV4Rnnt.is_compiled_in());
        let compiled = TranscriberType::compiled_engines();
        assert!(compiled.contains(&TranscriberType::GigaAm));
        assert!(compiled.contains(&TranscriberType::GigaAmRnnt));
        assert!(compiled.contains(&TranscriberType::GigaAmV4Ctc));
        assert!(compiled.contains(&TranscriberType::GigaAmV4Rnnt));
        // Дефолтный движок — GigaAM v4 RNN-T.
        assert_eq!(TranscriberType::default(), TranscriberType::GigaAmV4Rnnt);
        // Порядок compiled_engines оставлен прежним: v4-варианты в конце списка.
        let pos = |t: &TranscriberType| compiled.iter().position(|x| x == t).expect("движок в списке");
        assert!(pos(&TranscriberType::GigaAmV4Rnnt) > pos(&TranscriberType::GigaAmRnnt));
        assert!(pos(&TranscriberType::GigaAmV4Ctc) > pos(&TranscriberType::GigaAm));
    }

    #[test]
    fn test_deserialize_old_config_without_v4_fields_uses_defaults() {
        // Старый persisted-конфиг (TOML/SQLite JSON) без новых полей v4 должен
        // десериализоваться: serde(default) подставляет дефолтные каталоги моделей.
        let config = CoreConfig::default();
        let full = serde_json::to_string(&config).expect("сериализация");
        let mut value: serde_json::Value = serde_json::from_str(&full).expect("json");
        let obj = value.as_object_mut().expect("объект");
        assert!(obj.remove("gigaam_v4_ctc_model_path").is_some());
        assert!(obj.remove("gigaam_v4_rnnt_model_path").is_some());
        let old_json = serde_json::to_string(&value).expect("json без v4");
        let restored: CoreConfig = serde_json::from_str(&old_json).expect("десериализация старого конфига");
        assert!(restored.gigaam_v4_ctc_model_path.ends_with("models/gigaam-v4-e2e-ctc"));
        assert!(
            restored
                .gigaam_v4_rnnt_model_path
                .ends_with("models/gigaam-v4-e2e-rnnt")
        );
        assert_eq!(restored.transcriber, config.transcriber);
    }

    #[test]
    fn test_effective_gain_override_and_fallback() {
        let mut config = CoreConfig {
            mic_gain: 1.5,
            ..Default::default()
        };
        config.mic_gain_per_device.insert("Anker SoundCore".to_string(), 2.0);
        // Для устройства с override — берётся per-device значение.
        assert_eq!(config.effective_gain("Anker SoundCore"), 2.0);
        // Для остальных — глобальный mic_gain.
        assert_eq!(config.effective_gain("Встроенный микрофон"), 1.5);
    }

    #[test]
    fn test_transcriber_model_name_and_type_str() {
        let config = CoreConfig {
            transcriber: TranscriberType::Vosk,
            model_path: PathBuf::from("/opt/models/vosk-model-ru-0.42"),
            ..Default::default()
        };
        // Имя модели — последний компонент пути активного движка.
        assert_eq!(config.transcriber_model_name(), "vosk-model-ru-0.42");
        assert_eq!(config.transcriber_type_str(), "vosk");
    }

    #[test]
    fn test_widget_position_xy_corners_and_center() {
        // Экран 1000×800, виджет 100×40. MARGIN=24, TOP=48, BOTTOM=60.
        let (sw, sh, ww, wh) = (1000.0, 800.0, 100.0, 40.0);
        // Позиция виджета при фиксированной геометрии экрана и виджета.
        let at = |pos: &str| {
            widget_position_xy(WidgetPosition {
                pos,
                screen_w: sw,
                screen_h: sh,
                widget_w: ww,
                widget_h: wh,
            })
        };
        let x_left = 24.0;
        let x_center = (sw - ww) / 2.0; // 450
        let x_right = sw - ww - 24.0; // 876
        let y_top = 48.0;
        let y_mid = (sh - wh) / 2.0; // 380
        let y_bot = sh - wh - 60.0; // 700

        assert_eq!(at("top-left"), (x_left, y_top));
        assert_eq!(at("top-center"), (x_center, y_top));
        assert_eq!(at("top-right"), (x_right, y_top));
        assert_eq!(at("middle-left"), (x_left, y_mid));
        assert_eq!(at("middle-center"), (x_center, y_mid));
        assert_eq!(at("middle-right"), (x_right, y_mid));
        assert_eq!(at("bottom-left"), (x_left, y_bot));
        assert_eq!(at("bottom-right"), (x_right, y_bot));
        // bottom-center — явный валидный кейс.
        assert_eq!(at("bottom-center"), (x_center, y_bot));
    }

    #[test]
    fn test_widget_position_xy_invalid_falls_back_to_bottom_center() {
        // Любое невалидное имя позиции → bottom-center (дефолт CoreConfig).
        let (sw, sh, ww, wh) = (1920.0, 1080.0, 200.0, 60.0);
        let at = |pos: &str| {
            widget_position_xy(WidgetPosition {
                pos,
                screen_w: sw,
                screen_h: sh,
                widget_w: ww,
                widget_h: wh,
            })
        };
        let expected = ((sw - ww) / 2.0, sh - wh - 60.0);
        assert_eq!(at(""), expected);
        assert_eq!(at("garbage"), expected);
        assert_eq!(at("CENTER"), expected);
    }
}
