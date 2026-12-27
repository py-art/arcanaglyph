// crates/arcanaglyph-app/src/models/download.rs
//
// Скачивание моделей с прогресс-эвентами, распаковка zip (Vosk) и
// `ensure_active_model` — гарантирует наличие модели активного движка на
// диске перед стартом engine. Все ошибки преобразуются в `String`, потому
// что вызывающий код (Tauri-spawn и команда `download_model`) ожидает
// именно `Result<_, String>`.

use super::installed::{config_model_path, config_model_path_mut, is_model_installed};
use crate::net::{self, HttpRoute};
use arcanaglyph_core::CoreConfig;
use arcanaglyph_core::error::ModelDownloadErrorKind;
use arcanaglyph_core::transcription_models::SpeechModelInfo;

/// Классифицированная ошибка скачивания модели.
///
/// `message` — короткий понятный русский текст для UI (без сырого URL и
/// английского текста reqwest); `detail` — технические детали для лога.
#[derive(Debug, Clone)]
pub(crate) struct DownloadError {
    pub kind: ModelDownloadErrorKind,
    pub message: String,
    pub detail: String,
}

impl DownloadError {
    fn new(kind: ModelDownloadErrorKind, message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            detail: detail.into(),
        }
    }

    /// Транспортная сетевая ошибка (соединение/DNS/TLS/таймаут).
    fn network(filename: &str, detail: impl Into<String>) -> Self {
        Self::new(
            ModelDownloadErrorKind::Network,
            format!("Ошибка запроса при скачивании {filename}: нет соединения с сервером"),
            detail,
        )
    }

    /// Постоянная недоступность источника модели (HTTP 404/410).
    fn permanent_unavailable(filename: &str, status: u16, detail: impl Into<String>) -> Self {
        Self::new(
            ModelDownloadErrorKind::PermanentUnavailable,
            format!("Файл модели {filename} недоступен на сервере (HTTP {status})"),
            detail,
        )
    }

    /// Иная HTTP-ошибка сервера (кроме 404/410).
    fn http_status(filename: &str, status: u16, detail: impl Into<String>) -> Self {
        Self::new(
            ModelDownloadErrorKind::HttpStatus,
            format!("Сервер вернул ошибку {status} при скачивании {filename}"),
            detail,
        )
    }

    /// Ошибка локального ввода-вывода: выделяет нехватку места (`DiskSpace`).
    fn io(context: &str, err: &std::io::Error) -> Self {
        if is_no_space_error(err) {
            Self::new(
                ModelDownloadErrorKind::DiskSpace,
                format!("Недостаточно места на диске: {context}"),
                err.to_string(),
            )
        } else {
            Self::new(
                ModelDownloadErrorKind::Other,
                format!("Ошибка записи на диск: {context}"),
                err.to_string(),
            )
        }
    }

    /// Ошибка из произвольного текста (zip-распаковка и т.п.): по тексту
    /// определяет только нехватку места, остальное — `Other`.
    fn from_text(message: impl Into<String>, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        let kind = if detail.contains("No space left") || detail.contains("not enough space") {
            ModelDownloadErrorKind::DiskSpace
        } else {
            ModelDownloadErrorKind::Other
        };
        Self::new(kind, message, detail)
    }

    /// Повреждённый/недокачанный файл (не прошёл проверку размера).
    fn corrupted(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(ModelDownloadErrorKind::Corrupted, message, detail)
    }

    fn other(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(ModelDownloadErrorKind::Other, message, detail)
    }
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DownloadError {}

/// Признак ошибки «нет места на диске» для std::io::Error.
fn is_no_space_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::StorageFull {
        return true;
    }
    let s = err.to_string();
    s.contains("No space left") || s.contains("not enough space") || s.contains("There is not enough space")
}

/// Итог подготовки модели активного движка: какой движок и путь реально
/// запускать (с учётом перебазирования в текущий `models_base_dir` и
/// ограниченного fallback'а на парную модель GigaAM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedActiveModel {
    /// Строковый id движка, который реально запускать (обычно совпадает с
    /// активным; при model-fallback — парный движок GigaAM).
    pub transcriber: String,
    /// Фактический путь к модели (файл для Whisper, каталог для остальных).
    /// Пустой для неизвестного движка (engine create вернёт свою ошибку).
    pub path: std::path::PathBuf,
    /// Сработавший ограниченный fallback: `(исходный id модели, id замены)`.
    pub model_fallback: Option<(String, String)>,
}

/// Контекст пакетной загрузки одной модели: инварианты, общие для главного файла
/// и всех extra-файлов (одинаковы во всех вызовах `download_file` в пределах модели).
/// Собирается один раз перед скачиванием и прокидывается в каждый вызов —
/// снимает повторную передачу `model_id`/`total_files`/`app` на каждом файле.
pub(crate) struct DownloadCtx<'a, R: tauri::Runtime = tauri::Wry> {
    /// Хендл приложения для эмита `download://progress`.
    pub app: &'a tauri::AppHandle<R>,
    /// Идентификатор модели (в payload прогресса).
    pub model_id: &'a str,
    /// Всего файлов в загрузке модели (для индикатора `[idx/total]`).
    pub total_files: usize,
}

/// Скачивание одного файла с прогрессом.
///
/// Атомарность: пишем в `<dest>.partial` и переименовываем по успеху. Если процесс
/// прервётся (Ctrl+C, обрыв сети, нехватка места) — целевой файл не появится,
/// и следующий запуск перекачает с нуля. Это лечит «фантомно установленные» модели,
/// которые потом валятся в whisper_model_load с «expected N tensors, got 5».
///
/// `min_size` — необязательный минимальный размер в байтах. Если задан и фактический
/// размер меньше — возвращаем ошибку, файл `.partial` остаётся (перекачается заново).
/// Стримит тело `response` в открытый `file`, эмитя `download://progress` на каждом
/// изменении процента. Возвращает число фактически скачанных байт (для последующей
/// валидации размера). Вынесено из `download_file` — держит его цикл-скачивание отдельно
/// от setup/flush/rename.
async fn stream_to_file<R: tauri::Runtime>(
    ctx: &DownloadCtx<'_, R>,
    response: reqwest::Response,
    file: &mut tokio::fs::File,
    filename: &str,
    file_idx: usize,
) -> Result<u64, DownloadError> {
    use futures_util::StreamExt;
    use tauri::Emitter;

    let total_size = response.content_length().unwrap_or(0);
    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_progress: u64 = 0;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| DownloadError::network(filename, format!("{filename}: {e}")))?;
        tokio::io::AsyncWriteExt::write_all(file, &chunk)
            .await
            .map_err(|e| DownloadError::io(&format!("не удалось записать {filename}"), &e))?;

        downloaded += chunk.len() as u64;
        let progress_pct = (downloaded * 100).checked_div(total_size).unwrap_or(0);
        if progress_pct != last_progress {
            last_progress = progress_pct;
            // Прогресс-бар best-effort: сбой emit не должен прерывать скачивание.
            let _ = ctx.app.emit(
                "download://progress",
                serde_json::json!({
                    "model_id": ctx.model_id,
                    "file": filename,
                    "file_idx": file_idx,
                    "total_files": ctx.total_files,
                    "downloaded": downloaded,
                    "total": total_size,
                    "percent": progress_pct,
                }),
            );
        }
    }
    Ok(downloaded)
}

/// Транспортная ли ошибка reqwest (соединение/DNS/TLS/таймаут) — только для
/// таких имеет смысл повтор через прямое соединение после системного маршрута.
fn is_transport_error(err: &reqwest::Error) -> bool {
    err.is_connect() || err.is_timeout() || err.is_request() || err.is_dns()
}

/// Одна попытка скачивания через уже собранный клиент (свежий на каждый вызов).
/// Возвращает `DownloadError` с классификацией: HTTP 404/410 → постоянная
/// недоступность, транспортные ошибки → `Network`, ошибки диска → `DiskSpace`.
async fn attempt_download<R: tauri::Runtime>(
    client: &reqwest::Client,
    ctx: &DownloadCtx<'_, R>,
    url: &str,
    dest: &std::path::Path,
    file_idx: usize,
    min_size: Option<u64>,
) -> Result<(), DownloadError> {
    let filename = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    // Временный файл *.partial: по успеху atomic rename в dest.
    let partial = {
        let mut s = dest.as_os_str().to_os_string();
        s.push(".partial");
        std::path::PathBuf::from(s)
    };
    let response = client.get(url).send().await.map_err(|e| {
        let detail = format!("GET {url}: {e}");
        if is_transport_error(&e) {
            DownloadError::network(filename, detail)
        } else {
            DownloadError::other(format!("Ошибка запроса при скачивании {filename}"), detail)
        }
    })?;

    // Проверяем HTTP-статус ДО открытия файла: 404/410 отдают HTML-страницу,
    // которую раньше «успешно» писали в .partial и падали по размеру.
    let status = response.status();
    if !status.is_success() {
        let detail = format!("GET {url}: HTTP {status}");
        return Err(
            if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
                DownloadError::permanent_unavailable(filename, status.as_u16(), detail)
            } else {
                DownloadError::http_status(filename, status.as_u16(), detail)
            },
        );
    }

    let mut file = tokio::fs::File::create(&partial)
        .await
        .map_err(|e| DownloadError::io(&format!("не удалось создать временный файл {filename}"), &e))?;

    let downloaded = stream_to_file(ctx, response, &mut file, filename, file_idx).await?;

    // Гарантируем, что данные сброшены на диск перед rename
    if let Err(e) = tokio::io::AsyncWriteExt::flush(&mut file).await {
        return Err(DownloadError::io(
            &format!("не удалось сбросить {filename} на диск"),
            &e,
        ));
    }
    drop(file);

    // Валидация размера до rename — иначе мы рискуем «успешно» переименовать обрезанный файл.
    if let Some(min) = min_size
        && downloaded < min
    {
        return Err(DownloadError::corrupted(
            format!(
                "Скачано {} байт для {}, ожидалось не меньше {} (источник вернул обрезанный ответ)",
                downloaded, filename, min
            ),
            format!("{url}: downloaded {downloaded} < min_size {min}"),
        ));
    }

    tokio::fs::rename(&partial, dest).await.map_err(|e| {
        DownloadError::io(
            &format!("не удалось переименовать временный файл в {}", dest.display()),
            &e,
        )
    })?;
    Ok(())
}

/// Подпись маршрута для лога.
fn route_label(route: HttpRoute) -> &'static str {
    match route {
        HttpRoute::System => "системный",
        HttpRoute::Direct => "напрямую",
    }
}

/// Одна попытка скачивания через заданный маршрут со свежим HTTP-клиентом.
/// В `Err((err, retry_direct))` флаг `retry_direct` истинен для транспортной
/// ошибки системного маршрута, когда клиент шёл через прокси — есть смысл
/// повторить напрямую через `.no_proxy()`.
async fn download_via_route<R: tauri::Runtime>(
    ctx: &DownloadCtx<'_, R>,
    url: &str,
    dest: &std::path::Path,
    file_idx: usize,
    min_size: Option<u64>,
    route: HttpRoute,
) -> Result<(), (DownloadError, bool)> {
    let filename = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let built = net::build_model_download_client(route).map_err(|e| {
        (
            DownloadError::other("Не удалось создать HTTP-клиент для скачивания модели", e.to_string()),
            false,
        )
    })?;
    let label = route_label(route);
    tracing::info!(
        "Скачивание {}: маршрут {} (через прокси: {})",
        filename,
        label,
        built.uses_proxy
    );

    match attempt_download(&built.client, ctx, url, dest, file_idx, min_size).await {
        Ok(()) => {
            if route == HttpRoute::Direct {
                tracing::info!(
                    "Скачивание {}: успешно напрямую после ошибки системного маршрута",
                    filename
                );
            }
            Ok(())
        }
        Err(err) => {
            tracing::warn!(
                "Скачивание {}: ошибка маршрута '{}' ({:?}): {}",
                filename,
                label,
                err.kind,
                err.detail
            );
            let retry_direct =
                route == HttpRoute::System && err.kind == ModelDownloadErrorKind::Network && built.uses_proxy;
            if retry_direct {
                tracing::warn!(
                    "Скачивание {}: транспортная ошибка через системный прокси — повторяю напрямую",
                    filename
                );
            }
            Err((err, retry_direct))
        }
    }
}

pub(crate) async fn download_file<R: tauri::Runtime>(
    ctx: &DownloadCtx<'_, R>,
    url: &str,
    dest: &std::path::Path,
    file_idx: usize,
    min_size: Option<u64>,
) -> Result<(), DownloadError> {
    if let Some(parent) = dest.parent() {
        // Ошибку не логируем отдельно: создание файла ниже вернёт её с контекстом.
        let _ = tokio::fs::create_dir_all(parent).await;
    }

    let filename = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    tracing::info!(
        "Скачивание [{}/{}] {} → {}",
        file_idx + 1,
        ctx.total_files,
        filename,
        dest.display()
    );

    // Системный маршрут (env → системный прокси ОС → direct), при транспортной
    // ошибке через прокси — одна резервная попытка напрямую через `.no_proxy()`.
    // Клиент создаётся заново на каждую попытку, чтобы подхватить изменения VPN/прокси.
    match download_via_route(ctx, url, dest, file_idx, min_size, HttpRoute::System).await {
        Ok(()) => Ok(()),
        Err((_err, true)) => download_via_route(ctx, url, dest, file_idx, min_size, HttpRoute::Direct)
            .await
            .map_err(|(err, _)| err),
        Err((err, false)) => Err(err),
    }
}

/// Распаковывает `.zip`, рассчитывая что архив имеет top-level директорию с именем,
/// совпадающим с `expected_dir` (стандарт alphacephei для Vosk-моделей:
/// `vosk-model-ru-0.42.zip` → `vosk-model-ru-0.42/{am,conf,graph,...}`).
///
/// Распаковка идёт в **родителя `expected_dir`**, чтобы top-level dir архива создал
/// сам `expected_dir`. ВНИМАНИЕ: `zip_path.parent()` для нашей раскладки совпадает с
/// `expected_dir` (zip лежит ВНУТРИ него), так что extract'ить туда нельзя — получится
/// вложенность `expected_dir/expected_dir_name/...` и sanity-check не пройдёт.
///
/// После успешной распаковки сам `.zip` удаляется (~1.8 ГБ места).
///
/// Эмитит `download://extracting` сразу после старта чтобы UI заменил текст с
/// «Скачивание…» на «Распаковка…» — фронтенд иначе видит застывший 100% прогресс
/// на 30-90с (на N5095).
///
/// При ошибке распаковки **архив не удаляется** — пользователю нет смысла перекачивать
/// 1.8 ГБ если zip целый, проблема в чём-то другом (диск, права, нестандартная структура).
/// Удаляются только частично распакованные артефакты (всё в `expected_dir` КРОМЕ самого
/// архива). На следующий клик «Скачать» вызывающий код пропустит download_file
/// (увидит валидный zip на диске) и сразу попробует распаковать заново.
pub(crate) async fn extract_zip_into_model_dir<R: tauri::Runtime>(
    zip_path: &std::path::Path,
    expected_dir: &std::path::Path,
    model_id: &str,
    app: &tauri::AppHandle<R>,
) -> Result<(), String> {
    use tauri::Emitter;

    // UI-уведомление best-effort: сбой emit не должен прерывать распаковку.
    let _ = app.emit("download://extracting", serde_json::json!({ "model_id": model_id }));

    // Распаковка идёт в РОДИТЕЛЯ expected_dir, не в родителя zip_path. Подробности — в
    // doc-комментарии выше.
    let extract_target = expected_dir
        .parent()
        .ok_or_else(|| format!("у {} нет родителя", expected_dir.display()))?
        .to_path_buf();
    let zip_path_owned = zip_path.to_path_buf();

    tracing::info!(
        "Распаковка {} → {} (ожидается top-level дир {} в архиве)",
        zip_path_owned.display(),
        extract_target.display(),
        expected_dir.file_name().and_then(|s| s.to_str()).unwrap_or("?")
    );

    // zip-крейт синхронный; распаковка ~1.8 ГБ → 2.6 ГБ на N5095 ~30-90с,
    // нельзя блокировать async runtime — поэтому через spawn_blocking.
    let extract_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let f =
            std::fs::File::open(&zip_path_owned).map_err(|e| format!("открыть {}: {}", zip_path_owned.display(), e))?;
        let mut archive = zip::ZipArchive::new(f).map_err(|e| format!("zip read: {}", e))?;
        archive
            .extract(&extract_target)
            .map_err(|e| format!("zip extract: {}", e))
    })
    .await
    .map_err(|e| format!("spawn_blocking join: {}", e))?;

    if let Err(e) = extract_res {
        cleanup_extraction_artifacts(zip_path, expected_dir).await;
        return Err(e);
    }

    // Sanity-check: alphacephei Vosk-zip кладёт `conf/` рядом с `am/graph/...`.
    // Тот же чек используется в is_model_installed для vosk.
    // try_exists вместо Path::exists: синхронный stat в async-контексте блокирует реактор.
    if !tokio::fs::try_exists(expected_dir.join("conf")).await.unwrap_or(false) {
        cleanup_extraction_artifacts(zip_path, expected_dir).await;
        return Err(format!(
            "после распаковки нет {}/conf — структура архива не та, что ожидалась",
            expected_dir.display()
        ));
    }

    if let Err(e) = tokio::fs::remove_file(zip_path).await {
        tracing::warn!(
            "Не удалось удалить архив {} после распаковки: {}",
            zip_path.display(),
            e
        );
    }

    Ok(())
}

/// Удаляет содержимое `model_dir` КРОМЕ самого `zip_path` — после неудачной распаковки
/// частично созданные подпапки/файлы убираются, а архив сохраняется для retry без
/// повторной загрузки 1.8 ГБ. zip_path в нашей раскладке всегда лежит ВНУТРИ model_dir,
/// так что итерируем содержимое и пропускаем zip по имени файла.
async fn cleanup_extraction_artifacts(zip_path: &std::path::Path, model_dir: &std::path::Path) {
    let zip_name = zip_path.file_name();
    let Ok(mut entries) = tokio::fs::read_dir(model_dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if Some(entry.file_name().as_os_str()) == zip_name {
            continue; // не трогаем сам архив
        }
        let path = entry.path();
        // metadata (а не file_type) — чтобы сохранить прежнюю семантику Path::is_dir:
        // она следует по симлинкам.
        let is_dir = tokio::fs::metadata(&path).await.map(|m| m.is_dir()).unwrap_or(false);
        let _ = if is_dir {
            tokio::fs::remove_dir_all(&path).await
        } else {
            tokio::fs::remove_file(&path).await
        };
    }
}

/// План подготовки активной модели: какой путь фактически использовать и
/// нужно ли его перебазировать/скачивать. Чистая по логике (только чтение
/// диска через `is_model_installed`) — тестируема на tempdir.
#[derive(Debug, Clone)]
struct ActiveModelPlan {
    /// Запись реестра для активного движка (`None` — движка нет в реестре).
    model: Option<&'static SpeechModelInfo>,
    /// Путь, который нужно использовать/в который скачивать модель.
    path: std::path::PathBuf,
    /// Текущий путь из конфига (для сравнения и перебазирования).
    config_path: std::path::PathBuf,
    /// Установлена ли модель по итоговому пути.
    installed: bool,
    /// Итоговый путь отличается от пути в конфиге — нужно обновить config.
    rebased: bool,
}

/// Выбирает запись реестра для движка. Для Whisper в реестре несколько моделей
/// (Tiny/Small/Large) с разными размерами — выбираем ту, чей `default_filename`
/// совпадает с именем файла в config-пути, иначе валидация может ошибочно посчитать
/// Tiny-файл (~75 МБ) повреждённым по порогу Small (~400 МБ) или наоборот. Для
/// остальных движков — одна модель на тип. Чистая функция — тестируема без диска.
fn select_registry_model(transcriber_type: &str, filename: &str) -> Option<&'static SpeechModelInfo> {
    use arcanaglyph_core::transcription_models;
    if transcriber_type == "whisper" && !filename.is_empty() {
        transcription_models::find_by_type_and_filename(transcriber_type, filename)
    } else {
        transcription_models::find_by_transcriber_type(transcriber_type)
    }
}

/// Планирует подготовку активной модели: `None` — неизвестный тип движка.
///
/// Правила:
/// 1. Валидный путь из конфига — используем как есть (даже вне `models_base_dir`).
/// 2. Путь из конфига невалиден/отсутствует, но модель с тем же
///    `default_filename` лежит в текущем `models_base_dir` и валидна — используем её
///    и перебазируем путь в конфиге (не скачиваем дефолтную модель).
/// 3. Модели нет ни там, ни там — скачиваем активную модель в корректный текущий
///    каталог `models_base_dir/<default_filename>`, а не в чужой/устаревший путь.
fn plan_active_model(cfg: &CoreConfig, transcriber_type: &str) -> Option<ActiveModelPlan> {
    let config_path = config_model_path(cfg, transcriber_type)?.to_path_buf();
    let filename = config_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let model = select_registry_model(transcriber_type, filename);
    let min_size = model.and_then(|m| m.expected_min_size_bytes);

    if is_model_installed(&config_path, transcriber_type, min_size) {
        return Some(ActiveModelPlan {
            model,
            path: config_path.clone(),
            config_path,
            installed: true,
            rebased: false,
        });
    }

    if let Some(m) = model {
        let candidate = cfg.models_base_dir.join(m.default_filename);
        if candidate != config_path && is_model_installed(&candidate, transcriber_type, min_size) {
            return Some(ActiveModelPlan {
                model,
                path: candidate,
                config_path,
                installed: true,
                rebased: true,
            });
        }
        return Some(ActiveModelPlan {
            model,
            path: candidate.clone(),
            config_path: config_path.clone(),
            installed: false,
            rebased: candidate != config_path,
        });
    }

    // Известный тип, но модели в реестре нет (например feature выключена).
    Some(ActiveModelPlan {
        model: None,
        path: config_path.clone(),
        config_path,
        installed: false,
        rebased: false,
    })
}

/// Сохраняет перебазированный путь модели в БД-конфиг. Читает конфиг заново,
/// чтобы не перенести в БД временные runtime-изменения (например engine-fallback
/// по transcriber'у).
fn persist_rebased_model_path(transcriber_type: &str, new_path: &std::path::Path) {
    let Ok(mut stored) = CoreConfig::load() else {
        tracing::warn!("Не удалось перечитать конфиг для перебазирования пути модели");
        return;
    };
    let Some(field) = config_model_path_mut(&mut stored, transcriber_type) else {
        return;
    };
    if field == new_path {
        return;
    }
    *field = new_path.to_path_buf();
    match stored.save() {
        Ok(()) => tracing::info!(
            "Путь модели '{}' перебазирован в конфиге: {}",
            transcriber_type,
            new_path.display()
        ),
        Err(e) => tracing::warn!(
            "Не удалось сохранить перебазированный путь модели '{}' в конфиге: {}",
            transcriber_type,
            e
        ),
    }
}

/// Эмитит `download://complete` best-effort. `pub(crate)` — используется и
/// сценарием переключения по рекомендации (`models::recommendation`).
pub(crate) fn emit_download_complete<R: tauri::Runtime>(app: &tauri::AppHandle<R>, model_id: &str) {
    use tauri::Emitter;
    let _ = app.emit("download://complete", serde_json::json!({ "model_id": model_id }));
}

/// Скачивает модель реестра в `model_dir` (главный файл + extras, zip-распаковка).
/// Удаляет повреждённый главный файл перед перекачкой. `pub(crate)` — общий путь
/// для `ensure_active_model` и переключения по рекомендации модели.
pub(crate) async fn download_registry_model<R: tauri::Runtime>(
    model: &'static SpeechModelInfo,
    model_dir: &std::path::Path,
    app: &tauri::AppHandle<R>,
) -> Result<(), DownloadError> {
    let min_size = model.expected_min_size_bytes;
    let main_dest = prepare_main_dest(model.transcriber_type, model_dir, model).await;
    remove_corrupted_main_file(&main_dest, min_size).await;
    let extras = model.extra_files.unwrap_or(&[]);
    let ctx = DownloadCtx {
        app,
        model_id: model.id,
        total_files: 1 + extras.len(),
    };
    let spec = ModelDownloadSpec {
        url: model.download_url,
        main_dest: &main_dest,
        model_dir,
        extras,
        min_size,
    };
    download_model_files(&ctx, &spec).await
}

/// Ограниченный fallback моделей: ТОЛЬКО при постоянной недоступности
/// (`PermanentUnavailable`, HTTP 404/410) и ТОЛЬКО для явной пары из
/// `transcription_models::MODEL_FALLBACK_PAIRS` (GigaAM v3 RNN-T ↔ CTC).
/// При сетевой ошибке возвращает `None` — другой URL/модель не пробуем.
fn fallback_model_for(model: &'static SpeechModelInfo, err: &DownloadError) -> Option<&'static SpeechModelInfo> {
    if err.kind != ModelDownloadErrorKind::PermanentUnavailable {
        return None;
    }
    let fallback_id = arcanaglyph_core::transcription_models::fallback_model_id(model.id)?;
    // `find` ищет только среди доступных в текущей сборке моделей (на macOS —
    // только GigaAM), недоступную замену не предлагаем.
    arcanaglyph_core::transcription_models::find(fallback_id)
}

/// Вычисляет путь к главному файлу модели и (для не-Whisper движков) создаёт
/// директорию модели. Whisper: путь — это сам файл (`whisper_model_path` указывает
/// прямо на .bin). Остальные движки: путь — это директория; имя главного файла берём
/// из последнего сегмента URL (а не из `default_filename` — это имя ДИРЕКТОРИИ, не
/// файла; смешение сломало бы сохранение скачанной модели).
async fn prepare_main_dest(
    transcriber_type: &str,
    model_dir: &std::path::Path,
    model: &arcanaglyph_core::transcription_models::SpeechModelInfo,
) -> std::path::PathBuf {
    if transcriber_type == "whisper" {
        model_dir.to_path_buf()
    } else {
        // Ошибку не логируем отдельно: создание файла ниже вернёт её с контекстом.
        let _ = tokio::fs::create_dir_all(model_dir).await;
        let main_filename = model.download_url.rsplit('/').next().unwrap_or("model.bin");
        model_dir.join(main_filename)
    }
}

/// Чистит повреждённый главный файл (меньше порога `min_size`), чтобы не путать
/// atomic-rename при перекачке.
async fn remove_corrupted_main_file(main_dest: &std::path::Path, min_size: Option<u64>) {
    let main_meta = tokio::fs::metadata(main_dest).await;
    if let (Some(min), Ok(meta)) = (min_size, main_meta)
        && meta.is_file()
        && meta.len() < min
    {
        tracing::warn!(
            "Файл модели повреждён (размер {} байт, минимум {}) — будет перекачан: {}",
            meta.len(),
            min,
            main_dest.display()
        );
        if let Err(e) = tokio::fs::remove_file(main_dest).await {
            tracing::warn!("Не удалось удалить повреждённый файл {}: {}", main_dest.display(), e);
        }
    }
}

/// Что и куда скачивать в рамках одной модели — группирует параметры `download_model_files`
/// (Introduce Parameter Object). `model_id` намеренно не дублируется: он берётся из `DownloadCtx`.
pub(crate) struct ModelDownloadSpec<'a> {
    /// URL главного файла модели.
    pub url: &'a str,
    /// Куда сохранить главный файл.
    pub main_dest: &'a std::path::Path,
    /// Директория модели (цель распаковки zip и база для extra-файлов).
    pub model_dir: &'a std::path::Path,
    /// Дополнительные файлы: `(url, относительный путь внутри model_dir)`.
    pub extras: &'a [(&'a str, &'a str)],
    /// Минимальный размер главного файла (валидация + skip уже скачанного zip).
    pub min_size: Option<u64>,
}

/// Скачивает главный файл модели (со skip'ом уже валидного главного файла и zip),
/// при необходимости распаковывает zip и докачивает extra-файлы. Прогресс/распаковка
/// эмитятся внутри `download_file` / `extract_zip_into_model_dir`. Единый источник
/// для `ensure_active_model` (типовой путь: url/id/extras берутся из реестра) и
/// `registry::download_model` (ручная загрузка из UI, где url приходит параметром и
/// модели может не быть в реестре).
pub(crate) async fn download_model_files<R: tauri::Runtime>(
    ctx: &DownloadCtx<'_, R>,
    spec: &ModelDownloadSpec<'_>,
) -> Result<(), DownloadError> {
    let is_zip = spec.main_dest.extension().and_then(|s| s.to_str()) == Some("zip");
    // Skip: если главный файл уже на диске и проходит порог размера (для zip —
    // чтобы не перекачивать 1.8 ГБ ради повторной распаковки; для обычного файла —
    // чтобы не перекачивать 250 МБ при докачке extra-файлов после сбоя).
    let main_meta = tokio::fs::metadata(spec.main_dest).await;
    let main_already_valid = match main_meta {
        Ok(m) if m.is_file() => match spec.min_size {
            Some(min) => m.len() >= min,
            None => m.len() > 0,
        },
        _ => false,
    };
    if main_already_valid {
        tracing::info!(
            "Главный файл {} уже на диске и валиден по размеру — пропускаем загрузку{}",
            spec.main_dest.display(),
            if is_zip {
                " (zip будет распакован)"
            } else {
                ""
            }
        );
    } else {
        download_file(ctx, spec.url, spec.main_dest, 0, spec.min_size).await?;
    }
    // Если основной файл — .zip-архив, распаковываем сразу после скачивания.
    // Сейчас касается только Vosk; для будущих архивных моделей сработает автоматом.
    if is_zip {
        extract_zip_into_model_dir(spec.main_dest, spec.model_dir, ctx.model_id, ctx.app)
            .await
            .map_err(|detail| DownloadError::from_text("Не удалось распаковать архив модели", detail))?;
    }
    for (idx, (extra_url, rel)) in spec.extras.iter().enumerate() {
        let extra_dest = spec.model_dir.join(rel);
        // Для extra-файлов size-проверка не задаётся: размеры варьируются и порог в реестре пока один общий.
        download_file(ctx, extra_url, &extra_dest, idx + 1, None).await?;
    }
    Ok(())
}

/// Проверяет наличие модели для активного транскрайбера и при необходимости
/// скачивает её через `download_file()`. Прогресс эмитится через `download://progress`,
/// после завершения — `download://complete`. Возвращает [`PreparedActiveModel`] с
/// фактическим движком/путём (после перебазирования в текущий `models_base_dir` и,
/// при постоянной недоступности 404/410, ограниченного fallback'а GigaAM-пары).
///
/// Учитывает уже установленную модель из настроек: если путь из скопированного
/// конфига устарел/не существует, но валидная модель с тем же `default_filename`
/// лежит в текущем `cfg.models_base_dir`, используется она (без скачивания дефолтной).
/// Если модели нет ни там, ни там — скачивание идёт в текущий `models_base_dir`, а не
/// в чужой/устаревший путь.
///
/// Защита от прерванного скачивания: если файл существует, но меньше
/// `model.expected_min_size_bytes` — он считается повреждённым и удаляется
/// перед перекачиванием. Это лечит ситуацию, когда `make run` был оборван и
/// `whisper_model_load` падает с «expected N tensors, got 5».
pub(crate) async fn ensure_active_model(
    transcriber_type: &str,
    app: &tauri::AppHandle,
    cfg: &CoreConfig,
) -> Result<PreparedActiveModel, DownloadError> {
    let Some(plan) = plan_active_model(cfg, transcriber_type) else {
        // Неизвестный тип движка — пусть ArcanaEngine::new вернёт нормальную ошибку.
        return Ok(PreparedActiveModel {
            transcriber: transcriber_type.to_string(),
            path: std::path::PathBuf::new(),
            model_fallback: None,
        });
    };

    if plan.installed {
        if plan.rebased {
            tracing::info!(
                "Модель '{}' найдена в текущем каталоге моделей — перебазирую путь: {} → {}",
                transcriber_type,
                plan.config_path.display(),
                plan.path.display()
            );
            persist_rebased_model_path(transcriber_type, &plan.path);
        }
        return Ok(PreparedActiveModel {
            transcriber: transcriber_type.to_string(),
            path: plan.path,
            model_fallback: None,
        });
    }

    let Some(model) = plan.model else {
        return Err(DownloadError::other(
            format!("В реестре нет модели для движка '{}'", transcriber_type),
            format!("select_registry_model({transcriber_type}, ..) = None"),
        ));
    };

    tracing::info!(
        "Модель для '{}' не найдена локально или повреждена — скачиваю '{}' ({}) в {}",
        transcriber_type,
        model.display_name,
        model.size,
        plan.path.display()
    );

    match download_registry_model(model, &plan.path, app).await {
        Ok(()) => {
            // UI-уведомление best-effort: результат команды уже вернётся вызывающему.
            emit_download_complete(app, model.id);
            if plan.rebased {
                persist_rebased_model_path(model.transcriber_type, &plan.path);
            }
            tracing::info!("Модель '{}' успешно установлена", model.display_name);
            Ok(PreparedActiveModel {
                transcriber: model.transcriber_type.to_string(),
                path: plan.path,
                model_fallback: None,
            })
        }
        Err(err) => {
            let Some(fallback) = fallback_model_for(model, &err) else {
                return Err(err);
            };
            tracing::warn!(
                "Модель '{}' постоянно недоступна ({:?}) — ограниченный fallback на '{}' (конфиг пользователя не меняем)",
                model.id,
                err.kind,
                fallback.id
            );
            let fb_path = cfg.models_base_dir.join(fallback.default_filename);
            let fb_min = fallback.expected_min_size_bytes;
            if is_model_installed(&fb_path, fallback.transcriber_type, fb_min) {
                tracing::info!(
                    "Fallback-модель '{}' уже установлена в {} — скачивание не требуется",
                    fallback.id,
                    fb_path.display()
                );
            } else {
                download_registry_model(fallback, &fb_path, app)
                    .await
                    .inspect_err(|fb_err| {
                        tracing::error!(
                            "Ограниченный fallback на '{}' тоже не удался ({:?}): {}",
                            fallback.id,
                            fb_err.kind,
                            fb_err.detail
                        );
                    })?;
                emit_download_complete(app, fallback.id);
                tracing::info!("Fallback-модель '{}' успешно установлена", fallback.display_name);
            }
            Ok(PreparedActiveModel {
                transcriber: fallback.transcriber_type.to_string(),
                path: fb_path,
                model_fallback: Some((model.id.to_string(), fallback.id.to_string())),
            })
        }
    }
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
