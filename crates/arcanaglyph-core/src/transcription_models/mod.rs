// crates/arcanaglyph-core/src/transcription_models/mod.rs
//
// Реестр доступных моделей для распознавания речи.
// Каждый файл описывает одну модель: тип, имя, путь, размер, URL скачивания.
// Добавление новой модели: создать файл *_speech_model.rs и добавить в all().

// Модули с метаданными моделей (статические `SpeechModelInfo`) компилируются всегда —
// они нужны UI, чтобы показать пользователю даже те модели, чей backend в текущей
// сборке не включён (метка «не доступно»). Сами transcriber'ы по-прежнему за
// `#[cfg(feature = ...)]` и в реестр `all()` попадают только активные.
pub mod gigaam_v3_rnnt_speech_model;
pub mod gigaam_v3_speech_model;
pub mod gigaam_v4_ctc_speech_model;
pub mod gigaam_v4_rnnt_speech_model;
pub mod qwen3_asr_speech_model;
pub mod vosk_russian_speech_model;
pub mod whisper_large_v3_turbo_speech_model;
pub mod whisper_tiny_speech_model;

use serde::Serialize;

/// Описание модели распознавания речи
#[derive(Debug, Clone, Serialize)]
pub struct SpeechModelInfo {
    /// Уникальный идентификатор модели
    pub id: &'static str,
    /// Отображаемое имя в UI
    pub display_name: &'static str,
    /// Поставщик модели (например "SberDevices", "OpenAI") — внутренние
    /// метаданные для логики рекомендаций, без группировки в UI.
    pub provider: &'static str,
    /// Семейство моделей (например "gigaam", "whisper") — рекомендации
    /// переключения разрешены только внутри одной семьи/поставщика.
    pub family: &'static str,
    /// Тип транскрайбера: "vosk" или "whisper"
    pub transcriber_type: &'static str,
    /// Имя файла/директории модели по умолчанию
    pub default_filename: &'static str,
    /// Описание модели
    pub description: &'static str,
    /// Примерный размер модели
    pub size: &'static str,
    /// URL для скачивания (основной или первый файл)
    pub download_url: &'static str,
    /// Дополнительные файлы для скачивания (URL → относительный путь внутри директории модели)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_files: Option<&'static [(&'static str, &'static str)]>,
    /// Ожидаемый минимальный размер главного файла в байтах.
    /// Используется для валидации целостности после скачивания и при старте приложения:
    /// если файл существует, но меньше порога — он считается повреждённым (прерванное
    /// скачивание) и перекачивается заново. Оптимально брать ~90% реального размера.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_min_size_bytes: Option<u64>,
}

/// Все доступные модели распознавания речи (только для движков, включённых в сборку).
#[allow(clippy::vec_init_then_push, unused_mut)]
pub fn all() -> Vec<&'static SpeechModelInfo> {
    all_with_availability()
        .into_iter()
        .filter_map(|(m, available)| if available { Some(m) } else { None })
        .collect()
}

/// Все модели, известные приложению, с признаком «есть ли backend в этой сборке».
/// UI использует это, чтобы показывать карточки даже для отсутствующих движков
/// (с пометкой «не доступно»), а пользователь видел, что в принципе поддерживается.
pub fn all_with_availability() -> Vec<(&'static SpeechModelInfo, bool)> {
    vec![
        // GigaAM v4 E2E RNN-T — дефолтная модель для новых установок: первая
        // карточка списка «Доступные модели».
        (
            &gigaam_v4_rnnt_speech_model::MODEL,
            cfg!(any(feature = "gigaam", feature = "gigaam-system-ort")),
        ),
        // GigaAM v3 E2E RNN-T — предыдущая дефолтная модель, остаётся доступной.
        (
            &gigaam_v3_rnnt_speech_model::MODEL,
            cfg!(any(feature = "gigaam", feature = "gigaam-system-ort")),
        ),
        (&vosk_russian_speech_model::MODEL, cfg!(feature = "vosk")),
        // Whisper: Tiny идёт первой (быстрая, ~80 МБ — для слабых CPU без AVX2).
        // Large V3 Turbo — точнее, но очень медленно на безAVX2 (~20× от AVX2-machine).
        // UI-dropdown "Движок транскрибации" должен предлагать оба варианта раздельно.
        (&whisper_tiny_speech_model::MODEL, cfg!(feature = "whisper")),
        (&whisper_large_v3_turbo_speech_model::MODEL, cfg!(feature = "whisper")),
        // GigaAM v3 INT8 — единственный вариант, общий для обоих ort-backend'ов
        // (`gigaam` с download-binaries и `gigaam-system-ort` с load-dynamic).
        (
            &gigaam_v3_speech_model::MODEL,
            cfg!(any(feature = "gigaam", feature = "gigaam-system-ort")),
        ),
        // GigaAM v4 E2E (ru+en): доступны для выбора/скачивания; v4 RNN-T — дефолт.
        // В fallback-пары v3 их сознательно не добавляли.
        (
            &gigaam_v4_ctc_speech_model::MODEL,
            cfg!(any(feature = "gigaam", feature = "gigaam-system-ort")),
        ),
        (&qwen3_asr_speech_model::MODEL, cfg!(feature = "qwen3asr")),
    ]
}

/// Явный список разрешённых fallback-пар моделей для ограниченного fallback'а
/// при постоянной недоступности источника (HTTP 404/410). Пара `(from, to)`:
/// если модель `from` недоступна, допустимо использовать модель `to`.
/// Перебирать весь реестр запрещено — только эти пары. Сейчас единственная пара —
/// GigaAM v3 RNN-T ↔ CTC (обе доступны на всех сборках, включая macOS-сборку,
/// где доступны только GigaAM-модели).
pub const MODEL_FALLBACK_PAIRS: &[(&str, &str)] = &[
    ("gigaam-v3-e2e-rnnt", "gigaam-v3-e2e-ctc"),
    ("gigaam-v3-e2e-ctc", "gigaam-v3-e2e-rnnt"),
];

/// Id парной модели для ограниченного fallback'а или `None`, если для модели
/// fallback не предусмотрен. Список пар фиксирован — см. [`MODEL_FALLBACK_PAIRS`].
pub fn fallback_model_id(model_id: &str) -> Option<&'static str> {
    MODEL_FALLBACK_PAIRS
        .iter()
        .find(|(from, _)| *from == model_id)
        .map(|(_, to)| *to)
}

/// Найти модель по идентификатору
pub fn find(id: &str) -> Option<&'static SpeechModelInfo> {
    all().into_iter().find(|m| m.id == id)
}

/// Найти первую модель для заданного типа транскрайбера ("vosk", "whisper", "gigaam", "qwen3asr").
/// Возвращает None если соответствующая cargo-feature не включена в сборку.
pub fn find_by_transcriber_type(t_type: &str) -> Option<&'static SpeechModelInfo> {
    all().into_iter().find(|m| m.transcriber_type == t_type)
}

/// Найти модель по типу транскрайбера И имени файла (`default_filename`).
/// Если точного совпадения нет — возвращает первую модель этого типа.
pub fn find_by_type_and_filename(t_type: &str, filename: &str) -> Option<&'static SpeechModelInfo> {
    let models = all();
    models
        .iter()
        .find(|m| m.transcriber_type == t_type && m.default_filename == filename)
        .copied()
        .or_else(|| models.into_iter().find(|m| m.transcriber_type == t_type))
}

/// Модель Whisper по пути к файлу из конфига: сначала точное совпадение имени
/// файла с `default_filename` среди моделей Whisper, затем эвристика по подстроке
/// («tiny» → Whisper Tiny, «large» → Whisper Large V3 Turbo — покрывает файлы
/// вроде `ggml-large-v3.bin`, которых нет в реестре). Неизвестное имя → `None`.
fn whisper_model_for_path(path: &std::path::Path) -> Option<&'static SpeechModelInfo> {
    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let whisper_models = || {
        all_with_availability()
            .into_iter()
            .map(|(m, _)| m)
            .filter(|m| m.transcriber_type == "whisper")
    };
    if let Some(m) = whisper_models().find(|m| m.default_filename == filename) {
        return Some(m);
    }
    let lower = filename.to_ascii_lowercase();
    if lower.contains("tiny") {
        return whisper_models().find(|m| m.id == "whisper-tiny");
    }
    if lower.contains("large") {
        return whisper_models().find(|m| m.id == "whisper-large-v3-turbo");
    }
    None
}

/// Определяет модель из реестра, соответствующую текущему активному движку в
/// конфиге. Для большинства движков достаточно `transcriber_type`; у Whisper две
/// модели (Tiny/Large) делят один движок, поэтому различаем их по имени файла
/// `whisper_model_path`. Смотрит по ВСЕМ известным моделям (не только доступным
/// в текущей сборке) — метаданные нужны для логики рекомендаций. Неизвестный
/// движок/файл → `None`. Чистая функция — тестируема без диска.
pub fn current_model_from_config(config: &crate::config::CoreConfig) -> Option<&'static SpeechModelInfo> {
    let t_type = config.transcriber.as_str();
    if t_type == "whisper" {
        return whisper_model_for_path(&config.whisper_model_path);
    }
    all_with_availability()
        .into_iter()
        .map(|(m, _)| m)
        .find(|m| m.transcriber_type == t_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_with_availability_lists_every_known_model() {
        // Реестр известных моделей фиксирован (8 шт.) и компилируется всегда,
        // независимо от включённых backend-фич — UI показывает все карточки.
        let all = all_with_availability();
        assert_eq!(all.len(), 8);
        let ids: Vec<&str> = all.iter().map(|(m, _)| m.id).collect();
        for expected in [
            gigaam_v3_rnnt_speech_model::MODEL.id,
            vosk_russian_speech_model::MODEL.id,
            whisper_tiny_speech_model::MODEL.id,
            whisper_large_v3_turbo_speech_model::MODEL.id,
            gigaam_v3_speech_model::MODEL.id,
            gigaam_v4_rnnt_speech_model::MODEL.id,
            gigaam_v4_ctc_speech_model::MODEL.id,
            qwen3_asr_speech_model::MODEL.id,
        ] {
            assert!(ids.contains(&expected), "нет модели {expected} в реестре");
        }
    }

    #[test]
    fn test_gigaam_v4_models_metadata_matches_real_files() {
        // Контракт v4: id/transcriber_type/каталог/URL-файлы должны совпадать с
        // реальными файлами istupakov/gigaam-v4-onnx и с путями транскрайберов.
        let rnnt = &gigaam_v4_rnnt_speech_model::MODEL;
        assert_eq!(rnnt.transcriber_type, "gigaam-v4-rnnt");
        assert_eq!(rnnt.default_filename, "gigaam-v4-e2e-rnnt");
        assert!(rnnt.download_url.ends_with("/v4_rnnt_encoder.int8.onnx"));
        let rnnt_extras: Vec<(&str, &str)> = rnnt.extra_files.expect("у RNN-T есть extra_files").to_vec();
        let rnnt_dest: Vec<&str> = rnnt_extras.iter().map(|(_, dest)| *dest).collect();
        assert_eq!(
            rnnt_dest,
            vec![
                "v4_rnnt_e2e_decoder.int8.onnx",
                "v4_rnnt_e2e_joint.int8.onnx",
                "v4_rnnt_e2e_vocab.txt"
            ]
        );

        let ctc = &gigaam_v4_ctc_speech_model::MODEL;
        assert_eq!(ctc.transcriber_type, "gigaam-v4-ctc");
        assert_eq!(ctc.default_filename, "gigaam-v4-e2e-ctc");
        assert!(ctc.download_url.ends_with("/v4_ctc.int8.onnx"));
        let ctc_extras: Vec<(&str, &str)> = ctc.extra_files.expect("у CTC есть словарь").to_vec();
        assert_eq!(
            ctc_extras,
            vec![(
                "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_ctc_e2e_vocab.txt",
                "v4_ctc_e2e_vocab.txt"
            )]
        );
        // Главный файл URL совпадает с именем файла, которое ждёт installed.rs.
        assert_eq!(rnnt.download_url.rsplit('/').next(), Some("v4_rnnt_encoder.int8.onnx"));
        assert_eq!(ctc.download_url.rsplit('/').next(), Some("v4_ctc.int8.onnx"));
    }

    #[test]
    fn test_gigaam_v4_rnnt_is_first_in_list() {
        // Требование: дефолтная модель GigaAM v4 RNN-T идёт первой в списке
        // «Доступные модели» — UI рисует карточки в порядке этого реестра.
        let all = all_with_availability();
        assert_eq!(
            all[0].0.id, "gigaam-v4-e2e-rnnt",
            "v4 RNN-T должна быть первой в реестре"
        );
    }

    #[test]
    fn test_model_ids_are_unique() {
        let all = all_with_availability();
        let mut ids: Vec<&str> = all.iter().map(|(m, _)| m.id).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "id моделей не уникальны");
    }

    #[test]
    fn test_available_subset_of_known() {
        // all() = только доступные в этой сборке → их не больше, чем всего известно.
        assert!(all().len() <= all_with_availability().len());
    }

    #[test]
    fn test_find_unknown_returns_none() {
        assert!(find("no-such-model-id").is_none());
    }

    #[test]
    fn test_find_roundtrips_for_available_models() {
        // Любая доступная модель находится по своему id и по типу; поиск по
        // несуществующему имени файла откатывается на первую модель того же типа.
        for m in all() {
            assert!(find(m.id).is_some(), "find({}) пусто", m.id);
            assert!(find_by_transcriber_type(m.transcriber_type).is_some());
            assert!(find_by_type_and_filename(m.transcriber_type, "bogus-filename").is_some());
        }
    }

    #[test]
    fn test_find_by_transcriber_type_unknown_none() {
        assert!(find_by_transcriber_type("no-such-type").is_none());
    }

    #[test]
    fn test_all_models_have_provider_and_family_metadata() {
        // Метаданные поставщика/семьи заполнены у всех 8 моделей и соответствуют
        // семействам движков (нужны для рекомендаций «только своя семья»).
        let expected = [
            ("gigaam-v3-e2e-rnnt", "SberDevices", "gigaam"),
            ("vosk-ru-0.42", "Alpha Cephei", "vosk"),
            ("whisper-tiny", "OpenAI", "whisper"),
            ("whisper-large-v3-turbo", "OpenAI", "whisper"),
            ("gigaam-v3-e2e-ctc", "SberDevices", "gigaam"),
            ("gigaam-v4-e2e-rnnt", "SberDevices", "gigaam"),
            ("gigaam-v4-e2e-ctc", "SberDevices", "gigaam"),
            ("qwen3-asr-0.6b", "Alibaba", "qwen3-asr"),
        ];
        let all = all_with_availability();
        assert_eq!(all.len(), expected.len());
        for (id, provider, family) in expected {
            let m = all
                .iter()
                .map(|(m, _)| *m)
                .find(|m| m.id == id)
                .unwrap_or_else(|| panic!("нет модели {id} в реестре"));
            assert_eq!(m.provider, provider, "provider модели {id}");
            assert_eq!(m.family, family, "family модели {id}");
        }
    }

    #[test]
    fn test_current_model_from_config_resolves_every_transcriber_type() {
        use crate::config::{CoreConfig, TranscriberType};

        let cases = [
            (TranscriberType::GigaAmRnnt, "gigaam-v3-e2e-rnnt"),
            (TranscriberType::GigaAm, "gigaam-v3-e2e-ctc"),
            (TranscriberType::GigaAmV4Rnnt, "gigaam-v4-e2e-rnnt"),
            (TranscriberType::GigaAmV4Ctc, "gigaam-v4-e2e-ctc"),
            (TranscriberType::Vosk, "vosk-ru-0.42"),
            (TranscriberType::Qwen3Asr, "qwen3-asr-0.6b"),
        ];
        for (transcriber, expected_id) in cases {
            let cfg = CoreConfig {
                transcriber,
                ..CoreConfig::default()
            };
            let got = current_model_from_config(&cfg).unwrap_or_else(|| panic!("не определилась модель {expected_id}"));
            assert_eq!(got.id, expected_id);
        }
    }

    #[test]
    fn test_current_model_from_config_whisper_by_filename() {
        use crate::config::{CoreConfig, TranscriberType};

        let make = |path: &str| CoreConfig {
            transcriber: TranscriberType::Whisper,
            whisper_model_path: std::path::PathBuf::from(path),
            ..CoreConfig::default()
        };
        // Точное совпадение с default_filename.
        assert_eq!(
            current_model_from_config(&make("/models/ggml-tiny.bin")).map(|m| m.id),
            Some("whisper-tiny")
        );
        assert_eq!(
            current_model_from_config(&make("/models/ggml-large-v3-turbo.bin")).map(|m| m.id),
            Some("whisper-large-v3-turbo")
        );
        // Эвристика по имени файла вне реестра (ggml-large-v3.bin — Large).
        assert_eq!(
            current_model_from_config(&make("/models/ggml-large-v3.bin")).map(|m| m.id),
            Some("whisper-large-v3-turbo")
        );
        // Неизвестное имя файла Whisper → не определяем.
        assert_eq!(
            current_model_from_config(&make("/models/unknown.bin")).map(|m| m.id),
            None
        );
        assert_eq!(current_model_from_config(&make("")).map(|m| m.id), None);
    }

    #[test]
    fn test_fallback_model_id_only_explicit_gigaam_v3_pair() {
        // Единственная разрешённая fallback-пара — GigaAM v3 RNN-T ↔ CTC.
        assert_eq!(fallback_model_id("gigaam-v3-e2e-rnnt"), Some("gigaam-v3-e2e-ctc"));
        assert_eq!(fallback_model_id("gigaam-v3-e2e-ctc"), Some("gigaam-v3-e2e-rnnt"));
        for other in [
            "vosk-ru-0.42",
            "whisper-tiny",
            "whisper-large-v3-turbo",
            "gigaam-v4-e2e-rnnt",
            "gigaam-v4-e2e-ctc",
            "qwen3-asr-0.6b",
            "unknown",
        ] {
            assert_eq!(fallback_model_id(other), None, "неожиданный fallback для {other}");
        }
        // Обе стороны пары — реальные записи метаданных реестра.
        let known: Vec<&str> = all_with_availability().iter().map(|(m, _)| m.id).collect();
        for (from, to) in MODEL_FALLBACK_PAIRS {
            assert!(known.contains(from), "нет исходной модели {from} в реестре");
            assert!(known.contains(to), "нет fallback-модели {to} в реестре");
            assert_ne!(from, to, "fallback модели на саму себя бессмыслен");
        }
    }
}
