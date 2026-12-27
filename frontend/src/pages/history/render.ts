// pages/history/render.ts
//
// Rendering helpers для истории: одна запись = карточка с метой, dropdown'ом
// «выбор модели», текстом транскрибации (или кнопкой «Распознать»),
// действиями (play/copy/delete). Web Audio API для воспроизведения.

import { invoke, errorMessage } from '../../shared/lib/tauri';
import { i18n } from '../../shared/lib/i18n';
import { initCustomSelects } from '../../shared/ui/custom-select';
import { showToast } from '../../shared/ui/toast';

// Повторяющиеся DOM-тег и событие при сборке карточек.
const TAG_DIV = 'div';
const EVENT_CLICK = 'click';

// CSS-классы состояния.
const CLASS_VISIBLE = 'visible';
const CLASS_PLAYING = 'playing';

// i18n-ключи, дублируемые в тексте и data-атрибутах.
const I18N_RECOGNIZE_BTN = 'history.recognize_btn';
const I18N_MIC_PAUSE = 'mic.pause';
const I18N_MIC_RESUME = 'mic.resume';

// Форматирование даты/длительности и единицы времени.
const DATE_PART_2DIGIT = '2-digit';
const MS_PER_SECOND = 1000;
const SECONDS_PER_MINUTE = 60;

// Максимум int16 для нормировки PCM в диапазон [-1, 1].
const INT16_MAX = 32768.0;

interface HistoryEntry {
  recording: { id: number; timestamp: number; duration_secs: number };
  transcriptions: Array<{ model_name: string; text: string; transcriber_type: string }>;
  audio_exists: boolean;
}

/** Доступность движков/моделей для выбора в истории (из get_compiled_engines + get_models). */
export interface HistoryModelAvailability {
  compiled: string[];
  models: Array<{ transcriber_type: string; installed?: boolean }>;
}

interface RenderOptions {
  entries: HistoryEntry[];
  total: number;
  historyList: HTMLElement;
  historyEmpty: HTMLElement;
  histPagination: HTMLElement;
  histPrev: HTMLButtonElement;
  histNext: HTMLButtonElement;
  histPageInfo: HTMLElement;
  perPage: number;
  currentPage: number;
  onReload: () => Promise<void>;
  /** Если передан — недоступные/нескачанные модели помечаются disabled с подписью. */
  modelAvailability?: HistoryModelAvailability;
}

function fmtDate(ts: number): string {
  const d = new Date(ts * MS_PER_SECOND);
  const locale = i18n.getLanguage() === 'en' ? 'en-US' : 'ru-RU';
  return d.toLocaleString(locale, {
    day: DATE_PART_2DIGIT, month: DATE_PART_2DIGIT, year: 'numeric',
    hour: DATE_PART_2DIGIT, minute: DATE_PART_2DIGIT,
  });
}

function fmtDuration(secs: number): string {
  const m = Math.floor(secs / SECONDS_PER_MINUTE);
  const s = secs % SECONDS_PER_MINUTE;
  if (i18n.getLanguage() === 'en') {
    return m > 0 ? `${m}m ${s}s` : `${s}s`;
  }
  return m > 0 ? `${m}м ${s}с` : `${s}с`;
}

// Доступные типы моделей для кнопки "Распознать"
const MODEL_TYPES = [
  { type: 'vosk', label: 'Vosk' },
  { type: 'whisper', label: 'Whisper' },
  { type: 'gigaam-rnnt', label: 'GigaAM RNN-T' },
  { type: 'gigaam', label: 'GigaAM CTC' },
  { type: 'gigaam-v4-rnnt', label: 'GigaAM v4 RNN-T' },
  { type: 'gigaam-v4-ctc', label: 'GigaAM v4 CTC' },
  { type: 'qwen3asr', label: 'Qwen3-ASR' },
];

// Одна опция dropdown'а «выбор модели» для записи
interface ModelOption {
  label: string;
  text: string | null;
  type: string;
  hasText: boolean;
  isOriginal?: boolean;
  disabled?: boolean;
  disabledLabel?: string;
}

/** Причина недоступности модели для повторного распознавания: движок не собран,
 *  модель не скачана или всё доступно. Без availability возвращает null. */
function modelUnavailableLabel(
  type: string,
  availability?: HistoryModelAvailability,
): string | null {
  if (!availability) return null;
  if (!availability.compiled.includes(type)) {
    return i18n.t('settings.engine_unavailable');
  }
  const installed = availability.models.some(
    m => m.transcriber_type === type && m.installed === true,
  );
  return installed ? null : i18n.t('settings.model_not_installed');
}

// Собираем модели: существующие транскрибации + по одной "нераспознано" для
// каждого типа, которого ещё нет. Оригинал — самая ранняя (последняя в DESC-массиве).
function buildModelOptions(
  trans: HistoryEntry['transcriptions'],
  availability?: HistoryModelAvailability,
): ModelOption[] {
  const firstTrans = trans.length > 0 ? trans[trans.length - 1] : null;
  const originalModel = firstTrans ? firstTrans.model_name : null;
  const modelOptions: ModelOption[] = [];
  const seenTypes = new Set<string>();
  for (const t of trans) {
    modelOptions.push({
      label: t.model_name,
      text: t.text,
      type: t.transcriber_type,
      hasText: true,
      isOriginal: t.model_name === originalModel,
    });
    seenTypes.add(t.transcriber_type);
  }
  for (const m of MODEL_TYPES) {
    if (!seenTypes.has(m.type)) {
      const reason = modelUnavailableLabel(m.type, availability);
      modelOptions.push({
        label: m.label + ' ' + i18n.t('history.not_recognized'),
        text: null,
        type: m.type,
        hasText: false,
        disabled: !!reason,
        disabledLabel: reason ?? undefined,
      });
    }
  }
  return modelOptions;
}

// Обработчик кнопки "Распознать" — запускает retranscribe, при ошибке откатывает подпись.
async function doRetranscribe(e: Event, onReload: () => Promise<void>): Promise<void> {
  const btn = e.target as HTMLButtonElement;
  const rid = parseInt(btn.dataset.rid || '0');
  const ttype = btn.dataset.type || '';
  btn.textContent = i18n.t('history.recognizing');
  btn.dataset.i18n = 'history.recognizing';
  btn.disabled = true;
  try {
    await invoke('retranscribe', { recordingId: rid, transcriberType: ttype });
    await onReload();
  } catch (err) {
    showToast(i18n.t('toast.error') + ': ' + errorMessage(err), 'error', 5000);
    btn.textContent = i18n.t(I18N_RECOGNIZE_BTN);
    btn.dataset.i18n = I18N_RECOGNIZE_BTN;
    btn.disabled = false;
  }
}

// Заполняет contentDiv для выбранной модели: текст / кнопка «Распознать» / «аудио удалено».
// Единая точка — используется и на первом рендере, и при переключении модели в dropdown'е.
function fillContent(
  contentDiv: HTMLElement,
  opt: ModelOption | undefined,
  entry: HistoryEntry,
  onRetranscribe: (e: Event) => void,
): void {
  const r = entry.recording;
  contentDiv.innerHTML = '';
  contentDiv.className = '';
  if (opt && opt.hasText) {
    contentDiv.className = 'hist-text';
    contentDiv.textContent = opt.text;
  } else if (entry.audio_exists) {
    contentDiv.innerHTML = `<button class="hist-retranscribe-btn" data-rid="${r.id}" data-type="${opt ? opt.type : 'whisper'}" data-i18n="${I18N_RECOGNIZE_BTN}">${i18n.t(I18N_RECOGNIZE_BTN)}</button>`;
    contentDiv.querySelector('.hist-retranscribe-btn')?.addEventListener(EVENT_CLICK, onRetranscribe);
  } else {
    contentDiv.innerHTML = `<span style="color:#565f89;font-size:0.8rem;font-style:italic;" data-i18n="history.audio_deleted">${i18n.t('history.audio_deleted')}</span>`;
  }
}

// Первая строка карточки: дата, длительность + кнопки действий (play/copy/delete).
function buildMetaRow(entry: HistoryEntry): { metaDiv: HTMLElement; actionsDiv: HTMLElement } {
  const r = entry.recording;
  const metaDiv = document.createElement(TAG_DIV);
  metaDiv.className = 'hist-meta';
  metaDiv.innerHTML = `
      <span>${fmtDate(r.timestamp)}</span>
      <span>${fmtDuration(r.duration_secs)}</span>
    `;
  const actionsDiv = document.createElement(TAG_DIV);
  actionsDiv.className = 'hist-actions';
  actionsDiv.innerHTML = `
      ${entry.audio_exists ? `<button class="hist-btn play" data-i18n-title="history.play" title="${i18n.t('history.play')}" data-rid="${r.id}">
        <svg viewBox="0 0 24 24"><polygon points="5,3 19,12 5,21"/></svg>
      </button>` : ''}
      <button class="hist-btn copy" data-i18n-title="history.copy" title="${i18n.t('history.copy')}">
        <svg viewBox="0 0 24 24"><path d="M16 1H4c-1.1 0-2 .9-2 2v14h2V3h12V1zm3 4H8c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h11c1.1 0 2-.9 2-2V7c0-1.1-.9-2-2-2zm0 16H8V7h11v14z"/></svg>
      </button>
      <button class="hist-btn delete" data-i18n-title="history.delete" title="${i18n.t('history.delete')}">
        <svg viewBox="0 0 24 24"><path d="M6 19c0 1.1.9 2 2 2h8c1.1 0 2-.9 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z"/></svg>
      </button>
    `;
  metaDiv.appendChild(actionsDiv);
  return { metaDiv, actionsDiv };
}

// Вторая строка карточки: кастомный dropdown с моделями.
function buildModelSelect(
  modelOptions: ModelOption[],
  defaultModel: string,
  originalModel: string | null,
): HTMLElement {
  const selectWrap = document.createElement(TAG_DIV);
  selectWrap.className = 'custom-select';
  selectWrap.dataset.value = defaultModel;
  selectWrap.style.margin = '0.4rem 0';
  selectWrap.innerHTML = `
      <div class="custom-select-trigger${defaultModel === originalModel ? ' original' : ''}">${defaultModel}${defaultModel === originalModel ? ' ★' : ''}</div>
      <div class="custom-select-options">
        ${modelOptions.map(m =>
          `<div class="custom-select-option${m.label === defaultModel ? ' selected' : ''}${m.disabled ? ' option--disabled' : ''}" data-value="${m.label}" data-type="${m.type}" data-has-text="${m.hasText}"${m.disabled && m.disabledLabel ? ` data-disabled-label="(${m.disabledLabel})"` : ''}>${m.label}${m.isOriginal ? ' ★' : ''}</div>`,
        ).join('')}
      </div>
    `;
  return selectWrap;
}

// Сборка одной карточки записи + привязка всех обработчиков (dropdown/copy/delete/play).
function renderEntryCard(
  entry: HistoryEntry,
  onReload: () => Promise<void>,
  availability?: HistoryModelAvailability,
): HTMLElement {
  const r = entry.recording;
  const trans = entry.transcriptions;
  // Самая ранняя транскрибация — последняя в массиве (DESC порядок)
  const firstTrans = trans.length > 0 ? trans[trans.length - 1] : null;
  const originalModel = firstTrans ? firstTrans.model_name : null;
  const modelOptions = buildModelOptions(trans, availability);
  const defaultOption = firstTrans
    ? modelOptions.find(m => m.label === firstTrans.model_name)
    : modelOptions.find(m => !m.disabled);
  const defaultModel = firstTrans
    ? firstTrans.model_name
    : (defaultOption ? defaultOption.label : MODEL_TYPES[0].label);

  const div = document.createElement(TAG_DIV);
  div.className = 'hist-entry';

  const { metaDiv, actionsDiv } = buildMetaRow(entry);
  div.appendChild(metaDiv);

  const selectWrap = buildModelSelect(modelOptions, defaultModel, originalModel);
  div.appendChild(selectWrap);

  // Третья строка: текст или кнопка "Распознать"
  const contentDiv = document.createElement('div');
  const onRetranscribe = (e: Event): void => { void doRetranscribe(e, onReload); };
  fillContent(contentDiv, modelOptions.find(m => m.label === defaultModel), entry, onRetranscribe);
  div.appendChild(contentDiv);

  // Переключение модели
  selectWrap.addEventListener('change', () => {
    const selectedLabel = selectWrap.dataset.value || '';
    const opt = modelOptions.find(m => m.label === selectedLabel);
    const trigger = selectWrap.querySelector('.custom-select-trigger') as HTMLElement;
    trigger.classList.toggle('original', !!(opt && opt.isOriginal));
    trigger.textContent = selectedLabel + (opt && opt.isOriginal ? ' ★' : '');
    fillContent(contentDiv, opt, entry, onRetranscribe);
  });

  // Копировать
  actionsDiv.querySelector('.hist-btn.copy')?.addEventListener(EVENT_CLICK, async () => {
    const textEl = div.querySelector('.hist-text');
    if (textEl) await navigator.clipboard.writeText(textEl.textContent || '');
  });

  // Удалить
  actionsDiv.querySelector('.hist-btn.delete')?.addEventListener(EVENT_CLICK, async () => {
    await invoke('delete_history_entry', { recordingId: r.id });
    await onReload();
  });

  // Воспроизвести запись
  const playBtn = actionsDiv.querySelector<HTMLButtonElement>('.hist-btn.play');
  if (playBtn) {
    playBtn.addEventListener(EVENT_CLICK, () => playAudio(parseInt(playBtn.dataset.rid || '0'), playBtn));
  }

  return div;
}

// Пагинация: показать/скрыть блок + обновить состояние кнопок и подпись.
function renderPagination(opts: RenderOptions): void {
  const { total, perPage, currentPage, histPagination, histPrev, histNext, histPageInfo } = opts;
  const totalPages = Math.ceil(total / perPage);
  if (totalPages > 1) {
    histPagination.classList.add(CLASS_VISIBLE);
    histPrev.disabled = currentPage === 0;
    histNext.disabled = currentPage >= totalPages - 1;
    histPageInfo.textContent = i18n.t('history.page', { current: currentPage + 1, total: totalPages });
  } else {
    histPagination.classList.remove(CLASS_VISIBLE);
  }
}

/**
 * Рисует список записей истории: очищает контейнер, показывает empty-state
 * или карточки, инициализирует custom-select'ы одним проходом (O(N), не O(N²))
 * и обновляет пагинацию.
 */
export function renderHistoryEntries(opts: RenderOptions): void {
  const { entries, historyList, historyEmpty, histPagination, onReload, modelAvailability } = opts;
  historyList.innerHTML = '';
  if (entries.length === 0) {
    historyEmpty.style.display = 'block';
    histPagination.classList.remove(CLASS_VISIBLE);
    return;
  }
  historyEmpty.style.display = 'none';

  for (const entry of entries) {
    historyList.appendChild(renderEntryCard(entry, onReload, modelAvailability));
  }

  // Инициализация всех кастомных select'ов — один проход после добавления всех
  // записей. Раньше initCustomSelects() звался внутри цикла на каждую запись:
  // функция сканирует ВСЕ .custom-select на странице → O(N²) при N записях.
  // Идемпотентность делала это безопасным, но не быстрым. Один вызов → O(N).
  initCustomSelects();

  renderPagination(opts);
}

// === Воспроизведение аудио через Web Audio API ===
const SVG_PLAY = '<svg viewBox="0 0 24 24"><polygon points="5,3 19,12 5,21"/></svg>';
const SVG_STOP = '<svg viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="2"/></svg>';
const SVG_PAUSE = '<svg viewBox="0 0 24 24"><rect x="5" y="4" width="4" height="16"/><rect x="15" y="4" width="4" height="16"/></svg>';
const SVG_RESUME = '<svg viewBox="0 0 24 24"><polygon points="5,3 19,12 5,21"/></svg>';

interface PlayerState {
  source: AudioBufferSourceNode;
  ctx: AudioContext;
  playBtn: HTMLButtonElement;
  pauseBtn: HTMLButtonElement | null;
  paused: boolean;
}

let currentPlayer: PlayerState | null = null;

/**
 * Останавливает текущее воспроизведение аудио (Web Audio): закрывает
 * AudioContext, возвращает иконку play и убирает кнопку паузы.
 */
export function stopCurrentPlayer(): void {
  if (!currentPlayer) return;
  try { currentPlayer.source.stop(); } catch { /* already stopped */ }
  void currentPlayer.ctx.close();
  currentPlayer.playBtn.innerHTML = SVG_PLAY;
  currentPlayer.playBtn.classList.remove(CLASS_PLAYING);
  if (currentPlayer.pauseBtn) currentPlayer.pauseBtn.remove();
  currentPlayer = null;
}

async function playAudio(recordingId: number, playBtn: HTMLButtonElement): Promise<void> {
  // Если уже играет эту запись — стоп
  if (currentPlayer && currentPlayer.playBtn === playBtn) {
    stopCurrentPlayer();
    return;
  }
  // Остановить предыдущее
  stopCurrentPlayer();

  playBtn.innerHTML = SVG_STOP;
  playBtn.classList.add(CLASS_PLAYING);

  try {
    const result = await invoke<{ data: string; sample_rate: number }>('get_audio_data', { recordingId });
    const raw = atob(result.data);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);

    const view = new DataView(bytes.buffer);
    const numSamples = bytes.length / 2;
    const audioCtx = new AudioContext({ sampleRate: result.sample_rate });
    const buffer = audioCtx.createBuffer(1, numSamples, result.sample_rate);
    const channel = buffer.getChannelData(0);
    for (let i = 0; i < numSamples; i++) {
      channel[i] = view.getInt16(i * 2, true) / INT16_MAX;
    }

    const source = audioCtx.createBufferSource();
    source.buffer = buffer;
    source.connect(audioCtx.destination);

    // Кнопка паузы — вставляем перед play/stop
    const pauseBtn = document.createElement('button');
    pauseBtn.className = 'hist-btn play';
    pauseBtn.title = i18n.t(I18N_MIC_PAUSE);
    pauseBtn.dataset.i18nTitle = I18N_MIC_PAUSE;
    pauseBtn.innerHTML = SVG_PAUSE;
    playBtn.parentNode?.insertBefore(pauseBtn, playBtn);

    let paused = false;
    pauseBtn.addEventListener(EVENT_CLICK, () => {
      if (!currentPlayer) return;
      if (paused) {
        void audioCtx.resume();
        pauseBtn.innerHTML = SVG_PAUSE;
        pauseBtn.title = i18n.t(I18N_MIC_PAUSE);
        pauseBtn.dataset.i18nTitle = I18N_MIC_PAUSE;
        paused = false;
      } else {
        void audioCtx.suspend();
        pauseBtn.innerHTML = SVG_RESUME;
        pauseBtn.title = i18n.t(I18N_MIC_RESUME);
        pauseBtn.dataset.i18nTitle = I18N_MIC_RESUME;
        paused = true;
      }
    });

    currentPlayer = { source, ctx: audioCtx, playBtn, pauseBtn, paused };

    source.onended = (): void => {
      if (currentPlayer && currentPlayer.source === source) {
        stopCurrentPlayer();
      }
    };
    source.start();
  } catch (e) {
    playBtn.innerHTML = SVG_PLAY;
    playBtn.classList.remove(CLASS_PLAYING);
    console.error('Ошибка воспроизведения:', e);
  }
}
