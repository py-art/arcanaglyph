// features/settings/engine-availability.ts
//
// Помечает опции в dropdown'е «Движок транскрибации» как disabled
// при двух условиях:
//   (1) движок не включён в cargo-сборку — лейбл «(не собрано)»
//   (2) движок собран, но соответствующей модели нет на диске —
//       лейбл «(нет модели)»
// Опция остаётся видна (для информирования), но click не реагирует
// благодаря CSS pointer-events: none + JS-проверке в опции
// (см. initCustomSelects).

import { i18n } from '../../shared/lib/i18n';
import { getCompiledEngines, getModels, type ModelDescriptor } from '../../entities/model/api';

// Имя движка whisper и id его tiny-варианта. Экспортируются: соседние модули
// settings (load-config/save-config) сравнивают cfg.transcriber с тем же именем.
export const ENGINE_WHISPER = 'whisper';
const ENGINE_WHISPER_TINY = 'whisper-tiny';

// Классы и атрибуты состояния опции dropdown'а.
const CLASS_OPTION_DISABLED = 'option--disabled';
const CLASS_LOCKED = 'locked';
const ATTR_DISABLED_LABEL = 'data-disabled-label';

// Маппит расщеплённое значение dropdown'a ('whisper-tiny' / 'whisper-large')
// в обобщённый тип движка для логики, которая не различает варианты модели.
/** Приводит значение dropdown'а к обобщённому имени движка: варианты `whisper-tiny`/`whisper-large` → `whisper`. */
export function normalizeTranscriber(v: string): string {
  if (v === ENGINE_WHISPER_TINY || v === 'whisper-large') return ENGINE_WHISPER;
  return v;
}

// Нормализовать preload_models — модель по умолчанию всегда включена
/** Добавляет движок по умолчанию в preload-список и возвращает отсортированный набор без дублей. */
export function normalizePreload(preload: string[], transcriber: string): string[] {
  const set = new Set(preload);
  set.add(transcriber);
  return [...set].sort();
}

// Движки, у которых членство в preload-списке изменилось (cur vs orig).
// Чистая функция для по-тумблерной подсветки изменений: каждый preload-тумблер
// — отдельная строка, и .changed надо вешать только на реально изменившиеся.
/** Движки, чьё членство в preload-списке изменилось относительно исходного — по ним подсвечиваются строки тумблеров. */
export function preloadChangedEngines(cur: string[], orig: string[], engines: readonly string[]): string[] {
  return engines.filter(e => cur.includes(e) !== orig.includes(e));
}

/**
 * Помечает опции dropdown'а «Движок транскрибации» как disabled с лейблом
 * «(не собрано)» для отсутствующих в сборке движков и «(нет модели)» для
 * собранных, но не скачанных. Опция остаётся видимой для информирования.
 */
export async function applyEngineAvailability(): Promise<void> {
  let compiled: string[] = [];
  let models: ModelDescriptor[] = [];
  // try сужен на каждый вызов: отсутствие команды в старой сборке ожидаемо
  // только для getCompiledEngines; сбой getModels оставил бы models пустым
  // (все опции пометились бы «нет модели»), поэтому его надо видеть в консоли.
  try {
    compiled = await getCompiledEngines();
  } catch (err) {
    // старая сборка без команды — все опции активны
    console.warn('getCompiledEngines failed:', err);
  }
  try {
    models = await getModels();
  } catch (err) {
    // без списка моделей все опции пометятся «нет модели» — логируем сбой
    console.warn('getModels failed:', err);
  }
  if (!Array.isArray(compiled) || compiled.length === 0) return;
  const sel = document.getElementById('s-transcriber');
  if (!sel) return;
  const notBuiltLabel = i18n.t('settings.engine_unavailable');
  const noModelLabel = i18n.t('settings.model_not_installed');

  // Карта dropdown-value → id модели в реестре. Whisper-варианты явные.
  // Для остальных движков — id первой найденной модели этого transcriber_type.
  const valueToModelId = (value: string): string | null => {
    if (value === ENGINE_WHISPER_TINY) return ENGINE_WHISPER_TINY;
    if (value === 'whisper-large') return 'whisper-large-v3-turbo';
    // Для vosk/gigaam/qwen3asr берём первую модель с подходящим transcriber_type.
    const m = models.find(mm => mm.transcriber_type === value);
    return m ? m.id : null;
  };
  const isInstalled = (modelId: string | null): boolean => {
    if (!modelId) return false;
    const m = models.find(mm => mm.id === modelId);
    return !!(m && m.installed);
  };

  sel.querySelectorAll<HTMLElement>('.custom-select-option').forEach(opt => {
    const dropdownValue = opt.dataset.value || '';
    const engine = normalizeTranscriber(dropdownValue);
    if (!compiled.includes(engine)) {
      // (1) движок не собран
      opt.classList.add(CLASS_OPTION_DISABLED);
      opt.setAttribute(ATTR_DISABLED_LABEL, `(${notBuiltLabel})`);
      return;
    }
    // (2) движок собран — проверяем что модель скачана
    const modelId = valueToModelId(dropdownValue);
    if (isInstalled(modelId)) {
      opt.classList.remove(CLASS_OPTION_DISABLED);
      opt.removeAttribute(ATTR_DISABLED_LABEL);
    } else {
      opt.classList.add(CLASS_OPTION_DISABLED);
      opt.setAttribute(ATTR_DISABLED_LABEL, `(${noModelLabel})`);
    }
  });
}

/**
 * Блокирует preload-тумблер активного движка и включает его: модель по
 * умолчанию всегда держится в памяти.
 */
export function updatePreloadLocks(transcriber: string): void {
  transcriber = normalizeTranscriber(transcriber);
  const voskToggle = document.getElementById('s-preload-vosk');
  const whisperToggle = document.getElementById('s-preload-whisper');
  const gigaamToggle = document.getElementById('s-preload-gigaam');
  const gigaamRnntToggle = document.getElementById('s-preload-gigaam-rnnt');
  const qwen3asrToggle = document.getElementById('s-preload-qwen3asr');
  if (!voskToggle || !whisperToggle || !gigaamToggle || !gigaamRnntToggle || !qwen3asrToggle) return;
  voskToggle.classList.toggle(CLASS_LOCKED, transcriber === 'vosk');
  whisperToggle.classList.toggle(CLASS_LOCKED, transcriber === ENGINE_WHISPER);
  gigaamToggle.classList.toggle(CLASS_LOCKED, transcriber === 'gigaam');
  gigaamRnntToggle.classList.toggle(CLASS_LOCKED, transcriber === 'gigaam-rnnt');
  qwen3asrToggle.classList.toggle(CLASS_LOCKED, transcriber === 'qwen3asr');
  // Модель по умолчанию всегда ON
  if (transcriber === 'vosk') voskToggle.classList.add('on');
  if (transcriber === ENGINE_WHISPER) whisperToggle.classList.add('on');
  if (transcriber === 'gigaam') gigaamToggle.classList.add('on');
  if (transcriber === 'gigaam-rnnt') gigaamRnntToggle.classList.add('on');
  if (transcriber === 'qwen3asr') qwen3asrToggle.classList.add('on');
}
