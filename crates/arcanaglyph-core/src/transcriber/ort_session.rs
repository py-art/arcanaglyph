// crates/arcanaglyph-core/src/transcriber/ort_session.rs
//
// Общая сборка ONNX Runtime-сессий для STT-движков на ORT (GigaAM, Qwen3-ASR):
// builder → (опц. CUDA EP) → уровень оптимизации графа → intra-потоки → загрузка файла.

use std::path::Path;

#[cfg(feature = "cuda")]
use ort::execution_providers::CUDAExecutionProvider;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;

use crate::error::ArcanaError;

/// Число intra-потоков ORT по умолчанию: доступные ядра CPU, иначе 4.
pub(crate) fn default_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

/// Собирает ONNX-сессию из файла `path` с уровнем оптимизации графа `opt_level`
/// и `n_threads` intra-потоками (при feature `cuda` — с CUDA execution provider).
pub(crate) fn build_session(
    path: &Path,
    opt_level: GraphOptimizationLevel,
    n_threads: usize,
) -> Result<Session, ArcanaError> {
    #[allow(unused_mut)]
    let mut builder = Session::builder()
        .map_err(|e| ArcanaError::ModelLoad(format!("Ошибка создания ONNX Session builder: {}", e)))?;

    #[cfg(feature = "cuda")]
    {
        builder = builder
            .with_execution_providers([CUDAExecutionProvider::default().build()])
            .map_err(|e| ArcanaError::ModelLoad(format!("Ошибка настройки CUDA EP: {}", e)))?;
    }

    builder
        .with_optimization_level(opt_level)
        .map_err(|e| ArcanaError::ModelLoad(format!("Ошибка установки уровня оптимизации: {}", e)))?
        .with_intra_threads(n_threads)
        .map_err(|e| ArcanaError::ModelLoad(format!("Ошибка установки потоков: {}", e)))?
        .commit_from_file(path)
        .map_err(|e| ArcanaError::ModelLoad(format!("Не удалось загрузить ONNX-модель {}: {}", path.display(), e)))
}
