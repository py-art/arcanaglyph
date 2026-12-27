// crates/arcanaglyph-core/src/engine/mod.rs

mod lru;
mod record_session;
mod trigger;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::Instant;
use tokio::runtime::Handle;
use tokio::sync::broadcast;
use tracing::info;

use crate::audio::AudioCommand;
use crate::config::{CoreConfig, TranscriberType};
use crate::error::ArcanaError;
use crate::history::HistoryDB;
// Конкретные транскрайберы (Vosk/Whisper/GigaAm/Qwen3Asr) больше не импортируются
// здесь напрямую — их конструирует единая фабрика `transcriber::build_transcriber`.
use crate::transcriber::Transcriber;

// `EngineEvent` переехал в нейтральный модуль `crate::event` (разрыв цикла
// `audio ↔ engine`). Реэкспортируем здесь, чтобы `crate::engine::EngineEvent` и
// `super::EngineEvent` в подмодулях (record_session) продолжали работать.
pub use crate::event::EngineEvent;

/// Ёмкость broadcast-канала событий движка.
const EVENT_CHANNEL_CAPACITY: usize = 32;

/// Best-effort отправка события в broadcast-канал движка. `Err` означает только
/// отсутствие получателей (event loop ещё не подписан или уже завершился) — это
/// штатная ситуация, а не ошибка, поэтому не пробрасываем и пишем в DEBUG.
pub(super) fn send_event(tx: &broadcast::Sender<EngineEvent>, event: EngineEvent) {
    if tx.send(event).is_err() {
        tracing::debug!("Событие движка отброшено: нет подписчиков");
    }
}

/// Основной движок ArcanaGlyph: управляет записью, распознаванием и рассылкой событий
pub struct ArcanaEngine {
    config: std::sync::RwLock<CoreConfig>,
    /// Пул загруженных транскрайберов (ключ — имя модели)
    transcribers: Arc<std::sync::RwLock<HashMap<String, Arc<dyn Transcriber>>>>,
    /// Имя активной модели (ключ в transcribers)
    active_model: Arc<std::sync::RwLock<String>>,
    /// Когда модель использовалась в последний раз — для LRU-выгрузки sweeper'ом.
    /// Ключи синхронизированы с `transcribers`: запись добавляется при `preload`
    /// или первом `trigger`, удаляется одновременно с моделью из пула.
    last_used: Arc<std::sync::RwLock<HashMap<String, Instant>>>,
    config_changed: AtomicBool,
    is_busy: Arc<tokio::sync::Mutex<bool>>,
    is_paused: Arc<tokio::sync::Mutex<bool>>,
    current_cmd_tx: Arc<tokio::sync::Mutex<Option<std_mpsc::Sender<AudioCommand>>>>,
    event_tx: broadcast::Sender<EngineEvent>,
    audio_level: Arc<AtomicU32>,
    rt_handle: Handle,
    /// Флаг видимости окна: true — окно видимо, false — свёрнуто в трей
    window_visible: Arc<AtomicBool>,
    /// Флаг фокуса главного окна: true — окно в фокусе (активное окно ввода)
    window_focused: Arc<AtomicBool>,
    /// База данных истории транскрибаций
    history_db: Arc<HistoryDB>,
}

impl ArcanaEngine {
    /// Создаёт новый экземпляр движка: загружает модель, инициализирует каналы.
    /// Должен вызываться из контекста Tokio runtime (сохраняет Handle для spawn).
    /// `window_visible` и `window_focused` — разделяемые флаги главного окна,
    /// по которым принимается решение о вставке и запросе фокуса.
    pub fn new(
        config: CoreConfig,
        window_visible: Arc<AtomicBool>,
        window_focused: Arc<AtomicBool>,
    ) -> Result<Self, ArcanaError> {
        // ort инициализируется лениво в `build_pooled_transcriber` под плечом ONNX-движка —
        // чтобы не дёргать AVX-инструкции, если активный движок не GigaAM/Qwen3-ASR.
        // Загружаем основную модель
        let (model_name, transcriber) = Self::build_pooled_transcriber(&config, &config.transcriber)?;

        let mut transcribers = HashMap::new();
        transcribers.insert(model_name.clone(), transcriber);

        // Инициализация БД истории
        let db_path = CoreConfig::history_db_path()
            .ok_or_else(|| ArcanaError::Database("Не удалось определить путь к БД истории".into()))?;
        let audio_cache = CoreConfig::audio_cache_dir()
            .ok_or_else(|| ArcanaError::Database("Не удалось определить путь к кэшу аудио".into()))?;
        let history_db = Arc::new(HistoryDB::new(&db_path, audio_cache)?);

        let (event_tx, _) = broadcast::channel::<EngineEvent>(EVENT_CHANNEL_CAPACITY);

        let rt_handle = Handle::try_current().map_err(|_| {
            ArcanaError::Internal("ArcanaEngine::new() должен вызываться из контекста Tokio runtime".into())
        })?;

        // Стартовое значение last_used для основной (активной) модели — сейчас.
        // Sweeper никогда не выгружает активную, но запись нужна чтобы при смене
        // активной модели (через update_config) у предыдущей был корректный idle.
        let mut last_used = HashMap::new();
        last_used.insert(model_name.clone(), Instant::now());

        let engine = Self {
            config: std::sync::RwLock::new(config),
            transcribers: Arc::new(std::sync::RwLock::new(transcribers)),
            active_model: Arc::new(std::sync::RwLock::new(model_name)),
            last_used: Arc::new(std::sync::RwLock::new(last_used)),
            config_changed: AtomicBool::new(false),
            is_busy: Arc::new(tokio::sync::Mutex::new(false)),
            is_paused: Arc::new(tokio::sync::Mutex::new(false)),
            current_cmd_tx: Arc::new(tokio::sync::Mutex::new(None)),
            event_tx,
            audio_level: Arc::new(AtomicU32::new(0)),
            rt_handle,
            window_visible,
            window_focused,
            history_db,
        };

        // Фоновый sweeper: раз в минуту проверяем неактивные модели и выгружаем
        // из пула те, что простаивали дольше `config.model_unload_after_minutes`.
        // Отключается на 0 — настройка читается каждый тик (hot-reload).
        engine.spawn_lru_sweeper();

        Ok(engine)
    }

    /// Подавляет verbose-логи ONNX Runtime до создания первой сессии.
    /// Вызывается лениво — только когда реально создаётся ONNX-транскрайбер.
    /// Не активна для `gigaam-system-ort`: там `Environment::current()` до создания
    /// сессии может зависнуть в load-dynamic пути (см. transcriber инициализацию).
    #[cfg(any(feature = "gigaam", feature = "qwen3asr"))]
    fn init_ort_logging() {
        if let Ok(env) = ort::environment::Environment::current() {
            env.set_log_level(ort::logging::LogLevel::Warning);
        }
    }

    /// Создаёт транскрайбер по типу, возвращает (model_name, Arc<dyn Transcriber>).
    /// Конструирование делегировано единой фабрике `transcriber::build_transcriber`;
    /// здесь добавляется только инициализация ORT-логирования (зависит от линковки).
    fn build_pooled_transcriber(
        config: &CoreConfig,
        t_type: &TranscriberType,
    ) -> Result<(String, Arc<dyn Transcriber>), ArcanaError> {
        // init_ort_logging() ВРЕМЕННО только для feature `gigaam` (статически
        // линкованный ORT). Для `gigaam-system-ort` (load-dynamic) вызов
        // Environment::current() до dlopen сессии может зависнуть — пропускаем.
        #[cfg(feature = "gigaam")]
        if matches!(
            t_type,
            TranscriberType::GigaAm
                | TranscriberType::GigaAmRnnt
                | TranscriberType::GigaAmV4Ctc
                | TranscriberType::GigaAmV4Rnnt
        ) {
            Self::init_ort_logging();
        }
        #[cfg(feature = "qwen3asr")]
        if matches!(t_type, TranscriberType::Qwen3Asr) {
            Self::init_ort_logging();
        }
        let t = crate::transcriber::build_transcriber(config, t_type)?;
        Ok((config.model_name_for(t_type), Arc::from(t)))
    }

    /// Предзагрузить модель в пул (вызывать из фонового потока).
    /// Пропускает загрузку если модель уже в пуле.
    pub fn preload_model(&self, t_type: &TranscriberType) -> Result<String, ArcanaError> {
        let config = self
            .config
            .read()
            .map_err(|e| ArcanaError::Internal(format!("RwLock: {}", e)))?;

        // Определяем имя модели без загрузки — чтобы проверить пул
        let expected_name = config.model_name_for(t_type);

        // Если модель уже в пуле — пропускаем загрузку
        let already_loaded = self
            .transcribers
            .read()
            .map(|pool| pool.contains_key(&expected_name))
            .unwrap_or(false);
        if already_loaded {
            return Ok(expected_name);
        }

        // Эмитим событие "началась загрузка" — UI заменит top-status на «Загрузка модели N…»
        // и заблокирует mic-btn.
        send_event(&self.event_tx, EngineEvent::ModelLoading(expected_name.clone()));

        let (name, transcriber) = Self::build_pooled_transcriber(&config, t_type)?;
        let mut pool = self
            .transcribers
            .write()
            .map_err(|e| ArcanaError::Internal(format!("RwLock: {}", e)))?;
        pool.insert(name.clone(), transcriber);
        // LRU: засекаем момент попадания модели в пул. Без этого свежезагруженная
        // модель могла бы попасть под немедленную выгрузку, если sweeper тикнет
        // раньше первого использования (теоретически возможно, если TTL = 0
        // только что переключили на 1 мин в Settings).
        if let Ok(mut last) = self.last_used.write() {
            last.insert(name.clone(), Instant::now());
        }
        info!("Модель '{}' предзагружена в пул", name);
        // Возвращаем UI в «готов»-состояние.
        send_event(&self.event_tx, EngineEvent::ModelLoaded);
        Ok(name)
    }

    /// Прочитать значение из `RwLock` c graceful-fallback на `Default` при
    /// отравлении (poisoned) lock. Единая идиома для read-only геттеров
    /// (`loaded_models` / `active_model_name` / `active_transcriber_type`).
    fn read_or_default<T, R: Default>(lock: &std::sync::RwLock<T>, f: impl FnOnce(&T) -> R) -> R {
        lock.read().map(|g| f(&g)).unwrap_or_default()
    }

    /// Список загруженных моделей
    pub fn loaded_models(&self) -> Vec<String> {
        Self::read_or_default(&self.transcribers, |pool| pool.keys().cloned().collect())
    }

    /// Сколько секунд каждая загруженная модель не использовалась — для UI
    /// настройки LRU TTL («Загружено: GigaAM (idle 12с), Whisper (idle 3 мин)»).
    /// `Instant` не сериализуется через serde, поэтому конвертим в `u64`
    /// прямо здесь.
    pub fn loaded_models_idle_seconds(&self) -> HashMap<String, u64> {
        let now = Instant::now();
        match self.last_used.read() {
            Ok(last) => last
                .iter()
                .map(|(name, t)| (name.clone(), now.duration_since(*t).as_secs()))
                .collect(),
            Err(_) => HashMap::new(),
        }
    }

    /// Текущий активный тип транскрайбера (по конфигу).
    /// Используется снаружи (Tauri save_config) чтобы понять, нужна ли eager-preload
    /// после смены движка.
    pub fn active_transcriber_type(&self) -> crate::config::TranscriberType {
        Self::read_or_default(&self.config, |c| c.transcriber.clone())
    }

    /// Имя активной модели
    pub fn active_model_name(&self) -> String {
        Self::read_or_default(&self.active_model, |m| m.clone())
    }

    /// Обновить конфигурацию — если модель уже в пуле, мгновенное переключение
    pub fn update_config(&self, new_config: CoreConfig) {
        // Определяем имя модели для нового конфига
        let new_model_name = new_config.model_name_for(&new_config.transcriber);

        // Если модель уже в пуле — мгновенное переключение
        let already_loaded = self
            .transcribers
            .read()
            .map(|pool| pool.contains_key(&new_model_name))
            .unwrap_or(false);

        if already_loaded {
            if let Ok(mut active) = self.active_model.write() {
                *active = new_model_name.clone();
            }
            // LRU: при мгновенном переключении обновляем last_used новой активной
            // модели — иначе sweeper мог бы её выгрузить, если она долго простаивала
            // в пуле и пользователь только что переключился именно на неё.
            if let Ok(mut last) = self.last_used.write() {
                last.insert(new_model_name.clone(), Instant::now());
            }
            info!("Модель '{}' уже загружена — мгновенное переключение", new_model_name);
        } else {
            self.config_changed.store(true, Ordering::Relaxed);
            info!(
                "Модель '{}' не в пуле — загрузится при следующей записи",
                new_model_name
            );
        }

        if let Ok(mut cfg) = self.config.write() {
            *cfg = new_config;
        }
    }

    /// Доступ к БД истории (для Tauri команд)
    pub fn history_db(&self) -> &Arc<HistoryDB> {
        &self.history_db
    }

    /// Подписаться на события движка
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.event_tx.subscribe()
    }

    /// Получить текущий уровень громкости (0-100)
    pub fn get_audio_level(&self) -> u32 {
        self.audio_level.load(Ordering::Relaxed)
    }

    /// Проверить, идёт ли сейчас запись
    pub async fn is_recording(&self) -> bool {
        *self.is_busy.lock().await
    }

    /// Проверить, на паузе ли запись
    pub async fn is_paused(&self) -> bool {
        *self.is_paused.lock().await
    }

    /// Показывать ли виджет записи (из текущего конфига)
    pub fn show_widget(&self) -> bool {
        self.config.read().map_or(true, |c| c.show_widget)
    }

    /// Переключатель паузы: если записывает — приостановить/возобновить.
    pub fn pause(&self) {
        let is_busy = Arc::clone(&self.is_busy);
        let is_paused = Arc::clone(&self.is_paused);
        let current_cmd_tx = Arc::clone(&self.current_cmd_tx);
        let event_tx = self.event_tx.clone();

        self.rt_handle.spawn(async move {
            if !*is_busy.lock().await {
                info!("Игнорирую паузу, запись не идёт.");
                return;
            }

            let cmd_tx_guard = current_cmd_tx.lock().await;
            if let Some(tx) = cmd_tx_guard.as_ref() {
                // Err = приёмник уже закрыт (сессия записи завершилась) — команду
                // паузы тогда некуда слать, это не ошибка.
                let _ = tx.send(AudioCommand::TogglePause);
                let mut paused = is_paused.lock().await;
                *paused = !*paused;
                if *paused {
                    send_event(&event_tx, EngineEvent::RecordingPaused);
                } else {
                    send_event(&event_tx, EngineEvent::RecordingResumed);
                }
            }
        });
    }

    /// Прерывает текущую транскрибацию (только если активный движок поддерживает —
    /// сейчас Whisper через `whisper_full_params.abort_callback`). Для остальных
    /// движков no-op. Вызывается с UI thread'а в любой момент; если не транскрибация
    /// сейчас идёт — флаг просто будет проигнорирован при следующем transcribe().
    pub fn cancel_transcription(&self) -> bool {
        let active_name = self.active_model.read().unwrap_or_else(|e| e.into_inner()).clone();
        let transcriber = self
            .transcribers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&active_name)
            .cloned();
        if let Some(t) = transcriber
            && t.supports_cancel()
        {
            t.cancel();
            return true;
        }
        false
    }

    /// Поддерживает ли активный движок отмену транскрибации.
    pub fn active_supports_cancel(&self) -> bool {
        let active_name = self.active_model.read().unwrap_or_else(|e| e.into_inner()).clone();
        self.transcribers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&active_name)
            .map(|t| t.supports_cancel())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Заглушка Transcriber: без реальной модели, без поддержки отмены.
    struct DummyTranscriber;
    impl Transcriber for DummyTranscriber {
        fn transcribe(&self, _samples: &[i16], _sample_rate: u32) -> Result<String, ArcanaError> {
            Ok(String::new())
        }
    }

    use crate::history::test_fixtures::temp_history_db;

    /// Собирает `ArcanaEngine` для тестов: инъекция dummy-транскрайберов под
    /// заданными именами + временная БД, без загрузки реальной модели и без
    /// sweeper'а. tests-mod — дочерний модуль, поэтому имеет доступ к приватным
    /// полям (обходим `new()`, который требует ONNX-файлы и Tokio-runtime spawn).
    fn make_engine(config: CoreConfig, active: &str, model_names: &[&str], test_id: &str) -> ArcanaEngine {
        let mut transcribers: HashMap<String, Arc<dyn Transcriber>> = HashMap::new();
        let mut last_used = HashMap::new();
        for name in model_names {
            transcribers.insert((*name).to_string(), Arc::new(DummyTranscriber));
            last_used.insert((*name).to_string(), Instant::now());
        }
        let (event_tx, _) = broadcast::channel::<EngineEvent>(EVENT_CHANNEL_CAPACITY);
        ArcanaEngine {
            config: std::sync::RwLock::new(config),
            transcribers: Arc::new(std::sync::RwLock::new(transcribers)),
            active_model: Arc::new(std::sync::RwLock::new(active.to_string())),
            last_used: Arc::new(std::sync::RwLock::new(last_used)),
            config_changed: AtomicBool::new(false),
            is_busy: Arc::new(tokio::sync::Mutex::new(false)),
            is_paused: Arc::new(tokio::sync::Mutex::new(false)),
            current_cmd_tx: Arc::new(tokio::sync::Mutex::new(None)),
            event_tx,
            audio_level: Arc::new(AtomicU32::new(0)),
            rt_handle: Handle::current(),
            window_visible: Arc::new(AtomicBool::new(false)),
            window_focused: Arc::new(AtomicBool::new(false)),
            history_db: Arc::new(temp_history_db(test_id).0),
        }
    }

    #[tokio::test]
    async fn test_getters_reflect_injected_state() {
        // `CoreConfig::default().transcriber` = Vosk, поэтому выставляем GigaAm
        // явно — чтобы активная модель и тип в конфиге согласовались.
        let config = CoreConfig {
            transcriber: TranscriberType::GigaAm,
            ..CoreConfig::default()
        };
        let name = config.model_name_for(&TranscriberType::GigaAm);
        let engine = make_engine(config.clone(), &name, &[&name], "getters");

        assert_eq!(engine.active_model_name(), name);
        assert_eq!(engine.active_transcriber_type(), TranscriberType::GigaAm);
        assert!(engine.loaded_models().contains(&name));
        assert!(engine.loaded_models_idle_seconds().contains_key(&name));
        assert_eq!(engine.get_audio_level(), 0);
        assert_eq!(engine.show_widget(), config.show_widget);
    }

    #[tokio::test]
    async fn test_update_config_switches_to_already_loaded_model() {
        let config = CoreConfig::default();
        let giga = config.model_name_for(&TranscriberType::GigaAm);
        let whisper = config.model_name_for(&TranscriberType::Whisper);
        // Обе модели уже в пуле, активна gigaam.
        let engine = make_engine(config.clone(), &giga, &[&giga, &whisper], "switch_loaded");

        let mut new_config = config.clone();
        new_config.transcriber = TranscriberType::Whisper;
        engine.update_config(new_config);

        // Модель уже в пуле → мгновенное переключение активной.
        assert_eq!(engine.active_model_name(), whisper);
        assert_eq!(engine.active_transcriber_type(), TranscriberType::Whisper);
    }

    #[tokio::test]
    async fn test_update_config_defers_load_when_model_not_in_pool() {
        let config = CoreConfig::default();
        let giga = config.model_name_for(&TranscriberType::GigaAm);
        // Только gigaam в пуле.
        let engine = make_engine(config.clone(), &giga, &[&giga], "defer_load");

        let mut new_config = config.clone();
        new_config.transcriber = TranscriberType::Whisper;
        engine.update_config(new_config);

        // Модели нет в пуле → активная НЕ меняется (загрузится при следующей
        // записи), но тип в конфиге обновлён.
        assert_eq!(engine.active_model_name(), giga);
        assert_eq!(engine.active_transcriber_type(), TranscriberType::Whisper);
    }

    #[tokio::test]
    async fn test_cancel_unsupported_for_dummy_engine() {
        let config = CoreConfig::default();
        let name = config.model_name_for(&TranscriberType::GigaAm);
        let engine = make_engine(config, &name, &[&name], "cancel");

        // DummyTranscriber не поддерживает отмену → оба метода возвращают false.
        assert!(!engine.active_supports_cancel());
        assert!(!engine.cancel_transcription());
    }

    /// Свежий engine (запись не начиналась) — оба флага состояния сброшены.
    #[tokio::test]
    async fn test_is_recording_and_paused_false_on_idle() {
        let config = CoreConfig::default();
        let name = config.model_name_for(&TranscriberType::GigaAm);
        let engine = make_engine(config, &name, &[&name], "idle_flags");

        assert!(!engine.is_recording().await);
        assert!(!engine.is_paused().await);
    }

    /// `preload_model` для модели, уже лежащей в пуле, — ранний `Ok(name)` без
    /// загрузки с диска и без emit'ов (не дёргаем UI зря). `subscribe` даёт
    /// рабочий receiver, который при этой ветке остаётся пустым.
    #[tokio::test]
    async fn test_preload_already_loaded_returns_without_events() {
        let config = CoreConfig {
            transcriber: TranscriberType::GigaAm,
            ..CoreConfig::default()
        };
        let name = config.model_name_for(&TranscriberType::GigaAm);
        let engine = make_engine(config, &name, &[&name], "preload_loaded");

        let mut rx = engine.subscribe();
        let got = engine.preload_model(&TranscriberType::GigaAm).expect("уже в пуле → Ok");
        assert_eq!(got, name);
        // Ранняя ветка не шлёт ModelLoading/ModelLoaded — receiver пуст.
        assert!(rx.try_recv().is_err(), "preload уже загруженной не эмитит событий");
    }

    /// `pause` при отсутствии активной записи — no-op: спавн-таск видит
    /// `is_busy == false` и выходит, не трогая `is_paused`.
    #[tokio::test]
    async fn test_pause_ignored_when_not_recording() {
        let config = CoreConfig::default();
        let name = config.model_name_for(&TranscriberType::GigaAm);
        let engine = make_engine(config, &name, &[&name], "pause_idle");

        engine.pause();
        // Даём спавн-таске (rt_handle.spawn) шанс отработать до проверки.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!engine.is_paused().await, "пауза без записи не переводит в paused");
    }

    /// `trigger` при пустом пуле транскрайберов: запись не стартует, busy остаётся
    /// `false`, UI получает `Error`. Полная цепочка записи (микрофон → сессия)
    /// требует живого аудио-окружения → live-verify.
    #[tokio::test]
    async fn test_trigger_with_empty_pool_emits_error_and_stays_idle() {
        let config = CoreConfig::default();
        let engine = make_engine(config, "missing", &[], "trigger_empty_pool");
        let mut rx = engine.subscribe();

        engine.trigger();

        // Ждём именно Error из спавн-таски (без sleep-гонки).
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .expect("событие за 2с")
            .expect("канал событий жив");
        match event {
            EngineEvent::Error(msg) => {
                assert!(msg.contains("Модель ещё не загружена"), "текст ошибки: {msg}")
            }
            other => panic!("ожидали EngineEvent::Error, получили {other:?}"),
        }
        assert!(!engine.is_recording().await, "запись не должна была начаться");
    }
}
