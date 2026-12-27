// entities/recording/types.ts
//
// События engine, которые приходят через `listen('engine://*')` в UI.
// Зеркало `arcanaglyph_core::EngineEvent`.

import type { ApiError } from '../../shared/lib/tauri';

/** Имена событий движка, приходящих через `listen('engine://*')`; зеркало вариантов Rust `EngineEvent`. */
export type EngineEventName =
  | 'engine://recording-started'
  | 'engine://recording-stopped'
  | 'engine://transcription-result'
  | 'engine://error'
  | 'engine://model-loading'
  | 'engine://model-loaded'
  | 'engine://model-fallback'
  | 'engine://not-ready'
  | 'engine://request-focus'
  | 'engine://finished-processing';

/**
 * Статус запуска движка (ответ команд `get_engine_status` / `retry_engine_start`):
 * `loading` — модель готовится/скачивается, `ready` — движок создан, `error` — сбой
 * запуска с тем же `ApiError`, что приходит в событии `engine://error`.
 */
export type EngineStatusView =
  | { state: 'loading' }
  | { state: 'ready' }
  | { state: 'error'; error: ApiError };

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
