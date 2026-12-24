// crates/arcanaglyph-core/src/qwen3asr/mel.rs
//
// Mel-спектрограмма для Qwen3-ASR (Whisper-совместимая).
// Параметры: 16kHz, 128 mel bins, n_fft=400, hop=160, Slaney norm, center=true.

use ndarray::{Array1, Array2};

use crate::dsp::{self, StftConfig};

const SAMPLE_RATE: u32 = 16000;
const N_FFT: usize = 400;
const HOP_LENGTH: usize = 160;
const N_MELS: usize = 128;

/// Пол перед log10 mel-спектрограммы.
const LOG_MEL_FLOOR: f32 = 1e-10;
/// Динамический диапазон log-mel относительно максимума (Whisper-style).
const LOG_MEL_DYNAMIC_RANGE: f32 = 8.0;
/// Сдвиг и масштаб Whisper-нормализации: (x + 4) / 4.
const LOG_MEL_NORM_SHIFT: f32 = 4.0;

/// Вычисляет Whisper-совместимую log-mel спектрограмму.
/// Вход: f32 сэмплы при 16kHz. Выход: [128, T_frames].
pub fn compute_mel_spectrogram(samples: &[f32]) -> Array2<f32> {
    if samples.len() < N_FFT {
        return Array2::zeros((N_MELS, 0));
    }

    let filterbank = mel_filterbank_slaney();

    // STFT-ядро вынесено в dsp (общее с GigaAM). Qwen3-ASR — с center reflect-паддингом.
    let window = dsp::hann_window(N_FFT);
    let cfg = StftConfig {
        n_fft: N_FFT,
        hop_length: HOP_LENGTH,
        win_length: N_FFT,
        center: true,
    };
    // power_spec: канонический layout [n_bins, n_frames].
    let power_spec = dsp::stft_power(samples, &window, &cfg);

    // Mel filterbank → log scale (Whisper-style)
    let mut mel_spec = filterbank.dot(&power_spec);

    // log10(max(mel, 1e-10))
    mel_spec.mapv_inplace(|x| x.max(LOG_MEL_FLOOR).log10());

    // Dynamic range: max(x, max - 8.0)
    let max_val = mel_spec.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let min_val = max_val - LOG_MEL_DYNAMIC_RANGE;
    mel_spec.mapv_inplace(|x| x.max(min_val));

    // Нормализация: (x + 4.0) / 4.0
    mel_spec.mapv_inplace(|x| (x + LOG_MEL_NORM_SHIFT) / LOG_MEL_NORM_SHIFT);

    mel_spec
}

// Slaney (non-HTK) mel scale: линейно до 1000 Гц, лог-шкала выше.
const SLANEY_F_SP: f32 = 200.0 / 3.0;
const SLANEY_MIN_LOG_HZ: f32 = 1000.0;
/// Верхняя точка log-шага Slaney-шкалы.
const SLANEY_LOGSTEP_TOP: f32 = 6.4;
/// Делитель log-шага Slaney-шкалы (librosa: ln(6.4) / 27).
const SLANEY_LOGSTEP_DIVISOR: f32 = 27.0;
/// Множитель Slaney-нормализации треугольного фильтра.
const SLANEY_NORM_SCALE: f32 = 2.0;

/// Slaney mel scale: Hz → mel. Чистая функция (тестируется roundtrip'ом).
fn slaney_hz_to_mel(hz: f32) -> f32 {
    let min_log_mel = SLANEY_MIN_LOG_HZ / SLANEY_F_SP;
    let logstep = SLANEY_LOGSTEP_TOP.ln() / SLANEY_LOGSTEP_DIVISOR;
    if hz < SLANEY_MIN_LOG_HZ {
        hz / SLANEY_F_SP
    } else {
        min_log_mel + (hz / SLANEY_MIN_LOG_HZ).ln() / logstep
    }
}

/// Обратное `slaney_hz_to_mel`: mel → Hz. Чистая функция.
fn slaney_mel_to_hz(mel: f32) -> f32 {
    let min_log_mel = SLANEY_MIN_LOG_HZ / SLANEY_F_SP;
    let logstep = SLANEY_LOGSTEP_TOP.ln() / SLANEY_LOGSTEP_DIVISOR;
    if mel < min_log_mel {
        mel * SLANEY_F_SP
    } else {
        SLANEY_MIN_LOG_HZ * ((mel - min_log_mel) * logstep).exp()
    }
}

/// Границы треугольного mel-фильтра в Hz: левая, центральная и правая точки.
/// Тройка описывает одно окно и всегда передаётся вместе.
struct MelTriangle {
    left: f32,
    center: f32,
    right: f32,
}

/// Заполняет одну mel-строку filterbank треугольным окном [left, center, right]
/// с Slaney-нормализацией (деление на ширину полосы). Вынесено из цикла
/// `mel_filterbank_slaney` — убирает вложенность и снижает сложность.
fn fill_triangular_mel_filter(mut row: ndarray::ArrayViewMut1<f32>, fft_freqs: &Array1<f32>, triangle: MelTriangle) {
    let MelTriangle { left, center, right } = triangle;
    for (bin, &freq) in fft_freqs.iter().enumerate() {
        if freq >= left && freq <= center && center > left {
            row[bin] = (freq - left) / (center - left);
        } else if freq > center && freq <= right && right > center {
            row[bin] = (right - freq) / (right - center);
        }
    }
    // Slaney normalization: делим на ширину полосы.
    let enorm = SLANEY_NORM_SCALE / (right - left);
    for v in row.iter_mut() {
        *v *= enorm;
    }
}

/// Slaney mel filterbank: [128, 201]
/// fmin=0, fmax=8000, norm="slaney", htk=false
fn mel_filterbank_slaney() -> Array2<f32> {
    let n_bins = N_FFT / 2 + 1; // 201
    let fmin = 0.0f32;
    let fmax = (SAMPLE_RATE / 2) as f32; // 8000

    let mel_min = slaney_hz_to_mel(fmin);
    let mel_max = slaney_hz_to_mel(fmax);

    // n_mels + 2 точки
    let mel_points: Vec<f32> = (0..=N_MELS + 1)
        .map(|i| mel_min + (mel_max - mel_min) * i as f32 / (N_MELS + 1) as f32)
        .collect();
    let hz_points: Vec<f32> = mel_points.iter().map(|&m| slaney_mel_to_hz(m)).collect();

    // FFT bin frequencies
    let fft_freqs: Array1<f32> = Array1::from_vec(
        (0..n_bins)
            .map(|i| i as f32 * SAMPLE_RATE as f32 / N_FFT as f32)
            .collect(),
    );

    let mut filterbank = Array2::zeros((N_MELS, n_bins));
    for mel in 0..N_MELS {
        fill_triangular_mel_filter(
            filterbank.row_mut(mel),
            &fft_freqs,
            MelTriangle {
                left: hz_points[mel],
                center: hz_points[mel + 1],
                right: hz_points[mel + 2],
            },
        );
    }
    filterbank
}

/// Вычисляет длину выхода после 3x stride-2 свёрток
pub fn feat_extract_output_lengths(input_length: usize) -> usize {
    let mut l = input_length;
    for _ in 0..3 {
        l = (l - 1) / 2 + 1;
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::dsp::test_fixtures::{
        assert_filterbank_shape_and_non_negative, assert_hz_mel_roundtrip, silence_1s_16k,
    };

    #[test]
    fn test_mel_output_shape() {
        // 1 секунда при 16kHz (общая фикстура dsp::test_fixtures)
        let samples = silence_1s_16k();
        let mel = compute_mel_spectrogram(&samples);
        assert_eq!(mel.shape()[0], 128);
        // n_frames = (16000 + 400 - 400) / 160 + 1 = 101
        assert_eq!(mel.shape()[1], 101);
    }

    #[test]
    fn test_feat_output_lengths() {
        assert_eq!(feat_extract_output_lengths(100), 13);
        assert_eq!(feat_extract_output_lengths(50), 7);
    }

    #[test]
    fn test_slaney_filterbank_shape() {
        let fb = mel_filterbank_slaney();
        assert_filterbank_shape_and_non_negative(&fb, [128, 201]);
    }

    #[test]
    fn test_slaney_mel_hz_roundtrip() {
        // Hz → mel → Hz возвращает исходную частоту на обеих ветвях шкалы
        // (линейной < 1000 Гц и логарифмической выше).
        assert_hz_mel_roundtrip(
            slaney_hz_to_mel,
            slaney_mel_to_hz,
            &[0.0, 250.0, 999.0, 1000.0, 4000.0, 8000.0],
            1.0,
        );
    }
}
