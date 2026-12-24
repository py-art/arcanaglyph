// crates/arcanaglyph-core/src/dsp/mod.rs
//
// Общие DSP-примитивы аудио, не привязанные к конкретному движку. Три слоя:
// - `spectral`   — оконо Ханна + power-STFT для mel-бэкендов (GigaAM/Qwen3).
// - `argmax`     — argmax по логитам (greedy-декод) для тех же движков.
// - `preprocess` — обрезка тишины + i16→f32 + resample (общий вход whisper/mel).

// Спектральные примитивы и argmax нужны только mel-бэкендам (GigaAM/Qwen3);
// при whisper-only сборке модули не компилируются (иначе dead_code под clippy -D).
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort", feature = "qwen3asr"))]
mod argmax;
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort", feature = "qwen3asr"))]
pub(crate) use argmax::argmax_index;
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort", feature = "qwen3asr"))]
mod spectral;
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort", feature = "qwen3asr"))]
pub use spectral::{StftConfig, hann_window, stft_power};

// Общие входные сигналы тестов mel-бэкендов (GigaAM и Qwen3-ASR): только в
// test-сборке и только при собранном mel-движке (иначе фикстуры некому
// использовать → dead_code под clippy -D). Mel-реализации и их шкалы остаются
// в своих модулях, здесь лежат лишь данные.
#[cfg(test)]
#[cfg(any(feature = "gigaam", feature = "gigaam-system-ort", feature = "qwen3asr"))]
pub(crate) mod test_fixtures {
    use ndarray::Array2;

    /// Одна секунда тишины при 16 кГц: базовый вход тестов формы mel-спектрограммы.
    pub(crate) fn silence_1s_16k() -> Vec<f32> {
        vec![0.0; 16000]
    }

    /// Форма mel-фильтрбанка совпадает с ожидаемой, все веса неотрицательны.
    /// Общая часть тестов фильтрбанков GigaAM (HTK) и Qwen3-ASR (Slaney).
    pub(crate) fn assert_filterbank_shape_and_non_negative(fb: &Array2<f32>, expected: [usize; 2]) {
        assert_eq!(fb.shape(), &expected);
        assert!(fb.iter().all(|&v| v >= 0.0));
    }

    /// Проверка roundtrip'а mel-шкалы `hz → mel → hz` на заданных точках
    /// с абсолютным допуском `tol`. Шкалы разные (HTK/Slaney), логика теста общая.
    pub(crate) fn assert_hz_mel_roundtrip(
        hz_to_mel: impl Fn(f32) -> f32,
        mel_to_hz: impl Fn(f32) -> f32,
        points: &[f32],
        tol: f32,
    ) {
        for &hz in points {
            let restored = mel_to_hz(hz_to_mel(hz));
            assert!((hz - restored).abs() < tol, "hz={hz} restored={restored}");
        }
    }
}

// Входной препроцессинг нужен всем «тяжёлым» движкам (whisper + mel). Модуль
// компилируется при любом из них — он совпадает с cfg-гейтом самого `dsp`.
mod preprocess;
pub(crate) use preprocess::preprocess_to_f32_16k;
