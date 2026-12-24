// crates/arcanaglyph-core/src/transcriber/api.rs

use crate::error::ArcanaError;

/// Трейт для движков транскрибации (Vosk, Whisper и т.д.)
pub trait Transcriber: Send + Sync {
    /// Транскрибирует аудио (i16 сэмплы, mono)
    fn transcribe(&self, samples: &[i16], sample_rate: u32) -> Result<String, ArcanaError>;

    /// Поддерживает ли потоковую обработку (partial results в реальном времени).
    /// Дефолт — `false`; только Vosk (streaming-движок) переопределяет на `true`.
    fn supports_streaming(&self) -> bool {
        false
    }

    /// Потоковая обработка сэмплов: движок подмешивает чанк в своё streaming-состояние.
    ///
    /// Контракт:
    /// - вызывается только при `supports_streaming() == true`, из audio-цикла,
    ///   с моно-чанком `i16` на частоте захвата;
    /// - пустая волна — no-op (успех): финальный `transcribe` streaming-движка
    ///   получает пустой slice, потому что всё аудио уже прошло здесь;
    /// - ошибки: `Recognizer` при отказе движка, `Internal` при отравленном состоянии.
    ///
    /// Дефолт — no-op: batch-движкам потоковая обработка не нужна, вызывающий
    /// обязан проверять `supports_streaming()`.
    fn accept_waveform(&self, _samples: &[i16]) -> Result<(), ArcanaError> {
        Ok(())
    }

    /// Получить промежуточный результат (только Vosk, debug mode)
    fn partial_result(&self) -> String {
        String::new()
    }

    /// Сброс состояния между записями
    fn reset(&self) {}

    /// Поддерживает ли движок прерывание идущей транскрибации.
    /// `true` — есть рабочий `cancel()`, UI покажет кнопку «Стоп» во время инференса.
    /// Сейчас только Whisper (через `whisper_full_params.abort_callback`); Vosk и
    /// ORT-based (GigaAM/Qwen3-ASR) — `cancel()` no-op.
    fn supports_cancel(&self) -> bool {
        false
    }

    /// Сигнализировать запущенному инференсу остановиться. Send+Sync, вызывается
    /// из другого потока (UI thread) пока transcribe() работает в worker'е.
    /// Дефолт — no-op (для движков без API прерывания).
    fn cancel(&self) {}
}
