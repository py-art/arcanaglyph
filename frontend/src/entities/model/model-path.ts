// entities/model/model-path.ts
//
// Единый маппинг `TranscriberType → поле конфига с путём модели`. Раньше
// дублировался в `widgets/model-badge` (`modelPathFor`) и
// `features/model-management` (`getModelPathFromCard`).

import type { CoreConfig, TranscriberType } from '../config/types';

/** Поля `CoreConfig`, хранящие путь к модели движка. */
export type ModelPathField =
  | 'model_path'
  | 'whisper_model_path'
  | 'gigaam_model_path'
  | 'gigaam_rnnt_model_path'
  | 'gigaam_v4_ctc_model_path'
  | 'gigaam_v4_rnnt_model_path'
  | 'qwen3asr_model_path';

const MODEL_PATH_FIELD_BY_TYPE: Record<TranscriberType, ModelPathField> = {
  vosk: 'model_path',
  whisper: 'whisper_model_path',
  gigaam: 'gigaam_model_path',
  'gigaam-rnnt': 'gigaam_rnnt_model_path',
  'gigaam-v4-ctc': 'gigaam_v4_ctc_model_path',
  'gigaam-v4-rnnt': 'gigaam_v4_rnnt_model_path',
  qwen3asr: 'qwen3asr_model_path',
};

/** Имя поля конфига с путём модели для типа движка; `undefined` — неизвестный тип. */
export function modelPathFieldFor(ttype: string): ModelPathField | undefined {
  return (MODEL_PATH_FIELD_BY_TYPE as Record<string, ModelPathField | undefined>)[ttype];
}

/**
 * Путь к файлу модели для движка из конфига; `null` — неизвестный движок.
 * Без явного `ttype` берётся активный движок `cfg.transcriber`.
 */
export function modelPathFor(cfg: CoreConfig, ttype?: string): string | null {
  const field = modelPathFieldFor(ttype ?? cfg.transcriber);
  return field ? cfg[field] : null;
}
