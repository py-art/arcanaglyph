// crates/arcanaglyph-app/src/setup/engine_runtime.rs
//
// Состояние запуска движка (Loading / Ready / Error) и единый путь его запуска:
// первичный старт из `run_setup`, идемпотентный повтор `retry_engine_start`
// после ошибки и автозапуск после ручного скачивания активной модели в
// настройках. Держит флаг single-flight, чтобы двойной клик/параллельный запуск
// не создали второй движок и не подписали event loop дважды.

use crate::commands::EngineState;
use crate::models::download::{PreparedActiveModel, ensure_active_model};
use crate::setup::events::{WIDGET_WINDOW_LABEL, run_engine_event_loop};
use arcanaglyph_core::config::TranscriberType;
use arcanaglyph_core::error::{ApiError, ArcanaError};
use arcanaglyph_core::{ArcanaEngine, CoreConfig};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

/// Статус запуска движка для фронтенда: идёт загрузка модели/создание engine,
/// готов, либо ошибка с типизированным `ApiError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineStartupStatus {
    Loading,
    Ready,
    Error(ApiError),
}

/// JSON-контракт статуса запуска движка (команда `get_engine_status` и результат
/// `retry_engine_start`):
/// - `{ "state": "loading" }`
/// - `{ "state": "ready" }`
/// - `{ "state": "error", "error": { "kind": "...", "message": "...", "hint"?: "..." } }`
///
/// `error` — тот же `ApiError`, что приходит в событии `engine://error`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct EngineStatusView {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

impl EngineStatusView {
    fn loading() -> Self {
        Self {
            state: "loading",
            error: None,
        }
    }

    fn ready() -> Self {
        Self {
            state: "ready",
            error: None,
        }
    }

    fn error(err: ApiError) -> Self {
        Self {
            state: "error",
            error: Some(err),
        }
    }
}

impl From<&EngineStartupStatus> for EngineStatusView {
    fn from(status: &EngineStartupStatus) -> Self {
        match status {
            EngineStartupStatus::Loading => Self::loading(),
            EngineStartupStatus::Ready => Self::ready(),
            EngineStartupStatus::Error(err) => Self::error(err.clone()),
        }
    }
}

/// Управляемое Tauri-состояние запуска движка: текущий статус и флаг
/// single-flight запуска. Флаги окна (`window_visible`/`window_focused`) не
/// дублируются здесь — они уже manage-ятся в Tauri state и читаются через
/// `AppHandle` при создании engine (`window_flags`).
pub struct EngineStartupState {
    status: Mutex<EngineStartupStatus>,
    starting: AtomicBool,
}

impl EngineStartupState {
    pub fn new() -> Self {
        Self {
            status: Mutex::new(EngineStartupStatus::Loading),
            starting: AtomicBool::new(false),
        }
    }

    /// Текущий статус запуска (копия).
    pub fn status(&self) -> EngineStartupStatus {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Текущий статус в JSON-контракте для фронтенда.
    pub fn status_view(&self) -> EngineStatusView {
        EngineStatusView::from(&self.status())
    }

    fn set_status(&self, status: EngineStartupStatus) {
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = status;
    }

    /// Захватывает single-flight флаг запуска. `false` — запуск уже идёт.
    fn try_begin_start(&self) -> bool {
        self.starting
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Снимает single-flight флаг по завершении попытки запуска.
    fn finish_start(&self) {
        self.starting.store(false, Ordering::Release);
    }
}

/// JSON-полезная нагрузка события `engine://model-fallback`:
/// `{ "original": "<id исходной модели>", "fallback": "<id модели-замены>" }`.
#[cfg(test)]
fn model_fallback_payload(original: &str, fallback: &str) -> serde_json::Value {
    serde_json::json!({ "original": original, "fallback": fallback })
}

/// Запускает фоновую подготовку модели и создание движка. Идемпотентна: если
/// движок уже готов или запуск уже идёт — второй запуск не создаётся.
pub(crate) fn start_engine_loader(
    app_handle: AppHandle,
    engine_state: EngineState,
    startup: Arc<EngineStartupState>,
    config: CoreConfig,
    engine_fallback: Option<(String, String)>,
) {
    if engine_state.get().is_some() {
        startup.set_status(EngineStartupStatus::Ready);
        return;
    }
    if !startup.try_begin_start() {
        tracing::debug!("Запуск движка уже выполняется — повторный запрос проигнорирован");
        return;
    }
    startup.set_status(EngineStartupStatus::Loading);
    tauri::async_runtime::spawn(async move {
        run_engine_start(app_handle, engine_state, startup, config, engine_fallback).await;
    });
}

/// Итог успешной подготовки engine до подписки/установки в `OnceLock`.
struct StartedEngine {
    engine: ArcanaEngine,
    rx: tokio::sync::broadcast::Receiver<arcanaglyph_core::EngineEvent>,
    model_fallback: Option<(String, String)>,
}

/// Фоновая попытка запуска: подготовка модели → создание engine → установка в
/// `EngineState` → события/подписка/preload (ровно один раз) либо статус Error
/// и событие `engine://error`.
async fn run_engine_start(
    app_handle: AppHandle,
    engine_state: EngineState,
    startup: Arc<EngineStartupState>,
    config: CoreConfig,
    engine_fallback: Option<(String, String)>,
) {
    match prepare_engine(&app_handle, config).await {
        Ok(started) => {
            let StartedEngine {
                engine,
                rx,
                model_fallback,
            } = started;
            let installed = engine_state.set(engine).is_ok();
            if !installed {
                // Гонка невозможна при single-flight, но защищаемся от двойной
                // подписки event loop: статус Ready, события не дублируем.
                tracing::warn!("Engine уже был установлен — повторная установка проигнорирована");
                startup.set_status(EngineStartupStatus::Ready);
                startup.finish_start();
                return;
            }
            startup.set_status(EngineStartupStatus::Ready);
            tracing::info!("Engine готов к работе");

            // UI-событие best-effort: Err = нет окна/подписчика, не ошибка.
            let _ = app_handle.emit("engine://model-loaded", serde_json::json!({}));

            // Если при старте сработал auto-fallback на дефолтный движок — сообщаем UI,
            // чтобы тот показал toast «движок X недоступен, используется Y».
            if let Some((original, fallback)) = engine_fallback {
                let _ = app_handle.emit(
                    "engine://fallback",
                    serde_json::json!({ "original": original, "fallback": fallback }),
                );
            }

            // Ограниченный fallback модели (GigaAM v3 RNN-T ↔ CTC при 404/410).
            if let Some((original, fallback)) = model_fallback {
                let _ = app_handle.emit(
                    "engine://model-fallback",
                    serde_json::json!({ "original": original, "fallback": fallback }),
                );
            }

            // Предзагрузка дополнительных моделей в фоне.
            spawn_model_preload(&app_handle, &engine_state);

            // Event loop: пробрасываем события engine → фронтенд (один раз).
            tokio::spawn(run_engine_event_loop(app_handle.clone(), engine_state.clone(), rx));
        }
        Err(api_err) => {
            startup.set_status(EngineStartupStatus::Error(api_err.clone()));
            let _ = app_handle.emit("engine://error", &api_err);
        }
    }
    startup.finish_start();
}

/// Подготавливает модель активного движка и создаёт `ArcanaEngine`. Возвращает
/// типизированный `ApiError` для статуса/события без сырых URL/англ. текста.
async fn prepare_engine(app_handle: &AppHandle, mut config: CoreConfig) -> Result<StartedEngine, ApiError> {
    let active_transcriber = config.transcriber.as_str().to_string();
    let prepared = ensure_active_model(&active_transcriber, app_handle, &config)
        .await
        .map_err(|err| {
            tracing::warn!(
                "Не удалось подготовить модель для '{}' ({:?}): {}",
                active_transcriber,
                err.kind,
                err.detail
            );
            ApiError::from_model_download(err.kind)
        })?;

    apply_prepared_model(&mut config, &prepared);

    let (window_visible, window_focused) = window_flags(app_handle);
    let engine = tokio::task::spawn_blocking(move || ArcanaEngine::new(config, window_visible, window_focused))
        .await
        .map_err(|join_err| {
            tracing::error!("Задача создания engine завершилась аварийно: {join_err}");
            ApiError::from_arcana(&ArcanaError::Internal(
                "задача создания движка завершилась аварийно".into(),
            ))
        })?
        .map_err(|e| {
            tracing::error!("Ошибка создания engine: {e}");
            ApiError::from_arcana(&e)
        })?;

    let rx = engine.subscribe();
    Ok(StartedEngine {
        engine,
        rx,
        model_fallback: prepared.model_fallback,
    })
}

/// Достаёт флаги видимости/фокуса главного окна из Tauri-состояния (они
/// manage-ятся в `run_setup`: `Arc<AtomicBool>` и `WindowFocusFlag`). Если
/// состояние недоступно (ранний вызов/тест) — дефолтные флаги.
fn window_flags(app_handle: &AppHandle) -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    let visible = app_handle
        .try_state::<Arc<AtomicBool>>()
        .map(|s| s.inner().clone())
        .unwrap_or_else(|| Arc::new(AtomicBool::new(true)));
    let focused = app_handle
        .try_state::<crate::setup::WindowFocusFlag>()
        .map(|s| s.0.clone())
        .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    (visible, focused)
}

/// Применяет итог подготовки модели к рантайм-копии конфига: при
/// перебазировании пути — новый путь; при model-fallback — парный движок и его
/// путь. Пользовательский конфиг в БД при этом не перезаписывается.
fn apply_prepared_model(config: &mut CoreConfig, prepared: &PreparedActiveModel) {
    if let Some(t) = TranscriberType::from_id(&prepared.transcriber) {
        config.transcriber = t;
    }
    if !prepared.path.as_os_str().is_empty()
        && let Some(field) = crate::models::installed::config_model_path_mut(config, &prepared.transcriber)
    {
        *field = prepared.path.clone();
    }
}

/// Идемпотентный повторный запуск движка: перечитывает актуальный конфиг
/// (`CoreConfig::load()` + runtime-fallback), запускает фоновую подготовку, если
/// движок ещё не готов и запуск не идёт. Возвращает текущий статус (сразу после
/// старта — `loading`; если движок уже готов — `ready`).
pub(crate) fn retry_engine_start(
    app: &AppHandle,
    engine_state: &EngineState,
    startup: &Arc<EngineStartupState>,
) -> EngineStatusView {
    if engine_state.get().is_some() {
        startup.set_status(EngineStartupStatus::Ready);
        return startup.status_view();
    }
    // `load_startup_config` повторно читает CoreConfig::load() и заново
    // применяет runtime-fallback движка (несоответствие сборке/AVX) — тот же
    // механизм, что при первичном старте; результат в БД не сохраняется.
    let (config, engine_fallback) = crate::load_startup_config();
    start_engine_loader(
        app.clone(),
        engine_state.clone(),
        startup.clone(),
        config,
        engine_fallback,
    );
    startup.status_view()
}

/// Автозапуск движка после ручного скачивания активной модели в настройках.
/// Если движок уже готов/запуск уже идёт — идемпотентный no-op; если статус
/// Error/не запущен — поднимает движок тем же путём, что и `retry_engine_start`.
pub(crate) fn try_auto_start_after_download(app: &AppHandle) {
    let Some(engine_state) = app.try_state::<EngineState>() else {
        return;
    };
    if engine_state.get().is_some() {
        return;
    }
    let Some(startup) = app.try_state::<Arc<EngineStartupState>>() else {
        return;
    };
    let view = retry_engine_start(app, engine_state.inner(), startup.inner());
    tracing::info!("Автозапуск движка после скачивания модели: статус '{}'", view.state);
}

/// Состояние для подсказки `engine://not-ready` при попытке записи без готового
/// движка: `Some("loading")` / `Some("error")`; `None` — движок готов, подсказка
/// не нужна. Чистая функция — тестируется без Tauri.
fn not_ready_state(status: &EngineStartupStatus) -> Option<&'static str> {
    match status {
        EngineStartupStatus::Ready => None,
        EngineStartupStatus::Loading => Some("loading"),
        EngineStartupStatus::Error(_) => Some("error"),
    }
}

/// JSON-payload события `engine://not-ready`: `{ "state": "loading" | "error" }`.
fn not_ready_payload(state: &'static str) -> serde_json::Value {
    serde_json::json!({ "state": state })
}

/// Показывает виджет записи и эмитит `engine://not-ready` (`{"state":"loading"}`
/// или `{"state":"error"}`), если движок ещё не готов. Используется хоткеем,
/// треем и Linux IPC-триггером одинаково; `show_widget=false` не проверяется —
/// подсказка должна быть видна всегда. Если движок готов — no-op.
pub(crate) fn notify_engine_not_ready(app: &AppHandle) {
    let Some(engine_state) = app.try_state::<EngineState>() else {
        return;
    };
    if engine_state.get().is_some() {
        return;
    }
    let Some(startup) = app.try_state::<Arc<EngineStartupState>>() else {
        return;
    };
    let Some(state) = not_ready_state(&startup.status()) else {
        return;
    };
    if let Some(widget) = app.get_webview_window(WIDGET_WINDOW_LABEL) {
        // Косметика UI: окно всё равно считаем показанным, ошибка show не ломает запись.
        let _ = widget.show();
    }
    let _ = app.emit("engine://not-ready", not_ready_payload(state));
}

/// Предзагружает в фоне дополнительные модели из `config.preload_models` — каждую в
/// своём `spawn_blocking`, чтобы не блокировать. На успех эмитит `engine://model-
/// preloaded`. Вынесено из старта движка ради снятия глубокой вложенности.
fn spawn_model_preload(app_handle: &AppHandle, engine_state: &EngineState) {
    if engine_state.get().is_none() {
        return;
    }
    let preload_list: Vec<_> = CoreConfig::load().ok().map(|c| c.preload_models).unwrap_or_default();
    for t_type in preload_list {
        let app_h = app_handle.clone();
        let es = engine_state.clone();
        tokio::task::spawn_blocking(move || {
            let Some(e) = es.get() else {
                return;
            };
            match e.preload_model(&t_type) {
                Ok(name) => {
                    tracing::info!("Модель '{}' предзагружена", name);
                    // UI-событие best-effort: Err = нет окна/подписчика, не ошибка.
                    let _ = app_h.emit("engine://model-preloaded", serde_json::json!({ "model": name }));
                }
                Err(err) => tracing::warn!("Не удалось предзагрузить модель: {}", err),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcanaglyph_core::error::ModelDownloadErrorKind;

    #[test]
    fn test_status_view_json_contract_loading_ready_error() {
        let state = EngineStartupState::new();
        assert_eq!(state.status(), EngineStartupStatus::Loading);
        assert_eq!(
            serde_json::to_value(state.status_view()).unwrap(),
            serde_json::json!({ "state": "loading" })
        );

        state.set_status(EngineStartupStatus::Ready);
        assert_eq!(
            serde_json::to_value(state.status_view()).unwrap(),
            serde_json::json!({ "state": "ready" })
        );

        let api_err = ApiError::from_model_download(ModelDownloadErrorKind::Network);
        state.set_status(EngineStartupStatus::Error(api_err.clone()));
        let json = serde_json::to_value(state.status_view()).unwrap();
        assert_eq!(json["state"], "error");
        assert_eq!(json["error"]["kind"], "network");
        assert_eq!(json["error"]["message"], api_err.message);
        assert!(
            json["error"]["hint"].as_str().unwrap().contains("VPN"),
            "hint про интернет/VPN: {json}"
        );
    }

    #[test]
    fn test_begin_start_is_single_flight_and_resets() {
        let state = EngineStartupState::new();
        assert!(state.try_begin_start(), "первый запуск захватывает флаг");
        assert!(!state.try_begin_start(), "параллельный запуск отвергается");
        state.finish_start();
        assert!(state.try_begin_start(), "после завершения попытки можно повторить");
    }

    #[test]
    fn test_model_fallback_event_payload_contract() {
        let payload = model_fallback_payload("gigaam-v3-e2e-rnnt", "gigaam-v3-e2e-ctc");
        assert_eq!(
            payload,
            serde_json::json!({ "original": "gigaam-v3-e2e-rnnt", "fallback": "gigaam-v3-e2e-ctc" })
        );
    }

    #[test]
    fn test_not_ready_state_and_payload_contract() {
        assert_eq!(not_ready_state(&EngineStartupStatus::Loading), Some("loading"));
        assert_eq!(not_ready_state(&EngineStartupStatus::Ready), None);
        let err = ApiError::from_model_download(ModelDownloadErrorKind::Network);
        assert_eq!(not_ready_state(&EngineStartupStatus::Error(err)), Some("error"));

        assert_eq!(not_ready_payload("loading"), serde_json::json!({ "state": "loading" }));
        assert_eq!(not_ready_payload("error"), serde_json::json!({ "state": "error" }));
    }
}
