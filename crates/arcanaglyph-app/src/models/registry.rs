// crates/arcanaglyph-app/src/models/registry.rs
//
// Tauri-команды для управления реестром моделей: get_models (с проверкой
// наличия и подбором display-пути), delete_model (удаляет файлы + чистит
// совпадающий путь в config), download_model (старт ручной загрузки из UI).
// Проверка «модель установлена» живёт в нейтральном `installed` (разрыв цикла
// `download ↔ registry`).

use super::download::{DownloadCtx, ModelDownloadSpec, download_model_files};
use super::installed::{config_model_path, config_model_path_mut, is_model_installed};
use arcanaglyph_core::CoreConfig;

/// Резолвит путь к файлу модели для проверки наличия и отображения в UI.
///
/// Для Whisper в реестре две модели (Tiny + Large), но `whisper_model_path` в config
/// один. Если бы для обеих карточек брали config_path, одна показывала бы статус
/// другой (Large card видела бы `ggml-tiny.bin` → размер не совпадает с expected →
/// ложное «Не найдена», хотя файл Large лежит в `models_base_dir/...`). Решение:
/// **для Whisper — всегда `models_base_dir/<default_filename>` per-model**, независимо
/// от config_path (сам config_path engine использует для загрузки активной модели).
///
/// Для Vosk/GigaAM/Qwen3-ASR — одна модель на движок: берём config-путь, а если он
/// пуст — fallback на дефолтную локацию. Чистая функция — тестируема без диска.
pub(crate) fn resolve_model_file_path(
    transcriber_type: &str,
    default_filename: &str,
    config: &CoreConfig,
) -> std::path::PathBuf {
    if transcriber_type == "whisper" {
        return config.models_base_dir.join(default_filename);
    }
    // vosk и неизвестные движки исторически читают `model_path`.
    let config_path = config_model_path(config, transcriber_type).unwrap_or(&config.model_path);
    if config_path.as_os_str().is_empty() {
        config.models_base_dir.join(default_filename)
    } else {
        config_path.to_path_buf()
    }
}

/// Tauri-команда: получить реестр моделей с проверкой наличия файлов.
/// Возвращает ВСЕ известные модели (включая недоступные в текущей сборке) с
/// флагом `available`, чтобы UI мог показать неактивные карточки в disabled-стиле.
///
/// Путь модели резолвится так:
///   1. Если в config'е под движок есть непустой путь — используем его.
///   2. Иначе fallback на `models_base_dir/<default_filename>` из реестра.
/// Это позволяет UI корректно отображать «Установлено» для моделей, чьи файлы
/// физически лежат в дефолтной директории, но config-поле для них пустое
/// (например после `delete_model` который чистит config-путь, или после
/// первой установки `.deb` где config пустой по умолчанию).
#[tauri::command]
pub fn get_models() -> Result<serde_json::Value, String> {
    let config = CoreConfig::load().map_err(|e| e.to_string())?;
    let models = arcanaglyph_core::transcription_models::all_with_availability();
    let result: Vec<_> = models
        .iter()
        .map(|(m, available)| {
            // Резолвим путь к ФАЙЛУ модели (для проверки наличия + UI display) —
            // подробности per-движок в doc `resolve_model_file_path`.
            let resolved_path = resolve_model_file_path(m.transcriber_type, m.default_filename, &config);
            // Файл «установлен» считаем только для доступных движков —
            // нет смысла показывать «зелёную галочку» для модели, которой backend нет.
            let installed =
                *available && is_model_installed(&resolved_path, m.transcriber_type, m.expected_min_size_bytes);
            // Path для UI — если файла нет на диске, отдаём пустую строку. Иначе
            // path input в карточке заполнялся бы дефолтной локацией даже после
            // удаления, что вводит в заблуждение («путь есть, файла нет»).
            let display_path = if installed {
                resolved_path.display().to_string()
            } else {
                String::new()
            };
            serde_json::json!({
                "id": m.id,
                "display_name": m.display_name,
                "provider": m.provider,
                "family": m.family,
                "transcriber_type": m.transcriber_type,
                "default_filename": m.default_filename,
                "description": m.description,
                "size": m.size,
                "download_url": m.download_url,
                "installed": installed,
                "available": *available,
                "path": display_path,
            })
        })
        .collect();
    Ok(serde_json::json!(result))
}

/// Канонизирует `path` и требует, чтобы результат лежал внутри `dir`.
///
/// `delete_model` получает путь по IPC, поэтому без этой проверки можно было бы
/// удалить рекурсивно (`remove_dir_all`) произвольный каталог. Канонизация
/// резолвит `..` и симлинки: ссылка изнутри каталога наружу окажется снаружи и
/// будет отвергнута. Несуществующий путь сюда не попадает — удаление тогда
/// идемпотентно пропускается.
async fn ensure_within_dir(path: &std::path::Path, dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let canonical_path = tokio::fs::canonicalize(path)
        .await
        .map_err(|e| format!("Не удалось канонизировать путь {}: {}", path.display(), e))?;
    let canonical_dir = tokio::fs::canonicalize(dir)
        .await
        .map_err(|e| format!("Не удалось канонизировать каталог {}: {}", dir.display(), e))?;
    if !canonical_path.starts_with(&canonical_dir) {
        return Err(format!(
            "Путь {} находится вне каталога моделей {}",
            path.display(),
            canonical_dir.display()
        ));
    }
    Ok(canonical_path)
}

/// Лексическая нормализация пути: убирает `.` и схлопывает `..` без обращения к ФС.
///
/// Нужна ДО создания каталога: `create_dir_all(base/new/../../etc)` сначала создал бы
/// `new`, а потом вышел бы за пределы каталога моделей. `PathBuf::pop` на корне
/// оставляет корень, поэтому `..` выше `/` не выходит.
fn normalize_lexically(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut normalized = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Ближайший существующий предок `path` в каноническом виде.
///
/// Для ещё не созданного каталога сам путь канонизировать нельзя, а его существующий
/// предок показывает, не ведёт ли путь наружу через симлинк, — это позволяет проверить
/// containment ДО `create_dir_all`.
async fn canonical_existing_ancestor(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let mut candidate = path;
    loop {
        match tokio::fs::canonicalize(candidate).await {
            Ok(canonical) => return Ok(canonical),
            Err(e) => match candidate.parent() {
                Some(parent) => candidate = parent,
                None => {
                    return Err(format!(
                        "Не удалось канонизировать ни одного предка {}: {}",
                        path.display(),
                        e
                    ));
                }
            },
        }
    }
}

/// Проверяет, что каталог скачивания из IPC лежит внутри каталога моделей, и создаёт
/// его. Возвращает канонический путь каталога.
///
/// Проверка в три слоя, чтобы `create_dir_all` не создал ни одного каталога вне базы:
/// лексическая нормализация (`..`), канонизация существующего предка (симлинк) и
/// финальный `ensure_within_dir` уже после создания.
async fn ensure_download_dir_within_models(
    dest_dir: &std::path::Path,
    models_dir: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    tokio::fs::create_dir_all(models_dir)
        .await
        .map_err(|e| format!("Не удалось создать каталог моделей {}: {}", models_dir.display(), e))?;
    let canonical_models = tokio::fs::canonicalize(models_dir).await.map_err(|e| {
        format!(
            "Не удалось канонизировать каталог моделей {}: {}",
            models_dir.display(),
            e
        )
    })?;

    let normalized_models = normalize_lexically(models_dir);
    let normalized = normalize_lexically(dest_dir);
    // dest мог прийти в исходной (возможно, симлинкованной) форме базы или уже в
    // канонической — обе формы приводим к канонической базе.
    let target = if let Ok(rel) = normalized.strip_prefix(&normalized_models) {
        canonical_models.join(rel)
    } else if normalized.starts_with(&canonical_models) {
        normalized
    } else {
        return Err(format!(
            "Каталог {} находится вне каталога моделей {}",
            dest_dir.display(),
            canonical_models.display()
        ));
    };

    // До создания: существующий предок не должен выводить за пределы базы по симлинку.
    let ancestor = canonical_existing_ancestor(&target).await?;
    ensure_within_dir(&ancestor, &canonical_models).await?;

    tokio::fs::create_dir_all(&target)
        .await
        .map_err(|e| format!("Не удалось создать каталог {}: {}", target.display(), e))?;

    // После создания: финальная проверка канонизированного пути.
    ensure_within_dir(&target, &canonical_models).await
}

/// Проверяет, что запрошенный из IPC URL главного файла принадлежит реестровой записи
/// `model_id`, и возвращает эту запись.
///
/// `url` и `dest_dir` приходят из webview: без проверки команда превращается в
/// «скачай произвольный URL в произвольный путь» (CWE-22/918). Единственный легитимный
/// источник URL главного файла — `SpeechModelInfo::download_url`.
fn registry_model_for_url(
    model_id: &str,
    url: &str,
) -> Result<&'static arcanaglyph_core::transcription_models::SpeechModelInfo, String> {
    let model = arcanaglyph_core::transcription_models::find(model_id)
        .ok_or_else(|| format!("Модель '{}' не найдена в реестре", model_id))?;
    if model.download_url != url {
        return Err(format!("URL не совпадает с реестровым для модели '{}'", model_id));
    }
    Ok(model)
}

/// Удаляет файлы модели с диска (idempotent — отсутствие файла не ошибка). Whisper
/// хранит сам `.bin`-файл → `remove_file`; директорные движки (Vosk/GigaAM/Qwen3-ASR)
/// → `remove_dir_all`. Вынесено из `delete_model` ради снижения сложности. Async (fs)
/// — сам не юнит-тестируется (проверяется live), containment-хелпер покрыт тестами.
async fn remove_model_from_disk(
    transcriber_type: &str,
    pb: &std::path::Path,
    models_dir: &std::path::Path,
) -> Result<(), String> {
    // Async-версии проверок: у Path::exists/is_dir внутри синхронный stat, который
    // блокирует реактор прямо в async-контексте.
    if !tokio::fs::try_exists(pb).await.unwrap_or(false) {
        return Ok(());
    }
    // Путь пришёл из IPC: удалять можно только то, что реально лежит в каталоге моделей.
    let pb = ensure_within_dir(pb, models_dir).await?;
    let is_dir = tokio::fs::metadata(&pb).await.map(|m| m.is_dir()).unwrap_or(false);
    // Директорные движки удаляют дерево; whisper (и вырожденный «не директория») — файл.
    if transcriber_type != "whisper" && is_dir {
        tokio::fs::remove_dir_all(&pb)
            .await
            .map_err(|e| format!("Не удалось удалить директорию {}: {}", pb.display(), e))?;
        tracing::info!("Удалена директория модели: {}", pb.display());
    } else {
        tokio::fs::remove_file(&pb)
            .await
            .map_err(|e| format!("Не удалось удалить файл {}: {}", pb.display(), e))?;
        tracing::info!("Удалён файл модели: {}", pb.display());
    }
    Ok(())
}

/// Tauri-команда: удалить файлы модели с диска + очистить совпадающий путь в config'е.
/// Если в config-поле для движка лежит ИМЕННО этот путь — оно затирается на пустой
/// (чтобы UI после re-render'а не показывал мёртвый путь, и engine при следующем
/// запуске на этом движке выбрасывал чистую ошибку «модель не выбрана» вместо
/// попытки прочитать несуществующий файл). Если у пользователя несколько моделей
/// одного движка (Whisper Tiny + Large) и удалена только одна — путь чистится
/// только если совпадает с удалённой.
///
/// Whisper: путь это `.bin` файл → `remove_file`.
/// Vosk / GigaAM / Qwen3-ASR: путь это директория → `remove_dir_all`.
#[tauri::command]
pub async fn delete_model(model_id: String, path: String) -> Result<(), String> {
    let model_info = arcanaglyph_core::transcription_models::find(&model_id)
        .ok_or_else(|| format!("Модель '{}' не найдена в реестре", model_id))?;
    let pb = std::path::PathBuf::from(&path);

    // config нужен дважды: models_base_dir для containment-проверки пути из IPC
    // и очистка config-пути после удаления.
    let mut config = CoreConfig::load().map_err(|e| e.to_string())?;
    remove_model_from_disk(model_info.transcriber_type, &pb, &config.models_base_dir).await?;

    // Чистим config-путь, если он совпадает с удалённым.
    if clear_model_config_path_if_matches(&mut config, model_info.transcriber_type, &pb) {
        config.save().map_err(|e| e.to_string())?;
        tracing::info!(
            "Очищен config-путь для движка '{}' после удаления модели",
            model_info.transcriber_type
        );
    }
    Ok(())
}

/// Путь, который считается «установленной моделью» для движка: Whisper хранит сам
/// `.bin`-файл, остальные движки (Vosk/GigaAM/Qwen3-ASR) — директорию модели.
/// Чистая функция — единый выбор для guard'а установки и обновления config-пути
/// (раньше дублировался в `download_model` дважды). Тестируема без tauri.
fn model_install_path(
    transcriber_type: &str,
    main_dest: &std::path::Path,
    dest_path: &std::path::Path,
) -> std::path::PathBuf {
    if transcriber_type == "whisper" {
        main_dest.to_path_buf()
    } else {
        dest_path.to_path_buf()
    }
}

/// Проставляет в `config` путь скачанной модели в поле, соответствующее движку.
/// Возвращает `true`, если движок известен и поле обновлено (вызывающий тогда
/// сохраняет config); `false` для неизвестного типа. Чистая функция — мутирует
/// config без I/O, тестируема без tauri.
fn apply_model_config_path(config: &mut CoreConfig, transcriber_type: &str, path: std::path::PathBuf) -> bool {
    let Some(field) = config_model_path_mut(config, transcriber_type) else {
        return false;
    };
    *field = path;
    true
}

/// Затирает config-путь движка на пустой, ЕСЛИ он совпадает с удалённым `deleted_path`.
/// Возвращает `true`, если поле было очищено (вызывающий тогда сохраняет config).
/// Несколько моделей одного движка (Whisper Tiny+Large): чистим только при точном
/// совпадении пути — иначе удаление одной обнулило бы путь к оставшейся. Чистая
/// функция — мутирует config без I/O, тестируема.
fn clear_model_config_path_if_matches(
    config: &mut CoreConfig,
    transcriber_type: &str,
    deleted_path: &std::path::Path,
) -> bool {
    let Some(field) = config_model_path_mut(config, transcriber_type) else {
        return false;
    };
    if field.as_path() == deleted_path {
        *field = std::path::PathBuf::new();
        true
    } else {
        false
    }
}

/// Обновляет config-путь движка на скачанный файл и сохраняет config. Вынесено из
/// `download_model` ради снижения вложенности orchestrator'а. Зачем нужно: после
/// `delete_model` config-путь пуст, и без этого скачанная заново модель считалась бы
/// «не выбранной»; также позволяет переключать варианты Whisper (Tiny/Large) одним
/// «Скачать». Ошибка сохранения не фатальна (файлы уже на диске) — только логируется.
/// Ядро выбора поля — чистый `apply_model_config_path` (покрыт тестами).
fn persist_downloaded_model_path(transcriber_type: &str, main_dest: &std::path::Path, dest_path: &std::path::Path) {
    let saved_path = model_install_path(transcriber_type, main_dest, dest_path);
    let Ok(mut config) = CoreConfig::load() else {
        return;
    };
    if !apply_model_config_path(&mut config, transcriber_type, saved_path) {
        return;
    }
    match config.save() {
        Err(e) => tracing::warn!("Не удалось сохранить config-путь после скачивания: {}", e),
        Ok(()) => tracing::info!(
            "Config-путь для движка '{}' обновлён на скачанный файл",
            transcriber_type
        ),
    }
}

/// Tauri-команда: скачать модель (один или несколько файлов) с прогрессом.
///
/// `url` и `dest_dir` приходят из webview, поэтому проверяются: URL обязан быть
/// реестровым для `model_id`, каталог — лежать внутри `models_base_dir`.
#[tauri::command]
pub async fn download_model(
    model_id: String,
    url: String,
    dest_dir: String,
    app: tauri::AppHandle,
) -> Result<(), String> {
    use tauri::Emitter;

    // Находим модель в реестре: она же источник легитимного URL и extra_files.
    let model_info = registry_model_for_url(&model_id, &url)?;
    let config = CoreConfig::load().map_err(|e| e.to_string())?;
    let dest_path =
        ensure_download_dir_within_models(&std::path::PathBuf::from(&dest_dir), &config.models_base_dir).await?;

    let extra_files: Vec<(&str, &str)> = model_info.extra_files.map(|files| files.to_vec()).unwrap_or_default();

    let total_files = 1 + extra_files.len();
    let ctx = DownloadCtx {
        app: &app,
        model_id: &model_id,
        total_files,
    };

    // Скачиваем основной файл
    let main_filename = url.rsplit('/').next().unwrap_or("model");
    let main_dest = dest_path.join(main_filename);
    let min_size = model_info.expected_min_size_bytes;

    // Guard: если модель уже установлена и валидна — не качаем заново. Это защищает от
    // двойного клика, ре-нажатия после ошибки в другой части flow и от ситуации
    // «config пустой, но файлы на диске лежат» (ручная подкладка). Config-путь обновим
    // ниже как обычно, чтобы карточка перерисовалась корректно.
    let install_path = model_install_path(model_info.transcriber_type, &main_dest, &dest_path);
    let already_installed = is_model_installed(
        &install_path,
        model_info.transcriber_type,
        model_info.expected_min_size_bytes,
    );
    if already_installed {
        tracing::info!(
            "Модель '{}' уже установлена в {} — пропускаем скачивание",
            model_id,
            dest_path.display()
        );
    } else {
        // Скачивание главного файла + zip-распаковка + extra-файлы — общий helper
        // `download_model_files` (тот же путь, что и `ensure_active_model`).
        let spec = ModelDownloadSpec {
            url: &url,
            main_dest: &main_dest,
            model_dir: &dest_path,
            extras: &extra_files,
            min_size,
        };
        if let Err(err) = download_model_files(&ctx, &spec).await {
            // Технические детали — в лог; фронтенду отдаём понятное русское сообщение.
            tracing::warn!(
                "Не удалось скачать модель '{}' ({:?}): {}",
                model_id,
                err.kind,
                err.detail
            );
            return Err(err.to_string());
        }
    }

    // Авто-обновление config-пути для скачанной модели (детали — в doc хелпера).
    persist_downloaded_model_path(model_info.transcriber_type, &main_dest, &dest_path);

    // UI-уведомление best-effort: результат команды уже вернётся вызывающему.
    let _ = app.emit(
        "download://complete",
        serde_json::json!({
            "model_id": model_id,
        }),
    );

    // После ручного скачивания модели в настройках: если скачанная модель —
    // активная в конфиге, а движок ещё не поднят (ошибка/не запущен), запускаем
    // его автоматически тем же идемпотентным путём, что и `retry_engine_start`.
    if config.transcriber.as_str() == model_info.transcriber_type {
        crate::setup::engine_runtime::try_auto_start_after_download(&app);
    }

    tracing::info!("Модель '{}' скачана ({} файлов)", model_id, total_files);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_model_install_path_whisper_is_file_others_dir() {
        let main_dest = PathBuf::from("/models/ggml-large-v3-turbo.bin");
        let dest_dir = PathBuf::from("/models/whisper-dir");
        // Whisper → сам .bin-файл.
        assert_eq!(model_install_path("whisper", &main_dest, &dest_dir), main_dest);
        // Остальные движки → директория модели.
        for t in [
            "vosk",
            "gigaam",
            "gigaam-rnnt",
            "gigaam-v4-ctc",
            "gigaam-v4-rnnt",
            "qwen3asr",
            "totally-unknown",
        ] {
            assert_eq!(model_install_path(t, &main_dest, &dest_dir), dest_dir);
        }
    }

    #[test]
    fn test_apply_model_config_path_sets_right_field() {
        let p = PathBuf::from("/models/downloaded");

        let mut config = CoreConfig::default();
        assert!(apply_model_config_path(&mut config, "vosk", p.clone()));
        assert_eq!(config.model_path, p);

        let mut config = CoreConfig::default();
        assert!(apply_model_config_path(&mut config, "whisper", p.clone()));
        assert_eq!(config.whisper_model_path, p);

        let mut config = CoreConfig::default();
        assert!(apply_model_config_path(&mut config, "gigaam", p.clone()));
        assert_eq!(config.gigaam_model_path, p);

        let mut config = CoreConfig::default();
        assert!(apply_model_config_path(&mut config, "gigaam-rnnt", p.clone()));
        assert_eq!(config.gigaam_rnnt_model_path, p);

        let mut config = CoreConfig::default();
        assert!(apply_model_config_path(&mut config, "gigaam-v4-ctc", p.clone()));
        assert_eq!(config.gigaam_v4_ctc_model_path, p);

        let mut config = CoreConfig::default();
        assert!(apply_model_config_path(&mut config, "gigaam-v4-rnnt", p.clone()));
        assert_eq!(config.gigaam_v4_rnnt_model_path, p);

        let mut config = CoreConfig::default();
        assert!(apply_model_config_path(&mut config, "qwen3asr", p.clone()));
        assert_eq!(config.qwen3asr_model_path, p);
    }

    #[test]
    fn test_apply_model_config_path_unknown_returns_false_and_no_mutation() {
        let mut config = CoreConfig::default();
        let before = config.model_path.clone();
        // Неизвестный движок → false, ни одно поле не тронуто.
        assert!(!apply_model_config_path(
            &mut config,
            "totally-unknown",
            PathBuf::from("/x")
        ));
        assert_eq!(config.model_path, before);
    }

    #[test]
    fn test_clear_model_config_path_if_matches() {
        let p = PathBuf::from("/models/gigaam-v3");
        // Совпадает → поле очищено, true.
        let mut config = CoreConfig {
            gigaam_model_path: p.clone(),
            ..Default::default()
        };
        assert!(clear_model_config_path_if_matches(&mut config, "gigaam", &p));
        assert_eq!(config.gigaam_model_path, PathBuf::new());

        // Не совпадает (другая модель того же движка) → не трогаем, false.
        let other = PathBuf::from("/models/gigaam-other");
        let mut config = CoreConfig {
            gigaam_model_path: other.clone(),
            ..Default::default()
        };
        assert!(!clear_model_config_path_if_matches(&mut config, "gigaam", &p));
        assert_eq!(config.gigaam_model_path, other);

        // v4-движки чистят свои отдельные поля.
        let p4 = PathBuf::from("/models/gigaam-v4-e2e-ctc");
        let mut config = CoreConfig {
            gigaam_v4_ctc_model_path: p4.clone(),
            ..Default::default()
        };
        assert!(clear_model_config_path_if_matches(&mut config, "gigaam-v4-ctc", &p4));
        assert_eq!(config.gigaam_v4_ctc_model_path, PathBuf::new());

        let p4r = PathBuf::from("/models/gigaam-v4-e2e-rnnt");
        let mut config = CoreConfig {
            gigaam_v4_rnnt_model_path: p4r.clone(),
            ..Default::default()
        };
        assert!(clear_model_config_path_if_matches(&mut config, "gigaam-v4-rnnt", &p4r));
        assert_eq!(config.gigaam_v4_rnnt_model_path, PathBuf::new());

        // Неизвестный движок → false.
        let mut config = CoreConfig::default();
        assert!(!clear_model_config_path_if_matches(&mut config, "totally-unknown", &p));
    }

    #[test]
    fn test_resolve_model_file_path_whisper_always_base_dir() {
        // Whisper всегда base_dir/<filename>, даже если whisper_model_path задан.
        let config = CoreConfig {
            models_base_dir: PathBuf::from("/base"),
            whisper_model_path: PathBuf::from("/somewhere/ggml-tiny.bin"),
            ..Default::default()
        };
        assert_eq!(
            resolve_model_file_path("whisper", "ggml-large-v3-turbo.bin", &config),
            PathBuf::from("/base/ggml-large-v3-turbo.bin")
        );
    }

    #[test]
    fn test_resolve_model_file_path_uses_config_or_fallback() {
        let config = CoreConfig {
            models_base_dir: PathBuf::from("/base"),
            gigaam_model_path: PathBuf::from("/custom/gigaam"),
            gigaam_rnnt_model_path: PathBuf::new(), // явно пусто → fallback
            gigaam_v4_ctc_model_path: PathBuf::from("/custom/v4-ctc"),
            gigaam_v4_rnnt_model_path: PathBuf::new(), // явно пусто → fallback
            ..Default::default()
        };
        // Непустой config-путь движка → берётся как есть.
        assert_eq!(
            resolve_model_file_path("gigaam", "gigaam-v3-e2e-ctc", &config),
            PathBuf::from("/custom/gigaam")
        );
        // Пустой config-путь → fallback на base_dir/<filename>.
        assert_eq!(
            resolve_model_file_path("gigaam-rnnt", "gigaam-v3-e2e-rnnt", &config),
            PathBuf::from("/base/gigaam-v3-e2e-rnnt")
        );
        assert_eq!(
            resolve_model_file_path("gigaam-v4-ctc", "gigaam-v4-e2e-ctc", &config),
            PathBuf::from("/custom/v4-ctc")
        );
        assert_eq!(
            resolve_model_file_path("gigaam-v4-rnnt", "gigaam-v4-e2e-rnnt", &config),
            PathBuf::from("/base/gigaam-v4-e2e-rnnt")
        );
    }

    #[tokio::test]
    async fn test_ensure_within_dir_accepts_model_inside_base_dir() {
        let base = tempfile::tempdir().unwrap();
        let model_dir = base.path().join("models").join("gigaam-v3");
        std::fs::create_dir_all(&model_dir).unwrap();
        let got = ensure_within_dir(&model_dir, &base.path().join("models"))
            .await
            .unwrap();
        assert_eq!(got, std::fs::canonicalize(&model_dir).unwrap());
    }

    #[tokio::test]
    async fn test_ensure_within_dir_rejects_outside_and_dotdot_escape() {
        let base = tempfile::tempdir().unwrap();
        let models = base.path().join("models");
        std::fs::create_dir_all(&models).unwrap();
        let outside = base.path().join("secret.txt");
        std::fs::write(&outside, "x").unwrap();
        // Путь вне каталога моделей отвергается.
        assert!(ensure_within_dir(&outside, &models).await.is_err());
        // `..`-выход из каталога моделей тоже отвергается (канонизация резолвит `..`).
        let traversal = models.join("..").join("secret.txt");
        assert!(ensure_within_dir(&traversal, &models).await.is_err());
        // Похожий по префиксу каталог-сосед не считается вложенным.
        let sibling = base.path().join("models-evil");
        std::fs::create_dir_all(&sibling).unwrap();
        assert!(ensure_within_dir(&sibling, &models).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_ensure_within_dir_rejects_symlink_escape() {
        let base = tempfile::tempdir().unwrap();
        let models = base.path().join("models");
        std::fs::create_dir_all(&models).unwrap();
        let outside = base.path().join("secret.txt");
        std::fs::write(&outside, "x").unwrap();
        // Симлинк лежит внутри каталога моделей, но ведёт наружу → после канонизации отвергается.
        let link = models.join("link.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(ensure_within_dir(&link, &models).await.is_err());
    }

    #[test]
    fn test_normalize_lexically_resolves_dot_and_dotdot() {
        assert_eq!(
            normalize_lexically(std::path::Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        // `..` выше корня не выходит за корень.
        assert_eq!(normalize_lexically(std::path::Path::new("/../a")), PathBuf::from("/a"));
    }

    #[tokio::test]
    async fn test_ensure_download_dir_accepts_and_creates_inside_models() {
        let base = tempfile::tempdir().unwrap();
        let models = base.path().join("models");
        let dest = models.join("gigaam-v3").join("nested");
        let got = ensure_download_dir_within_models(&dest, &models).await.unwrap();
        assert!(dest.is_dir(), "каталог внутри базы создаётся");
        assert_eq!(got, std::fs::canonicalize(&dest).unwrap());
        // `..` внутри базы нормализуется и не считается выходом.
        let via_dotdot = models.join("gigaam-v3").join("..").join("other");
        assert!(ensure_download_dir_within_models(&via_dotdot, &models).await.is_ok());
    }

    #[tokio::test]
    async fn test_ensure_download_dir_rejects_outside_and_dotdot_without_creating() {
        let base = tempfile::tempdir().unwrap();
        let models = base.path().join("models");
        std::fs::create_dir_all(&models).unwrap();

        let outside = base.path().join("evil");
        assert!(ensure_download_dir_within_models(&outside, &models).await.is_err());
        assert!(!outside.exists(), "каталог вне базы не создаётся");

        // `..`-выход: create_dir_all не должен успеть создать промежуточные каталоги.
        let traversal = models.join("new").join("..").join("..").join("evil2");
        assert!(ensure_download_dir_within_models(&traversal, &models).await.is_err());
        assert!(!base.path().join("evil2").exists(), "..-выход не создаёт каталог");

        // Похожий по префиксу каталог-сосед не считается вложенным.
        let sibling = base.path().join("models-evil");
        assert!(ensure_download_dir_within_models(&sibling, &models).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_ensure_download_dir_rejects_symlink_escape_without_creating() {
        let base = tempfile::tempdir().unwrap();
        let models = base.path().join("models");
        std::fs::create_dir_all(&models).unwrap();
        let outside = base.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let link = models.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        // Симлинк внутри базы ведёт наружу → подкаталог через него не создаётся.
        assert!(
            ensure_download_dir_within_models(&link.join("sub"), &models)
                .await
                .is_err()
        );
        assert!(!outside.join("sub").exists());
    }

    #[test]
    fn test_registry_model_for_url_accepts_registry_url() {
        let model = arcanaglyph_core::transcription_models::all()
            .into_iter()
            .next()
            .expect("в реестре есть хотя бы одна доступная модель");
        assert!(registry_model_for_url(model.id, model.download_url).is_ok());
    }

    #[test]
    fn test_registry_model_for_url_rejects_foreign_url_and_unknown_model() {
        let model = arcanaglyph_core::transcription_models::all()
            .into_iter()
            .next()
            .expect("в реестре есть хотя бы одна доступная модель");
        assert!(registry_model_for_url(model.id, "https://evil.example/model.bin").is_err());
        assert!(registry_model_for_url("no-such-model-id", model.download_url).is_err());
    }
}
