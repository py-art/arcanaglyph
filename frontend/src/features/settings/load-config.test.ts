import { beforeEach, describe, expect, it, vi } from 'vitest';
import { buildSnapshot, loadSettings, resolveTranscriberDropdown } from './load-config';
import { settingsState } from './state';
import { setCustomSelectValue } from '../../shared/ui/custom-select';
import { setHotkeyValue } from '../hotkey-config/hotkey-config';
import { refreshMicDevice } from './mic-device';
import { renderModelCards } from '../model-management/model-cards';

// Side-effect'ы loadSettings мокаем no-op'ами (образец — settings.test.ts):
// проверяем собственную оркестрацию загрузки, а не чужие модули. engine-availability
// мокается частично: её чистые функции (normalizePreload, ENGINE_WHISPER) нужны
// buildSnapshot/resolveTranscriberDropdown из этого же файла.
vi.mock('./mic-device', () => ({ refreshMicDevice: vi.fn(async () => {}) }));
vi.mock('../model-management/model-cards', () => ({ renderModelCards: vi.fn(async () => {}) }));
vi.mock('../../shared/ui/custom-select', () => ({ setCustomSelectValue: vi.fn() }));
vi.mock('../hotkey-config/hotkey-config', () => ({ setHotkeyValue: vi.fn() }));
vi.mock('./engine-availability', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./engine-availability')>();
  return { ...actual, applyEngineAvailability: vi.fn(async () => {}), updatePreloadLocks: vi.fn() };
});

const invokeMock = (globalThis as Record<string, unknown>).__invokeMock as {
  mockImplementation: (fn: (cmd: string) => Promise<unknown>) => void;
  mock: { calls: unknown[][] };
};

describe('load-config', () => {
  describe('buildSnapshot', () => {
    it('применяет дефолты для отсутствующих полей', () => {
      const snap = buildSnapshot({ transcriber: 'gigaam' });
      expect(snap.hotkey_pause).toBe('');
      expect(snap.vad_enabled).toBe(true); // undefined !== false → true
      expect(snap.vad_silence_secs).toBe(15);
      expect(snap.remove_fillers).toBe(true);
      expect(snap.mic_gain).toBe(1.0); // не число → 1.0
      expect(snap.mic_gain_per_device).toEqual({});
      expect(snap.retention_hours).toBe(0);
      expect(snap.autostart).toBe(false);
      expect(snap.start_minimized).toBe(false);
      expect(snap.show_widget).toBe(true);
      expect(snap.widget_position).toBe('bottom-center');
      expect(snap.show_tray).toBe(true);
      expect(snap.models_base_dir).toBe('');
      // новые поля путей v4 безопасно дефолтятся в '' при их отсутствии
      expect(snap.gigaam_v4_ctc_model_path).toBe('');
      expect(snap.gigaam_v4_rnnt_model_path).toBe('');
    });

    it('сохраняет явно заданные значения и копирует mic_gain_per_device', () => {
      const snap = buildSnapshot({
        transcriber: 'whisper',
        vad_enabled: false,
        vad_silence_secs: 5,
        remove_fillers: false,
        mic_gain: 2.5,
        mic_gain_per_device: { mic1: 1.5 },
        retention_hours: 24,
        autostart: true,
        show_widget: false,
        widget_position: 'top-center',
        show_tray: false,
        gigaam_v4_ctc_model_path: '/m/v4-ctc',
        gigaam_v4_rnnt_model_path: '/m/v4-rnnt',
      });
      expect(snap.vad_enabled).toBe(false);
      expect(snap.gigaam_v4_ctc_model_path).toBe('/m/v4-ctc');
      expect(snap.gigaam_v4_rnnt_model_path).toBe('/m/v4-rnnt');
      expect(snap.vad_silence_secs).toBe(5);
      expect(snap.remove_fillers).toBe(false);
      expect(snap.mic_gain).toBe(2.5);
      expect(snap.mic_gain_per_device).toEqual({ mic1: 1.5 });
      expect(snap.retention_hours).toBe(24);
      expect(snap.autostart).toBe(true);
      expect(snap.show_widget).toBe(false);
      expect(snap.widget_position).toBe('top-center');
      expect(snap.show_tray).toBe(false);
    });
  });

  describe('resolveTranscriberDropdown', () => {
    it('whisper с tiny-путём → whisper-tiny', () => {
      expect(resolveTranscriberDropdown({ transcriber: 'whisper', whisper_model_path: '/m/ggml-tiny.bin' }))
        .toBe('whisper-tiny');
    });

    it('whisper с large-путём → whisper-large', () => {
      expect(resolveTranscriberDropdown({ transcriber: 'whisper', whisper_model_path: '/m/ggml-large-v3-turbo.bin' }))
        .toBe('whisper-large');
    });

    it('whisper без пути → whisper-large (дефолт)', () => {
      expect(resolveTranscriberDropdown({ transcriber: 'whisper' })).toBe('whisper-large');
    });

    it('не-whisper движок возвращается как есть', () => {
      expect(resolveTranscriberDropdown({ transcriber: 'gigaam' })).toBe('gigaam');
      expect(resolveTranscriberDropdown({ transcriber: 'vosk' })).toBe('vosk');
    });
  });

  describe('loadSettings', () => {
    function input(id: string): void {
      const el = document.createElement('input');
      el.id = id;
      document.body.appendChild(el);
    }

    function toggle(id: string): void {
      const el = document.createElement('div');
      el.id = id;
      document.body.appendChild(el);
    }

    // Минимальный DOM формы settings: только элементы, которые loadSettings
    // читает без `?.` (иначе null!.value / null!.classList кинет TypeError).
    function buildSettingsDom(): void {
      for (const id of ['s-models-base-dir', 's-max-record', 's-vad-silence']) input(id);
      for (const id of [
        's-auto-type', 's-debug', 's-vad-enabled', 's-remove-fillers',
        's-autostart', 's-start-minimized', 's-show-widget', 's-show-tray',
        's-preload-vosk', 's-preload-whisper', 's-preload-gigaam',
        's-preload-gigaam-rnnt', 's-preload-gigaam-v4-rnnt',
        's-preload-gigaam-v4-ctc', 's-preload-qwen3asr',
      ]) toggle(id);
    }

    const cpuFeatureCalls = (): number =>
      invokeMock.mock.calls.filter(c => c[0] === 'get_cpu_features').length;

    beforeEach(() => {
      settingsState.setOriginal(null);
    });

    it('загружает конфиг с backend, заполняет форму и фиксирует original-снимок', async () => {
      buildSettingsDom();
      const cfg = {
        transcriber: 'gigaam', sample_rate: 16000, max_record_secs: 120,
        vad_silence_secs: 7, auto_type: true, show_tray: false,
        models_base_dir: '/models', hotkey: 'Ctrl+Ё', preload_models: ['vosk'],
      };
      invokeMock.mockImplementation((cmd: string) => {
        if (cmd === 'load_config') return Promise.resolve(cfg);
        if (cmd === 'get_cpu_features') return Promise.resolve({ avx: true, avx2: false, fma: true });
        return Promise.resolve(undefined);
      });
      const resetSaveButtons = vi.fn();

      await loadSettings({ resetSaveButtons });

      // конфиг забран у backend и лёг в snapshot для change-detection
      expect(invokeMock.mock.calls[0]).toEqual(['load_config']);
      expect(settingsState.getOriginal()).toEqual(buildSnapshot(cfg));
      // поля формы заполнены из конфига
      expect((document.getElementById('s-models-base-dir') as HTMLInputElement).value).toBe('/models');
      expect((document.getElementById('s-max-record') as HTMLInputElement).value).toBe('120');
      expect((document.getElementById('s-vad-silence') as HTMLInputElement).value).toBe('7');
      expect(document.getElementById('s-auto-type')!.classList.contains('on')).toBe(true);
      expect(document.getElementById('s-show-tray')!.classList.contains('on')).toBe(false);
      // активный движок всегда в preload, остальные — по списку конфига
      expect(document.getElementById('s-preload-vosk')!.classList.contains('on')).toBe(true);
      expect(document.getElementById('s-preload-gigaam')!.classList.contains('on')).toBe(true);
      expect(document.getElementById('s-preload-whisper')!.classList.contains('on')).toBe(false);
      expect(document.getElementById('s-preload-gigaam-v4-rnnt')!.classList.contains('on')).toBe(false);
      expect(document.getElementById('s-preload-gigaam-v4-ctc')!.classList.contains('on')).toBe(false);
      // UI-обвязка вызвана после заполнения полей
      expect(setCustomSelectValue).toHaveBeenCalledWith('s-transcriber', 'gigaam');
      expect(setCustomSelectValue).toHaveBeenCalledWith('s-language', 'ru'); // i18n-фолбэк
      expect(setHotkeyValue).toHaveBeenCalledWith('hk-trigger', 'Ctrl+Ё');
      expect(refreshMicDevice).toHaveBeenCalledWith(cfg);
      expect(resetSaveButtons).toHaveBeenCalled();
      expect(renderModelCards).toHaveBeenCalled();
    });

    it('включает preload-тумблеры v4: по списку preload_models и для активного движка', async () => {
      buildSettingsDom();
      const cfg = {
        transcriber: 'gigaam-v4-rnnt', sample_rate: 16000, max_record_secs: 120,
        preload_models: ['gigaam-v4-ctc'],
      };
      invokeMock.mockImplementation((cmd: string) =>
        cmd === 'load_config' ? Promise.resolve(cfg) : Promise.resolve({}));

      await loadSettings({ resetSaveButtons: vi.fn() });

      // активный v4 RNN-T включён принудительно, v4 CTC — из preload_models
      expect(document.getElementById('s-preload-gigaam-v4-rnnt')!.classList.contains('on')).toBe(true);
      expect(document.getElementById('s-preload-gigaam-v4-ctc')!.classList.contains('on')).toBe(true);
      expect(document.getElementById('s-preload-gigaam-rnnt')!.classList.contains('on')).toBe(false);
    });

    it('CPU-фичи: запрос один раз, затем кэш; при сбое backend’а — fallback', async () => {
      // Свежий module-registry: settingsState-cpuFeatures — модульный singleton,
      // и тест не должен зависеть от состояния, оставленного соседними тестами.
      vi.resetModules();
      const { loadSettings: load } = await import('./load-config');
      const { settingsState: freshState } = await import('./state');
      expect(freshState.getCpuFeatures()).toBeNull();
      buildSettingsDom();
      invokeMock.mockImplementation((cmd: string) =>
        cmd === 'get_cpu_features'
          ? Promise.reject(new Error('no backend'))
          : Promise.resolve({}));

      await load({ resetSaveButtons: vi.fn() });

      // сбой backend'а не роняет загрузку: пессимистичный fallback «всё поддерживается»
      expect(freshState.getCpuFeatures()).toEqual({ avx: true, avx2: true, fma: true });
      expect(cpuFeatureCalls()).toBe(1);

      await load({ resetSaveButtons: vi.fn() });

      // второй заход берёт кэш и в backend не идёт
      expect(cpuFeatureCalls()).toBe(1);
    });
  });
});
