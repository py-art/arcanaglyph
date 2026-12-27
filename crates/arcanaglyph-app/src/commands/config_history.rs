// crates/arcanaglyph-app/src/commands/config_history.rs
//
// Команды для работы с конфигом (load/save с применением hot-reload эффектов:
// autostart / tray visibility / widget position), фильтр истории, выбор языка,
// CRUD по истории транскрипций, экспорт, retranscribe, get_audio_data.

use super::hotkeys::{HotkeyBindings, HotkeyState, apply_plugin_hotkeys, parse_shortcuts_strict};
use super::{EngineState, get_engine};
use crate::setup::bootstrap::set_autostart;
use crate::tray;
use arcanaglyph_core::CoreConfig;
use arcanaglyph_core::config::{TranscriberType, WidgetPosition};
use arcanaglyph_core::history::{HistoryDB, HistoryEntry};
use std::sync::Arc;
use tauri::Manager;

/// Текст ошибки, когда запись истории с указанным `recording_id` не найдена.
const RECORDING_NOT_FOUND: &str = "Запись не найдена";
/// Сколько последних записей просматривать при поиске записи для retranscribe.
const LOOKUP_LIMIT_RETRANSCRIBE: u32 = 1_000;
/// Сколько последних записей просматривать при поиске записи для воспроизведения.
const LOOKUP_LIMIT_AUDIO_DATA: u32 = 100_000;

/// Декодирует сырой PCM s16le (little-endian) в сэмплы i16. Неполный хвостовой
/// байт игнорируется (`as_chunks`). Чистая функция — вынесена для тестируемости.
fn decode_pcm_i16le(raw: &[u8]) -> Vec<i16> {
    raw.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c)).collect()
}

/// Находит запись истории по `recording_id` (среди первых `limit`) и проверяет
/// наличие аудиофайла на диске. `missing_msg` — текст ошибки, если аудио удалён.
/// Общий пролог `retranscribe` / `get_audio_data`; возвращает owned-запись
/// (`into_iter` без клона).
fn find_recording_with_audio(
    db: &HistoryDB,
    recording_id: i64,
    limit: u32,
    missing_msg: &str,
) -> Result<HistoryEntry, String> {
    let entries = db.query(0, limit, 0).map_err(|e| e.to_string())?.0;
    let entry = entries
        .into_iter()
        .find(|e| e.recording.id == recording_id)
        .ok_or(RECORDING_NOT_FOUND)?;
    if !entry.audio_exists {
        return Err(missing_msg.to_string());
    }
    Ok(entry)
}

/// Tauri-команда: загрузить текущую конфигурацию
#[tauri::command]
pub fn load_config() -> Result<serde_json::Value, String> {
    let config = CoreConfig::load().map_err(|e| e.to_string())?;
    serde_json::to_value(&config).map_err(|e| e.to_string())
}

/// Tauri-команда: сохранить конфигурацию и применить к движку
#[tauri::command]
pub fn save_config(
    config: serde_json::Value,
    app: tauri::AppHandle,
    engine: tauri::State<'_, EngineState>,
) -> Result<(), String> {
    let _ = get_engine; // silence unused warning when engine не используется в feature-set
    let config: CoreConfig = serde_json::from_value(config).map_err(|e| format!("Ошибка парсинга конфига: {}", e))?;

    // Горячие клавиши: валидируем строки и перерегистрируем их в
    // tauri-plugin-global-shortcut ДО сохранения конфига (см. doc хелпера).
    let new_bindings = parse_shortcuts_strict(&config.hotkey, &config.hotkey_pause)?;
    let hotkey_state = app.try_state::<HotkeyState>();
    let old_bindings = hotkey_state.as_ref().map(|s| s.snapshot()).unwrap_or_default();
    let hotkeys_changed = apply_hotkeys_before_save(
        &app,
        hotkey_state.as_ref().map(|s| s.inner()),
        old_bindings,
        new_bindings,
    )?;

    if let Err(e) = config.save() {
        // Сохранение конфига не удалось — откатываем уже применённые хоткеи,
        // чтобы рантайм и БД не разъехались (при рестарте вернулись бы старые).
        if hotkeys_changed {
            rollback_hotkeys(
                &app,
                hotkey_state.as_ref().map(|s| s.inner()),
                old_bindings,
                new_bindings,
            );
        }
        return Err(e.to_string());
    }

    // Управляем автозапуском
    set_autostart(config.autostart);

    // Управляем видимостью трея
    tray::set_tray_visible(&app, config.show_tray);

    apply_widget_position(&app, &config);
    update_engine_config(engine, config);
    Ok(())
}

/// Репозиционирует виджет на лету и пишет позицию в gsettings GNOME-расширения.
/// Best-effort: ошибки позиционирования не фатальны (на Wayland mutter может
/// проигнорировать set_position), конфиг уже сохранён.
fn apply_widget_position(app: &tauri::AppHandle, config: &CoreConfig) {
    // Репозиционируем виджет если он создан — на лету, без рестарта приложения.
    // На Wayland set_position может быть проигнорирован mutter'ом — это ожидаемо.
    if let Some(w) = app.get_webview_window("widget")
        && let Ok(Some(monitor)) = w.primary_monitor()
    {
        let screen = monitor.size();
        let scale = monitor.scale_factor();
        let (x, y) = arcanaglyph_core::config::widget_position_xy(WidgetPosition {
            pos: &config.widget_position,
            screen_w: screen.width as f64 / scale,
            screen_h: screen.height as f64 / scale,
            widget_w: arcanaglyph_core::config::WIDGET_WIDTH,
            widget_h: arcanaglyph_core::config::WIDGET_HEIGHT,
        });
        // Косметика: позиция виджета best-effort (на Wayland её может проигнорировать mutter,
        // см. комментарий выше) — конфиг уже сохранён.
        let _ = w.set_position(tauri::LogicalPosition::new(x, y));
    }

    // Wayland-путь: пишем позицию в gsettings нашего GNOME-расширения.
    // Если расширение установлено и включено — оно сразу подхватит и переместит
    // окно. Если нет — gsettings вернёт ошибку, игнорируем (для X11/non-GNOME
    // эта запись просто бессмысленна, но безвредна).
    let _ = std::process::Command::new("gsettings")
        .args([
            "set",
            "org.gnome.shell.extensions.arcanaglyph-widget",
            "position",
            &config.widget_position,
        ])
        .output();
}

/// Обновляет конфиг движка и при смене активного движка запускает eager-preload
/// новой модели в фоне.
fn update_engine_config(engine: tauri::State<'_, EngineState>, config: CoreConfig) {
    let Some(e) = engine.get() else {
        return;
    };
    let prev_transcriber = e.active_transcriber_type();
    let new_transcriber = config.transcriber.clone();
    e.update_config(config);

    // Eager-preload: если активный движок изменился — грузим новую модель в фоне
    // СРАЗУ (не дожидаясь первого Ctrl+Ё). preload_model сам эмитит ModelLoading и
    // ModelLoaded → frontend обновит top-status и блокирует mic-btn на время загрузки.
    // Это убирает тот баг, когда top-status горел «Готов» пока на самом деле модель
    // ещё не была в памяти и trigger() лениво её догружал на 10-20с.
    if prev_transcriber == new_transcriber {
        return;
    }
    let engine_state: EngineState = engine.inner().clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = tokio::task::spawn_blocking(move || {
            if let Some(e) = engine_state.get()
                && let Err(err) = e.preload_model(&new_transcriber)
            {
                tracing::warn!("Eager preload '{:?}' не удалась: {}", new_transcriber, err);
            }
        })
        .await
        {
            tracing::warn!("Eager preload завершился с ошибкой: {}", e);
        }
    });
}

/// Применяет новые хоткеи перед сохранением конфига: перерегистрирует
/// изменившиеся слоты в tauri-plugin-global-shortcut и обновляет managed-state.
/// При невалидном/занятом сочетании возвращает понятную ошибку — конфиг в БД
/// остаётся прежним, старые рабочие хоткеи восстановлены (не оставляем UI без
/// управления). Возвращает `true`, если сочетания изменились и применены
/// (нужно для отката при ошибке сохранения конфига).
fn apply_hotkeys_before_save(
    app: &tauri::AppHandle,
    state: Option<&HotkeyState>,
    old: HotkeyBindings,
    new: HotkeyBindings,
) -> Result<bool, String> {
    // Без managed-state (не бывает в проде) регистрировать некуда — валидация
    // уже выполнена вызывающим.
    let Some(state) = state else {
        return Ok(false);
    };
    // apply_plugin_hotkeys сам пропускает неизменные слоты (сравнение Shortcut).
    apply_plugin_hotkeys(app, old, new)?;
    if old == new {
        return Ok(false);
    }
    state.replace(new);
    Ok(true)
}

/// Откатывает хоткеи к прежним сочетаниям при ошибке сохранения конфига.
fn rollback_hotkeys(app: &tauri::AppHandle, state: Option<&HotkeyState>, old: HotkeyBindings, new: HotkeyBindings) {
    let Some(state) = state else {
        return;
    };
    if let Err(e) = apply_plugin_hotkeys(app, new, old) {
        tracing::error!(
            "Не удалось откатить горячие клавиши после ошибки сохранения конфига: {}",
            e
        );
    }
    state.replace(old);
}

/// Загружает конфиг, применяет мутацию одного поля и сохраняет. Общий путь для
/// команд вида «сохранить настройку» (load → mutate → save).
fn mutate_config(mutate: impl FnOnce(&mut CoreConfig)) -> Result<(), String> {
    let mut cfg = CoreConfig::load().map_err(|e| e.to_string())?;
    mutate(&mut cfg);
    cfg.save().map_err(|e| e.to_string())
}

/// Tauri-команда: сохранить выбранный период фильтра истории (без применения к движку)
#[tauri::command]
pub fn set_history_filter(secs: u64) -> Result<(), String> {
    mutate_config(|cfg| cfg.history_filter_secs = secs)
}

/// Tauri-команда: сохранить выбранный язык интерфейса (без применения к движку)
#[tauri::command]
pub fn set_language(lang: String) -> Result<(), String> {
    mutate_config(|cfg| cfg.language = lang)
}

/// Tauri-команда: получить историю транскрибаций
#[tauri::command]
pub fn get_history(
    since_secs: u64,
    limit: u32,
    offset: u32,
    db: tauri::State<'_, Arc<HistoryDB>>,
) -> Result<serde_json::Value, String> {
    let since_timestamp = if since_secs == 0 {
        0 // Все записи
    } else {
        chrono::Utc::now().timestamp() - since_secs as i64
    };
    let (entries, total) = db.query(since_timestamp, limit, offset).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "entries": entries, "total": total }))
}

/// Tauri-команда: удалить запись из истории
#[tauri::command]
pub fn delete_history_entry(recording_id: i64, db: tauri::State<'_, Arc<HistoryDB>>) -> Result<(), String> {
    db.delete_recording(recording_id).map_err(|e| e.to_string())
}

/// Tauri-команда: очистить всю историю
#[tauri::command]
pub fn clear_history(db: tauri::State<'_, Arc<HistoryDB>>) -> Result<(), String> {
    db.clear().map_err(|e| e.to_string())
}

/// Tauri-команда: экспорт истории в файл (txt или csv)
#[tauri::command]
pub fn export_history(format: String, db: tauri::State<'_, Arc<HistoryDB>>) -> Result<String, String> {
    let content = db.export(&format).map_err(|e| e.to_string())?;
    let ext = if format == "csv" { "csv" } else { "txt" };
    let date = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
    let filename = format!("arcanaglyph-history-{}.{}", date, ext);

    // Сохраняем в ~/Downloads/ или ~/
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .ok_or("Не удалось определить директорию для сохранения")?;
    let path = dir.join(&filename);
    std::fs::write(&path, &content).map_err(|e| format!("Ошибка записи файла: {}", e))?;

    Ok(path.to_string_lossy().to_string())
}

/// Загружает PCM-семплы записи с диска: находит запись (с проверкой наличия аудио
/// на диске), читает файл и декодирует s16le mono. Вынесено из `retranscribe`.
async fn load_recording_samples(db: &HistoryDB, recording_id: i64) -> Result<Vec<i16>, String> {
    let entry = find_recording_with_audio(
        db,
        recording_id,
        LOOKUP_LIMIT_RETRANSCRIBE,
        "Аудиофайл удалён — повторная транскрибация невозможна",
    )?;
    let raw_bytes = tokio::fs::read(&entry.recording.audio_path)
        .await
        .map_err(|e| format!("Не удалось прочитать аудио: {}", e))?;
    Ok(decode_pcm_i16le(&raw_bytes))
}

/// Проверяет, что у записи ещё нет транскрибации моделью `model_name`. Вынесено
/// из `retranscribe` — убирает ветвление get_transcriptions + any из оркестратора.
fn ensure_not_duplicate(db: &HistoryDB, recording_id: i64, model_name: &str) -> Result<(), String> {
    let existing = db.get_transcriptions(recording_id).map_err(|e| e.to_string())?;
    if existing.iter().any(|t| t.model_name == model_name) {
        return Err(format!("Запись уже распознана моделью {}", model_name));
    }
    Ok(())
}

/// Проверяет, что модель для движка `transcriber_type` установлена на диске, и
/// возвращает понятную русскую ошибку, если модель не скачана/повреждена.
/// Путь берётся из конфига (`config_model_path`), порог размера главного файла —
/// из реестра моделей (`expected_min_size_bytes`). Чистая по отношению к Tauri —
/// тестируется с временными путями.
fn ensure_model_installed(config: &CoreConfig, transcriber_type: &str) -> Result<(), String> {
    let Some(model_path) = crate::models::installed::config_model_path(config, transcriber_type) else {
        return Err(format!("Неизвестный тип транскрайбера: '{}'", transcriber_type));
    };
    let filename = model_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let min_size = arcanaglyph_core::transcription_models::find_by_type_and_filename(transcriber_type, filename)
        .and_then(|m| m.expected_min_size_bytes);
    if !crate::models::installed::is_model_installed(model_path, transcriber_type, min_size) {
        return Err(format!(
            "Модель для движка '{}' не установлена — скачайте её в Настройках → Модели",
            transcriber_type
        ));
    }
    Ok(())
}

/// Tauri-команда: повторно транскрибировать запись другой моделью.
///
/// `allow`'ы нужны для сборок с уменьшенным набором features (например `--no-default-features`),
/// где после раннего возврата ошибки оставшийся код становится статически unreachable.
#[tauri::command]
#[allow(unreachable_code, unused_variables)]
pub async fn retranscribe(
    recording_id: i64,
    transcriber_type: String,
    db: tauri::State<'_, Arc<HistoryDB>>,
) -> Result<serde_json::Value, String> {
    // Ранний выход, если запрошенный движок не включён в текущую сборку.
    // Это убирает unreachable-предупреждения при сборках с уменьшенным набором features
    // и даёт пользователю понятную ошибку до чтения аудиофайла.
    if !TranscriberType::compiled_engines()
        .iter()
        .any(|e| e.as_str() == transcriber_type)
    {
        return Err(format!(
            "Движок '{}' недоступен в этой сборке — пересоберите с соответствующей cargo feature",
            transcriber_type
        ));
    }

    // Тип движка и наличие модели проверяем до чтения аудиофайла.
    let t_type =
        TranscriberType::from_id(&transcriber_type).ok_or_else(|| "Неизвестный тип транскрайбера".to_string())?;
    let config = arcanaglyph_core::CoreConfig::load().map_err(|e| e.to_string())?;
    ensure_model_installed(&config, &transcriber_type)?;

    // Загружаем PCM-семплы записи (find + read + decode вынесены в helper).
    let samples = load_recording_samples(&db, recording_id).await?;

    // Имя модели — через единый резолвер в core (без дубля match по типам).
    let model_name = config.model_name_for(&t_type);

    // Проверяем, нет ли уже транскрибации этой моделью.
    ensure_not_duplicate(&db, recording_id, &model_name)?;

    // Создаём транскрайбер через единую фабрику в core (без дубля cfg-match).
    // sr во всех движках = config.sample_rate.
    let transcriber = arcanaglyph_core::transcriber::build_transcriber(&config, &t_type).map_err(|e| e.to_string())?;
    let sr = config.sample_rate;

    // Транскрибируем
    let text = tokio::task::spawn_blocking(move || transcriber.transcribe(&samples, sr))
        .await
        .map_err(|e| format!("{:?}", e))?
        .map_err(|e| e.to_string())?;

    if text.is_empty() {
        return Err("Распознавание вернуло пустой результат".to_string());
    }

    // Сохраняем в БД
    db.add_transcription(recording_id, &text, &model_name, t_type.as_str())
        .map_err(|e| e.to_string())?;

    Ok(serde_json::json!({ "text": text, "model_name": model_name }))
}

/// Tauri-команда: получить аудиоданные записи для воспроизведения (base64)
#[tauri::command]
pub fn get_audio_data(recording_id: i64, db: tauri::State<'_, Arc<HistoryDB>>) -> Result<serde_json::Value, String> {
    use base64::Engine;

    let entry = find_recording_with_audio(&db, recording_id, LOOKUP_LIMIT_AUDIO_DATA, "Аудиофайл удалён")?;

    let raw_bytes =
        std::fs::read(&entry.recording.audio_path).map_err(|e| format!("Не удалось прочитать аудио: {}", e))?;

    let b64 = base64::engine::general_purpose::STANDARD.encode(&raw_bytes);

    let config = CoreConfig::load().map_err(|e| e.to_string())?;

    Ok(serde_json::json!({
        "data": b64,
        "sample_rate": config.sample_rate,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcanaglyph_core::history::test_fixtures::temp_history_db;

    /// App на MockRuntime с управляемым `Arc<HistoryDB>`: команды принимают
    /// `tauri::State<'_, Arc<HistoryDB>>`, которому не нужен живой дисплей/окно.
    /// App держим живым в тесте, пока нужен state.
    fn mock_app_with_db(db: HistoryDB) -> tauri::App<tauri::test::MockRuntime> {
        let app = tauri::test::mock_app();
        app.manage(Arc::new(db));
        app
    }

    #[test]
    fn test_decode_pcm_i16le() {
        // Пусто → пусто.
        assert_eq!(decode_pcm_i16le(&[]), Vec::<i16>::new());
        // LE-пары: 0x0001 = 1, 0xFFFF = -1, 0x8000 = i16::MIN.
        assert_eq!(
            decode_pcm_i16le(&[0x01, 0x00, 0xFF, 0xFF, 0x00, 0x80]),
            vec![1, -1, i16::MIN]
        );
        // Неполный хвостовой байт игнорируется (chunks_exact).
        assert_eq!(decode_pcm_i16le(&[0x01, 0x00, 0x7F]), vec![1]);
    }

    /// `get_history` читает историю из управляемого `Arc<HistoryDB>` и отдаёт
    /// фронту JSON `{ entries, total }` (без фильтра по времени: since_secs = 0).
    #[test]
    fn get_history_returns_entries_and_total_from_db() {
        let (db, dir) = temp_history_db("get_history");
        let rec = db.add_recording("/tmp/a.raw", 5).unwrap();
        db.add_transcription(rec, "привет мир", "gigaam-v3", "gigaam").unwrap();

        let app = mock_app_with_db(db);
        let json = get_history(0, 10, 0, app.state()).expect("get_history");

        assert_eq!(json["total"], 1);
        assert_eq!(json["entries"][0]["recording"]["id"], rec);
        assert_eq!(json["entries"][0]["transcriptions"][0]["text"], "привет мир");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `delete_history_entry` удаляет запись (и каскадом её транскрибации) из БД.
    #[test]
    fn delete_history_entry_removes_recording() {
        let (db, dir) = temp_history_db("delete_entry");
        let rec = db.add_recording("/tmp/b.raw", 3).unwrap();
        db.add_transcription(rec, "текст", "m", "gigaam").unwrap();

        let app = mock_app_with_db(db);
        delete_history_entry(rec, app.state()).expect("delete_history_entry");

        let (entries, total) = app.state::<Arc<HistoryDB>>().query(0, 10, 0).expect("query");
        assert_eq!(total, 0);
        assert!(entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `clear_history` очищает всю историю одним вызовом.
    #[test]
    fn clear_history_empties_db() {
        let (db, dir) = temp_history_db("clear_history");
        db.add_recording("/tmp/c1.raw", 1).unwrap();
        db.add_recording("/tmp/c2.raw", 2).unwrap();

        let app = mock_app_with_db(db);
        clear_history(app.state()).expect("clear_history");

        let (_, total) = app.state::<Arc<HistoryDB>>().query(0, 10, 0).expect("query");
        assert_eq!(total, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `get_audio_data` без валидной записи возвращает понятную ошибку и не
    /// доходит до чтения конфига/аудио (успешный путь требует CoreConfig::load
    /// из реального XDG-конфига → live-verify).
    #[test]
    fn get_audio_data_errors_for_unknown_or_missing_audio() {
        let (db, dir) = temp_history_db("audio_data_errors");
        let app = mock_app_with_db(db);

        assert_eq!(get_audio_data(999, app.state()).unwrap_err(), "Запись не найдена");

        let rec = app
            .state::<Arc<HistoryDB>>()
            .add_recording("/tmp/nope_arcanaglyph.wav", 1)
            .unwrap();
        assert_eq!(get_audio_data(rec, app.state()).unwrap_err(), "Аудиофайл удалён");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `find_recording_with_audio` различает три исхода: запись не найдена,
    /// запись есть но аудио удалено, запись с аудио на диске.
    #[test]
    fn find_recording_with_audio_distinguishes_outcomes() {
        let (db, dir) = temp_history_db("find_audio");

        assert_eq!(
            find_recording_with_audio(&db, 42, 100, "Аудио удалено").unwrap_err(),
            "Запись не найдена"
        );

        let missing = db.add_recording("/tmp/nope_arcanaglyph.wav", 1).unwrap();
        assert_eq!(
            find_recording_with_audio(&db, missing, 100, "Аудио удалено").unwrap_err(),
            "Аудио удалено"
        );

        let audio_path = dir.join("real.raw");
        std::fs::write(&audio_path, [0u8, 1]).unwrap();
        let ok = db.add_recording(audio_path.to_str().unwrap(), 1).unwrap();
        let entry = find_recording_with_audio(&db, ok, 100, "Аудио удалено").expect("entry");
        assert_eq!(entry.recording.id, ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `ensure_not_duplicate` блокирует только уже распознанную модель, а другую
    /// модель для той же записи пропускает.
    #[test]
    fn ensure_not_duplicate_blocks_only_same_model() {
        let (db, dir) = temp_history_db("ensure_dup");
        let rec = db.add_recording("/tmp/d.raw", 1).unwrap();

        ensure_not_duplicate(&db, rec, "gigaam-v3").expect("пока транскрибаций нет");
        db.add_transcription(rec, "t", "gigaam-v3", "gigaam").unwrap();

        let err = ensure_not_duplicate(&db, rec, "gigaam-v3").unwrap_err();
        assert!(err.contains("уже распознана"), "err: {err}");
        ensure_not_duplicate(&db, rec, "whisper-large").expect("другая модель не блокируется");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `load_recording_samples` читает PCM-файл записи и декодирует s16le,
    /// а на несуществующей записи возвращает ошибку, а не пустой вектор.
    #[tokio::test]
    async fn load_recording_samples_reads_and_decodes_pcm() {
        let (db, dir) = temp_history_db("load_samples");
        let audio_path = dir.join("samples.raw");
        std::fs::write(&audio_path, [0x01, 0x00, 0xFF, 0xFF]).unwrap();
        let rec = db.add_recording(audio_path.to_str().unwrap(), 1).unwrap();

        assert_eq!(load_recording_samples(&db, rec).await.expect("samples"), vec![1, -1]);
        assert!(load_recording_samples(&db, 999).await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ранний выход `retranscribe`: движок, не скомпилированный в сборку,
    /// отвергается до чтения аудио и конфига. В all-engines сборке раннего
    /// выхода нет (все движки доступны) — тест тогда ничего не проверяет.
    #[tokio::test]
    async fn retranscribe_rejects_engine_not_compiled() {
        let Some(uncompiled) = [
            "vosk",
            "whisper",
            "gigaam",
            "gigaam-rnnt",
            "gigaam-v4-ctc",
            "gigaam-v4-rnnt",
            "qwen3asr",
        ]
        .into_iter()
        .find(|id| !TranscriberType::compiled_engines().iter().any(|t| t.as_str() == *id)) else {
            return;
        };

        let (db, dir) = temp_history_db("retranscribe_uncompiled");
        let app = mock_app_with_db(db);
        let err = retranscribe(1, uncompiled.to_string(), app.state()).await.unwrap_err();
        assert!(err.contains("недоступен в этой сборке"), "err: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `ensure_model_installed`: неизвестный тип — ошибка; отсутствующая модель —
    /// понятное сообщение для UI («скачайте её в Настройках → Модели»).
    #[test]
    fn ensure_model_installed_gives_clear_error_for_missing_model() {
        let dir = std::env::temp_dir().join(format!("arcanaglyph_retranscribe_model_missing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Неизвестный тип движка.
        let config = CoreConfig::default();
        let err = ensure_model_installed(&config, "totally-unknown").unwrap_err();
        assert!(err.contains("Неизвестный тип"), "err: {err}");

        // Известный тип, но модели по пути конфига нет.
        let config = CoreConfig {
            gigaam_model_path: dir.join("missing"),
            ..Default::default()
        };
        let err = ensure_model_installed(&config, "gigaam").unwrap_err();
        assert!(err.contains("Модель для движка 'gigaam' не установлена"), "err: {err}");
        assert!(err.contains("Настройках → Модели"), "err: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `ensure_model_installed` пропускает установленную модель: для
    /// скомпилированного gigaam создаём sparse-файл порога размера + vocab.
    #[test]
    fn ensure_model_installed_accepts_installed_model() {
        if !TranscriberType::GigaAm.is_compiled_in() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("arcanaglyph_retranscribe_model_ok_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let Some(min_size) = arcanaglyph_core::transcription_models::find_by_type_and_filename("gigaam", "")
            .and_then(|m| m.expected_min_size_bytes)
        else {
            return;
        };
        // Sparse-файл нужного размера — не занимает места на диске.
        let main_file = std::fs::File::create(dir.join("v3_e2e_ctc.int8.onnx")).unwrap();
        main_file.set_len(min_size).unwrap();
        std::fs::write(dir.join("v3_e2e_ctc_vocab.txt"), b"v").unwrap();

        let config = CoreConfig {
            gigaam_model_path: dir.clone(),
            ..Default::default()
        };
        ensure_model_installed(&config, "gigaam").expect("установленная модель должна приниматься");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
