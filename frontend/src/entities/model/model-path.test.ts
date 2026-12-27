import { describe, expect, it } from 'vitest';
import type { CoreConfig } from '../config/types';
import { modelPathFieldFor, modelPathFor } from './model-path';

// Хелперы внутри внешнего describe (см. hotkey-config.test) — top-level function
// declaration ломает синтез test_scope-узла графа → потеря test→prod рёбер.
describe('model-path', () => {
  function config(over: Partial<CoreConfig> = {}): CoreConfig {
    return {
      transcriber: 'gigaam',
      model_path: '/m/vosk',
      whisper_model_path: '/m/ggml.bin',
      gigaam_model_path: '/m/gigaam',
      gigaam_rnnt_model_path: '/m/rnnt',
      gigaam_v4_ctc_model_path: '/m/v4-ctc',
      gigaam_v4_rnnt_model_path: '/m/v4-rnnt',
      qwen3asr_model_path: '/m/qwen',
      sample_rate: 16000,
      max_record_secs: 60,
      hotkey: '',
      auto_type: false,
      debug: false,
      ...over,
    };
  }

  it('modelPathFieldFor маппит каждый тип движка и неизвестный', () => {
    expect(modelPathFieldFor('vosk')).toBe('model_path');
    expect(modelPathFieldFor('whisper')).toBe('whisper_model_path');
    expect(modelPathFieldFor('gigaam')).toBe('gigaam_model_path');
    expect(modelPathFieldFor('gigaam-rnnt')).toBe('gigaam_rnnt_model_path');
    expect(modelPathFieldFor('gigaam-v4-ctc')).toBe('gigaam_v4_ctc_model_path');
    expect(modelPathFieldFor('gigaam-v4-rnnt')).toBe('gigaam_v4_rnnt_model_path');
    expect(modelPathFieldFor('qwen3asr')).toBe('qwen3asr_model_path');
    expect(modelPathFieldFor('totally-unknown')).toBeUndefined();
  });

  it('modelPathFor берёт путь активного движка и допускает явный тип', () => {
    expect(modelPathFor(config())).toBe('/m/gigaam');
    expect(modelPathFor(config({ transcriber: 'qwen3asr' }))).toBe('/m/qwen');
    expect(modelPathFor(config(), 'whisper')).toBe('/m/ggml.bin');
    expect(modelPathFor(config({ transcriber: 'gigaam-v4-ctc' }))).toBe('/m/v4-ctc');
    expect(modelPathFor(config({ transcriber: 'gigaam-v4-rnnt' }))).toBe('/m/v4-rnnt');
    expect(modelPathFor(config(), 'gigaam-v4-ctc')).toBe('/m/v4-ctc');
    expect(modelPathFor(config({ transcriber: 'totally-unknown' as never }))).toBeNull();
  });
});
