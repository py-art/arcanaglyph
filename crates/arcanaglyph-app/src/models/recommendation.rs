// crates/arcanaglyph-app/src/models/recommendation.rs
//
// Рекомендация новой модели (вариант A — только своя семья/поставщик) и
// переключение на неё по одной кнопке.
//
// Рекомендации задаются явным списком `MODEL_RECOMMENDATIONS`: рекомендация
// попадает к пользователю только по решению владельца (привязана к обновлению
// приложения), а не просто потому, что модель появилась в реестре. Сейчас
// владелец выбрал GigaAM v4 RNN-T новой моделью по умолчанию, поэтому
// пользователям GigaAM v3 предлагается один раз переключиться на неё.
//
// Отклонённые рекомендации хранятся в HistoryDB (setting
// `model_recommendation_state`, JSON-массив id) — не в CoreConfig, чтобы не
// ломать формат конфига фронтенда.
//
// Команды:
// - `get_model_recommendation` — активная рекомендация (или `null`);
// - `dismiss_model_recommendation` — «не сейчас» (идемпотентно);
// - `apply_model_recommendation` — скачать (при необходимости), загрузить и
//   переключить движок с откатом на прежнюю модель при ошибке.

use super::installed::{config_model_path_mut, is_model_installed};
use super::registry::resolve_model_file_path;
use crate::commands::EngineState;
use arcanaglyph_core::CoreConfig;
use arcanaglyph_core::config::TranscriberType;
use arcanaglyph_core::error::ArcanaError;
use arcanaglyph_core::history::HistoryDB;
use arcanaglyph_core::transcription_models::{self, SpeechModelInfo};
use serde::Serialize;
use std::sync::Arc;

/// Одна рекомендация перехода на другую модель внутри той же семьи.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRecommendation {
    /// Стабильный идентификатор рекомендации (для хранения отказа и вызовов
    /// `dismiss_model_recommendation` / `apply_model_recommendation`).
    pub id: &'static str,
    /// id моделей реестра, для которых рекомендация актуальна (текущая модель
    /// пользователя должна входить в этот список).
    pub from_models: &'static [&'static str],
    /// id целевой модели реестра (например `gigaam-v4-e2e-rnnt`).
    pub to_model: &'static str,
}

/// Активные рекомендации моделей. Порядок записей — приоритет показа (первая
/// подходящая даёт единственный баннер). Сейчас одна рекомендация: пользователям
/// GigaAM v3 (RNN-T или CTC) предлагается перейти на новую дефолтную GigaAM v4
/// RNN-T. Пользователи, у которых уже активна v4 RNN-T, баннер не видят.
pub const MODEL_RECOMMENDATIONS: &[ModelRecommendation] = &[ModelRecommendation {
    id: "gigaam-v4-upgrade",
    from_models: &["gigaam-v3-e2e-rnnt", "gigaam-v3-e2e-ctc"],
    to_model: "gigaam-v4-e2e-rnnt",
}];

/// Ключ настройки в HistoryDB: JSON-массив id отклонённых рекомендаций.
pub(crate) const DISMISSED_SETTING_KEY: &str = "model_recommendation_state";

/// Максимальная разумная длина id рекомендации (защита от мусора из IPC).
const MAX_RECOMMENDATION_ID_LEN: usize = 128;

/// Проверяет, что id рекомендации из IPC корректен: непустой, разумной длины,
/// только `[A-Za-z0-9._-]`. Чистая функция.
pub(crate) fn is_valid_recommendation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_RECOMMENDATION_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Читает список отклонённых id рекомендаций из HistoryDB. Нет записи или
/// битый JSON → пустой список (баннеры не подавлены).
pub(crate) fn read_dismissed(db: &HistoryDB) -> Vec<String> {
    db.get_setting(DISMISSED_SETTING_KEY)
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
}

/// Сериализует список отклонённых id в JSON и сохраняет в HistoryDB.
pub(crate) fn write_dismissed(db: &HistoryDB, ids: &[String]) -> Result<(), ArcanaError> {
    let json = serde_json::to_string(ids)
        .map_err(|e| ArcanaError::Internal(format!("model_recommendation_state serialize: {}", e)))?;
    db.set_setting(DISMISSED_SETTING_KEY, &json)
}

/// Запоминает отказ от рекомендации (идемпотентно: повторный вызов для уже
/// отклонённого id не перезаписывает настройку и не добавляет дубль).
pub(crate) fn dismiss(db: &HistoryDB, recommendation_id: &str) -> Result<(), ArcanaError> {
    let mut ids = read_dismissed(db);
    if ids.iter().any(|id| id == recommendation_id) {
        return Ok(());
    }
    ids.push(recommendation_id.to_string());
    write_dismissed(db, &ids)
}

/// Ищет рекомендацию по id в заданном списке. Чистая функция.
fn find_recommendation<'a>(recommendations: &'a [ModelRecommendation], id: &str) -> Option<&'a ModelRecommendation> {
    recommendations.iter().find(|rec| rec.id == id)
}

/// Выбор активной рекомендации с подменяемым поиском целевой модели (для
/// детерминированных тестов независимо от набора cargo-features). Правила:
/// - текущая модель известна;
/// - id рекомендации не в списке отклонённых;
/// - целевая модель ещё не активна (`to_model != current.id`);
/// - текущая модель входит в `from_models`;
/// - целевая модель доступна в текущей сборке (`lookup` вернул запись);
/// - вариант A: семья И поставщик целевой модели совпадают с текущей;
/// - возвращается первая подходящая (приоритет = порядок списка).
fn select_recommendation_with<'a>(
    recommendations: &'a [ModelRecommendation],
    current: Option<&SpeechModelInfo>,
    dismissed: &[String],
    lookup: &dyn Fn(&str) -> Option<&'static SpeechModelInfo>,
) -> Option<&'a ModelRecommendation> {
    let current = current?;
    for rec in recommendations {
        if dismissed.iter().any(|id| id == rec.id) {
            continue;
        }
        if rec.to_model == current.id {
            continue;
        }
        if !rec.from_models.contains(&current.id) {
            continue;
        }
        let Some(target) = lookup(rec.to_model) else {
            continue;
        };
        if target.family != current.family || target.provider != current.provider {
            continue;
        }
        return Some(rec);
    }
    None
}

/// Выбор активной рекомендации по реальному реестру текущей сборки.
pub(crate) fn select_recommendation<'a>(
    recommendations: &'a [ModelRecommendation],
    current: Option<&SpeechModelInfo>,
    dismissed: &[String],
) -> Option<&'a ModelRecommendation> {
    select_recommendation_with(recommendations, current, dismissed, &|id| {
        transcription_models::find(id)
    })
}

/// JSON-контракт команды `get_model_recommendation` (объект; если рекомендации
/// нет — команда возвращает `null`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ModelRecommendationView {
    /// id рекомендации (для `dismiss_model_recommendation` / `apply_model_recommendation`).
    pub recommendation_id: &'static str,
    /// id целевой модели реестра.
    pub model_id: &'static str,
    /// Строковый id движка целевой модели.
    pub transcriber_type: &'static str,
    /// Отображаемое имя целевой модели.
    pub display_name: &'static str,
    /// Поставщик модели.
    pub provider: &'static str,
    /// Семейство модели.
    pub family: &'static str,
    /// Описание модели.
    pub description: &'static str,
    /// Примерный размер модели.
    pub size: &'static str,
    /// Установлена ли целевая модель на диске (валидные файлы).
    pub installed: bool,
}

/// Собирает view активной рекомендации: выбирает рекомендацию, находит целевую
/// модель в реестре и проверяет её установку на диске. Чистая по логике (кроме
/// проверки файлов через `is_model_installed`). `None` — показывать нечего.
pub(crate) fn build_recommendation_view(
    recommendations: &[ModelRecommendation],
    current: Option<&SpeechModelInfo>,
    dismissed: &[String],
    config: &CoreConfig,
) -> Option<ModelRecommendationView> {
    let rec = select_recommendation(recommendations, current, dismissed)?;
    let target = transcription_models::find(rec.to_model)?;
    let path = resolve_model_file_path(target.transcriber_type, target.default_filename, config);
    let installed = is_model_installed(&path, target.transcriber_type, target.expected_min_size_bytes);
    Some(ModelRecommendationView {
        recommendation_id: rec.id,
        model_id: target.id,
        transcriber_type: target.transcriber_type,
        display_name: target.display_name,
        provider: target.provider,
        family: target.family,
        description: target.description,
        size: target.size,
        installed,
    })
}

/// Проверяет, что рекомендация ещё применима к текущему конфигу, и возвращает
/// целевую модель реестра. Подменяемый `lookup` — для тестов.
fn resolve_applicable_target_with(
    rec: &ModelRecommendation,
    current: Option<&SpeechModelInfo>,
    lookup: &dyn Fn(&str) -> Option<&'static SpeechModelInfo>,
) -> Result<&'static SpeechModelInfo, String> {
    let current = current.ok_or_else(|| "Не удалось определить текущую модель для рекомендации".to_string())?;
    if !rec.from_models.contains(&current.id) {
        return Err("Рекомендация больше не применима к текущей модели".to_string());
    }
    let target = lookup(rec.to_model).ok_or_else(|| "Рекомендуемая модель недоступна в этой сборке".to_string())?;
    if target.id == current.id {
        return Err("Рекомендуемая модель уже используется".to_string());
    }
    if target.family != current.family || target.provider != current.provider {
        return Err("Рекомендация не может переключить на модель другой семьи".to_string());
    }
    Ok(target)
}

/// Проверка применимости рекомендации по реальному реестру сборки.
fn resolve_applicable_target(
    rec: &ModelRecommendation,
    current: Option<&SpeechModelInfo>,
) -> Result<&'static SpeechModelInfo, String> {
    resolve_applicable_target_with(rec, current, &|id| transcription_models::find(id))
}

/// Путь установки целевой модели и признак «уже установлена валидно»:
/// валидный путь из конфига/реестра (`registry::resolve_model_file_path`, тот
/// же источник `installed` в `get_models`), а если его нет — базовая локация
/// для скачивания `models_base_dir/<default_filename>`.
pub(crate) fn resolve_target_install_path(cfg: &CoreConfig, target: &SpeechModelInfo) -> (std::path::PathBuf, bool) {
    let resolved = resolve_model_file_path(target.transcriber_type, target.default_filename, cfg);
    if is_model_installed(&resolved, target.transcriber_type, target.expected_min_size_bytes) {
        return (resolved, true);
    }
    let base_path = cfg.models_base_dir.join(target.default_filename);
    if base_path != resolved && is_model_installed(&base_path, target.transcriber_type, target.expected_min_size_bytes)
    {
        return (base_path, true);
    }
    (base_path, false)
}

/// Собирает новую копию конфига для переключения: `transcriber = target`,
/// поле пути целевого движка = фактический путь установленной модели.
/// Остальные поля (включая пути ПРЕЖНЕЙ модели) сохраняются — старая модель не
/// удаляется и остаётся доступной для возврата. Исключение — Whisper: у Tiny и
/// Large общее поле `whisper_model_path`, прежний файл при этом остаётся на диске.
pub(crate) fn build_switched_config(
    old_cfg: &CoreConfig,
    target: &SpeechModelInfo,
    installed_path: &std::path::Path,
) -> Result<CoreConfig, String> {
    let transcriber =
        TranscriberType::from_id(target.transcriber_type).ok_or_else(|| "Неизвестный движок модели".to_string())?;
    let mut new_cfg = old_cfg.clone();
    new_cfg.transcriber = transcriber;
    let field = config_model_path_mut(&mut new_cfg, target.transcriber_type)
        .ok_or_else(|| "Для движка модели нет поля пути в настройках".to_string())?;
    *field = installed_path.to_path_buf();
    Ok(new_cfg)
}

/// Читает конфиг в blocking-пуле (SQLite — блокирующий вызов, не в async-потоке).
async fn load_config_blocking() -> Result<CoreConfig, String> {
    tokio::task::spawn_blocking(CoreConfig::load)
        .await
        .map_err(|e| format!("Не удалось прочитать настройки: {}", e))?
        .map_err(|e| format!("Не удалось прочитать настройки: {}", e))
}

/// Сохраняет конфиг в blocking-пуле.
async fn save_config_blocking(cfg: CoreConfig) -> Result<(), String> {
    tokio::task::spawn_blocking(move || cfg.save())
        .await
        .map_err(|e| format!("Не удалось сохранить настройки: {}", e))?
        .map_err(|e| format!("Не удалось сохранить настройки: {}", e))
}

/// Tauri-команда: активная рекомендация модели (или `null`). Баннер показывается
/// только при готовом движке (условие плана), читает актуальный конфиг и HistoryDB
/// при каждом вызове.
#[tauri::command]
pub fn get_model_recommendation(
    engine: tauri::State<'_, EngineState>,
    history_db: tauri::State<'_, Arc<HistoryDB>>,
) -> Result<Option<ModelRecommendationView>, String> {
    if engine.get().is_none() {
        return Ok(None);
    }
    let config = CoreConfig::load().map_err(|e| e.to_string())?;
    let current = transcription_models::current_model_from_config(&config);
    let dismissed = read_dismissed(history_db.inner());
    Ok(build_recommendation_view(
        MODEL_RECOMMENDATIONS,
        current,
        &dismissed,
        &config,
    ))
}

/// Tauri-команда: «Не сейчас» — запоминает отказ от рекомендации в HistoryDB
/// (идемпотентно). Валидирует id из IPC.
#[tauri::command]
pub fn dismiss_model_recommendation(
    recommendation_id: String,
    history_db: tauri::State<'_, Arc<HistoryDB>>,
) -> Result<(), String> {
    if !is_valid_recommendation_id(&recommendation_id) {
        return Err("Некорректный идентификатор рекомендации".to_string());
    }
    dismiss(history_db.inner(), &recommendation_id).map_err(|e| e.to_string())
}

/// Гарантирует, что целевая модель рекомендации установлена на диске: если
/// валидных файлов нет — скачивает в базовую локацию (прогресс
/// `download://progress` и `download://complete` эмитятся существующим
/// механизмом) и проверяет результат. Возвращает фактический путь модели.
/// Ошибки — понятный русский текст (без URL).
async fn ensure_recommended_model_installed(
    old_cfg: &CoreConfig,
    target: &'static SpeechModelInfo,
    app: &tauri::AppHandle,
) -> Result<std::path::PathBuf, String> {
    let (install_path, installed) = resolve_target_install_path(old_cfg, target);
    if installed {
        return Ok(install_path);
    }
    if let Err(err) = crate::models::download::download_registry_model(target, &install_path, app).await {
        // Технические детали — в лог; фронтенду понятное русское сообщение без URL.
        tracing::warn!(
            "Не удалось скачать рекомендованную модель '{}' ({:?}): {}",
            target.id,
            err.kind,
            err.detail
        );
        return Err(err.to_string());
    }
    crate::models::download::emit_download_complete(app, target.id);
    if !is_model_installed(&install_path, target.transcriber_type, target.expected_min_size_bytes) {
        return Err(format!(
            "Модель '{}' не прошла проверку после скачивания",
            target.display_name
        ));
    }
    Ok(install_path)
}

/// Переключает готовый движок на новый конфиг с откатом:
/// `update_config(new)` → `preload_model` в `spawn_blocking` → при ошибке
/// `update_config(old)` без сохранения конфига (старая модель остаётся
/// рабочей) → при успехе повторный `update_config(new)` (переключает
/// `active_model` на уже загруженную модель) и `new_cfg.save()`. При ошибке
/// сохранения движок возвращается на старую модель.
async fn switch_ready_engine(
    engine_state: &EngineState,
    old_cfg: CoreConfig,
    new_cfg: CoreConfig,
    new_transcriber: TranscriberType,
    target: &'static SpeechModelInfo,
) -> Result<(), String> {
    let Some(engine_arc) = engine_state.get() else {
        return Err("Движок недоступен во время переключения модели".to_string());
    };
    engine_arc.update_config(new_cfg.clone());
    let load_state = engine_state.clone();
    let load_type = new_transcriber.clone();
    let load_result = tokio::task::spawn_blocking(move || match load_state.get() {
        Some(e) => e.preload_model(&load_type),
        None => Err(ArcanaError::Internal(
            "движок недоступен во время загрузки модели".into(),
        )),
    })
    .await;
    let load_err = match load_result {
        Ok(Ok(_model_name)) => None,
        Ok(Err(err)) => Some(err.to_string()),
        Err(join_err) => Some(format!("задача загрузки завершилась аварийно: {}", join_err)),
    };
    if let Some(detail) = load_err {
        tracing::warn!(
            "Переключение на рекомендованную модель '{}' не удалось ({}) — откат на прежнюю модель",
            target.id,
            detail
        );
        // Старая модель остаётся в пуле/рабочей; конфиг в БД не тронут.
        engine_arc.update_config(old_cfg);
        return Err(format!(
            "Не удалось загрузить модель '{}' — оставлена прежняя модель",
            target.display_name
        ));
    }

    // Успех: повторный update_config переключает active_model на уже
    // загруженную модель (она теперь в пуле), затем фиксируем конфиг в БД.
    engine_arc.update_config(new_cfg.clone());
    if let Err(err) = save_config_blocking(new_cfg).await {
        // Движок уже переключён в памяти — возвращаем старую модель, чтобы
        // состояние совпадало с сохранённым в БД конфигом.
        engine_arc.update_config(old_cfg);
        return Err(err);
    }
    Ok(())
}

/// Tauri-команда: переключиться на рекомендованную модель по одной кнопке.
///
/// Шаги: найти рекомендацию и проверить применимость к текущему конфигу →
/// скачать целевую модель, если её нет на диске (прогресс `download://progress`
/// и `download://complete`) → собрать новую копию конфига (путь старой модели
/// сохраняется) → если движок готов: `update_config(new)` → `preload_model` в
/// `spawn_blocking` → при ошибке откат `update_config(old)` без сохранения
/// конфига; при успехе повторный `update_config(new)` (переключает
/// `active_model` на уже загруженную модель) и сохранение конфига → если движка
/// ещё нет: сохранить конфиг и поднять движок существующим путём
/// (`try_auto_start_after_download`). При ошибке сохранения уже переключённый
/// движок откатывается на старую модель. Возвращает `Ok(())` (JSON `null`).
#[tauri::command]
pub async fn apply_model_recommendation(
    recommendation_id: String,
    app: tauri::AppHandle,
    engine: tauri::State<'_, EngineState>,
) -> Result<(), String> {
    if !is_valid_recommendation_id(&recommendation_id) {
        return Err("Некорректный идентификатор рекомендации".to_string());
    }
    let rec = find_recommendation(MODEL_RECOMMENDATIONS, &recommendation_id)
        .ok_or_else(|| "Рекомендация не найдена".to_string())?;

    let old_cfg = load_config_blocking().await?;
    let current = transcription_models::current_model_from_config(&old_cfg);
    let target = resolve_applicable_target(rec, current)?;

    // Скачиваем целевую модель, только если она ещё не установлена валидно.
    let install_path = ensure_recommended_model_installed(&old_cfg, target, &app).await?;
    let new_cfg = build_switched_config(&old_cfg, target, &install_path)?;
    let new_transcriber =
        TranscriberType::from_id(target.transcriber_type).ok_or_else(|| "Неизвестный движок модели".to_string())?;

    let engine_state: EngineState = engine.inner().clone();
    if engine_state.get().is_none() {
        // Движок ещё не создан (старт не завершён или ошибка): сохраняем конфиг и
        // поднимаем движок существующим идемпотентным путём (он перечитает конфиг).
        save_config_blocking(new_cfg).await?;
        crate::setup::engine_runtime::try_auto_start_after_download(&app);
        return Ok(());
    }

    switch_ready_engine(&engine_state, old_cfg, new_cfg, new_transcriber, target).await?;
    tracing::info!(
        "Модель переключена по рекомендации '{}' на '{}' (старая модель сохранена)",
        rec.id,
        target.id
    );
    Ok(())
}

#[cfg(test)]
#[path = "recommendation_tests.rs"]
mod tests;
