use super::*;
use arcanaglyph_core::transcription_models;
use tauri::test::{MockRuntime, mock_app};

/// Хендл приложения на MockRuntime: функциям нужен `AppHandle` для `Emitter`,
/// но не живое окно и не дисплей. `App` держим живым рядом с хендлом.
fn mock_handle() -> (tauri::App<MockRuntime>, tauri::AppHandle<MockRuntime>) {
    let app = mock_app();
    let handle = app.handle().clone();
    (app, handle)
}

/// Одноразовый локальный HTTP-сервер на 127.0.0.1: отдаёт `body` со статусом
/// `status_line` (например "200 OK" / "404 Not Found") на каждый из `requests`
/// запросов. Внешняя сеть не нужна.
fn serve_http_with_status(
    status_line: &'static str,
    body: Vec<u8>,
    requests: usize,
) -> (String, std::thread::JoinHandle<()>) {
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
                "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).expect("write head");
            stream.write_all(&body).expect("write body");
            stream.flush().expect("flush");
        }
    });
    (format!("http://{}/model.bin", addr), worker)
}

/// Одноразовый локальный HTTP-сервер 200 OK.
fn serve_http(body: Vec<u8>, requests: usize) -> (String, std::thread::JoinHandle<()>) {
    serve_http_with_status("200 OK", body, requests)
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

/// Создаёт файл заданного размера без реального выделения диска (sparse):
/// достаточно для проверки порога `expected_min_size_bytes` в тестах.
fn sparse_file(path: &std::path::Path, len: u64) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    let f = std::fs::File::create(path).expect("create sparse file");
    f.set_len(len).expect("set_len sparse file");
}

/// Создаёт валидную директорию GigaAM v3 CTC (главный файл порога + vocab).
fn write_valid_gigaam_ctc(dir: &std::path::Path) {
    let min = transcription_models::find("gigaam-v3-e2e-ctc")
        .and_then(|m| m.expected_min_size_bytes)
        .expect("ctc min size");
    sparse_file(&dir.join("v3_e2e_ctc.int8.onnx"), min);
    std::fs::write(dir.join("v3_e2e_ctc_vocab.txt"), b"vocab").unwrap();
}

#[test]
fn plan_active_model_unknown_type_is_none() {
    assert!(plan_active_model(&CoreConfig::default(), "totally-unknown").is_none());
}

#[test]
fn plan_active_model_uses_valid_config_path_without_rebase() {
    let base = tempfile::tempdir().unwrap();
    let custom = base.path().join("custom-models/ctc");
    write_valid_gigaam_ctc(&custom);
    let cfg = CoreConfig {
        models_base_dir: base.path().join("models"),
        gigaam_model_path: custom.clone(),
        ..Default::default()
    };

    let plan = plan_active_model(&cfg, "gigaam").expect("known engine");

    assert!(plan.installed);
    assert!(!plan.rebased);
    assert_eq!(plan.path, custom);
    assert_eq!(plan.model.map(|m| m.id), Some("gigaam-v3-e2e-ctc"));
}

#[test]
fn plan_active_model_rebases_stale_path_to_valid_model_in_models_base_dir() {
    // Путь из скопированного конфига указывает в несуществующее место, но
    // валидная GigaAM CTC лежит в текущем models_base_dir — используем её и
    // перебазируем без скачивания.
    let base = tempfile::tempdir().unwrap();
    let models_dir = base.path().join("models");
    let valid = models_dir.join("gigaam-v3-e2e-ctc");
    write_valid_gigaam_ctc(&valid);
    let cfg = CoreConfig {
        models_base_dir: models_dir.clone(),
        gigaam_model_path: base.path().join("old-machine/gigaam-v3-e2e-ctc"),
        ..Default::default()
    };

    let plan = plan_active_model(&cfg, "gigaam").expect("known engine");

    assert!(plan.installed, "модель в models_base_dir валидна");
    assert!(plan.rebased, "путь нужно перебазировать");
    assert_eq!(plan.path, valid);
    assert_eq!(plan.config_path, base.path().join("old-machine/gigaam-v3-e2e-ctc"));
}

#[test]
fn plan_active_model_downloads_active_model_into_current_models_base_dir() {
    // Старый чужой абсолютный путь пуст, в models_base_dir модели нет —
    // цель скачивания = текущий models_base_dir/<default_filename>, не чужой путь.
    let base = tempfile::tempdir().unwrap();
    let models_dir = base.path().join("models");
    let stale = base.path().join("foreign-machine/gigaam-v3-e2e-ctc");
    let cfg = CoreConfig {
        models_base_dir: models_dir.clone(),
        gigaam_model_path: stale.clone(),
        ..Default::default()
    };

    let plan = plan_active_model(&cfg, "gigaam").expect("known engine");

    assert!(!plan.installed);
    assert!(plan.rebased, "итоговый путь отличается от старого config-пути");
    assert_eq!(plan.path, models_dir.join("gigaam-v3-e2e-ctc"));
    assert!(!plan.path.starts_with(&stale), "не пишем в чужой путь");
    assert_eq!(plan.model.map(|m| m.id), Some("gigaam-v3-e2e-ctc"));
}

#[test]
fn plan_active_model_active_config_model_available_does_not_need_rnnt_default() {
    // Инвариант: если активная модель из настроек (GigaAM CTC) доступна —
    // она installed, скачивание не требуется (дефолтная RNN-T не при чём).
    let base = tempfile::tempdir().unwrap();
    let models_dir = base.path().join("models");
    write_valid_gigaam_ctc(&models_dir.join("gigaam-v3-e2e-ctc"));
    let cfg = CoreConfig {
        transcriber: arcanaglyph_core::config::TranscriberType::GigaAm,
        models_base_dir: models_dir.clone(),
        gigaam_model_path: models_dir.join("gigaam-v3-e2e-ctc"),
        // RNN-T-модели на диске нет.
        gigaam_rnnt_model_path: models_dir.join("gigaam-v3-e2e-rnnt"),
        ..Default::default()
    };
    let plan = plan_active_model(&cfg, "gigaam").expect("known engine");
    assert!(plan.installed);
    assert!(!plan.rebased);
    assert_eq!(plan.model.map(|m| m.id), Some("gigaam-v3-e2e-ctc"));
    assert!(!models_dir.join("gigaam-v3-e2e-rnnt").exists());
}

/// Создаёт валидную директорию GigaAM v3 RNN-T (encoder порога + decoder/joint/vocab).
fn write_valid_gigaam_rnnt(dir: &std::path::Path) {
    let min = transcription_models::find("gigaam-v3-e2e-rnnt")
        .and_then(|m| m.expected_min_size_bytes)
        .expect("rnnt min size");
    sparse_file(&dir.join("v3_e2e_rnnt_encoder.int8.onnx"), min);
    std::fs::write(dir.join("v3_e2e_rnnt_decoder.int8.onnx"), b"dec").unwrap();
    std::fs::write(dir.join("v3_e2e_rnnt_joint.int8.onnx"), b"joint").unwrap();
    std::fs::write(dir.join("v3_e2e_rnnt_vocab.txt"), b"vocab").unwrap();
}

#[test]
fn plan_active_model_rebases_gigaam_rnnt_to_models_base_dir() {
    let base = tempfile::tempdir().unwrap();
    let models_dir = base.path().join("models");
    let valid = models_dir.join("gigaam-v3-e2e-rnnt");
    write_valid_gigaam_rnnt(&valid);
    let cfg = CoreConfig {
        models_base_dir: models_dir.clone(),
        gigaam_rnnt_model_path: base.path().join("old/gigaam-v3-e2e-rnnt"),
        ..Default::default()
    };

    let plan = plan_active_model(&cfg, "gigaam-rnnt").expect("known engine");

    assert!(plan.installed);
    assert!(plan.rebased);
    assert_eq!(plan.path, valid);
    assert_eq!(plan.model.map(|m| m.id), Some("gigaam-v3-e2e-rnnt"));
}

/// Создаёт валидную директорию GigaAM v4 E2E CTC (главный файл порога + E2E-словарь).
fn write_valid_gigaam_v4_ctc(dir: &std::path::Path) {
    let min = transcription_models::find("gigaam-v4-e2e-ctc")
        .and_then(|m| m.expected_min_size_bytes)
        .expect("v4 ctc min size");
    sparse_file(&dir.join("v4_ctc.int8.onnx"), min);
    std::fs::write(dir.join("v4_ctc_e2e_vocab.txt"), b"vocab").unwrap();
}

/// Создаёт валидную директорию GigaAM v4 E2E RNN-T (энкодер порога + decoder/joint/vocab).
fn write_valid_gigaam_v4_rnnt(dir: &std::path::Path) {
    let min = transcription_models::find("gigaam-v4-e2e-rnnt")
        .and_then(|m| m.expected_min_size_bytes)
        .expect("v4 rnnt min size");
    sparse_file(&dir.join("v4_rnnt_encoder.int8.onnx"), min);
    std::fs::write(dir.join("v4_rnnt_e2e_decoder.int8.onnx"), b"dec").unwrap();
    std::fs::write(dir.join("v4_rnnt_e2e_joint.int8.onnx"), b"joint").unwrap();
    std::fs::write(dir.join("v4_rnnt_e2e_vocab.txt"), b"vocab").unwrap();
}

#[test]
fn plan_active_model_rebases_gigaam_v4_models_to_models_base_dir() {
    let base = tempfile::tempdir().unwrap();
    let models_dir = base.path().join("models");
    let valid_ctc = models_dir.join("gigaam-v4-e2e-ctc");
    write_valid_gigaam_v4_ctc(&valid_ctc);
    let cfg = CoreConfig {
        models_base_dir: models_dir.clone(),
        gigaam_v4_ctc_model_path: base.path().join("old/gigaam-v4-e2e-ctc"),
        ..Default::default()
    };
    let plan = plan_active_model(&cfg, "gigaam-v4-ctc").expect("known engine");
    assert!(plan.installed);
    assert!(plan.rebased);
    assert_eq!(plan.path, valid_ctc);
    assert_eq!(plan.model.map(|m| m.id), Some("gigaam-v4-e2e-ctc"));

    let valid_rnnt = models_dir.join("gigaam-v4-e2e-rnnt");
    write_valid_gigaam_v4_rnnt(&valid_rnnt);
    let cfg = CoreConfig {
        models_base_dir: models_dir.clone(),
        gigaam_v4_rnnt_model_path: base.path().join("old/gigaam-v4-e2e-rnnt"),
        ..Default::default()
    };
    let plan = plan_active_model(&cfg, "gigaam-v4-rnnt").expect("known engine");
    assert!(plan.installed);
    assert!(plan.rebased);
    assert_eq!(plan.path, valid_rnnt);
    assert_eq!(plan.model.map(|m| m.id), Some("gigaam-v4-e2e-rnnt"));
}

#[test]
fn select_registry_model_v4_types_resolve_to_their_models() {
    assert_eq!(
        select_registry_model("gigaam-v4-ctc", "").map(|m| m.id),
        Some("gigaam-v4-e2e-ctc")
    );
    assert_eq!(
        select_registry_model("gigaam-v4-rnnt", "").map(|m| m.id),
        Some("gigaam-v4-e2e-rnnt")
    );
}

#[test]
fn fallback_model_for_only_permanent_unavailable_and_gigaam_pair() {
    let rnnt = transcription_models::find("gigaam-v3-e2e-rnnt").expect("rnnt в реестре");
    let ctc_id = transcription_models::find("gigaam-v3-e2e-ctc")
        .expect("ctc в реестре")
        .id;

    let permanent = DownloadError::new(
        ModelDownloadErrorKind::PermanentUnavailable,
        "недоступна",
        "GET http://x: 404",
    );
    let fb = fallback_model_for(rnnt, &permanent).expect("fallback на пару");
    assert_eq!(fb.id, "gigaam-v3-e2e-ctc");
    assert_eq!(fb.id, ctc_id);

    // Сетевая ошибка (таймаут/DNS) — НЕ повод менять модель.
    let network = DownloadError::new(ModelDownloadErrorKind::Network, "сеть", "timeout");
    assert!(fallback_model_for(rnnt, &network).is_none());
    // Иные ошибки — тоже нет.
    for kind in [
        ModelDownloadErrorKind::HttpStatus,
        ModelDownloadErrorKind::DiskSpace,
        ModelDownloadErrorKind::Corrupted,
        ModelDownloadErrorKind::Other,
    ] {
        let err = DownloadError::new(kind, "err", "detail");
        assert!(fallback_model_for(rnnt, &err).is_none(), "kind {kind:?}");
    }
    // Для моделей вне пары fallback запрещён.
    let vosk = &transcription_models::vosk_russian_speech_model::MODEL;
    assert!(fallback_model_for(vosk, &permanent).is_none());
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

    assert_eq!(err.kind, ModelDownloadErrorKind::Corrupted);
    assert!(err.message.contains("ожидалось не меньше"), "err: {}", err.message);
    assert!(!dest.exists(), "обрезанный файл не должен появиться под целевым именем");
    assert!(dir.path().join("model.bin.partial").exists());
    server.join().unwrap();
}

#[tokio::test]
async fn download_file_unreachable_url_reports_network_error() {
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

    assert_eq!(err.kind, ModelDownloadErrorKind::Network);
    assert!(err.message.contains("Ошибка запроса"), "err: {}", err.message);
    // Основное сообщение не содержит сырой URL (он только в detail для лога).
    assert!(!err.message.contains("127.0.0.1"), "message: {}", err.message);
    assert!(err.detail.contains("127.0.0.1"), "detail: {}", err.detail);
}

#[tokio::test]
async fn download_file_http_404_is_permanent_unavailable_without_writing_file() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.bin");
    let (url, server) = serve_http_with_status("404 Not Found", b"<html>not found</html>".to_vec(), 1);
    let (_app, handle) = mock_handle();
    let ctx = DownloadCtx {
        app: &handle,
        model_id: "m",
        total_files: 1,
    };

    let err = download_file(&ctx, &url, &dest, 0, None).await.unwrap_err();

    assert_eq!(err.kind, ModelDownloadErrorKind::PermanentUnavailable);
    assert!(!dest.exists(), "404-HTML не должен сохраняться как файл модели");
    assert!(!dir.path().join("model.bin.partial").exists());
    assert!(!err.message.contains("http://"), "message: {}", err.message);
    server.join().unwrap();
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
async fn download_model_files_skips_valid_main_file_and_fetches_only_extras() {
    let dir = tempfile::tempdir().unwrap();
    let model_dir = dir.path().join("model");
    std::fs::create_dir_all(&model_dir).unwrap();
    let main_dest = model_dir.join("main.bin");
    // Главный файл уже скачан и валиден по размеру.
    std::fs::write(&main_dest, b"existing-main").unwrap();
    let extra_body = b"extra".to_vec();
    // Сервер поднимаем на ОДИН запрос: если главный файл не пропущен, тест повиснет/упадёт.
    let (extra_url, server) = serve_http(extra_body.clone(), 1);
    let (_app, handle) = mock_handle();
    let ctx = DownloadCtx {
        app: &handle,
        model_id: "m",
        total_files: 2,
    };
    let extras: &[(&str, &str)] = &[(&extra_url, "extra/extra.txt")];
    let spec = ModelDownloadSpec {
        // URL главного файла заведомо недоступен: валидный файл обязан исключить его загрузку.
        url: "http://127.0.0.1:1/never-main",
        main_dest: &main_dest,
        model_dir: &model_dir,
        extras,
        min_size: Some(5),
    };

    download_model_files(&ctx, &spec).await.unwrap();

    assert_eq!(std::fs::read(&main_dest).unwrap(), b"existing-main");
    assert_eq!(std::fs::read(model_dir.join("extra/extra.txt")).unwrap(), extra_body);
    server.join().unwrap();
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
async fn prepare_main_dest_v4_paths_match_installed_checks() {
    // Имя главного файла из URL обязано совпасть с тем, что `is_model_installed`
    // ждёт в каталоге модели (иначе скачанный файл не будет засчитан установленным).
    let dir = tempfile::tempdir().unwrap();
    for (transcriber_type, model_id, expected_file) in [
        ("gigaam-v4-ctc", "gigaam-v4-e2e-ctc", "v4_ctc.int8.onnx"),
        ("gigaam-v4-rnnt", "gigaam-v4-e2e-rnnt", "v4_rnnt_encoder.int8.onnx"),
    ] {
        let model_dir = dir.path().join(transcriber_type);
        let model = transcription_models::find(model_id).expect("v4 модель в реестре");
        let got = prepare_main_dest(transcriber_type, &model_dir, model).await;
        assert_eq!(got, model_dir.join(expected_file));
    }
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
