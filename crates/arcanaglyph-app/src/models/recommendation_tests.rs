use super::*;
use arcanaglyph_core::config::TranscriberType;
use arcanaglyph_core::history::test_fixtures::temp_history_db;
use arcanaglyph_core::transcription_models as tm;
use tauri::Manager;

fn current_for(transcriber: TranscriberType) -> &'static SpeechModelInfo {
    let cfg = CoreConfig {
        transcriber,
        ..CoreConfig::default()
    };
    tm::current_model_from_config(&cfg).expect("текущая модель должна определиться")
}

/// Записывает разреженный файл заданного размера (не занимает диск).
fn write_sparse(path: &std::path::Path, len: u64) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    let f = std::fs::File::create(path).expect("create file");
    f.set_len(len).expect("set_len");
}

/// Создаёт валидный набор файлов GigaAM v4 RNN-T в `dir`.
fn create_gigaam_v4_rnnt_model(dir: &std::path::Path) {
    let min = tm::gigaam_v4_rnnt_speech_model::MODEL
        .expected_min_size_bytes
        .expect("min_size");
    write_sparse(&dir.join("v4_rnnt_encoder.int8.onnx"), min);
    write_sparse(&dir.join("v4_rnnt_e2e_decoder.int8.onnx"), 16);
    write_sparse(&dir.join("v4_rnnt_e2e_joint.int8.onnx"), 16);
    write_sparse(&dir.join("v4_rnnt_e2e_vocab.txt"), 16);
}

#[test]
fn test_default_recommendations_offer_v4_to_v3_only() {
    // Активная рекомендация: владельцам GigaAM v3 предлагаем перейти на v4 RNN-T.
    assert!(!MODEL_RECOMMENDATIONS.is_empty());
    let v3 = current_for(TranscriberType::GigaAmRnnt);
    let got = select_recommendation(MODEL_RECOMMENDATIONS, Some(v3), &[]).expect("v3 → v4 рекомендация");
    assert_eq!(got.id, "gigaam-v4-upgrade");
    assert_eq!(got.to_model, "gigaam-v4-e2e-rnnt");
    // Уже на v4 RNN-T — рекомендации нет.
    let v4 = current_for(TranscriberType::GigaAmV4Rnnt);
    assert!(select_recommendation(MODEL_RECOMMENDATIONS, Some(v4), &[]).is_none());
    // Другая семья (Whisper) — рекомендации нет.
    let whisper = current_for(TranscriberType::Whisper);
    assert!(select_recommendation(MODEL_RECOMMENDATIONS, Some(whisper), &[]).is_none());
    // Отклонённая рекомендация — не показывается.
    let dismissed = vec!["gigaam-v4-upgrade".to_string()];
    assert!(select_recommendation(MODEL_RECOMMENDATIONS, Some(v3), &dismissed).is_none());
    // View для v3 заполнен; путь из дефолтного конфига смотрит на v4-директорию.
    let view = build_recommendation_view(MODEL_RECOMMENDATIONS, Some(v3), &[], &CoreConfig::default())
        .expect("view рекомендации");
    assert_eq!(view.model_id, "gigaam-v4-e2e-rnnt");
    assert_eq!(view.provider, "SberDevices");
}

#[test]
fn test_select_same_family_recommendation_is_shown() {
    let recs = [ModelRecommendation {
        id: "gigaam-v4-upgrade",
        from_models: &["gigaam-v3-e2e-rnnt", "gigaam-v3-e2e-ctc"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    let current = &tm::gigaam_v3_rnnt_speech_model::MODEL;
    let lookup = |id: &str| {
        if id == "gigaam-v4-e2e-rnnt" {
            Some(&tm::gigaam_v4_rnnt_speech_model::MODEL)
        } else {
            None
        }
    };
    let got = select_recommendation_with(&recs, Some(current), &[], &lookup).expect("same-family → Some");
    assert_eq!(got.id, "gigaam-v4-upgrade");
}

#[test]
fn test_select_cross_family_recommendation_is_not_shown() {
    // Вариант A: кросс-семейные рекомендации (GigaAM → Whisper) запрещены.
    let recs = [ModelRecommendation {
        id: "cross-family",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "whisper-large-v3-turbo",
    }];
    let current = &tm::gigaam_v3_rnnt_speech_model::MODEL;
    let lookup = |id: &str| {
        if id == "whisper-large-v3-turbo" {
            Some(&tm::whisper_large_v3_turbo_speech_model::MODEL)
        } else {
            None
        }
    };
    assert!(select_recommendation_with(&recs, Some(current), &[], &lookup).is_none());
}

#[test]
fn test_select_skips_already_active_target() {
    let recs = [ModelRecommendation {
        id: "v4-active",
        from_models: &["gigaam-v3-e2e-rnnt", "gigaam-v4-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    let current = &tm::gigaam_v4_rnnt_speech_model::MODEL;
    let lookup = |_id: &str| Some(&tm::gigaam_v4_rnnt_speech_model::MODEL);
    assert!(select_recommendation_with(&recs, Some(current), &[], &lookup).is_none());
}

#[test]
fn test_select_skips_current_not_in_from_models() {
    let recs = [ModelRecommendation {
        id: "only-ctc",
        from_models: &["gigaam-v3-e2e-ctc"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    let current = &tm::gigaam_v3_rnnt_speech_model::MODEL;
    let lookup = |_id: &str| Some(&tm::gigaam_v4_rnnt_speech_model::MODEL);
    assert!(select_recommendation_with(&recs, Some(current), &[], &lookup).is_none());
}

#[test]
fn test_select_skips_dismissed_recommendation() {
    let recs = [ModelRecommendation {
        id: "gigaam-v4-upgrade",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    let current = &tm::gigaam_v3_rnnt_speech_model::MODEL;
    let lookup = |_id: &str| Some(&tm::gigaam_v4_rnnt_speech_model::MODEL);
    let dismissed = vec!["gigaam-v4-upgrade".to_string()];
    assert!(select_recommendation_with(&recs, Some(current), &dismissed, &lookup).is_none());
}

#[test]
fn test_select_skips_target_unavailable_in_build() {
    let recs = [ModelRecommendation {
        id: "gigaam-v4-upgrade",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    let current = &tm::gigaam_v3_rnnt_speech_model::MODEL;
    let lookup = |_id: &str| None; // целевая модель недоступна в сборке
    assert!(select_recommendation_with(&recs, Some(current), &[], &lookup).is_none());
}

#[test]
fn test_select_returns_first_applicable_by_priority() {
    let recs = [
        ModelRecommendation {
            id: "first-dismissed",
            from_models: &["gigaam-v3-e2e-rnnt"],
            to_model: "gigaam-v4-e2e-ctc",
        },
        ModelRecommendation {
            id: "second-applicable",
            from_models: &["gigaam-v3-e2e-rnnt"],
            to_model: "gigaam-v4-e2e-rnnt",
        },
        ModelRecommendation {
            id: "third-applicable",
            from_models: &["gigaam-v3-e2e-rnnt"],
            to_model: "gigaam-v4-e2e-ctc",
        },
    ];
    let current = &tm::gigaam_v3_rnnt_speech_model::MODEL;
    let lookup = |id: &str| match id {
        "gigaam-v4-e2e-rnnt" => Some(&tm::gigaam_v4_rnnt_speech_model::MODEL),
        "gigaam-v4-e2e-ctc" => Some(&tm::gigaam_v4_ctc_speech_model::MODEL),
        _ => None,
    };
    let dismissed = vec!["first-dismissed".to_string()];
    let got = select_recommendation_with(&recs, Some(current), &dismissed, &lookup).expect("вторая подходит");
    assert_eq!(got.id, "second-applicable");

    // Без отклонения — первая подходящая (порядок списка = приоритет).
    let got_first = select_recommendation_with(&recs, Some(current), &[], &lookup).expect("первая подходит");
    assert_eq!(got_first.id, "first-dismissed");
}

#[test]
fn test_select_with_unknown_current_returns_none() {
    let recs = [ModelRecommendation {
        id: "any",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    let lookup = |_id: &str| Some(&tm::gigaam_v4_rnnt_speech_model::MODEL);
    assert!(select_recommendation_with(&recs, None, &[], &lookup).is_none());
}

#[test]
fn test_build_recommendation_view_fields_and_installed_flag() {
    // Проверяем поля JSON-контракта и installed на реальном find — только если
    // целевая модель (gigaam-v4-e2e-rnnt) доступна в текущей сборке.
    if tm::find("gigaam-v4-e2e-rnnt").is_none() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let model_dir = dir.path().join("gigaam-v4-e2e-rnnt");
    let config = CoreConfig {
        transcriber: TranscriberType::GigaAmRnnt,
        models_base_dir: dir.path().to_path_buf(),
        gigaam_v4_rnnt_model_path: model_dir.clone(),
        ..CoreConfig::default()
    };
    let recs = [ModelRecommendation {
        id: "gigaam-v4-upgrade",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    let current = current_for(TranscriberType::GigaAmRnnt);

    // Файлов нет → installed=false, поля заполнены из реестра.
    let view = build_recommendation_view(&recs, Some(current), &[], &config).expect("view");
    assert!(!view.installed);
    assert_eq!(view.recommendation_id, "gigaam-v4-upgrade");
    assert_eq!(view.model_id, "gigaam-v4-e2e-rnnt");
    assert_eq!(view.transcriber_type, "gigaam-v4-rnnt");
    assert_eq!(view.display_name, "GigaAM v4 E2E RNN-T");
    assert_eq!(view.provider, "SberDevices");
    assert_eq!(view.family, "gigaam");
    assert!(!view.description.is_empty());
    assert!(!view.size.is_empty());

    // Модель установлена на диск → installed=true.
    create_gigaam_v4_rnnt_model(&model_dir);
    let view = build_recommendation_view(&recs, Some(current), &[], &config).expect("view");
    assert!(view.installed);
}

#[test]
fn test_validate_recommendation_id() {
    assert!(is_valid_recommendation_id("gigaam-v4-upgrade"));
    assert!(is_valid_recommendation_id("rec_1.v2"));
    assert!(!is_valid_recommendation_id(""));
    assert!(!is_valid_recommendation_id("с пробелом"));
    assert!(!is_valid_recommendation_id(" with-space"));
    assert!(!is_valid_recommendation_id("a/b"));
    assert!(!is_valid_recommendation_id(&"a".repeat(MAX_RECOMMENDATION_ID_LEN + 1)));
}

#[test]
fn test_dismiss_persistence_is_idempotent() {
    let (db, dir) = temp_history_db("recommendation_dismiss");
    assert!(read_dismissed(&db).is_empty());

    dismiss(&db, "gigaam-v4-upgrade").expect("dismiss");
    assert_eq!(read_dismissed(&db), vec!["gigaam-v4-upgrade".to_string()]);

    // Повторный отказ того же id → без дубля.
    dismiss(&db, "gigaam-v4-upgrade").expect("dismiss повторно");
    assert_eq!(read_dismissed(&db), vec!["gigaam-v4-upgrade".to_string()]);

    // Второй id добавляется рядом.
    dismiss(&db, "other-rec").expect("dismiss other");
    let got = read_dismissed(&db);
    assert_eq!(got.len(), 2);
    assert!(got.contains(&"gigaam-v4-upgrade".to_string()));
    assert!(got.contains(&"other-rec".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_read_dismissed_tolerates_corrupted_setting() {
    let (db, dir) = temp_history_db("recommendation_broken");
    db.set_setting(DISMISSED_SETTING_KEY, "{not-json").expect("set");
    assert!(read_dismissed(&db).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_dismiss_command_validates_and_persists() {
    let (db, dir) = temp_history_db("recommendation_cmd_dismiss");
    let app = tauri::test::mock_app();
    app.manage(Arc::new(db));

    // Некорректный id отвергается до записи в БД.
    let err = dismiss_model_recommendation("bad id".to_string(), app.state()).unwrap_err();
    assert!(err.contains("Некорректный"), "err: {err}");

    // Корректный id сохраняется; повторная команда идемпотентна.
    dismiss_model_recommendation("gigaam-v4-upgrade".to_string(), app.state()).expect("dismiss");
    dismiss_model_recommendation("gigaam-v4-upgrade".to_string(), app.state()).expect("dismiss повторно");
    let got = read_dismissed(app.state::<Arc<HistoryDB>>().inner());
    assert_eq!(got, vec!["gigaam-v4-upgrade".to_string()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_applicable_target_checks() {
    let rec = ModelRecommendation {
        id: "gigaam-v4-upgrade",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    };
    let v3 = &tm::gigaam_v3_rnnt_speech_model::MODEL;
    let v4 = &tm::gigaam_v4_rnnt_speech_model::MODEL;
    let lookup_v4 = |id: &str| if id == "gigaam-v4-e2e-rnnt" { Some(v4) } else { None };

    // Применима к v3 RNN-T.
    assert_eq!(
        resolve_applicable_target_with(&rec, Some(v3), &lookup_v4).unwrap().id,
        v4.id
    );
    // Текущая модель не входит в from_models.
    let v3_ctc = &tm::gigaam_v3_speech_model::MODEL;
    assert!(resolve_applicable_target_with(&rec, Some(v3_ctc), &lookup_v4).is_err());
    // Текущая модель неизвестна.
    assert!(resolve_applicable_target_with(&rec, None, &lookup_v4).is_err());
    // Цель недоступна в сборке.
    let lookup_none = |_id: &str| None;
    assert!(resolve_applicable_target_with(&rec, Some(v3), &lookup_none).is_err());
    // Цель уже активна.
    let rec_active = ModelRecommendation {
        id: "active",
        from_models: &["gigaam-v4-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    };
    let err = resolve_applicable_target_with(&rec_active, Some(v4), &lookup_v4).unwrap_err();
    assert!(err.contains("уже используется"), "err: {err}");
    // Кросс-семейная рекомендация отвергается.
    let rec_cross = ModelRecommendation {
        id: "cross",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "whisper-tiny",
    };
    let lookup_whisper = |id: &str| {
        if id == "whisper-tiny" {
            Some(&tm::whisper_tiny_speech_model::MODEL)
        } else {
            None
        }
    };
    let err = resolve_applicable_target_with(&rec_cross, Some(v3), &lookup_whisper).unwrap_err();
    assert!(err.contains("другой семьи"), "err: {err}");
}

#[test]
fn test_find_recommendation_by_id() {
    let recs = [ModelRecommendation {
        id: "gigaam-v4-upgrade",
        from_models: &["gigaam-v3-e2e-rnnt"],
        to_model: "gigaam-v4-e2e-rnnt",
    }];
    assert_eq!(
        find_recommendation(&recs, "gigaam-v4-upgrade").map(|r| r.id),
        Some("gigaam-v4-upgrade")
    );
    assert!(find_recommendation(&recs, "unknown").is_none());
    assert_eq!(
        find_recommendation(MODEL_RECOMMENDATIONS, "gigaam-v4-upgrade").map(|r| r.id),
        Some("gigaam-v4-upgrade")
    );
    assert!(find_recommendation(MODEL_RECOMMENDATIONS, "unknown").is_none());
}

#[test]
fn test_build_switched_config_updates_target_and_keeps_old_model_path() {
    let old_cfg = CoreConfig {
        transcriber: TranscriberType::GigaAmRnnt,
        gigaam_rnnt_model_path: std::path::PathBuf::from("/models/gigaam-v3-e2e-rnnt"),
        gigaam_v4_rnnt_model_path: std::path::PathBuf::from("/stale/v4"),
        mic_gain: 2.5,
        ..CoreConfig::default()
    };
    let target = &tm::gigaam_v4_rnnt_speech_model::MODEL;
    let installed = std::path::Path::new("/models/gigaam-v4-e2e-rnnt");

    let new_cfg = build_switched_config(&old_cfg, target, installed).expect("config");
    assert_eq!(new_cfg.transcriber, TranscriberType::GigaAmV4Rnnt);
    assert_eq!(new_cfg.gigaam_v4_rnnt_model_path, installed);
    // Путь старой модели сохранён (модель не удаляется — можно вернуться).
    assert_eq!(
        new_cfg.gigaam_rnnt_model_path,
        std::path::PathBuf::from("/models/gigaam-v3-e2e-rnnt")
    );
    // Прочие настройки не тронуты.
    assert_eq!(new_cfg.mic_gain, 2.5);
    assert_eq!(old_cfg.gigaam_v4_rnnt_model_path, std::path::PathBuf::from("/stale/v4"));
}

#[test]
fn test_build_switched_config_unknown_transcriber_errors() {
    let mut bogus = tm::gigaam_v3_rnnt_speech_model::MODEL.clone();
    bogus.transcriber_type = "no-such-engine";
    let err = build_switched_config(&CoreConfig::default(), &bogus, std::path::Path::new("/x")).unwrap_err();
    assert!(err.contains("Неизвестный движок"), "err: {err}");
}

#[test]
fn test_resolve_installed_target_path_prefers_valid_installed_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = &tm::gigaam_v4_rnnt_speech_model::MODEL;
    let base = dir.path().join("models");
    let cfg_path = dir.path().join("custom-v4");
    let cfg = CoreConfig {
        models_base_dir: base.clone(),
        gigaam_v4_rnnt_model_path: cfg_path.clone(),
        ..CoreConfig::default()
    };

    // Нигде нет файлов → не установлена, базовая локация для скачивания.
    assert_eq!(
        resolve_target_install_path(&cfg, target),
        (base.join(target.default_filename), false)
    );

    // Валидная модель в базовой локации (config-путь невалиден) → установлена там.
    create_gigaam_v4_rnnt_model(&base.join(target.default_filename));
    assert_eq!(
        resolve_target_install_path(&cfg, target),
        (base.join(target.default_filename), true)
    );

    // Валидная модель по config-пути → приоритет config-пути.
    create_gigaam_v4_rnnt_model(&cfg_path);
    assert_eq!(resolve_target_install_path(&cfg, target), (cfg_path, true));
}

#[test]
fn test_write_and_read_dismissed_roundtrip() {
    let (db, dir) = temp_history_db("recommendation_write_read");
    let ids = vec!["a".to_string(), "b".to_string()];
    write_dismissed(&db, &ids).expect("write");
    assert_eq!(read_dismissed(&db), ids);
    // Пустой список перезаписывает настройку.
    write_dismissed(&db, &[]).expect("write empty");
    assert!(read_dismissed(&db).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
