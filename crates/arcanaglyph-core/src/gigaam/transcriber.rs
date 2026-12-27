// crates/arcanaglyph-core/src/gigaam/transcriber.rs
//
// Транскрайбер на основе GigaAM CTC (ONNX, высокоточный для русского языка).
// v3: v3_e2e_ctc.int8.onnx (225 МБ), WER ~8.4% на русском.
// v4: v4_ctc.int8.onnx (~250 МБ), русский + английский, выход `e2e_log_probs`.

use std::path::Path;
use std::sync::Mutex;

use ort::session::Session;
use ort::value::TensorRef;

use crate::error::ArcanaError;
use crate::transcriber::api::Transcriber;
use crate::transcriber::ort_session;

use super::{mel, session_opt_level};

/// Профиль конкретной CTC-модели GigaAM: имена файлов и имя выходного тензора.
/// Позволяет одному транскрайберу обслуживать v3 и v4 без дублирования кода.
#[derive(Debug, Clone, Copy)]
struct CtcProfile {
    /// Метка версии для логов (v3 / v4).
    version: &'static str,
    /// Имя ONNX-файла в каталоге модели.
    onnx_file: &'static str,
    /// Имя файла словаря в каталоге модели.
    vocab_file: &'static str,
    /// Имя выходного тензора с логитами CTC; `None` — первый выход графа (v3).
    logits_output: Option<&'static str>,
}

/// GigaAM v3 E2E CTC: `v3_e2e_ctc.int8.onnx` + `v3_e2e_ctc_vocab.txt`.
const PROFILE_V3: CtcProfile = CtcProfile {
    version: "v3",
    onnx_file: "v3_e2e_ctc.int8.onnx",
    vocab_file: "v3_e2e_ctc_vocab.txt",
    logits_output: None,
};

/// GigaAM v4 E2E CTC: `v4_ctc.int8.onnx` + `v4_ctc_e2e_vocab.txt`.
/// В графе v4 два выхода логитов (`e2e_log_probs` и `raw_log_probs`) — берём
/// именованный E2E-выход, а не первый по индексу.
const PROFILE_V4_E2E: CtcProfile = CtcProfile {
    version: "v4",
    onnx_file: "v4_ctc.int8.onnx",
    vocab_file: "v4_ctc_e2e_vocab.txt",
    logits_output: Some("e2e_log_probs"),
};

/// Транскрайбер на основе GigaAM CTC (SberDevices, ONNX Runtime).
pub struct GigaAmTranscriber {
    session: Mutex<Session>,
    vocab: Vec<String>,
    /// Имя выходного тензора с логитами (`None` — первый выход, как у v3).
    logits_output: Option<&'static str>,
}

impl GigaAmTranscriber {
    /// Создаёт GigaAmTranscriber (v3): загружает ONNX-модель и словарь из директории.
    /// Директория должна содержать v3_e2e_ctc.int8.onnx и v3_e2e_ctc_vocab.txt.
    pub fn new(model_dir: &Path) -> Result<Self, ArcanaError> {
        Self::with_profile(model_dir, PROFILE_V3)
    }

    /// Создаёт GigaAmTranscriber для v4 E2E CTC: директория должна содержать
    /// v4_ctc.int8.onnx и v4_ctc_e2e_vocab.txt.
    pub fn new_v4_e2e(model_dir: &Path) -> Result<Self, ArcanaError> {
        Self::with_profile(model_dir, PROFILE_V4_E2E)
    }

    /// Общий конструктор по профилю модели: проверка файлов, загрузка ONNX-сессии
    /// и словаря. Единый код для v3/v4, разница только в профиле.
    fn with_profile(model_dir: &Path, profile: CtcProfile) -> Result<Self, ArcanaError> {
        let onnx_path = model_dir.join(profile.onnx_file);
        let vocab_path = model_dir.join(profile.vocab_file);

        if !onnx_path.exists() {
            return Err(ArcanaError::ModelLoad(format!(
                "ONNX-модель не найдена: {}",
                onnx_path.display()
            )));
        }
        if !vocab_path.exists() {
            return Err(ArcanaError::ModelLoad(format!(
                "Словарь не найден: {}",
                vocab_path.display()
            )));
        }

        tracing::info!("Загрузка GigaAM {} из: {:?}", profile.version, model_dir);

        let n_threads = ort_session::default_threads();

        #[cfg(feature = "cuda")]
        tracing::info!("CUDA ExecutionProvider запрошен для GigaAM");

        let session = ort_session::build_session(&onnx_path, session_opt_level(), n_threads)?;

        let vocab_content = std::fs::read_to_string(&vocab_path)
            .map_err(|e| ArcanaError::ModelLoad(format!("Не удалось прочитать словарь: {}", e)))?;
        // Формат строки: "токен индекс" (например "▁при 134" или "<blk> 256")
        // Берём только первое слово — сам токен
        let vocab: Vec<String> = vocab_content
            .lines()
            .filter(|s| !s.is_empty())
            .map(|s| s.split_whitespace().next().unwrap_or("").to_string())
            .collect();

        tracing::info!(
            "GigaAM {} загружена: {} токенов в словаре, {} потоков",
            profile.version,
            vocab.len(),
            n_threads
        );

        Ok(Self {
            session: Mutex::new(session),
            vocab,
            logits_output: profile.logits_output,
        })
    }
}

impl Transcriber for GigaAmTranscriber {
    fn transcribe(&self, samples: &[i16], sample_rate: u32) -> Result<String, ArcanaError> {
        // Общий вход GigaAM (препроцессинг + mel); None → пустой результат.
        let Some(mel_spec) = mel::prepare_mel_input(samples, sample_rate) else {
            return Ok(String::new());
        };
        let n_frames = mel_spec.shape()[2];

        // Подготовка входных тензоров для ONNX Runtime
        let mel_contiguous = mel_spec.as_standard_layout();
        let mel_tensor = TensorRef::from_array_view(mel_contiguous.view())
            .map_err(|e| ArcanaError::Recognizer(format!("Ошибка создания mel тензора: {}", e)))?;

        let length = ndarray::Array1::from_vec(vec![n_frames as i64]);
        let length_tensor = TensorRef::from_array_view(length.view())
            .map_err(|e| ArcanaError::Recognizer(format!("Ошибка создания length тензора: {}", e)))?;

        let mut session = self.session.lock().map_err(super::mutex_poisoned)?;

        let outputs = session
            .run(ort::inputs![
                "features" => mel_tensor,
                "feature_lengths" => length_tensor
            ])
            .map_err(|e| ArcanaError::Recognizer(format!("Ошибка ONNX inference: {}", e)))?;

        // Извлекаем логиты [1, T/4, vocab_size]. У v3 это первый выход графа,
        // у v4 — именованный `e2e_log_probs` (рядом лежит `raw_log_probs`).
        let output = match self.logits_output {
            Some(name) => &outputs[name],
            None => &outputs[0],
        };
        let (shape, logits_data) = output
            .try_extract_tensor::<f32>()
            .map_err(|e| ArcanaError::Recognizer(format!("Ошибка извлечения выходного тензора: {}", e)))?;

        // shape = [1, T_out, vocab_size] → обрабатываем как 2D [T_out, vocab_size]
        let t_out = shape[1] as usize;
        let vocab_size = shape[2] as usize;
        let text = ctc_greedy_decode(logits_data, t_out, vocab_size, &self.vocab);

        Ok(text)
    }
}

/// CTC greedy decode: argmax по кадрам, удаление дубликатов и blank-токенов.
/// logits_data — плоский массив [T_out * vocab_size], row-major.
fn ctc_greedy_decode(logits_data: &[f32], t_out: usize, vocab_size: usize, vocab: &[String]) -> String {
    // blank = токен "<blk>" (обычно последний в словаре, индекс 256)
    let blank_id = vocab
        .iter()
        .position(|t| t == super::BLANK_TOKEN)
        .unwrap_or(vocab.len() - 1);
    let mut token_ids = Vec::new();
    let mut prev_tok = blank_id;

    for t in 0..t_out {
        let frame = &logits_data[t * vocab_size..(t + 1) * vocab_size];

        // argmax по кадру; пустой/вырожденный кадр → blank
        let tok = crate::dsp::argmax_index(frame).unwrap_or(blank_id);

        if tok != blank_id && (tok != prev_tok || prev_tok == blank_id) {
            token_ids.push(tok);
        }
        prev_tok = tok;
    }

    // Собираем текст из subword-токенов
    let mut text = String::new();
    for &id in &token_ids {
        if id < vocab.len() {
            let token = &vocab[id];
            // Пропускаем служебные токены
            if token == super::BLANK_TOKEN || token == super::UNK_TOKEN {
                continue;
            }
            text.push_str(token);
        }
    }

    // SentencePiece: символ ▁ → пробел
    text = text.replace('\u{2581}', " ");
    text.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ctc_greedy_decode_basic() {
        let vocab: Vec<String> = vec![
            "\u{2581}при".to_string(), // 0
            "вет".to_string(),         // 1
            "\u{2581}мир".to_string(), // 2
            "<blk>".to_string(),       // 3 (blank)
        ];
        // blank_id = 3 (токен "<blk>"), vocab_size = 4

        // Кадры с argmax = [0, 0, 3, 1, 3, 2]
        // После dedupe: [0, 1, 2] → "▁привет▁мир" → " привет мир" → "привет мир"
        #[rustfmt::skip]
        let logits: Vec<f32> = vec![
            10.0, 0.0, 0.0, 0.0,  // → 0
            10.0, 0.0, 0.0, 0.0,  // → 0 (дубликат, пропуск)
            0.0, 0.0, 0.0, 10.0,  // → 3 (blank)
            0.0, 10.0, 0.0, 0.0,  // → 1
            0.0, 0.0, 0.0, 10.0,  // → 3 (blank)
            0.0, 0.0, 10.0, 0.0,  // → 2
        ];

        let result = ctc_greedy_decode(&logits, 6, 4, &vocab);
        assert_eq!(result, "привет мир");
    }

    #[test]
    fn test_ctc_greedy_decode_empty() {
        let vocab: Vec<String> = vec!["а".to_string(), "<blk>".to_string()];
        // Все кадры = blank (индекс 1)
        let logits: Vec<f32> = vec![0.0, 10.0, 0.0, 10.0];
        let result = ctc_greedy_decode(&logits, 2, 2, &vocab);
        assert_eq!(result, "");
    }

    #[test]
    fn v4_e2e_profile_targets_real_file_names_and_output() {
        // Контракт v4: файлы `v4_ctc.int8.onnx` + `v4_ctc_e2e_vocab.txt`, логиты из
        // именованного выхода `e2e_log_probs` (не первый выход графа).
        assert_eq!(PROFILE_V4_E2E.onnx_file, "v4_ctc.int8.onnx");
        assert_eq!(PROFILE_V4_E2E.vocab_file, "v4_ctc_e2e_vocab.txt");
        assert_eq!(PROFILE_V4_E2E.logits_output, Some("e2e_log_probs"));
        // v3-профиль не изменился.
        assert_eq!(PROFILE_V3.onnx_file, "v3_e2e_ctc.int8.onnx");
        assert_eq!(PROFILE_V3.logits_output, None);
    }

    // Интеграционный smoke-test v4 CTC: требует скачанную модель в каталоге из
    // ARCANA_GIGAAM_V4_DIR (v4_ctc.int8.onnx + v4_ctc_e2e_vocab.txt). Гоняет
    // полный путь mel → ONNX → CTC-декод на синтетическом сигнале — ловит ошибки
    // имён/форм тензоров без микрофона. Запуск:
    //   ARCANA_GIGAAM_V4_DIR=/tmp/opencode/gigaam-v4-check \
    //   LIBRARY_PATH=/usr/local/lib cargo test -p arcanaglyph-core \
    //     gigaam::transcriber::tests::smoke -- --ignored --nocapture
    #[test]
    #[ignore = "требует скачанную v4-модель в ARCANA_GIGAAM_V4_DIR"]
    fn smoke_transcribe_v4_runs_without_errors() {
        let dir = match std::env::var("ARCANA_GIGAAM_V4_DIR") {
            Ok(d) => d,
            Err(_) => return,
        };
        let transcriber = GigaAmTranscriber::new_v4_e2e(std::path::Path::new(&dir)).expect("загрузка v4 CTC");
        let n = 24_000usize;
        let samples: Vec<i16> = (0..n)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                let s = 0.3 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
                    + 0.2 * (2.0 * std::f32::consts::PI * 320.0 * t).sin();
                (s * 12_000.0) as i16
            })
            .collect();
        let out = transcriber.transcribe(&samples, 16_000).expect("transcribe вернул Err");
        // Текст на синтетике может быть пустым/мусорным — важен успешный путь ORT.
        println!("GigaAM v4 CTC smoke output: {out:?}");
    }
}
