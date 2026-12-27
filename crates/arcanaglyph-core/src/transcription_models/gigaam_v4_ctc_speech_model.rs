// crates/arcanaglyph-core/src/transcription_models/gigaam_v4_ctc_speech_model.rs
//
// GigaAM v4 E2E CTC — русский и английский (SberDevices, istupakov/gigaam-v4-onnx)
//
// Характеристики:
// - Пакетная обработка (после записи целиком)
// - Русский + английский (v4 расширила языковую поддержку)
// - Быстрый CTC-декод (одна ONNX-сессия), легче/быстрее RNN-T-варианта
// - Размер ~250 МБ (один ONNX-файл `v4_ctc.int8.onnx` + E2E-словарь)
// - ONNX (INT8), словарь `v4_ctc_e2e_vocab.txt` (E2E-голова, а не raw `v4_ctc_vocab.txt`)

use super::SpeechModelInfo;

/// Метаданные GigaAM v4 E2E CTC для реестра моделей: id, имя, URL модели и
/// E2E-словаря, порог размера главного файла.
pub static MODEL: SpeechModelInfo = SpeechModelInfo {
    id: "gigaam-v4-e2e-ctc",
    display_name: "GigaAM v4 E2E CTC",
    provider: "SberDevices",
    family: "gigaam",
    transcriber_type: "gigaam-v4-ctc",
    default_filename: "gigaam-v4-e2e-ctc",
    description: "Новое поколение GigaAM (SberDevices): русский и английский. Быстрый CTC-декод, INT8.",
    size: "~250 МБ",
    download_url: "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_ctc.int8.onnx",
    extra_files: Some(&[(
        "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_ctc_e2e_vocab.txt",
        "v4_ctc_e2e_vocab.txt",
    )]),
    // Главный файл `v4_ctc.int8.onnx` ~250 МБ; порог ~90% (225 МБ).
    expected_min_size_bytes: Some(225_000_000),
};
