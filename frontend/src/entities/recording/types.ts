// entities/recording/types.ts
//
// События engine, которые приходят через `listen('engine://*')` в UI.
// Зеркало `arcanaglyph_core::EngineEvent`.

/** Имена событий движка, приходящих через `listen('engine://*')`; зеркало вариантов Rust `EngineEvent`. */
export type EngineEventName =
  | 'engine://recording-started'
  | 'engine://recording-stopped'
  | 'engine://transcription-result'
  | 'engine://error'
  | 'engine://model-loading'
  | 'engine://model-loaded'
  | 'engine://request-focus'
  | 'engine://finished-processing';

/** Payload `engine://transcription-result`: распознанный текст. */
export interface TranscriptionResult {
  text: string;
}

/** Payload `engine://error`: сообщение об ошибке движка для показа пользователю. */
export interface EngineError {
  message: string;
}

/** Payload `engine://model-loading`: имя модели, которая загружается. */
export interface ModelLoadingPayload {
  model: string;
}
