// crates/arcanaglyph-core/src/engine/trigger.rs
//
// Переключатель записи `ArcanaEngine::trigger` и его эксклюзивные помощники:
// дебаунс double-trigger, выбор транскрайбера, остановка и старт сессии записи.
// Вынесено из `engine/mod.rs` дословно — структурное разбиение god-файла,
// поведение не меняется.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::broadcast;
use tracing::info;

use super::record_session::{ModelPool, RecordSession, resolve_reloaded_transcriber, run_record_session};
use super::{ArcanaEngine, EngineEvent, send_event};
use crate::audio::{self, AudioCommand};
use crate::transcriber::Transcriber;

/// Окно дебаунса double-trigger, мс.
const TRIGGER_DEBOUNCE_MS: u64 = 250;

/// Дебаунс double-trigger: `true` → этот вызов нужно проглотить (повтор в пределах
/// 250мс от предыдущего). На GNOME одна клавиша приходит и через Tauri global-
/// shortcut, и через GNOME→`arcanaglyph --trigger`→Unix-сокет — два `trigger()` за миллисекунды дают
/// start+stop («визуал пляшет»). Человек физически не успевает нажать старт+стоп
/// за это время, так что окно безопасно. Состояние — в process-global `static`.
fn trigger_debounced(now: Instant) -> bool {
    static LAST_TRIGGER: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST_TRIGGER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = *last
        && now.duration_since(prev) < Duration::from_millis(TRIGGER_DEBOUNCE_MS)
    {
        return true;
    }
    *last = Some(now);
    false
}

impl ArcanaEngine {
    /// Берёт из пула активный транскрайбер, с fallback на первый доступный.
    /// Пустой пул (модель ещё не загружена) не паникует: эмитит `Error` для UI
    /// и возвращает `None` — вызывающему запись начинать нельзя.
    fn pick_transcriber(
        &self,
        active_name: &str,
        event_tx: &broadcast::Sender<EngineEvent>,
    ) -> Option<Arc<dyn Transcriber>> {
        let pool = self.transcribers.read().unwrap_or_else(|e| e.into_inner());
        match pool.get(active_name).cloned().or_else(|| pool.values().next().cloned()) {
            Some(t) => Some(t),
            None => {
                tracing::error!("Пул транскрайберов пуст — модель ещё не загружена");
                send_event(
                    event_tx,
                    EngineEvent::Error("Модель ещё не загружена, подождите завершения загрузки".to_string()),
                );
                None
            }
        }
    }

    /// Переключатель записи: если не записывает — начать, если записывает — остановить.
    pub fn trigger(&self) {
        // Глобальный счётчик вызовов trigger() — для диагностики double-trigger
        // (см. main.rs UDP listener vs Tauri global-shortcut handler). В логах
        // call_id=N + was_busy позволяет понять: 2 быстрых вызова подряд start+stop?
        static TRIGGER_CALL_COUNT: AtomicU32 = AtomicU32::new(0);
        let call_id = TRIGGER_CALL_COUNT.fetch_add(1, Ordering::Relaxed);
        info!(trigger_call_id = call_id, "ArcanaEngine::trigger ENTRY (sync)");

        // Дебаунс double-trigger (см. trigger_debounced): глушим повтор в пределах
        // 250мс, иначе одна клавиша на GNOME даёт start+stop и «визуал пляшет».
        if trigger_debounced(Instant::now()) {
            info!(trigger_call_id = call_id, "trigger() debounced (double-trigger guard)");
            return;
        }

        let is_busy = Arc::clone(&self.is_busy);
        let is_paused = Arc::clone(&self.is_paused);
        let current_cmd_tx = Arc::clone(&self.current_cmd_tx);
        let event_tx = self.event_tx.clone();
        let active_name = self.active_model.read().unwrap_or_else(|e| e.into_inner()).clone();
        // LRU: обновляем last_used для активной модели — каждое нажатие Ctrl+Ё
        // отодвигает время выгрузки. Без этого активно используемая модель могла
        // бы попасть под выгрузку, если пользователь делает паузы > TTL между записями.
        if let Ok(mut last) = self.last_used.write() {
            last.insert(active_name.clone(), Instant::now());
        }
        // Берём активный транскрайбер; пустой пул обрабатывается внутри
        // (эмитит Error вместо паники).
        let Some(transcriber) = self.pick_transcriber(&active_name, &event_tx) else {
            return;
        };
        let need_reload = self.config_changed.swap(false, Ordering::Relaxed);
        let config = self.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        let transcribers_rw = Arc::clone(&self.transcribers);
        let active_model_rw = Arc::clone(&self.active_model);
        // Передаём last_used в async-блок — обновим внутри lazy-reload ветки после
        // pool.insert. Sync-секция выше уже обновила last_used для active_name.
        let last_used_arc = Arc::clone(&self.last_used);
        let silence_timeout_secs = config.max_record_secs;
        let sample_rate = config.sample_rate;
        let auto_type = config.auto_type;
        let remove_fillers = config.remove_fillers;
        let vad_enabled = config.vad_enabled;
        let vad_silence_secs = config.vad_silence_secs;
        let debug = config.debug;
        // Effective gain зависит от **текущего активного** микрофона: если в БД есть
        // override для этого устройства — берём его, иначе глобальный mic_gain.
        // Это позволяет одной настройке работать со встроенным миком и наушниками.
        let device_name = audio::default_input_device_name().unwrap_or_default();
        let mic_gain = config.effective_gain(&device_name);
        let audio_level = Arc::clone(&self.audio_level);
        let handle = self.rt_handle.clone();
        let window_visible = Arc::clone(&self.window_visible);
        let window_focused = Arc::clone(&self.window_focused);
        let history_db = Arc::clone(&self.history_db);

        self.rt_handle.spawn(async move {
            let mut busy_guard = is_busy.lock().await;
            let was_busy = *busy_guard;
            info!(
                trigger_call_id = call_id,
                was_busy, "trigger() async entered; deciding start vs stop"
            );

            // Уже записываем → это запрос на остановку. Шлём Stop и выходим.
            if stop_current_recording(&mut busy_guard, &current_cmd_tx, call_id).await {
                return;
            }

            info!("Получен триггер для начала записи.");

            // Если конфиг изменился — разрешаем/пересоздаём транскрайбер (в фоне).
            let Some(transcriber) = resolve_reloaded_transcriber(
                need_reload,
                transcriber,
                &config,
                &ModelPool {
                    transcribers: &transcribers_rw,
                    active_model: &active_model_rw,
                    last_used: &last_used_arc,
                },
                &event_tx,
            )
            .await
            else {
                return;
            };

            // Микрофон больше НЕ проверяем отдельным probe-потоком: запись стартует
            // сразу (плашка появляется по нажатию, а не после первого слова), а
            // мёртвый/молчащий микрофон ловится грейс-окном живости внутри
            // `record_and_transcribe` на том же потоке — без двойного cold-start и
            // потери начала фразы. Ошибка приходит в UI через `EngineEvent::Error`.
            // Вся фоновая запись/финализация — в run_record_session (owned-снимок).
            let session = RecordSession {
                transcriber,
                history_db,
                event_tx: event_tx.clone(),
                audio_level,
                window_visible,
                window_focused,
                is_busy: Arc::clone(&is_busy),
                is_paused: Arc::clone(&is_paused),
                cmd_tx_cleanup: Arc::clone(&current_cmd_tx),
                config,
                sample_rate,
                debug,
                silence_timeout_secs,
                vad_enabled,
                vad_silence_secs,
                mic_gain,
                auto_type,
                remove_fillers,
            };
            start_record_session(busy_guard, &is_paused, &current_cmd_tx, &event_tx, session, &handle).await;
        });
    }
}

/// Обрабатывает триггер во время уже идущей записи: шлёт `AudioCommand::Stop`
/// в активную сессию. `true` — триггер был обработан как «остановить», и
/// вызывающий async-блок должен выйти.
async fn stop_current_recording(
    busy_guard: &mut tokio::sync::MutexGuard<'_, bool>,
    current_cmd_tx: &tokio::sync::Mutex<Option<std_mpsc::Sender<AudioCommand>>>,
    call_id: u32,
) -> bool {
    if !**busy_guard {
        return false;
    }
    let mut cmd_tx_guard = current_cmd_tx.lock().await;
    if let Some(tx) = cmd_tx_guard.take() {
        info!(trigger_call_id = call_id, "trigger() → STOP recording");
        // Err = приёмник уже закрыт (сессия записи завершилась) — команду
        // останова тогда некуда слать, это не ошибка.
        let _ = tx.send(AudioCommand::Stop);
    } else {
        info!(trigger_call_id = call_id, "Игнорирую триггер, идет обработка...");
    }
    true
}

/// Переводит движок в режим записи (busy/paused, канал управления) и запускает
/// фоновую сессию «запись → транскрибация → финализация».
async fn start_record_session(
    mut busy_guard: tokio::sync::MutexGuard<'_, bool>,
    is_paused: &tokio::sync::Mutex<bool>,
    current_cmd_tx: &tokio::sync::Mutex<Option<std_mpsc::Sender<AudioCommand>>>,
    event_tx: &broadcast::Sender<EngineEvent>,
    session: RecordSession,
    handle: &Handle,
) {
    *busy_guard = true;
    *is_paused.lock().await = false;
    drop(busy_guard);

    let (cmd_tx, cmd_rx) = std_mpsc::channel();
    *current_cmd_tx.lock().await = Some(cmd_tx);

    send_event(event_tx, EngineEvent::RecordingStarted);
    handle.spawn(run_record_session(session, cmd_rx));
}
