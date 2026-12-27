// crates/arcanaglyph-core/src/transcription_models/gigaam_v4_rnnt_speech_model.rs
//
// GigaAM v4 E2E RNN-T — русский и английский (SberDevices, istupakov/gigaam-v4-onnx)
//
// Характеристики:
// - Пакетная обработка (после записи целиком)
// - Русский + английский (v4 расширила языковую поддержку)
// - Точнее CTC-варианта; encoder + decoder + joint, авторегрессивный greedy-декод
//   (до 10 токенов на кадр энкодера в v4)
// - Размер ~253 МБ: encoder ~250 МБ + decoder ~2.2 МБ + joint ~0.7 МБ, INT8
// - ВАЖНО: у v4 E2E энкодер лежит в файле `v4_rnnt_encoder.int8.onnx` (без `_e2e`),
//   а decoder/joint — в `v4_rnnt_e2e_*`; словарь `v4_rnnt_e2e_vocab.txt`.

use super::SpeechModelInfo;

/// Метаданные GigaAM v4 E2E RNN-T для реестра моделей: id, имя, URL энкодера,
/// extra-файлы (decoder, joint, словарь) и порог размера главного файла.
pub static MODEL: SpeechModelInfo = SpeechModelInfo {
    id: "gigaam-v4-e2e-rnnt",
    display_name: "GigaAM v4 E2E RNN-T",
    provider: "SberDevices",
    family: "gigaam",
    transcriber_type: "gigaam-v4-rnnt",
    default_filename: "gigaam-v4-e2e-rnnt",
    description: "Новое поколение GigaAM (SberDevices): русский и английский. Точный RNN-T-декод, INT8.",
    size: "~253 МБ",
    // Главный файл — энкодер (~250 МБ); decoder/joint/словарь идут как extra_files.
    download_url: "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_rnnt_encoder.int8.onnx",
    extra_files: Some(&[
        (
            "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_rnnt_e2e_decoder.int8.onnx",
            "v4_rnnt_e2e_decoder.int8.onnx",
        ),
        (
            "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_rnnt_e2e_joint.int8.onnx",
            "v4_rnnt_e2e_joint.int8.onnx",
        ),
        (
            "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_rnnt_e2e_vocab.txt",
            "v4_rnnt_e2e_vocab.txt",
        ),
    ]),
    // Главный файл `v4_rnnt_encoder.int8.onnx` ~250 МБ; порог ~90% (225 МБ).
    expected_min_size_bytes: Some(225_000_000),
};
