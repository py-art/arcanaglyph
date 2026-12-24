// crates/arcanaglyph-core/src/gigaam/mel.rs
//
// Вычисление mel-спектрограммы для GigaAM v3.
// Параметры: 16kHz, 64 mel bins, n_fft=320, hop=160, HTK scale, center=false.

use ndarray::{Array2, Array3};

use crate::dsp::{self, StftConfig};

/// Параметры препроцессинга GigaAM v3
const SAMPLE_RATE: u32 = 16000;
const N_FFT: usize = 320;
const HOP_LENGTH: usize = 160;
const WIN_LENGTH: usize = 320;
const N_MELS: usize = 64;

/// Нижняя граница power-спектра перед логарифмом (защита от log(0)).
const LOG_MEL_MIN: f32 = 1e-9;
/// Верхняя граница power-спектра перед логарифмом (защита от переполнения).
const LOG_MEL_MAX: f32 = 1e9;
/// Коэффициент HTK mel-шкалы: mel = 2595 * log10(1 + hz / 700).
const HTK_MEL_SCALE: f32 = 2595.0;
/// Опорная частота HTK mel-шкалы, Гц.
const HTK_MEL_HZ_OFFSET: f32 = 700.0;
/// Основание логарифма HTK mel-шкалы (обратное преобразование — 10^).
const HTK_MEL_LOG_BASE: f32 = 10.0;

/// Вычисляет log-mel спектрограмму для GigaAM v3.
/// Вход: f32 сэмплы при 16kHz. Выход: [1, 64, T_frames].
pub fn compute_mel_spectrogram(samples: &[f32]) -> Array3<f32> {
    if samples.len() < WIN_LENGTH {
        // Слишком короткое аудио — возвращаем пустую спектрограмму
        return Array3::zeros((1, N_MELS, 0));
    }

    // STFT-ядро вынесено в dsp (общее с Qwen3-ASR). GigaAM — без center-паддинга.
    let window = dsp::hann_window(WIN_LENGTH);
    let cfg = StftConfig {
        n_fft: N_FFT,
        hop_length: HOP_LENGTH,
        win_length: WIN_LENGTH,
        center: false,
    };
    // power_spec: канонический layout [n_bins, n_frames].
    let power_spec = dsp::stft_power(samples, &window, &cfg);
    let filterbank = mel_filterbank();

    // mel_spec = filterbank @ power_spec → [N_MELS, n_frames].
    // Порядок суммирования по бинам тот же, что был в ручном цикле, — результат идентичен.
    let mut mel_spec = filterbank.dot(&power_spec);

    // log(clamp(x, 1e-9, 1e9)) поэлементно.
    mel_spec.mapv_inplace(|x| x.clamp(LOG_MEL_MIN, LOG_MEL_MAX).ln());

    mel_spec.insert_axis(ndarray::Axis(0))
}

/// Общий вход GigaAM для обоих backend'ов (CTC и RNN-T): обрезка тишины +
/// i16→f32 + resample до 16 кГц + лог-mel `[1, 64, T]`. Возвращает `None`, если
/// аудио короче одного окна STFT или mel вышел пустым — тогда `transcribe`
/// отдаёт `Ok(String::new())`. Пролог у CTC и RNN-T идентичен; сам инференс
/// (одна CTC-сессия vs encoder + авторегрессивный RNN-T декод) — намеренно разный.
pub(crate) fn prepare_mel_input(samples: &[i16], sample_rate: u32) -> Option<Array3<f32>> {
    let audio_f32 = dsp::preprocess_to_f32_16k(samples, sample_rate);
    if audio_f32.len() < WIN_LENGTH {
        return None;
    }
    let mel_spec = compute_mel_spectrogram(&audio_f32);
    if mel_spec.shape()[2] == 0 {
        return None;
    }
    Some(mel_spec)
}

/// HTK mel filterbank: [n_mels, n_fft/2 + 1]
fn mel_filterbank() -> Array2<f32> {
    let n_bins = N_FFT / 2 + 1; // 161

    // Границы mel-шкалы
    let mel_low = hz_to_mel(0.0);
    let mel_high = hz_to_mel(SAMPLE_RATE as f32 / 2.0);

    // Равномерно распределённые точки в mel-шкале (n_mels + 2 точки)
    let mel_points: Vec<f32> = (0..=N_MELS + 1)
        .map(|i| mel_low + (mel_high - mel_low) * i as f32 / (N_MELS + 1) as f32)
        .collect();

    // Конвертируем обратно в Hz и затем в FFT-бины
    let hz_points: Vec<f32> = mel_points.iter().map(|&m| mel_to_hz(m)).collect();
    let bin_points: Vec<f32> = hz_points
        .iter()
        .map(|&f| f * N_FFT as f32 / SAMPLE_RATE as f32)
        .collect();

    let mut filterbank = Array2::zeros((N_MELS, n_bins));

    for mel in 0..N_MELS {
        let left = bin_points[mel];
        let center = bin_points[mel + 1];
        let right = bin_points[mel + 2];

        for bin in 0..n_bins {
            let freq_bin = bin as f32;

            if freq_bin >= left && freq_bin <= center && center > left {
                // Восходящий склон
                filterbank[[mel, bin]] = (freq_bin - left) / (center - left);
            } else if freq_bin > center && freq_bin <= right && right > center {
                // Нисходящий склон
                filterbank[[mel, bin]] = (right - freq_bin) / (right - center);
            }
        }
    }

    filterbank
}

/// Hz → mel (HTK формула)
fn hz_to_mel(hz: f32) -> f32 {
    HTK_MEL_SCALE * (1.0 + hz / HTK_MEL_HZ_OFFSET).log10()
}

/// mel → Hz (HTK формула)
fn mel_to_hz(mel: f32) -> f32 {
    HTK_MEL_HZ_OFFSET * (HTK_MEL_LOG_BASE.powf(mel / HTK_MEL_SCALE) - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::dsp::test_fixtures::{
        assert_filterbank_shape_and_non_negative, assert_hz_mel_roundtrip, silence_1s_16k,
    };

    // Тест окна Ханна переехал в crate::dsp (источник истины hann_window).

    #[test]
    fn test_mel_filterbank_shape() {
        let fb = mel_filterbank();
        assert_filterbank_shape_and_non_negative(&fb, [64, 161]);
        // Каждый фильтр имеет хотя бы один ненулевой элемент
        for mel in 0..64 {
            let row_sum: f32 = fb.row(mel).iter().sum();
            assert!(row_sum > 0.0, "Фильтр {} пустой", mel);
        }
    }

    #[test]
    fn test_hz_mel_roundtrip() {
        assert_hz_mel_roundtrip(hz_to_mel, mel_to_hz, &[0.0, 440.0, 1000.0, 4000.0, 8000.0], 0.01);
    }

    #[test]
    fn test_mel_spectrogram_output_shape() {
        // 1 секунда аудио при 16kHz = 16000 сэмплов (общая фикстура dsp::test_fixtures)
        let samples = silence_1s_16k();
        let spec = compute_mel_spectrogram(&samples);
        // T_frames = (16000 - 320) / 160 + 1 = 99
        assert_eq!(spec.shape(), &[1, 64, 99]);
    }

    #[test]
    fn test_mel_spectrogram_short_audio() {
        // Аудио короче одного окна
        let samples = vec![0.0f32; 100];
        let spec = compute_mel_spectrogram(&samples);
        assert_eq!(spec.shape(), &[1, 64, 0]);
    }

    #[test]
    fn test_prepare_mel_input_short_is_none() {
        // Аудио короче одного окна STFT → None (transcribe вернёт пустую строку).
        assert!(prepare_mel_input(&[0i16; 100], 16000).is_none());
    }

    #[test]
    fn test_prepare_mel_input_voiced_produces_frames() {
        // 1 с синусоиды 440 Гц при 16 кГц → Some([1, 64, T>0]).
        let samples: Vec<i16> = (0..16000)
            .map(|i| ((2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16000.0).sin() * 8000.0) as i16)
            .collect();
        let mel = prepare_mel_input(&samples, 16000).expect("непустой mel для voiced-сигнала");
        assert_eq!(mel.shape()[1], 64);
        assert!(mel.shape()[2] > 0);
    }

    #[test]
    fn test_mel_spectrogram_sine_wave() {
        // Синусоида 1kHz — энергия должна быть сконцентрирована в средних mel-бинах
        let samples: Vec<f32> = (0..16000)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 16000.0).sin())
            .collect();
        let spec = compute_mel_spectrogram(&samples);
        assert_eq!(spec.shape()[0], 1);
        assert_eq!(spec.shape()[1], 64);
        assert!(spec.shape()[2] > 0);

        // Средний кадр: максимальная энергия не в первом и не в последнем mel-бине
        let mid_frame = spec.shape()[2] / 2;
        let mut max_mel = 0;
        let mut max_val = f32::NEG_INFINITY;
        for mel in 0..64 {
            let val = spec[[0, mel, mid_frame]];
            if val > max_val {
                max_val = val;
                max_mel = mel;
            }
        }
        // 1kHz должна быть примерно в 15-25 mel-бине (не на краях)
        assert!(
            max_mel > 5 && max_mel < 50,
            "1kHz в mel-бине {}, ожидалось 10-40",
            max_mel
        );
    }
}
