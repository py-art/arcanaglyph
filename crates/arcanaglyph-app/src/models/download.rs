// crates/arcanaglyph-app/src/models/download.rs
//
// Скачивание моделей с прогресс-эвентами, распаковка zip (Vosk) и
// `ensure_active_model` — гарантирует наличие модели активного движка на
// диске перед стартом engine. Все ошибки преобразуются в `String`, потому
// что вызывающий код (Tauri-spawn и команда `download_model`) ожидает
// именно `Result<_, String>`.

use super::installed::{config_model_path, is_model_installed};
use arcanaglyph_core::CoreConfig;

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
) -> Result<u64, String> {
    use futures_util::StreamExt;
    use tauri::Emitter;

    let total_size = response.content_length().unwrap_or(0);
    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_progress: u64 = 0;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Ошибка скачивания {}: {}", filename, e))?;
        tokio::io::AsyncWriteExt::write_all(file, &chunk)
            .await
            .map_err(|e| format!("Ошибка записи {}: {}", filename, e))?;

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

pub(crate) async fn download_file<R: tauri::Runtime>(
    ctx: &DownloadCtx<'_, R>,
    url: &str,
    dest: &std::path::Path,
    file_idx: usize,
    min_size: Option<u64>,
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        // Ошибку не логируем отдельно: создание файла ниже вернёт её с контекстом.
        let _ = tokio::fs::create_dir_all(parent).await;
    }

    let filename = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    // Скачиваем во временный *.partial, по успеху делаем atomic rename.
    let partial = {
        let mut s = dest.as_os_str().to_os_string();
        s.push(".partial");
        std::path::PathBuf::from(s)
    };
    tracing::info!(
        "Скачивание [{}/{}] {} → {}",
        file_idx + 1,
        ctx.total_files,
        filename,
        dest.display()
    );

    let response = reqwest::get(url)
        .await
        .map_err(|e| format!("Ошибка запроса {}: {}", filename, e))?;

    let mut file = tokio::fs::File::create(&partial)
        .await
        .map_err(|e| format!("Не удалось создать {}: {}", partial.display(), e))?;

    let downloaded = stream_to_file(ctx, response, &mut file, filename, file_idx).await?;

    // Гарантируем, что данные сброшены на диск перед rename
    if let Err(e) = tokio::io::AsyncWriteExt::flush(&mut file).await {
        return Err(format!("Ошибка flush {}: {}", filename, e));
    }
    drop(file);

    // Валидация размера до rename — иначе мы рискуем «успешно» переименовать обрезанный файл.
    if let Some(min) = min_size
        && downloaded < min
    {
        return Err(format!(
            "Скачано {} байт для {}, ожидалось не меньше {} (источник вернул обрезанный ответ)",
            downloaded, filename, min
        ));
    }

    tokio::fs::rename(&partial, dest).await.map_err(|e| {
        format!(
            "Не удалось переименовать {} → {}: {}",
            partial.display(),
            dest.display(),
            e
        )
    })?;
    Ok(())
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

/// Резолвит путь к модели активного движка из конфига. `None` — неизвестный тип
/// движка: вызывающий код тогда просто выходит (engine create вернёт нормальную ошибку).
/// Чистая функция — тестируема без диска.
fn resolve_active_model_path(cfg: &CoreConfig, transcriber_type: &str) -> Option<std::path::PathBuf> {
    config_model_path(cfg, transcriber_type).map(std::path::Path::to_path_buf)
}

/// Выбирает запись реестра для движка. Для Whisper в реестре несколько моделей
/// (Tiny/Small/Large) с разными размерами — выбираем ту, чей `default_filename`
/// совпадает с именем файла в config-пути, иначе валидация может ошибочно посчитать
/// Tiny-файл (~75 МБ) повреждённым по порогу Small (~400 МБ) или наоборот. Для
/// остальных движков — одна модель на тип. Чистая функция — тестируема без диска.
fn select_registry_model(
    transcriber_type: &str,
    filename: &str,
) -> Option<&'static arcanaglyph_core::transcription_models::SpeechModelInfo> {
    use arcanaglyph_core::transcription_models;
    if transcriber_type == "whisper" && !filename.is_empty() {
        transcription_models::find_by_type_and_filename(transcriber_type, filename)
    } else {
        transcription_models::find_by_transcriber_type(transcriber_type)
    }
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

/// Скачивает главный файл модели (со skip'ом уже валидного zip), при необходимости
/// распаковывает zip и докачивает extra-файлы. Прогресс/распаковка эмитятся внутри
/// `download_file` / `extract_zip_into_model_dir`. Единый источник для `ensure_active_model`
/// (типовой путь: url/id/extras берутся из реестра) и `registry::download_model` (ручная
/// загрузка из UI, где url приходит параметром и модели может не быть в реестре).
pub(crate) async fn download_model_files<R: tauri::Runtime>(
    ctx: &DownloadCtx<'_, R>,
    spec: &ModelDownloadSpec<'_>,
) -> Result<(), String> {
    // Тот же skip как в download_model: если zip уже скачан и валиден по размеру,
    // не перекачиваем 1.8 ГБ ради повторной попытки распаковки.
    let zip_meta = tokio::fs::metadata(spec.main_dest).await;
    let zip_already_downloaded = spec.main_dest.extension().and_then(|s| s.to_str()) == Some("zip")
        && match (spec.min_size, zip_meta) {
            (Some(min), Ok(m)) if m.is_file() => m.len() >= min,
            _ => false,
        };
    if zip_already_downloaded {
        tracing::info!(
            "zip-архив {} уже на диске и валидного размера — пропускаем загрузку",
            spec.main_dest.display()
        );
    } else {
        download_file(ctx, spec.url, spec.main_dest, 0, spec.min_size).await?;
    }
    // Если основной файл — .zip-архив, распаковываем сразу после скачивания.
    // Сейчас касается только Vosk; для будущих архивных моделей сработает автоматом.
    if spec.main_dest.extension().and_then(|s| s.to_str()) == Some("zip") {
        extract_zip_into_model_dir(spec.main_dest, spec.model_dir, ctx.model_id, ctx.app).await?;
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
/// после завершения — `download://complete`. Возвращает Ok(()) когда модель установлена
/// (включая случай, когда она уже была на диске).
///
/// Защита от прерванного скачивания: если файл существует, но меньше
/// `model.expected_min_size_bytes` — он считается повреждённым и удаляется
/// перед перекачиванием. Это лечит ситуацию, когда `make run` был оборван и
/// `whisper_model_load` падает с «expected N tensors, got 5».
pub async fn ensure_active_model(transcriber_type: &str, app: &tauri::AppHandle) -> Result<(), String> {
    use tauri::Emitter;

    let cfg = CoreConfig::load().map_err(|e| e.to_string())?;
    let Some(path) = resolve_active_model_path(&cfg, transcriber_type) else {
        return Ok(()); // unknown тип — пусть engine create вернёт нормальную ошибку
    };

    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let model = select_registry_model(transcriber_type, filename);
    let min_size = model.and_then(|m| m.expected_min_size_bytes);

    if is_model_installed(&path, transcriber_type, min_size) {
        return Ok(()); // модель уже на месте и валидна
    }

    let model = model.ok_or_else(|| format!("В реестре нет модели для движка '{}'", transcriber_type))?;
    tracing::info!(
        "Модель для '{}' не найдена локально или повреждена — скачиваю '{}' ({})",
        transcriber_type,
        model.display_name,
        model.size
    );

    let main_dest = prepare_main_dest(transcriber_type, &path, model).await;
    remove_corrupted_main_file(&main_dest, min_size).await;

    let ctx = DownloadCtx {
        app,
        model_id: model.id,
        total_files: 1 + model.extra_files.unwrap_or(&[]).len(),
    };
    let spec = ModelDownloadSpec {
        url: model.download_url,
        main_dest: &main_dest,
        model_dir: &path,
        extras: model.extra_files.unwrap_or(&[]),
        min_size,
    };
    download_model_files(&ctx, &spec).await?;

    // UI-уведомление best-effort: результат команды уже вернётся вызывающему.
    let _ = app.emit("download://complete", serde_json::json!({ "model_id": model.id }));
    tracing::info!("Модель '{}' успешно установлена", model.display_name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcanaglyph_core::transcription_models;
    use std::path::PathBuf;
    use tauri::test::{MockRuntime, mock_app};

    /// Хендл приложения на MockRuntime: функциям нужен `AppHandle` для `Emitter`,
    /// но не живое окно и не дисплей. `App` держим живым рядом с хендлом.
    fn mock_handle() -> (tauri::App<MockRuntime>, tauri::AppHandle<MockRuntime>) {
        let app = mock_app();
        let handle = app.handle().clone();
        (app, handle)
    }

    /// Одноразовый локальный HTTP-сервер на 127.0.0.1: отдаёт `body` на каждый
    /// из `requests` запросов и закрывает соединение. Внешняя сеть не нужна.
    fn serve_http(body: Vec<u8>, requests: usize) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local http");
        let addr = listener.local_addr().expect("local addr");
        let worker = std::thread::spawn(move || {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().expect("accept");
                // Дочитываем заголовки запроса до пустой строки, затем отвечаем.
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut buf).expect("read request");
                    if n == 0 {
                        break;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).expect("write head");
                stream.write_all(&body).expect("write body");
                stream.flush().expect("flush");
            }
        });
        (format!("http://{}/model.bin", addr), worker)
    }

    /// Собирает zip-архив из пар `(путь внутри архива, содержимое)`.
    fn write_zip(path: &std::path::Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let file = std::fs::File::create(path).expect("create zip");
        let mut zip = zip::ZipWriter::new(file);
        for (name, data) in entries {
            zip.start_file(*name, SimpleFileOptions::default())
                .expect("start zip file");
            zip.write_all(data).expect("write zip entry");
        }
        zip.finish().expect("finish zip");
    }

    #[test]
    fn resolve_active_model_path_maps_each_engine() {
        let cfg = CoreConfig {
            model_path: PathBuf::from("/m/vosk"),
            whisper_model_path: PathBuf::from("/m/whisper.bin"),
            gigaam_model_path: PathBuf::from("/m/gigaam"),
            gigaam_rnnt_model_path: PathBuf::from("/m/rnnt"),
            qwen3asr_model_path: PathBuf::from("/m/qwen"),
            ..Default::default()
        };
        assert_eq!(resolve_active_model_path(&cfg, "vosk"), Some(PathBuf::from("/m/vosk")));
        assert_eq!(
            resolve_active_model_path(&cfg, "whisper"),
            Some(PathBuf::from("/m/whisper.bin"))
        );
        assert_eq!(
            resolve_active_model_path(&cfg, "gigaam"),
            Some(PathBuf::from("/m/gigaam"))
        );
        assert_eq!(
            resolve_active_model_path(&cfg, "gigaam-rnnt"),
            Some(PathBuf::from("/m/rnnt"))
        );
        assert_eq!(
            resolve_active_model_path(&cfg, "qwen3asr"),
            Some(PathBuf::from("/m/qwen"))
        );
    }

    #[test]
    fn resolve_active_model_path_unknown_is_none() {
        assert_eq!(
            resolve_active_model_path(&CoreConfig::default(), "totally-unknown"),
            None
        );
    }

    #[test]
    fn select_registry_model_non_whisper_by_type() {
        // Не-Whisper: одна модель на тип, filename игнорируется.
        let m = select_registry_model("gigaam", "");
        assert!(m.is_some(), "gigaam модель должна быть в реестре");
        assert_eq!(m.unwrap().transcriber_type, "gigaam");
    }

    // Whisper-модели за cargo-feature — в тестовой сборке их может не быть в реестре,
    // поэтому проверяем не наличие модели, а КОРРЕКТНОСТЬ ДЕЛЕГАЦИИ (какую ветку выбирает
    // select_registry_model). Инвариант держится и когда обе стороны дают None.
    #[test]
    fn select_registry_model_whisper_with_filename_delegates_by_file() {
        let expected = transcription_models::find_by_type_and_filename("whisper", "ggml-large-v3-turbo.bin");
        let got = select_registry_model("whisper", "ggml-large-v3-turbo.bin");
        assert_eq!(got.map(|m| m.id), expected.map(|m| m.id));
    }

    #[test]
    fn select_registry_model_whisper_empty_filename_delegates_by_type() {
        let expected = transcription_models::find_by_transcriber_type("whisper");
        let got = select_registry_model("whisper", "");
        assert_eq!(got.map(|m| m.id), expected.map(|m| m.id));
    }

    #[test]
    fn select_registry_model_unknown_is_none() {
        assert!(select_registry_model("totally-unknown", "").is_none());
    }

    #[tokio::test]
    async fn download_file_saves_body_and_drops_partial() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("nested/model.bin");
        let body = b"model-bytes".to_vec();
        let (url, server) = serve_http(body.clone(), 1);
        let (_app, handle) = mock_handle();
        let ctx = DownloadCtx {
            app: &handle,
            model_id: "test-model",
            total_files: 1,
        };

        download_file(&ctx, &url, &dest, 0, Some(body.len() as u64))
            .await
            .unwrap();

        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert!(!dir.path().join("nested/model.bin.partial").exists());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn download_file_min_size_mismatch_keeps_partial_and_no_dest() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        let (url, server) = serve_http(b"short".to_vec(), 1);
        let (_app, handle) = mock_handle();
        let ctx = DownloadCtx {
            app: &handle,
            model_id: "m",
            total_files: 1,
        };

        let err = download_file(&ctx, &url, &dest, 0, Some(1000)).await.unwrap_err();

        assert!(err.contains("ожидалось не меньше"), "err: {err}");
        assert!(!dest.exists(), "обрезанный файл не должен появиться под целевым именем");
        assert!(dir.path().join("model.bin.partial").exists());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn download_file_unreachable_url_reports_request_error() {
        let dir = tempfile::tempdir().unwrap();
        let (_app, handle) = mock_handle();
        let ctx = DownloadCtx {
            app: &handle,
            model_id: "m",
            total_files: 1,
        };

        let err = download_file(&ctx, "http://127.0.0.1:1/model.bin", &dir.path().join("m.bin"), 0, None)
            .await
            .unwrap_err();

        assert!(err.contains("Ошибка запроса"), "err: {err}");
    }

    #[tokio::test]
    async fn extract_zip_into_model_dir_extracts_and_removes_archive() {
        let dir = tempfile::tempdir().unwrap();
        let expected_dir = dir.path().join("vosk-model-test");
        std::fs::create_dir_all(&expected_dir).unwrap();
        let zip_path = expected_dir.join("vosk-model-test.zip");
        write_zip(
            &zip_path,
            &[
                ("vosk-model-test/conf/model.conf", b"cfg"),
                ("vosk-model-test/am/final.mdl", b"am"),
            ],
        );
        let (_app, handle) = mock_handle();

        extract_zip_into_model_dir(&zip_path, &expected_dir, "vosk-model-test", &handle)
            .await
            .unwrap();

        assert_eq!(std::fs::read(expected_dir.join("conf/model.conf")).unwrap(), b"cfg");
        assert!(expected_dir.join("am/final.mdl").exists());
        assert!(!zip_path.exists(), "архив удаляется после успешной распаковки");
    }

    #[tokio::test]
    async fn extract_zip_into_model_dir_without_conf_cleans_artifacts_and_keeps_zip() {
        let dir = tempfile::tempdir().unwrap();
        let expected_dir = dir.path().join("vosk-model-broken");
        std::fs::create_dir_all(&expected_dir).unwrap();
        let zip_path = expected_dir.join("vosk-model-broken.zip");
        write_zip(&zip_path, &[("vosk-model-broken/am/final.mdl", b"am")]);
        let (_app, handle) = mock_handle();

        let err = extract_zip_into_model_dir(&zip_path, &expected_dir, "vosk-model-broken", &handle)
            .await
            .unwrap_err();

        assert!(err.contains("нет"), "err: {err}");
        assert!(zip_path.exists(), "архив сохраняется для retry без перекачки");
        assert!(!expected_dir.join("am").exists(), "частично распакованное удаляется");
    }

    #[tokio::test]
    async fn download_model_files_downloads_main_and_extras() {
        let dir = tempfile::tempdir().unwrap();
        let model_dir = dir.path().join("model");
        std::fs::create_dir_all(&model_dir).unwrap();
        let main_dest = model_dir.join("main.bin");
        let body = b"main".to_vec();
        // Два запроса: главный файл + один extra.
        let (url, server) = serve_http(body.clone(), 2);
        let (_app, handle) = mock_handle();
        let ctx = DownloadCtx {
            app: &handle,
            model_id: "m",
            total_files: 2,
        };
        let extras: &[(&str, &str)] = &[(&url, "extra/extra.txt")];
        let spec = ModelDownloadSpec {
            url: &url,
            main_dest: &main_dest,
            model_dir: &model_dir,
            extras,
            min_size: None,
        };

        download_model_files(&ctx, &spec).await.unwrap();

        assert_eq!(std::fs::read(&main_dest).unwrap(), body);
        assert_eq!(std::fs::read(model_dir.join("extra/extra.txt")).unwrap(), body);
        server.join().unwrap();
    }

    #[tokio::test]
    async fn download_model_files_skips_valid_zip_and_extracts() {
        let dir = tempfile::tempdir().unwrap();
        let model_dir = dir.path().join("vosk-model-cached");
        std::fs::create_dir_all(&model_dir).unwrap();
        let zip_path = model_dir.join("vosk-model-cached.zip");
        write_zip(&zip_path, &[("vosk-model-cached/conf/model.conf", b"cfg")]);
        let (_app, handle) = mock_handle();
        let ctx = DownloadCtx {
            app: &handle,
            model_id: "m",
            total_files: 1,
        };
        let spec = ModelDownloadSpec {
            // URL заведомо недоступен: валидный zip на диске обязан исключить скачивание.
            url: "http://127.0.0.1:1/never",
            main_dest: &zip_path,
            model_dir: &model_dir,
            extras: &[],
            min_size: Some(1),
        };

        download_model_files(&ctx, &spec).await.unwrap();

        assert!(model_dir.join("conf/model.conf").exists());
        assert!(!zip_path.exists());
    }

    #[tokio::test]
    async fn prepare_main_dest_whisper_is_the_file_path_itself() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ggml.bin");
        let model = transcription_models::find_by_transcriber_type("whisper")
            .or_else(|| transcription_models::find_by_transcriber_type("gigaam"))
            .expect("в реестре есть хотя бы одна модель");

        let got = prepare_main_dest("whisper", &path, model).await;

        assert_eq!(got, path);
    }

    #[tokio::test]
    async fn prepare_main_dest_engine_dir_uses_url_filename_and_creates_dir() {
        let dir = tempfile::tempdir().unwrap();
        let model_dir = dir.path().join("gigaam");
        let model = transcription_models::find_by_transcriber_type("gigaam").expect("gigaam модель в реестре");

        let got = prepare_main_dest("gigaam", &model_dir, model).await;

        let expected_name = model.download_url.rsplit('/').next().unwrap();
        assert_eq!(got, model_dir.join(expected_name));
        assert!(model_dir.is_dir(), "директория модели должна быть создана");
    }

    #[tokio::test]
    async fn remove_corrupted_main_file_removes_only_too_small() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.bin");
        std::fs::write(&small, vec![0u8; 3]).unwrap();
        let big = dir.path().join("big.bin");
        std::fs::write(&big, vec![0u8; 10]).unwrap();

        remove_corrupted_main_file(&small, Some(10)).await;
        remove_corrupted_main_file(&big, Some(10)).await;
        remove_corrupted_main_file(&dir.path().join("missing.bin"), Some(10)).await;

        assert!(!small.exists(), "повреждённый (меньше порога) удалён");
        assert!(big.exists(), "файл валидного размера не тронут");
    }
}
