// crates/arcanaglyph-app/src/models/installed.rs
//
// Проверка «модель установлена на диске» — ключевые файлы движка, а не просто
// существование директории. Вынесено в отдельный нейтральный модуль, чтобы и
// `registry` (guard в download_model, get_models), и `download::ensure_active_model`
// зависели от него, не образуя цикла `download ↔ registry`.

use arcanaglyph_core::CoreConfig;

/// Путь к модели движка в конфиге по строковому id движка. Единый маппинг
/// `transcriber_type → поле CoreConfig`: раньше этот `match` дублировался в
/// `download::resolve_active_model_path`, `registry::resolve_model_file_path`,
/// `registry::apply_model_config_path` и `registry::clear_model_config_path_if_matches`.
/// `None` — неизвестный тип движка. Чистая функция — тестируема без диска.
pub(crate) fn config_model_path<'a>(cfg: &'a CoreConfig, transcriber_type: &str) -> Option<&'a std::path::Path> {
    let path = match transcriber_type {
        "vosk" => &cfg.model_path,
        "whisper" => &cfg.whisper_model_path,
        "gigaam" => &cfg.gigaam_model_path,
        "gigaam-rnnt" => &cfg.gigaam_rnnt_model_path,
        "gigaam-v4-ctc" => &cfg.gigaam_v4_ctc_model_path,
        "gigaam-v4-rnnt" => &cfg.gigaam_v4_rnnt_model_path,
        "qwen3asr" => &cfg.qwen3asr_model_path,
        _ => return None,
    };
    Some(path)
}

/// Мутабельная ссылка на поле конфига с путём модели движка — тот же единый
/// маппинг, что и в [`config_model_path`], для записи/очистки. `None` — неизвестный
/// тип движка.
pub(crate) fn config_model_path_mut<'a>(
    cfg: &'a mut CoreConfig,
    transcriber_type: &str,
) -> Option<&'a mut std::path::PathBuf> {
    match transcriber_type {
        "vosk" => Some(&mut cfg.model_path),
        "whisper" => Some(&mut cfg.whisper_model_path),
        "gigaam" => Some(&mut cfg.gigaam_model_path),
        "gigaam-rnnt" => Some(&mut cfg.gigaam_rnnt_model_path),
        "gigaam-v4-ctc" => Some(&mut cfg.gigaam_v4_ctc_model_path),
        "gigaam-v4-rnnt" => Some(&mut cfg.gigaam_v4_rnnt_model_path),
        "qwen3asr" => Some(&mut cfg.qwen3asr_model_path),
        _ => None,
    }
}

/// Главный файл модели, размер которого валидируется по `min_size`. Для whisper это
/// сам путь (он и есть файл), для директорных движков — ключевой файл внутри.
/// `None` — у движка нет одного «главного» файла для size-проверки (vosk/неизвестный).
/// Чистая функция (только склейка путей) — тестируема.
fn model_main_file(transcriber_type: &str, path: &std::path::Path) -> Option<std::path::PathBuf> {
    match transcriber_type {
        "whisper" => Some(path.to_path_buf()),
        "gigaam" => Some(path.join("v3_e2e_ctc.int8.onnx")),
        "gigaam-rnnt" => Some(path.join("v3_e2e_rnnt_encoder.int8.onnx")),
        "gigaam-v4-ctc" => Some(path.join("v4_ctc.int8.onnx")),
        // У v4 E2E RNN-T энкодер лежит в `v4_rnnt_encoder.int8.onnx` (без `_e2e`).
        "gigaam-v4-rnnt" => Some(path.join("v4_rnnt_encoder.int8.onnx")),
        "qwen3asr" => Some(path.join("tokenizer.json")),
        _ => None,
    }
}

/// Главный файл присутствует и (если задан `min_size`) не меньше ожидаемого размера.
/// `None`-файл считается валидным (у движка нет главного файла для size-проверки).
/// Меньший размер трактуем как повреждённый/недокачанный файл.
fn model_main_file_valid(main_file: Option<&std::path::Path>, min_size: Option<u64>) -> bool {
    let Some(f) = main_file else {
        return true;
    };
    if !f.exists() {
        return false;
    }
    let Some(min) = min_size else {
        return true;
    };
    matches!(std::fs::metadata(f), Ok(meta) if meta.is_file() && meta.len() >= min)
}

/// Дополнительные обязательные файлы движка присутствуют (без проверки размера —
/// только наличие). Для неизвестного типа доп-файлов нет → `true`. Чистая функция.
fn model_extra_files_present(transcriber_type: &str, path: &std::path::Path) -> bool {
    match transcriber_type {
        "gigaam" => path.join("v3_e2e_ctc_vocab.txt").exists(),
        "gigaam-rnnt" => {
            path.join("v3_e2e_rnnt_decoder.int8.onnx").exists()
                && path.join("v3_e2e_rnnt_joint.int8.onnx").exists()
                && path.join("v3_e2e_rnnt_vocab.txt").exists()
        }
        // v4 CTC использует E2E-словарь (не raw `v4_ctc_vocab.txt`).
        "gigaam-v4-ctc" => path.join("v4_ctc_e2e_vocab.txt").exists(),
        "gigaam-v4-rnnt" => {
            path.join("v4_rnnt_e2e_decoder.int8.onnx").exists()
                && path.join("v4_rnnt_e2e_joint.int8.onnx").exists()
                && path.join("v4_rnnt_e2e_vocab.txt").exists()
        }
        "qwen3asr" => path.join("onnx_models/encoder_conv.onnx").exists(),
        "vosk" => path.join("conf").exists() || path.join("am").exists() || path.join("graph").exists(),
        _ => true,
    }
}

/// Проверяет, установлена ли модель (не просто существование директории, а ключевые файлы).
///
/// `min_size` — минимальный ожидаемый размер главного файла. Если задан и фактический
/// размер меньше — считаем, что файл повреждён (например, прерванное скачивание).
pub(crate) fn is_model_installed(path: &std::path::Path, transcriber_type: &str, min_size: Option<u64>) -> bool {
    if !path.exists() {
        return false;
    }
    let main_file = model_main_file(transcriber_type, path);
    if !model_main_file_valid(main_file.as_deref(), min_size) {
        return false;
    }
    model_extra_files_present(transcriber_type, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// Уникальная временная директория под тест (без внешних crate'ов, как `temp_db`).
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("arcanaglyph_installed_test_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write_file(path: &std::path::Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, vec![0u8; bytes]).expect("write file");
    }

    #[test]
    fn test_missing_path_is_not_installed() {
        let missing = std::env::temp_dir().join("arcanaglyph_installed_does_not_exist_xyz");
        let _ = fs::remove_dir_all(&missing);
        assert!(!is_model_installed(&missing, "gigaam", None));
    }

    #[test]
    fn test_gigaam_requires_main_file_and_vocab() {
        let dir = temp_dir("gigaam");
        // Только onnx, без vocab → не установлена.
        write_file(&dir.join("v3_e2e_ctc.int8.onnx"), 1024);
        assert!(!is_model_installed(&dir, "gigaam", None));
        // Добавили vocab → установлена.
        write_file(&dir.join("v3_e2e_ctc_vocab.txt"), 16);
        assert!(is_model_installed(&dir, "gigaam", None));
        // Главный файл отсутствует → не установлена.
        fs::remove_file(dir.join("v3_e2e_ctc.int8.onnx")).unwrap();
        assert!(!is_model_installed(&dir, "gigaam", None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_whisper_validates_min_size() {
        let dir = temp_dir("whisper");
        let model = dir.join("ggml-large-v3-turbo.bin");
        write_file(&model, 100);
        // Размер 100 >= min 50 → установлена.
        assert!(is_model_installed(&model, "whisper", Some(50)));
        // Размер 100 < min 1000 → повреждена/недокачана.
        assert!(!is_model_installed(&model, "whisper", Some(1000)));
        // Без min_size — достаточно существования файла.
        assert!(is_model_installed(&model, "whisper", None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_unknown_type_only_checks_path_exists() {
        let dir = temp_dir("unknown");
        // Неизвестный тип: main_file = None, доп-файлов нет → достаточно наличия пути.
        assert!(is_model_installed(&dir, "totally-unknown", None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_gigaam_v4_requires_main_file_and_extras() {
        // v4 CTC: главный `v4_ctc.int8.onnx` + E2E-словарь.
        let dir = temp_dir("gigaam_v4_ctc");
        write_file(&dir.join("v4_ctc.int8.onnx"), 1024);
        assert!(!is_model_installed(&dir, "gigaam-v4-ctc", None));
        write_file(&dir.join("v4_ctc_e2e_vocab.txt"), 16);
        assert!(is_model_installed(&dir, "gigaam-v4-ctc", None));
        // raw-словарь без E2E-словаря не должен засчитываться.
        fs::remove_file(dir.join("v4_ctc_e2e_vocab.txt")).unwrap();
        write_file(&dir.join("v4_ctc_vocab.txt"), 16);
        assert!(!is_model_installed(&dir, "gigaam-v4-ctc", None));
        let _ = fs::remove_dir_all(&dir);

        // v4 RNN-T: энкодер `v4_rnnt_encoder.int8.onnx` + decoder/joint/E2E-словарь.
        let dir = temp_dir("gigaam_v4_rnnt");
        write_file(&dir.join("v4_rnnt_encoder.int8.onnx"), 1024);
        assert!(!is_model_installed(&dir, "gigaam-v4-rnnt", None));
        write_file(&dir.join("v4_rnnt_e2e_decoder.int8.onnx"), 16);
        write_file(&dir.join("v4_rnnt_e2e_joint.int8.onnx"), 16);
        assert!(!is_model_installed(&dir, "gigaam-v4-rnnt", None));
        write_file(&dir.join("v4_rnnt_e2e_vocab.txt"), 16);
        assert!(is_model_installed(&dir, "gigaam-v4-rnnt", None));
        // Нехватка любого extra-файла ломает установленность.
        fs::remove_file(dir.join("v4_rnnt_e2e_joint.int8.onnx")).unwrap();
        assert!(!is_model_installed(&dir, "gigaam-v4-rnnt", None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_config_model_path_maps_each_type_and_unknown() {
        let cfg = CoreConfig {
            model_path: PathBuf::from("/m/vosk"),
            whisper_model_path: PathBuf::from("/m/ggml.bin"),
            gigaam_model_path: PathBuf::from("/m/gigaam"),
            gigaam_rnnt_model_path: PathBuf::from("/m/rnnt"),
            gigaam_v4_ctc_model_path: PathBuf::from("/m/v4-ctc"),
            gigaam_v4_rnnt_model_path: PathBuf::from("/m/v4-rnnt"),
            qwen3asr_model_path: PathBuf::from("/m/qwen"),
            ..Default::default()
        };
        assert_eq!(config_model_path(&cfg, "vosk"), Some(std::path::Path::new("/m/vosk")));
        assert_eq!(
            config_model_path(&cfg, "whisper"),
            Some(std::path::Path::new("/m/ggml.bin"))
        );
        assert_eq!(
            config_model_path(&cfg, "gigaam"),
            Some(std::path::Path::new("/m/gigaam"))
        );
        assert_eq!(
            config_model_path(&cfg, "gigaam-rnnt"),
            Some(std::path::Path::new("/m/rnnt"))
        );
        assert_eq!(
            config_model_path(&cfg, "gigaam-v4-ctc"),
            Some(std::path::Path::new("/m/v4-ctc"))
        );
        assert_eq!(
            config_model_path(&cfg, "gigaam-v4-rnnt"),
            Some(std::path::Path::new("/m/v4-rnnt"))
        );
        assert_eq!(
            config_model_path(&cfg, "qwen3asr"),
            Some(std::path::Path::new("/m/qwen"))
        );
        assert_eq!(config_model_path(&cfg, "totally-unknown"), None);
    }

    #[test]
    fn test_config_model_path_mut_maps_each_type_and_unknown() {
        let mut cfg = CoreConfig::default();
        *config_model_path_mut(&mut cfg, "vosk").unwrap() = PathBuf::from("/v");
        *config_model_path_mut(&mut cfg, "whisper").unwrap() = PathBuf::from("/w");
        *config_model_path_mut(&mut cfg, "gigaam").unwrap() = PathBuf::from("/g");
        *config_model_path_mut(&mut cfg, "gigaam-rnnt").unwrap() = PathBuf::from("/r");
        *config_model_path_mut(&mut cfg, "gigaam-v4-ctc").unwrap() = PathBuf::from("/v4c");
        *config_model_path_mut(&mut cfg, "gigaam-v4-rnnt").unwrap() = PathBuf::from("/v4r");
        *config_model_path_mut(&mut cfg, "qwen3asr").unwrap() = PathBuf::from("/q");
        assert_eq!(cfg.model_path, PathBuf::from("/v"));
        assert_eq!(cfg.whisper_model_path, PathBuf::from("/w"));
        assert_eq!(cfg.gigaam_model_path, PathBuf::from("/g"));
        assert_eq!(cfg.gigaam_rnnt_model_path, PathBuf::from("/r"));
        assert_eq!(cfg.gigaam_v4_ctc_model_path, PathBuf::from("/v4c"));
        assert_eq!(cfg.gigaam_v4_rnnt_model_path, PathBuf::from("/v4r"));
        assert_eq!(cfg.qwen3asr_model_path, PathBuf::from("/q"));
        assert!(config_model_path_mut(&mut cfg, "totally-unknown").is_none());
    }

    #[test]
    fn test_model_main_file_picks_engine_specific_path() {
        let base = PathBuf::from("/models/x");
        // Whisper: главный файл — сам путь.
        assert_eq!(model_main_file("whisper", &base), Some(base.clone()));
        // Директорные движки: ключевой файл внутри директории.
        assert_eq!(
            model_main_file("gigaam", &base),
            Some(base.join("v3_e2e_ctc.int8.onnx"))
        );
        assert_eq!(
            model_main_file("gigaam-rnnt", &base),
            Some(base.join("v3_e2e_rnnt_encoder.int8.onnx"))
        );
        assert_eq!(
            model_main_file("gigaam-v4-ctc", &base),
            Some(base.join("v4_ctc.int8.onnx"))
        );
        assert_eq!(
            model_main_file("gigaam-v4-rnnt", &base),
            Some(base.join("v4_rnnt_encoder.int8.onnx"))
        );
        assert_eq!(model_main_file("qwen3asr", &base), Some(base.join("tokenizer.json")));
        // Vosk / неизвестный — нет одного главного файла для size-проверки.
        assert_eq!(model_main_file("vosk", &base), None);
        assert_eq!(model_main_file("totally-unknown", &base), None);
    }

    #[test]
    fn test_model_main_file_valid_none_and_size_checks() {
        // None-файл (vosk) → валиден без size-проверки.
        assert!(model_main_file_valid(None, Some(1000)));

        let dir = temp_dir("mainvalid");
        let f = dir.join("model.bin");
        write_file(&f, 100);
        // Существует, без min_size → валиден.
        assert!(model_main_file_valid(Some(&f), None));
        // 100 >= 50 → валиден; 100 < 1000 → невалиден (повреждён/недокачан).
        assert!(model_main_file_valid(Some(&f), Some(50)));
        assert!(!model_main_file_valid(Some(&f), Some(1000)));
        // Несуществующий файл → невалиден.
        assert!(!model_main_file_valid(Some(&dir.join("nope.bin")), None));
        let _ = fs::remove_dir_all(&dir);
    }
}
