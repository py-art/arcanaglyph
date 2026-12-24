// entities/model/types.ts
//
// Domain-типы для модели транскрибации. Зеркало
// `arcanaglyph_core::transcription_models`.

import type { TranscriberType } from '../config/types';

/**
 * Общее ядро описания модели транскрибации: идентификация и источник загрузки.
 * Parameter Object для группы `(id, display_name, transcriber_type,
 * download_url)`, которая раньше объявлялась отдельно в `Model` и `ModelDescriptor`.
 */
export interface ModelIdentity<T extends string = string> {
  id: string;
  display_name: string;
  transcriber_type: T;
  download_url?: string;
}

/**
 * Модель транскрибации в UI: идентичность движка, размер и флаги.
 * `available` — модель есть в реестре текущей сборки, `active` — выбрана в конфиге.
 */
export interface Model extends ModelIdentity<TranscriberType> {
  size_mb?: number;
  available: boolean;
  active?: boolean;
}

/** Карта коротких display-имён для model badge на главной странице. */
export const MODEL_SHORT_NAMES: Record<string, string> = {
  'vosk-model-ru-0.42': 'Vosk',
  'ggml-large-v3-turbo.bin': 'Whisper Large',
  'ggml-tiny.bin': 'Whisper Tiny',
  'gigaam-v3-e2e-ctc': 'GigaAM v3',
  'qwen3-asr-0.6b': 'Qwen3-ASR',
};
