// crates/arcanaglyph-app/src/setup/app_setup.rs
//
// `run_setup` — тело Tauri-замыкания `.setup(...)`, вытащенное в обычную функцию
// с явными параметрами. Создаёт виджет, регистрирует tauri-plugin хоткеи,
// авторегистрирует GNOME custom-keybindings (Wayland/X11), спавнит engine в фоне
// после ensure_active_model, поднимает auto-cleanup истории, update checker и
// IPC trigger listener (Unix-сокет, только Linux).
//
// Тело разбито на связные step-функции: `run_setup` — линейный оркестратор,
// каждый шаг изолирован (ниже по файлу). Чистая логика probe/XKB — в
// `commands::hotkeys` (тестируется без tauri).

use crate::commands::EngineState;
use crate::models;
use crate::setup::bootstrap::cleanup_legacy_scripts;
#[cfg(target_os = "linux")]
use crate::setup::events::spawn_trigger_listener;
use crate::setup::events::{run_engine_event_loop, spawn_update_checker};
use crate::tray;
use crate::updater;
use arcanaglyph_core::config::WidgetPosition;
use arcanaglyph_core::error::ApiError;
use arcanaglyph_core::history::HistoryDB;
use arcanaglyph_core::{ArcanaEngine, CoreConfig};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use tauri::{Emitter, Manager};
use tauri_plugin_global_shortcut::GlobalShortcutExt;

/// Флаг фокуса главного окна для Tauri-state. Отдельный тип нужен, потому что
/// state в Tauri различается по типу, а `Arc<AtomicBool>` уже занят флагом
/// видимости окна.
pub struct WindowFocusFlag(pub Arc<AtomicBool>);

/// Линейный оркестратор Tauri-`.setup()`: создаёт каталог моделей, синхронизирует
/// autostart, чистит историю, инициализирует окно, engine-загрузчик, update-checker,
/// глобальные хоткеи (`hotkey` — старт/стоп записи, `hotkey_pause` — пауза), трей и
/// IPC-trigger listener (Linux). `engine_fallback` — пара (исходный движок,
/// используемый) для toast'а, если при старте сработал auto-fallback.
/// Каждый шаг изолирован в своей step-функции ниже; ошибки инициализации
/// возвращаются вызывающему.
pub fn run_setup(
    app: &mut tauri::App,
    hotkey: String,
    hotkey_pause: String,
    config: CoreConfig,
    engine_fallback: Option<(String, String)>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Создаём директорию моделей если не существует. Сами модели качаем
    // позже через `ensure_active_model` — единым generic-механизмом для всех движков.
    if let Some(models_dir) = CoreConfig::models_dir() {
        // Ошибку не логируем: без каталога скачивание модели ниже вернёт её с контекстом.
        let _ = std::fs::create_dir_all(&models_dir);
    }

    cleanup_legacy_scripts();

    // Синхронизируем autostart с конфигом при старте — на всех платформах.
    // Иначе при обновлении с уже включённой галочкой (autostart=true в БД)
    // фактическая регистрация автозапуска делается ТОЛЬКО на UI-save, а
    // пользователь её не пересохраняет (тумблер и так «вкл») → на Windows ключ
    // реестра HKCU\...\Run / на macOS LaunchAgent plist так и не создаётся.
    // На Linux вдобавок перезаписывает устаревший `Exec=` (dev-путь от
    // `make run` или после переустановки). `set_autostart` идемпотентна и
    // определена для всех таргетов (no-op для прочих ОС).
    crate::setup::bootstrap::set_autostart(config.autostart);

    run_startup_history_cleanup();
    spawn_retention_cleanup();

    let (window_visible, window_focused) = init_window_state(app);

    // Engine создаётся в фоне — окно показывается сразу (если не minimized)
    let engine_state: EngineState = Arc::new(OnceLock::new());
    app.manage(engine_state.clone());

    let history_db = init_history_db(app)?;
    init_update_checker(app, &history_db);

    // Копию widget_position берём заранее — ниже config moves в engine.
    let widget_position = config.widget_position.clone();
    spawn_engine_loader(
        app.handle().clone(),
        engine_state.clone(),
        config,
        window_visible,
        window_focused,
        engine_fallback,
    );

    init_tray(app);
    build_recording_widget(app, &widget_position);
    register_app_hotkeys(app, &hotkey, &hotkey_pause);

    // macOS гейтит вставку (Accessibility) и глобальный хоткей (Input Monitoring)
    // отдельными грантами — логируем их статус при старте, чтобы denied было
    // видно из лог-файла сразу (тест на macOS идёт через друга, цикл медленный).
    #[cfg(target_os = "macos")]
    crate::setup::macos_permissions::log_macos_permission_status();

    #[cfg(target_os = "linux")]
    ensure_gnome_hotkeys(&hotkey, &hotkey_pause);

    // Проактивный warmup XDG RemoteDesktop при старте (Wayland, нет токена):
    // portal-popup всплывёт при запуске — спокойный момент, — а не лениво при
    // первом Ctrl+Ё (диалог посреди записи). После первого согласия токен
    // переиспользуется и диалога больше нет.
    #[cfg(target_os = "linux")]
    spawn_portal_warmup();

    // IPC-триггер для Linux (GNOME-хоткей → `arcanaglyph --trigger` → Unix-сокет).
    // На Win/macOS хоткей ловится in-process плагином global-shortcut — слушатель
    // не нужен.
    #[cfg(target_os = "linux")]
    spawn_trigger_listener(engine_state.clone());

    Ok(())
}

/// Разовая очистка старых записей при старте (если включён retention).
fn run_startup_history_cleanup() {
    if let Ok(cfg) = CoreConfig::load()
        && cfg.retention_hours > 0
        && let (Some(db_path), Some(cache)) = (CoreConfig::history_db_path(), CoreConfig::audio_cache_dir())
        && let Ok(db) = arcanaglyph_core::history::HistoryDB::new(&db_path, cache)
        && let Err(e) = db.cleanup_old_recordings(cfg.retention_hours)
    {
        tracing::warn!("Разовая очистка истории не удалась: {}", e);
    }
}

/// Проактивный warmup XDG RemoteDesktop при старте. Если на Wayland ещё нет
/// сохранённого restore_token — запрашиваем разрешение в фоне сейчас (popup в
/// момент запуска), чтобы не ловить его лениво при первом Ctrl+Ё посреди записи.
/// Best-effort: ошибку только логируем (UI-баннер портала остаётся fallback'ом).
#[cfg(target_os = "linux")]
fn spawn_portal_warmup() {
    if !arcanaglyph_core::input::needs_portal_grant() {
        return;
    }
    tauri::async_runtime::spawn(async {
        if let Err(e) = arcanaglyph_core::input::warmup_remote_desktop().await {
            tracing::warn!("Проактивный warmup RemoteDesktop не удался: {e}");
        }
    });
}

/// Секунд в часе — перевод `retention_hours` в длительность сна.
const SECS_PER_HOUR: u64 = 3_600;

/// Периодическая очистка истории: интервал = `retention_hours` (читается каждый цикл).
fn spawn_retention_cleanup() {
    tauri::async_runtime::spawn(async {
        loop {
            let hours = CoreConfig::load().map(|c| c.retention_hours).unwrap_or(0);
            if hours == 0 {
                // Хранить вечно — спим час и проверяем снова (вдруг настройку поменяли)
                tokio::time::sleep(std::time::Duration::from_secs(SECS_PER_HOUR)).await;
                continue;
            }
            // Спим retention_hours, потом чистим
            tokio::time::sleep(std::time::Duration::from_secs(hours * SECS_PER_HOUR)).await;

            if let (Some(db_path), Some(cache)) = (CoreConfig::history_db_path(), CoreConfig::audio_cache_dir())
                && let Ok(db) = arcanaglyph_core::history::HistoryDB::new(&db_path, cache)
                && let Err(e) = db.cleanup_old_recordings(hours)
            {
                tracing::warn!("Периодическая очистка истории не удалась: {}", e);
            }
        }
    });
}

/// Создаёт флаги видимости (по `start_minimized`) и фокуса главного окна,
/// регистрирует их в Tauri и показывает окно, если запуск не свёрнутый.
/// Возвращает `(window_visible, window_focused)` для передачи в engine.
/// Флаг фокуса обновляется в `handle_window_event` по `WindowEvent::Focused`.
fn init_window_state(app: &mut tauri::App) -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    // Проверяем start_minimized до инициализации движка
    let start_minimized = CoreConfig::load().map(|c| c.start_minimized).unwrap_or(false);

    let window_visible = Arc::new(AtomicBool::new(!start_minimized));
    let window_focused = Arc::new(AtomicBool::new(false));
    app.manage(window_visible.clone());
    app.manage(WindowFocusFlag(window_focused.clone()));

    // Окно создаётся скрытым (`"visible": false` в tauri.conf) — показываем его
    // ТОЛЬКО если старт не свёрнутый. Так нет гонки «окно мелькнуло и спряталось»:
    // при start_minimized оно вообще не появляется. Прежний подход (visible:true +
    // hide() здесь) был ненадёжен — компоновщик успевал показать окно до hide().
    if !start_minimized && let Some(window) = app.get_webview_window("main") {
        // Косметика UI: ошибки показа/фокуса не влияют на работу приложения.
        let _ = window.show();
        let _ = window.set_focus();
    }

    (window_visible, window_focused)
}

/// Создаёт временную `HistoryDB` (до загрузки engine) и регистрирует её в Tauri.
fn init_history_db(app: &mut tauri::App) -> Result<Arc<HistoryDB>, Box<dyn std::error::Error>> {
    let db_path = CoreConfig::history_db_path().ok_or_else(|| "Не удалось определить путь БД".to_string())?;
    let audio_cache = CoreConfig::audio_cache_dir().ok_or_else(|| "Не удалось определить путь кэша".to_string())?;
    let history_db = Arc::new(HistoryDB::new(&db_path, audio_cache).map_err(|e| e.to_string())?);
    app.manage(history_db.clone());
    Ok(history_db)
}

/// Восстанавливает applying-режим после restart, эмитит cached-available и
/// запускает фоновый update-checker.
fn init_update_checker(app: &tauri::App, history_db: &Arc<HistoryDB>) {
    // 0. Сброс устаревшей applying-метки на старте приложения.
    //    На СВЕЖЕМ старте метка всегда устаревшая, что бы в ней ни стояло:
    //      * applying == APP_VERSION → установка прошла успешно (версия догнала);
    //      * applying != APP_VERSION → установка НЕ завершилась (пользователь
    //        закрыл терминал install.sh до конца / отмена / падение — версия
    //        не догнала).
    //    В обоих случаях метку снимаем. Раньше для несовпавшей версии здесь
    //    повторно эмитился `update://applying`, и при прерванной установке
    //    приложение НАВСЕГДА залипало в баннере «Установка идёт… / Перезапустить»
    //    (applying глушит баннер «Доступно», кнопка «Перезапустить» ждёт флаг
    //    готовности, которого после обрыва нет) — перезапуск приложения не лечил.
    //    Сняв метку, отдаём приоритет `cached_pending_update` ниже: при
    //    незавершённой установке снова покажется баннер «Доступно», и пользователь
    //    сможет повторить обновление.
    if updater::read_state(history_db).applying_version.is_some() {
        updater::clear_applying_logged(history_db);
    }
    // 1. Если в state уже знаем про более свежий релиз — эмитим
    //    `update://available` сразу, чтобы UI получил баннер до
    //    первой фоновой проверки (которая через 60 секунд).
    //    `cached_pending_update` сам фильтрует applying_version,
    //    так что available + applying для одной версии не конфликтуют.
    if let Some(info) = updater::cached_pending_update(history_db) {
        // UI-событие best-effort: если фронтенд не подписан, баннер появится
        // на первой фоновой проверке.
        let _ = app.handle().emit("update://available", info);
    }
    // 2. Фоновый чекер с exponential backoff.
    spawn_update_checker(app.handle().clone(), Arc::clone(history_db));
}

/// Скачивает модель активного движка и создаёт engine в фоне (строго
/// последовательно: сначала модель на диске, затем `ArcanaEngine::new`), затем
/// подписывает event-loop и предзагружает дополнительные модели.
fn spawn_engine_loader(
    app_handle: tauri::AppHandle,
    engine_state: EngineState,
    config: CoreConfig,
    window_visible: Arc<AtomicBool>,
    window_focused: Arc<AtomicBool>,
    engine_fallback: Option<(String, String)>,
) {
    let active_transcriber = config.transcriber.as_str().to_string();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = models::download::ensure_active_model(&active_transcriber, &app_handle).await {
            tracing::error!("Не удалось подготовить модель для '{}': {}", active_transcriber, e);
            // Парсим строку ошибки в ApiError — формат events.rs::EngineEvent::Error
            // ожидает frontend; UI получит правильный kind (DiskSpace / Network / ModelLoad)
            // и подходящий hint.
            let api_err = ApiError::from_message(&format!("Не удалось скачать модель: {}", e));
            // UI-событие best-effort; сама ошибка уже залогирована выше.
            let _ = app_handle.emit("engine://error", &api_err);
            return;
        }

        let result =
            tokio::task::spawn_blocking(move || ArcanaEngine::new(config, window_visible, window_focused)).await;

        match result {
            Ok(Ok(engine)) => {
                // Подписываемся на события ПЕРЕД set, пока есть ownership
                let rx = engine.subscribe();
                // OnceLock ставится один раз за жизнь процесса; Err = уже установлен.
                let _ = engine_state.set(engine);
                tracing::info!("Engine готов к работе");
                // UI-событие best-effort: Err = нет окна/подписчика, не ошибка.
                let _ = app_handle.emit("engine://model-loaded", serde_json::json!({}));

                // Если при старте сработал auto-fallback на дефолтный движок — сообщаем UI,
                // чтобы тот показал toast «движок X недоступен, используется Y».
                if let Some((original, fallback)) = engine_fallback {
                    // UI-событие best-effort: Err = нет окна/подписчика, не ошибка.
                    let _ = app_handle.emit(
                        "engine://fallback",
                        serde_json::json!({ "original": original, "fallback": fallback }),
                    );
                }

                // Предзагрузка дополнительных моделей в фоне
                spawn_model_preload(&app_handle, &engine_state);

                // Event loop: пробрасываем события engine → фронтенд
                tokio::spawn(run_engine_event_loop(app_handle.clone(), engine_state.clone(), rx));
            }
            Ok(Err(e)) => {
                tracing::error!("Ошибка создания engine: {}", e);
                // `e` тут — `ArcanaError`, поэтому конвертим напрямую через from_arcana
                // (точнее чем from_message — не теряем kind на парсинге строки).
                let api_err = ApiError::from_arcana(&e);
                // UI-событие best-effort; сама ошибка уже залогирована выше.
                let _ = app_handle.emit("engine://error", &api_err);
            }
            Err(e) => {
                tracing::error!("Ошибка загрузки: {:?}", e);
            }
        }
    });
}

/// Предзагружает в фоне дополнительные модели из `config.preload_models` — каждую в
/// своём `spawn_blocking`, чтобы не блокировать. На успех эмитит `engine://model-
/// preloaded`. Вынесено из `spawn_engine_loader` ради снятия глубокой вложенности
/// (был nesting 6). Async/Tauri-bound — проверяется live-verify, не юнитом.
fn spawn_model_preload(app_handle: &tauri::AppHandle, engine_state: &EngineState) {
    if engine_state.get().is_none() {
        return;
    }
    let preload_list: Vec<_> = arcanaglyph_core::CoreConfig::load()
        .ok()
        .map(|c| c.preload_models)
        .unwrap_or_default();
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

/// Создаёт иконку в системном трее (и скрывает её, если выключена в настройках).
fn init_tray(app: &tauri::App) {
    if let Err(e) = tray::create_tray(app) {
        tracing::error!("Не удалось создать иконку в трее: {}", e);
    }

    // Скрываем иконку трея если выключена в настройках
    if !CoreConfig::load().map(|c| c.show_tray).unwrap_or(true) {
        tray::set_tray_visible(app.handle(), false);
    }
}

/// Создаёт виджет записи программно (для точного контроля размера) и позиционирует
/// его по `widget_position`.
fn build_recording_widget(app: &tauri::App, widget_position: &str) {
    let widget_width = arcanaglyph_core::config::WIDGET_WIDTH;
    let widget_height = arcanaglyph_core::config::WIDGET_HEIGHT;
    let mut builder = tauri::WebviewWindowBuilder::new(app, "widget", tauri::WebviewUrl::App("widget.html".into()))
        // Title используется GNOME-расширением arcanaglyph-widget@arfi.tech
        // для идентификации именно этого окна (wm_class общий с главным).
        .title("ArcanaGlyph Recording Widget")
        .inner_size(widget_width, widget_height)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .visible(false)
        .focusable(false)
        .skip_taskbar(true);

    // Позиционируем виджет по выбору пользователя (config.widget_position).
    // На Wayland mutter может проигнорировать приложенческое позиционирование
    // (security-model `xdg_toplevel`) — это ожидаемо, в UI показывается хинт.
    if let Some(monitor) = app.primary_monitor().ok().flatten() {
        let screen = monitor.size();
        let scale = monitor.scale_factor();
        let (x, y) = arcanaglyph_core::config::widget_position_xy(WidgetPosition {
            pos: widget_position,
            screen_w: screen.width as f64 / scale,
            screen_h: screen.height as f64 / scale,
            widget_w: widget_width,
            widget_h: widget_height,
        });
        builder = builder.position(x, y);
    }

    if let Err(e) = builder.build() {
        tracing::error!("Не удалось создать виджет записи: {}", e);
    }
}

/// Регистрирует одну горячую клавишу: разбирает строку в `Shortcut` и передаёт
/// её в `register`, логируя исход. Регистрация приходит замыканием, поэтому
/// разбор и ветвление по ошибкам проверяются юнит-тестом без живого Tauri App.
fn register_one_hotkey<E: std::fmt::Display>(
    hotkey: &str,
    register: impl FnOnce(tauri_plugin_global_shortcut::Shortcut) -> Result<(), E>,
) {
    match hotkey.parse::<tauri_plugin_global_shortcut::Shortcut>() {
        Ok(shortcut) => match register(shortcut) {
            Ok(()) => tracing::info!("Горячая клавиша '{}' зарегистрирована", hotkey),
            Err(e) => {
                tracing::error!("Не удалось зарегистрировать горячую клавишу '{}': {}", hotkey, e)
            }
        },
        Err(e) => tracing::error!("Невалидная горячая клавиша '{}': {}", hotkey, e),
    }
}

/// Регистрирует глобальные горячие клавиши через tauri-plugin-global-shortcut
/// (trigger + опциональная пауза).
fn register_app_hotkeys(app: &tauri::App, hotkey: &str, hotkey_pause: &str) {
    // Регистрируем глобальные горячие клавиши
    register_one_hotkey(hotkey, |shortcut| app.global_shortcut().register(shortcut));

    // Регистрируем горячую клавишу паузы (если задана)
    if !hotkey_pause.is_empty() {
        register_one_hotkey(hotkey_pause, |shortcut| app.global_shortcut().register(shortcut));
    }
}

// Авторегистрация горячих клавиш в GNOME (Wayland И X11) при первом запуске.
// Запускаем на любом GNOME-сеансе:
// - на Wayland tauri-plugin-global-shortcut вообще не работает (нет X11);
// - на X11+GNOME он часто не получает event'ы (mutter их перехватывает).
// Нативные GNOME custom-keybindings → ag-trigger → UDP — единственный
// надёжный путь для GNOME. Для не-GNOME DE (KDE/i3/sway) этот блок просто
// тихо отвалится с ошибкой gsettings — там нужно настраивать вручную.
#[cfg(target_os = "linux")]
fn ensure_gnome_hotkeys(hotkey: &str, hotkey_pause: &str) {
    use crate::commands::hotkeys::{
        binding_is_empty, command_is_legacy, gsettings_get_keybinding, kick_xkb_on_x11, register_gnome_hotkeys,
    };

    if hotkey.is_empty() {
        return;
    }

    // Проверяем, зарегистрированы ли уже наши хоткеи. Перерегистрируем если
    // отсутствует ЛЮБОЙ из четырёх slots — особенно cyr-варианты, которые
    // могли не быть созданы старой версией кода без mapping для grave.
    let probe =
        |slot: &str| -> bool { gsettings_get_keybinding(slot, "binding").is_none_or(|v| binding_is_empty(v.trim())) };
    // Миграция со старого механизма: до перехода на Unix-сокет command хоткея
    // указывал на bash-скрипт ag-trigger (UDP :9002). Теперь это `<exe> --trigger`.
    // Если в slot осталась старая форма — принудительно перерегистрируем, иначе
    // обновившийся пользователь продолжил бы дёргать удалённый скрипт.
    let cmd_outdated =
        |slot: &str| -> bool { gsettings_get_keybinding(slot, "command").is_some_and(|v| command_is_legacy(&v)) };
    let needs_register = probe("arcanaglyph-trigger")
        || probe("arcanaglyph-trigger-cyr")
        || probe("arcanaglyph-pause")
        || probe("arcanaglyph-pause-cyr")
        || cmd_outdated("arcanaglyph-trigger")
        || cmd_outdated("arcanaglyph-pause");
    if needs_register {
        tracing::info!("Регистрирую глобальные горячие клавиши в GNOME...");
        if let Err(e) = register_gnome_hotkeys(hotkey.to_string(), hotkey_pause.to_string()) {
            tracing::warn!("Не удалось зарегистрировать GNOME-хоткеи (не GNOME?): {}", e);
        }
    }

    // Пинок XKB на X11+GNOME: без него кириллические keybindings не срабатывают
    // до ручного переключения раскладки (детали — в `kick_xkb_on_x11`).
    kick_xkb_on_x11();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn test_register_one_hotkey_registers_valid_shortcut() {
        // Валидный хоткей доходит до регистрации уже разобранным в Shortcut.
        let registered = RefCell::new(Vec::new());
        register_one_hotkey("Ctrl+Shift+A", |shortcut| {
            registered.borrow_mut().push(shortcut);
            Ok::<(), &str>(())
        });

        let expected = "Ctrl+Shift+A"
            .parse::<tauri_plugin_global_shortcut::Shortcut>()
            .expect("хоткей должен разбираться");
        assert_eq!(*registered.borrow(), vec![expected]);
    }

    #[test]
    fn test_register_one_hotkey_skips_register_for_invalid_shortcut() {
        // Невалидная строка не должна доходить до регистрации.
        let called = RefCell::new(false);
        register_one_hotkey("не-хоткей", |_| {
            *called.borrow_mut() = true;
            Ok::<(), &str>(())
        });

        assert!(
            !*called.borrow(),
            "register не должен вызываться для невалидного хоткея"
        );
    }

    #[test]
    fn test_register_one_hotkey_keeps_going_on_register_error() {
        // Ошибка регистрации только логируется: попытка одна, паники нет.
        let attempts = RefCell::new(0);
        register_one_hotkey("Ctrl+Shift+A", |_| {
            *attempts.borrow_mut() += 1;
            Err::<(), &str>("занято")
        });

        assert_eq!(*attempts.borrow(), 1);
    }
}
