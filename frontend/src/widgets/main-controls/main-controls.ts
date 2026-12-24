// widgets/main-controls/main-controls.ts
//
// Главный recording widget: микрофон-кнопка, статус, результат
// транскрибации, таймер, level-meter, controls (stop/pause).
// Слушает события engine: recording-started/paused/resumed/transcribing/
// transcription-result/error/finished-processing/model-loading/loaded/
// fallback и реагирует на них (UI state machine).
//
// Этот widget один и тот же для главной страницы — он не разбит на
// отдельные mic-button / level-meter / status-display модули намеренно:
// они тесно переплетены состоянием (recording, transcribing, modelReady,
// timerId, levelId), и любой реальный split привёл бы к экспорту mutable
// state наружу. Лучше монолит с единым lifecycle.
//
// Внутри файла обработчики сгруппированы по концернам в приватные wire-*
// функции (кнопки / model-lifecycle / recording / transcription) и три
// фабрики helper'ов (startLevelTimers / resetToIdle / onModelReady). State
// и DOM-refs остаются приватными для модуля — наружу утекает только
// onModelReady, как и раньше.

import { invoke, listen, isCancelled, errorHint } from '../../shared/lib/tauri';
import type { ApiError } from '../../shared/lib/tauri';
import { t } from '../../shared/lib/i18n';
import { showToast } from '../../shared/ui/toast';
import { updateModelBadge } from '../model-badge/model-badge';

// CSS-классы, которыми управляет виджет.
const CLASS_RECORDING = 'recording';
const CLASS_ACTIVE = 'active';
const CLASS_VISIBLE = 'visible';
const CLASS_ERROR = 'error';
const CLASS_TRANSCRIBING = 'transcribing';
const CLASS_COPIED = 'copied';
const CLASS_RESUME = 'resume';

// i18n-ключи, которые служат и текстом, и значением dataset-маркера.
const I18N_STATUS_READY = 'status.ready';
const I18N_STATUS_RECORDING = 'status.recording';
const I18N_STATUS_TRANSCRIBING = 'status.transcribing';
const I18N_STATUS_PAUSED = 'status.paused';
const I18N_STATUS_LOADING_MODEL = 'status.loading_model';
const I18N_MIC_RESUME = 'mic.resume';
const I18N_MIC_PAUSE = 'mic.pause';

// Единицы времени и интервалы таймеров (мс).
const MS_PER_SECOND = 1000;
const SECONDS_PER_MINUTE = 60;
const MS_PER_CENTISECOND = 10;
const TIMER_TICK_MS = 70;
const LEVEL_POLL_MS = 100;
const COPIED_FEEDBACK_MS = 1500;
const TOAST_ERROR_MS = 5000;
const MODEL_POLL_MS = 200;
const WATCHDOG_INTERVAL_MS = 1500;

// DOM-событие клика повторяется на каждой кнопке виджета.
const EVENT_CLICK = 'click';

// Нулевая ширина level-meter.
const LEVEL_ZERO_WIDTH = '0%';

function fmt(ms: number): string {
  const totalSec = Math.floor(ms / MS_PER_SECOND);
  const m = Math.floor(totalSec / SECONDS_PER_MINUTE);
  const s = totalSec % SECONDS_PER_MINUTE;
  const cs = Math.floor((ms % MS_PER_SECOND) / MS_PER_CENTISECOND);
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${String(cs).padStart(2, '0')}`;
}

interface State {
  recording: boolean;
  transcribing: boolean;
  modelReady: boolean;
  timerMs: number;
  timerId: ReturnType<typeof setInterval> | null;
  levelId: ReturnType<typeof setInterval> | null;
}

// DOM-элементы виджета, собранные один раз при монтировании.
interface Refs {
  statusEl: HTMLElement;
  resultWrap: HTMLElement;
  resultEl: HTMLElement;
  copyBtn: HTMLElement;
  micBtn: HTMLElement;
  micGlow: HTMLElement;
  timerEl: HTMLElement;
  levelBar: HTMLElement;
  levelFill: HTMLElement;
  controlsEl: HTMLElement;
  stopBtn: HTMLElement;
  pauseBtn: HTMLElement;
}

function queryRefs(): Refs {
  return {
    statusEl: document.getElementById('status')!,
    resultWrap: document.getElementById('result-wrap')!,
    resultEl: document.getElementById('result')!,
    copyBtn: document.getElementById('copy-btn')!,
    micBtn: document.getElementById('mic-btn') as HTMLElement,
    micGlow: document.getElementById('mic-glow')!,
    timerEl: document.getElementById('timer')!,
    levelBar: document.getElementById('level-bar')!,
    levelFill: document.getElementById('level-fill') as HTMLElement,
    controlsEl: document.getElementById('controls')!,
    stopBtn: document.getElementById('stop-btn')!,
    pauseBtn: document.getElementById('pause-btn')!,
  };
}

// Статус всегда меняется триадой: текст, dataset-маркер для i18n и CSS-класс.
// Сеттер держит их синхронными, чтобы обработчики не расходились между собой.
function setStatus(refs: Refs, key: string, className = ''): void {
  refs.statusEl.textContent = t(key);
  refs.statusEl.dataset.i18n = key;
  refs.statusEl.className = className;
}

// Остановка таймера записи и level-поллинга + обнуление индикатора уровня:
// один и тот же блок нужен в idle-сбросе, на паузе и при транскрибации.
function stopLevelTimers(refs: Refs, s: State): void {
  if (s.timerId) clearInterval(s.timerId);
  if (s.levelId) clearInterval(s.levelId);
  refs.levelFill.style.width = LEVEL_ZERO_WIDTH;
}

// Классы «идёт запись» включаются и выключаются строго вместе: вход в
// recording (started) и выход (reset) не должны разъезжаться по набору.
function setRecordingUi(refs: Refs, on: boolean): void {
  refs.micBtn.classList.toggle(CLASS_RECORDING, on);
  refs.micGlow.classList.toggle(CLASS_RECORDING, on);
  refs.controlsEl.classList.toggle(CLASS_ACTIVE, on);
  refs.levelBar.classList.toggle(CLASS_ACTIVE, on);
  refs.timerEl.classList.toggle(CLASS_ACTIVE, on);
}

// Запуск таймера записи + level-meter с предварительной очисткой. И
// recording-started, и recording-resumed раньше создавали setInterval БЕЗ
// clearInterval — при потерянном/сдвоенном событии интервалы накладывались
// и таймер «дёргался». Очищаем перед запуском → ровно один активный интервал
// каждого вида. timerMs здесь НЕ сбрасываем (resume продолжает счёт).
function createStartLevelTimers(refs: Refs, s: State): () => void {
  return () => {
    if (s.timerId) clearInterval(s.timerId);
    if (s.levelId) clearInterval(s.levelId);
    s.timerId = setInterval(() => {
      s.timerMs += TIMER_TICK_MS;
      refs.timerEl.textContent = fmt(s.timerMs);
    }, TIMER_TICK_MS);
    s.levelId = setInterval(async () => {
      const level = await invoke<number>('get_audio_level');
      refs.levelFill.style.width = level + '%';
    }, LEVEL_POLL_MS);
  };
}

// Возврат UI в idle. Вынесено из engine://finished-processing, чтобы тот же
// сброс мог вызвать watchdog при потере broadcast-события (см. ниже).
function createResetToIdle(refs: Refs, s: State): () => void {
  return () => {
    s.recording = false;
    s.transcribing = false;
    void updateModelBadge();

    setStatus(refs, I18N_STATUS_READY);

    refs.controlsEl.classList.remove(CLASS_TRANSCRIBING);
    setRecordingUi(refs, false);

    stopLevelTimers(refs, s);
  };
}

function createOnModelReady(refs: Refs, s: State): () => void {
  return () => {
    if (s.modelReady) return;
    s.modelReady = true;
    setStatus(refs, I18N_STATUS_READY);
    refs.micBtn.style.opacity = '';
    refs.micBtn.style.cursor = 'pointer';
    void updateModelBadge();
  };
}

// === Buttons ===
function wireButtons(refs: Refs, s: State): void {
  refs.micBtn.addEventListener(EVENT_CLICK, () => {
    if (!s.recording && s.modelReady) void invoke('trigger');
  });
  // Замечание: во время транскрибации кнопка скрыта (см. transcribing event).
  refs.stopBtn.addEventListener(EVENT_CLICK, () => {
    if (s.recording && !s.transcribing) void invoke('trigger');
  });
  refs.pauseBtn.addEventListener(EVENT_CLICK, () => {
    if (s.recording) void invoke('pause');
  });
  refs.copyBtn.addEventListener(EVENT_CLICK, async () => {
    await navigator.clipboard.writeText(refs.resultEl.textContent ?? '');
    refs.copyBtn.classList.add(CLASS_COPIED);
    setTimeout(() => refs.copyBtn.classList.remove(CLASS_COPIED), COPIED_FEEDBACK_MS);
  });
}

// === Model lifecycle events ===
function wireModelLifecycle(refs: Refs, s: State, onModelReady: () => void): void {
  void listen('engine://model-loaded', onModelReady);

  void listen<{ model?: string }>('engine://model-loading', ev => {
    const modelName = ev?.payload?.model || '';
    s.modelReady = false;
    refs.statusEl.textContent = t(I18N_STATUS_LOADING_MODEL).replace('{model}', modelName);
    refs.statusEl.dataset.i18n = I18N_STATUS_LOADING_MODEL;
    refs.statusEl.className = '';
    refs.micBtn.style.opacity = '0.4';
    refs.micBtn.style.cursor = 'default';
  });

  void listen<{ original?: string; fallback?: string }>('engine://fallback', ev => {
    const original = ev?.payload?.original ?? '';
    const fallback = ev?.payload?.fallback ?? '';
    const msg = t('toast.engine_fallback')
      .replace('{original}', original)
      .replace('{fallback}', fallback);
    showToast(msg, CLASS_ERROR, TOAST_ERROR_MS);
  });

  void listen<{ percent?: number }>('download://progress', ev => {
    if (s.modelReady) return;
    const pct = ev?.payload?.percent ?? 0;
    refs.statusEl.textContent = t('status.downloading_model').replace('{percent}', String(pct));
  });
  void listen('download://complete', () => {
    if (s.modelReady) return;
    refs.statusEl.textContent = t('status.loading');
  });

  // Поллинг на случай если model-loaded event пришёл до подписки.
  void (async () => {
    while (!s.modelReady) {
      try {
        const loaded = await invoke<boolean>('is_model_loaded');
        if (loaded) {
          onModelReady();
          break;
        }
      } catch { /* временный сбой invoke — poll повторит через 200ms */ }
      await new Promise(r => setTimeout(r, MODEL_POLL_MS));
    }
  })();
}

// === Recording events ===
function wireRecordingEvents(refs: Refs, s: State, startLevelTimers: () => void): void {
  void listen('engine://recording-started', () => {
    s.recording = true;
    refs.resultWrap.classList.remove(CLASS_VISIBLE);
    refs.resultEl.textContent = '';
    refs.resultEl.classList.remove(CLASS_ERROR);

    setStatus(refs, I18N_STATUS_RECORDING, CLASS_RECORDING);
    setRecordingUi(refs, true);

    s.timerMs = 0;
    refs.timerEl.textContent = '00:00.00';
    startLevelTimers();
  });

  void listen('engine://recording-paused', () => {
    setStatus(refs, I18N_STATUS_PAUSED, CLASS_RECORDING);
    stopLevelTimers(refs, s);
    refs.pauseBtn.innerHTML = '<svg viewBox="0 0 24 24"><polygon points="6,4 20,12 6,20"/></svg>';
    refs.pauseBtn.classList.add(CLASS_RESUME);
    refs.pauseBtn.title = t(I18N_MIC_RESUME);
    refs.pauseBtn.dataset.i18nTitle = I18N_MIC_RESUME;
  });

  void listen('engine://recording-resumed', () => {
    setStatus(refs, I18N_STATUS_RECORDING, CLASS_RECORDING);
    startLevelTimers();
    refs.levelBar.classList.add(CLASS_ACTIVE);
    refs.pauseBtn.innerHTML = '<svg viewBox="0 0 24 24"><rect x="6" y="4" width="4" height="16"/><rect x="14" y="4" width="4" height="16"/></svg>';
    refs.pauseBtn.classList.remove(CLASS_RESUME);
    refs.pauseBtn.title = t(I18N_MIC_PAUSE);
    refs.pauseBtn.dataset.i18nTitle = I18N_MIC_PAUSE;
  });
}

// === Transcription events ===
function wireTranscriptionEvents(refs: Refs, s: State, resetToIdle: () => void): void {
  void listen('engine://transcribing', async () => {
    s.transcribing = true;
    setStatus(refs, I18N_STATUS_TRANSCRIBING, CLASS_RECORDING);
    stopLevelTimers(refs, s);
    refs.levelBar.classList.remove(CLASS_ACTIVE);
    refs.controlsEl.classList.remove(CLASS_ACTIVE);
    // Whisper поддерживает cancel — показываем кнопку Стоп.
    try {
      const canCancel = await invoke<boolean>('active_supports_cancel');
      if (canCancel) refs.controlsEl.classList.add(CLASS_TRANSCRIBING);
    } catch (err) {
      // best-effort: не узнали cancel-capability — кнопку «Стоп» просто не показываем
      console.warn('active_supports_cancel failed:', err);
    }
  });

  void listen<{ text: string }>('engine://transcription-result', ev => {
    refs.resultEl.textContent = ev.payload.text || t('result.empty');
    refs.resultWrap.classList.add(CLASS_VISIBLE);
    requestAnimationFrame(() => {
      refs.resultEl.classList.toggle(
        'scrollable',
        refs.resultEl.scrollHeight > refs.resultEl.clientHeight,
      );
    });
  });

  void listen<ApiError>('engine://error', ev => {
    // Cancelled — не ошибка, пользователь сам нажал «Стоп»: не подсвечиваем
    // result-блок красным и не показываем сообщение. UI вернётся в idle через
    // engine://finished-processing.
    if (isCancelled(ev.payload)) return;
    const msg = ev.payload.message || t('result.unknown_error');
    const hint = errorHint(ev.payload);
    // Если есть hint — показываем «<сообщение> — <подсказка>». Два строки в
    // одном result-блоке: основное сообщение + что делать.
    refs.resultEl.textContent = hint ? `${msg} — ${hint}` : msg;
    refs.resultEl.classList.add(CLASS_ERROR);
    refs.resultWrap.classList.add(CLASS_VISIBLE);
  });

  void listen('engine://finished-processing', resetToIdle);
}

// Watchdog рассинхрона: если broadcast-событие engine://finished-processing
// потерялось (лаг/переполнение канала), UI мог залипнуть в «recording». Раз в
// ~1.5с сверяемся с реальным состоянием движка: если он уже не пишет и мы не
// в фазе транскрибации, а UI всё ещё думает что recording — возвращаем idle.
function startFinishWatchdog(s: State, resetToIdle: () => void): void {
  setInterval(async () => {
    if (!s.recording || s.transcribing) return;
    try {
      const stillRecording = await invoke<boolean>('is_recording');
      if (!stillRecording) resetToIdle();
    } catch { /* тик watchdog: ошибка одного опроса не критична, повторим через 1.5с */ }
  }, WATCHDOG_INTERVAL_MS);
}

/**
 * Инициализирует главный блок управления записью: состояние UI, таймеры
 * уровня и длительности, обработчики кнопок, подписки на события движка и
 * watchdog рассинхрона. Возвращает `onModelReady` для загрузчика модели.
 */
export function mountMainControls(): { onModelReady: () => void } {
  const refs = queryRefs();

  const s: State = {
    recording: false,
    transcribing: false,
    modelReady: false,
    timerMs: 0,
    timerId: null,
    levelId: null,
  };

  refs.micBtn.style.opacity = '0.4';
  refs.micBtn.style.cursor = 'default';

  const startLevelTimers = createStartLevelTimers(refs, s);
  const resetToIdle = createResetToIdle(refs, s);
  const onModelReady = createOnModelReady(refs, s);

  wireButtons(refs, s);
  wireModelLifecycle(refs, s, onModelReady);
  wireRecordingEvents(refs, s, startLevelTimers);
  wireTranscriptionEvents(refs, s, resetToIdle);
  startFinishWatchdog(s, resetToIdle);

  return { onModelReady };
}
