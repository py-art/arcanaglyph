// crates/arcanaglyph-core/src/gigaam/mod.rs
//
// Модуль GigaAM v3 — высокоточная STT-модель для русского языка (SberDevices).
// Содержит препроцессинг (mel-спектрограмма) и транскрайбер (ONNX inference + CTC decode).

pub mod mel;

use ort::session::builder::GraphOptimizationLevel;

/// Служебный токен blank в словарях GigaAM (CTC и RNN-T).
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort"))]
pub(crate) const BLANK_TOKEN: &str = "<blk>";
/// Служебный токен неизвестного символа в словарях GigaAM.
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort"))]
pub(crate) const UNK_TOKEN: &str = "<unk>";

/// Ошибка `Internal` для отравленного мьютекса (единый текст на все сайты).
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort"))]
pub(crate) fn mutex_poisoned<E: std::fmt::Display>(e: E) -> crate::error::ArcanaError {
    crate::error::ArcanaError::Internal(format!("Mutex отравлен: {}", e))
}

/// Уровень оптимизации ONNX-графа для GigaAM по backend'у:
/// - `gigaam-system-ort` (локально собранный ORT, без AVX) — Disable: на slow CPU
///   оптимизация даёт малый выигрыш, и модель уже квантизована (INT8).
/// - `gigaam` (Microsoft pre-built ORT, AVX) — Level3: full optimization, быстро.
pub(crate) fn session_opt_level() -> GraphOptimizationLevel {
    #[cfg(feature = "gigaam-system-ort")]
    {
        GraphOptimizationLevel::Disable
    }
    #[cfg(all(feature = "gigaam", not(feature = "gigaam-system-ort")))]
    {
        GraphOptimizationLevel::Level3
    }
}

// `transcriber` (через ort) активен и для `gigaam` (ort с download-binaries),
// и для `gigaam-system-ort` (ort с load-dynamic). Реализация одна — отличается
// только способ доставки libonnxruntime.so (см. core/Cargo.toml).
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort"))]
pub mod transcriber;

// E2E RNN-T вариант (точнее CTC, но тяжелее: encoder+decoder+joint, greedy-декод).
// Тот же ort-backend, что и `transcriber`.
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort"))]
pub mod transcriber_rnnt;
