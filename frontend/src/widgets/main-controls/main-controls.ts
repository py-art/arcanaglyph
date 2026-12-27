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

import { invoke, listen, isCancelled, isApiError, errorHint, errorMessage } from '../../shared/lib/tauri';
import type { ApiError } from '../../shared/lib/tauri';
import type { EngineStatusView } from '../../entities/recording/types';
import type { ModelRecommendation } from '../../entities/model/types';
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
const I18N_STATUS_LOADING = 'status.loading';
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
  downloading: boolean;
  timerMs: number;
  timerId: ReturnType<typeof setInterval> | null;
  levelId: ReturnType<typeof setInterval> | null;
}

// DOM-элементы виджета, собранные один раз при монтировании.
interface Refs {
  statusEl: HTMLElement;
  engineErrorEl: HTMLElement;
  engineErrorTextEl: HTMLElement;
  retryBtn: HTMLButtonElement;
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
    engineErrorEl: document.getElementById('engine-error')!,
    engineErrorTextEl: document.getElementById('engine-error-text')!,
    retryBtn: document.getElementById('engine-error-retry') as HTMLButtonElement,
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

// Нормализуем payload ошибки к ApiError: backend шлёт структуру, но старый
// формат/непредвиденный payload не должен ронять обработчик события.
function toApiError(value: unknown): ApiError {
  if (isApiError(value)) return value;
  return { kind: 'internal', message: t('result.unknown_error') };
}

// Ошибка запуска модели (движок ещё не готов): компактный блок на главном
// экране с сообщением и подсказкой + одна кнопка «Повторить загрузку».
// Сырой технический текст не показываем — только message/hint от backend.
function showStartupError(refs: Refs, err: ApiError): void {
  const msg = err.message || t('result.unknown_error');
  refs.engineErrorTextEl.textContent = err.hint ? `${msg} — ${err.hint}` : msg;
  refs.engineErrorEl.hidden = false;
  refs.statusEl.hidden = true;
  refs.retryBtn.disabled = false;
}

// Убирает блок ошибки запуска и возвращает обычный статус.
function hideStartupError(refs: Refs): void {
  refs.engineErrorEl.hidden = true;
  refs.engineErrorTextEl.textContent = '';
  refs.retryBtn.disabled = false;
  refs.statusEl.hidden = false;
}

// === Рекомендация новой модели (компактный баннер на главном экране) ===
// Логика вынесена в отдельный блок фабрик, но живёт в этом модуле: показ
// баннера напрямую завязан на состояние готовности движка (s.modelReady),
// которое приватно для main-controls.

// DOM-элементы баннера рекомендации; без них виджет работает как no-op.
interface RecommendationRefs {
  banner: HTMLElement;
  titleEl: HTMLElement;
  detailEl: HTMLElement;
  errorEl: HTMLElement;
  applyBtn: HTMLButtonElement;
  dismissBtn: HTMLButtonElement;
}

// Состояние баннера: текущая рекомендация, идущий apply/dismiss и номер
// поколения запросов (защита от устаревшего ответа get_model_recommendation).
interface RecommendationState {
  refs: RecommendationRefs | null;
  current: ModelRecommendation | null;
  applying: boolean;
  generation: number;
}

// Колбэки баннера в main-controls: успех/ошибка переключения меняют
// состояние готовности и badge модели.
interface RecommendationHandlers {
  onApplied: () => void;
  onFailed: () => void;
}

interface RecommendationController {
  /** Движок готов: запросить активную рекомендацию и показать/скрыть баннер. */
  refresh(): Promise<void>;
  /** Движок не готов (loading/error/model-loading): скрыть баннер. */
  hide(): void;
}

function queryRecommendationRefs(): RecommendationRefs | null {
  const banner = document.getElementById('model-recommendation');
  const titleEl = document.getElementById('model-rec-text');
  const detailEl = document.getElementById('model-rec-detail');
  const errorEl = document.getElementById('model-rec-error');
  const applyBtn = document.getElementById('model-rec-apply') as HTMLButtonElement | null;
  const dismissBtn = document.getElementById('model-rec-dismiss') as HTMLButtonElement | null;
  if (!banner || !titleEl || !detailEl || !errorEl || !applyBtn || !dismissBtn) return null;
  return { banner, titleEl, detailEl, errorEl, applyBtn, dismissBtn };
}

function clearRecommendationError(rs: RecommendationState): void {
  if (!rs.refs) return;
  rs.refs.errorEl.hidden = true;
  rs.refs.errorEl.textContent = '';
}

// Блокировка обеих кнопок на время invoke + подпись «Переключение…».
function setRecommendationBusy(rs: RecommendationState, busy: boolean): void {
  if (!rs.refs) return;
  rs.refs.applyBtn.disabled = busy;
  rs.refs.dismissBtn.disabled = busy;
  rs.refs.applyBtn.textContent = t(busy ? 'model_rec.applying' : 'model_rec.apply');
}

// Скрывает баннер и забывает текущую рекомендацию (без сброса applying:
// его ведёт обработчик клика, которому нужно пережить скрытие событиями).
function hideRecommendationBanner(rs: RecommendationState): void {
  rs.current = null;
  clearRecommendationError(rs);
  if (!rs.refs) return;
  rs.refs.banner.hidden = true;
}

function showRecommendationError(rs: RecommendationState, message: string): void {
  if (!rs.refs) return;
  rs.refs.errorEl.textContent = t('model_rec.error', { err: message });
  rs.refs.errorEl.hidden = false;
}

function renderRecommendation(rs: RecommendationState, rec: ModelRecommendation): void {
  rs.current = rec;
  if (!rs.refs) return;
  rs.refs.titleEl.textContent = t('model_rec.title', { name: rec.display_name });
  const detailParts: string[] = [];
  if (rec.description) {
    detailParts.push(t('model_rec.detail', { provider: rec.provider, description: rec.description }));
  } else if (rec.provider) {
    detailParts.push(rec.provider);
  }
  if (!rec.installed && rec.size) {
    detailParts.push(t('model_rec.download', { size: rec.size }));
  }
  rs.refs.detailEl.textContent = detailParts.join(' ');
  clearRecommendationError(rs);
  setRecommendationBusy(rs, false);
  rs.refs.banner.hidden = false;
}

async function refreshRecommendation(rs: RecommendationState): Promise<void> {
  if (!rs.refs || rs.applying) return;
  const generation = ++rs.generation;
  try {
    const rec = await invoke<ModelRecommendation | null>('get_model_recommendation');
    // Пока ждали ответ, движок ушёл в loading/error или началось переключение.
    if (generation !== rs.generation || rs.applying) return;
    if (rec) {
      renderRecommendation(rs, rec);
    } else {
      hideRecommendationBanner(rs);
    }
  } catch (err) {
    console.warn('get_model_recommendation failed:', err);
    if (generation === rs.generation) hideRecommendationBanner(rs);
  }
}

function hideRecommendation(rs: RecommendationState): void {
  rs.generation++;
  hideRecommendationBanner(rs);
}

// Кнопки «Переключиться» и «Не сейчас» + контроллер для жизненного цикла.
function createRecommendation(
  rs: RecommendationState,
  handlers: RecommendationHandlers,
): RecommendationController {
  const refs = rs.refs;
  if (refs) {
    refs.applyBtn.addEventListener(EVENT_CLICK, async () => {
      if (rs.applying || !rs.current) return;
      const rec = rs.current;
      rs.applying = true;
      clearRecommendationError(rs);
      setRecommendationBusy(rs, true);
      try {
        await invoke('apply_model_recommendation', { recommendationId: rec.recommendation_id });
        rs.applying = false;
        rs.generation++;
        hideRecommendationBanner(rs);
        setRecommendationBusy(rs, false);
        handlers.onApplied();
      } catch (err) {
        console.warn('apply_model_recommendation failed:', err);
        rs.applying = false;
        // Backend откатил движок на прежнюю модель — возвращаем рабочий UI,
        // баннер оставляем с ошибкой для повтора или отказа.
        handlers.onFailed();
        renderRecommendation(rs, rec);
        showRecommendationError(rs, errorMessage(err));
      }
    });

    refs.dismissBtn.addEventListener(EVENT_CLICK, async () => {
      if (rs.applying || !rs.current) return;
      const rec = rs.current;
      rs.applying = true;
      clearRecommendationError(rs);
      setRecommendationBusy(rs, true);
      try {
        await invoke('dismiss_model_recommendation', { recommendationId: rec.recommendation_id });
        rs.applying = false;
        rs.generation++;
        hideRecommendationBanner(rs);
        setRecommendationBusy(rs, false);
      } catch (err) {
        console.warn('dismiss_model_recommendation failed:', err);
        // Отказ не сохранён — баннер остаётся, кнопки снова доступны.
        rs.applying = false;
        rs.current = rec;
        refs.banner.hidden = false;
        setRecommendationBusy(rs, false);
      }
    });
  }
  return {
    refresh: () => refreshRecommendation(rs),
    hide: () => hideRecommendation(rs),
  };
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

// Переводит UI в состояние «модель готова»: снимает ошибку запуска, статус
// «Готов к записи» (если раньше модель не была готова — иначе не трогаем,
// например идёт запись), активирует микрофон и обновляет badge. Повторный
// вызов безопасен и нужен после переключения модели по рекомендации.
function createMarkModelReady(refs: Refs, s: State): () => void {
  return () => {
    const wasReady = s.modelReady;
    s.modelReady = true;
    s.downloading = false;
    hideStartupError(refs);
    if (!wasReady) setStatus(refs, I18N_STATUS_READY);
    refs.micBtn.style.opacity = '';
    refs.micBtn.style.cursor = 'pointer';
    void updateModelBadge();
  };
}

// Готовность движка: обновляем UI и запрашиваем рекомендацию модели
// (backend возвращает null, пока EngineState пуст, поэтому спрашиваем только
// при готовом движке).
function createOnModelReady(
  markModelReady: () => void,
  recommendation: RecommendationController,
): () => void {
  return () => {
    markModelReady();
    void recommendation.refresh();
  };
}

// Применяет снимок статуса движка (из get_engine_status / retry_engine_start).
// Устаревший ответ после готовности не понижает UI, а error/ready показывают
// соответствующий экран.
function createApplyEngineStatus(
  refs: Refs,
  s: State,
  onModelReady: () => void,
  recommendation: RecommendationController,
): (status: EngineStatusView | null | undefined) => void {
  return status => {
    if (!status) return;
    if (status.state === 'ready') {
      onModelReady();
      return;
    }
    // Пока движок готов — снимок статуса/событие уже устарели.
    if (s.modelReady) return;
    if (status.state === 'loading') {
      hideStartupError(refs);
      recommendation.hide();
      if (!s.downloading) setStatus(refs, I18N_STATUS_LOADING);
    } else if (status.state === 'error') {
      s.downloading = false;
      recommendation.hide();
      showStartupError(refs, status.error);
    }
  };
}

// Кнопка «Повторить загрузку»: вызывает идемпотентный retry_engine_start и
// применяет возвращённый статус; при повторной ошибке блок снова виден.
function createRetryEngineStart(
  refs: Refs,
  applyEngineStatus: (status: EngineStatusView | null | undefined) => void,
  recommendation: RecommendationController,
): () => Promise<void> {
  return async () => {
    if (refs.retryBtn.disabled) return;
    hideStartupError(refs);
    recommendation.hide();
    refs.retryBtn.disabled = true;
    setStatus(refs, I18N_STATUS_LOADING);
    try {
      const status = await invoke<EngineStatusView>('retry_engine_start');
      applyEngineStatus(status);
    } catch (err) {
      console.warn('retry_engine_start failed:', err);
      recommendation.hide();
      showStartupError(refs, { kind: 'internal', message: t('engine_error.retry_failed') });
    }
  };
}

// === Buttons ===
function wireButtons(refs: Refs, s: State, onRetryEngine: () => void): void {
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
  refs.retryBtn.addEventListener(EVENT_CLICK, onRetryEngine);
}

// === Model lifecycle events ===
function wireModelLifecycle(
  refs: Refs,
  s: State,
  onModelReady: () => void,
  recommendation: RecommendationController,
  pending: Promise<unknown>[],
): void {
  pending.push(listen('engine://model-loaded', onModelReady));

  pending.push(
    listen<{ model?: string }>('engine://model-loading', ev => {
      hideStartupError(refs);
      // Идёт загрузка/переключение модели — баннер рекомендации убираем до
      // следующей готовности движка.
      recommendation.hide();
      const modelName = ev?.payload?.model || '';
      s.modelReady = false;
      s.downloading = false;
      refs.statusEl.textContent = t(I18N_STATUS_LOADING_MODEL).replace('{model}', modelName);
      refs.statusEl.dataset.i18n = I18N_STATUS_LOADING_MODEL;
      refs.statusEl.className = '';
      refs.micBtn.style.opacity = '0.4';
      refs.micBtn.style.cursor = 'default';
    }),
  );

  pending.push(
    listen<{ original?: string; fallback?: string }>('engine://fallback', ev => {
      const original = ev?.payload?.original ?? '';
      const fallback = ev?.payload?.fallback ?? '';
      const msg = t('toast.engine_fallback')
        .replace('{original}', original)
        .replace('{fallback}', fallback);
      showToast(msg, CLASS_ERROR, TOAST_ERROR_MS);
    }),
  );

  // Автоматическое переключение на запасную модель (GigaAM RNN-T ↔ CTC) при
  // постоянной недоступности исходной — уведомляем пользователя toast'ом.
  pending.push(
    listen<{ original?: string; fallback?: string }>('engine://model-fallback', ev => {
      const original = ev?.payload?.original ?? '';
      const fallback = ev?.payload?.fallback ?? '';
      showToast(
        t('toast.model_fallback', { original, fallback }),
        CLASS_ERROR,
        TOAST_ERROR_MS,
      );
    }),
  );

  pending.push(
    listen<{ percent?: number }>('download://progress', ev => {
      if (s.modelReady) return;
      hideStartupError(refs);
      s.downloading = true;
      const pct = ev?.payload?.percent ?? 0;
      refs.statusEl.textContent = t('status.downloading_model').replace('{percent}', String(pct));
    }),
  );
  pending.push(
    listen('download://complete', () => {
      if (s.modelReady) return;
      hideStartupError(refs);
      s.downloading = false;
      refs.statusEl.textContent = t(I18N_STATUS_LOADING);
    }),
  );
}

// === Recording events ===
function wireRecordingEvents(
  refs: Refs,
  s: State,
  startLevelTimers: () => void,
  pending: Promise<unknown>[],
): void {
  pending.push(
    listen('engine://recording-started', () => {
      s.recording = true;
      refs.resultWrap.classList.remove(CLASS_VISIBLE);
      refs.resultEl.textContent = '';
      refs.resultEl.classList.remove(CLASS_ERROR);

      setStatus(refs, I18N_STATUS_RECORDING, CLASS_RECORDING);
      setRecordingUi(refs, true);

      s.timerMs = 0;
      refs.timerEl.textContent = '00:00.00';
      startLevelTimers();
    }),
  );

  pending.push(
    listen('engine://recording-paused', () => {
      setStatus(refs, I18N_STATUS_PAUSED, CLASS_RECORDING);
      stopLevelTimers(refs, s);
      refs.pauseBtn.innerHTML = '<svg viewBox="0 0 24 24"><polygon points="6,4 20,12 6,20"/></svg>';
      refs.pauseBtn.classList.add(CLASS_RESUME);
      refs.pauseBtn.title = t(I18N_MIC_RESUME);
      refs.pauseBtn.dataset.i18nTitle = I18N_MIC_RESUME;
    }),
  );

  pending.push(
    listen('engine://recording-resumed', () => {
      setStatus(refs, I18N_STATUS_RECORDING, CLASS_RECORDING);
      startLevelTimers();
      refs.levelBar.classList.add(CLASS_ACTIVE);
      refs.pauseBtn.innerHTML = '<svg viewBox="0 0 24 24"><rect x="6" y="4" width="4" height="16"/><rect x="14" y="4" width="4" height="16"/></svg>';
      refs.pauseBtn.classList.remove(CLASS_RESUME);
      refs.pauseBtn.title = t(I18N_MIC_PAUSE);
      refs.pauseBtn.dataset.i18nTitle = I18N_MIC_PAUSE;
    }),
  );
}

// === Transcription events ===
function wireTranscriptionEvents(
  refs: Refs,
  s: State,
  resetToIdle: () => void,
  recommendation: RecommendationController,
  pending: Promise<unknown>[],
): void {
  pending.push(
    listen('engine://transcribing', async () => {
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
    }),
  );

  pending.push(
    listen<{ text: string }>('engine://transcription-result', ev => {
      refs.resultEl.textContent = ev.payload.text || t('result.empty');
      refs.resultWrap.classList.add(CLASS_VISIBLE);
      requestAnimationFrame(() => {
        refs.resultEl.classList.toggle(
          'scrollable',
          refs.resultEl.scrollHeight > refs.resultEl.clientHeight,
        );
      });
    }),
  );

  pending.push(
    listen<ApiError>('engine://error', ev => {
      const err = toApiError(ev.payload);
      // Cancelled — не ошибка, пользователь сам нажал «Стоп»: не подсвечиваем
      // result-блок красным и не показываем сообщение. UI вернётся в idle через
      // engine://finished-processing.
      if (isCancelled(err)) return;
      // Пока движок не готов — это ошибка запуска/загрузки модели: компактный
      // блок с кнопкой «Повторить загрузку» вместо красного блока результата.
      // Баннер рекомендации при этом скрыт (не показываем одновременно с ошибкой).
      if (!s.modelReady) {
        s.downloading = false;
        recommendation.hide();
        showStartupError(refs, err);
        return;
      }
      const msg = err.message || t('result.unknown_error');
      const hint = errorHint(err);
      // Если есть hint — показываем «<сообщение> — <подсказка>». Два строки в
      // одном result-блоке: основное сообщение + что делать.
      refs.resultEl.textContent = hint ? `${msg} — ${hint}` : msg;
      refs.resultEl.classList.add(CLASS_ERROR);
      refs.resultWrap.classList.add(CLASS_VISIBLE);
    }),
  );

  pending.push(listen('engine://finished-processing', resetToIdle));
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
    downloading: false,
    timerMs: 0,
    timerId: null,
    levelId: null,
  };

  refs.micBtn.style.opacity = '0.4';
  refs.micBtn.style.cursor = 'default';

  const startLevelTimers = createStartLevelTimers(refs, s);
  const resetToIdle = createResetToIdle(refs, s);
  const markModelReady = createMarkModelReady(refs, s);
  const recommendation = createRecommendation(
    { refs: queryRecommendationRefs(), current: null, applying: false, generation: 0 },
    { onApplied: markModelReady, onFailed: markModelReady },
  );
  const onModelReady = createOnModelReady(markModelReady, recommendation);
  const applyEngineStatus = createApplyEngineStatus(refs, s, onModelReady, recommendation);
  const retryEngineStart = createRetryEngineStart(refs, applyEngineStatus, recommendation);

  const pendingListens: Promise<unknown>[] = [];
  wireButtons(refs, s, () => void retryEngineStart());
  wireModelLifecycle(refs, s, onModelReady, recommendation, pendingListens);
  wireRecordingEvents(refs, s, startLevelTimers, pendingListens);
  wireTranscriptionEvents(refs, s, resetToIdle, recommendation, pendingListens);
  startFinishWatchdog(s, resetToIdle);

  // Статус спрашиваем ПОСЛЕ регистрации подписок: снимок закрывает события,
  // пришедшие до listen (включая ошибку/готовность на старте), а подписки —
  // последующие изменения. Бесконечного поллинга больше нет.
  void Promise.allSettled(pendingListens).then(async () => {
    try {
      const status = await invoke<EngineStatusView>('get_engine_status');
      applyEngineStatus(status);
    } catch (err) {
      // Команда недоступна (старый backend/тест) — остаёмся на ожидании событий.
      console.warn('get_engine_status failed:', err);
    }
  });

  return { onModelReady };
}
