// pages/history/history-page.ts
//
// Страница «История»: список записей с пагинацией, фильтр периода,
// воспроизведение аудио (Web Audio API), переключение между вариантами
// транскрибации, retranscribe, удаление одной/всех записей, экспорт.

import { invoke } from '../../shared/lib/tauri';
import { i18n } from '../../shared/lib/i18n';
import { showToast } from '../../shared/ui/toast';
import { showConfirm } from '../../shared/ui/confirm';
import { initCustomSelects, setCustomSelectValue } from '../../shared/ui/custom-select';
import { showPage, subscribePage } from '../../features/page-navigation/page-navigation';
import { mountHistoryExport } from '../../features/history-export/history-export';
import { getCompiledEngines, getModels } from '../../entities/model/api';
import { renderHistoryEntries, stopCurrentPlayer, type HistoryModelAvailability } from './render';

const HIST_PER_PAGE = 10;

// Повторяющееся DOM-событие клика.
const EVENT_CLICK = 'click';

// Длительности toast-уведомлений (мс).
const TOAST_MS_SHORT = 1500;
const TOAST_MS_ERROR = 3000;

let histPage = 0;

// Навигация в меню → история/about + закрытие save-notice при уходе со страницы
// settings (раньше делалось в menuBtn-handler'е, теперь — через subscribePage).
function bindHistoryNavigation(loadHistory: () => Promise<void>): void {
  document.getElementById('menu-history')?.addEventListener(EVENT_CLICK, () => {
    showPage('history');
    histPage = 0;
    void loadHistory();
  });
  document.getElementById('menu-about')?.addEventListener(EVENT_CLICK, () => {
    showPage('about');
  });
  subscribePage(page => {
    const saveNotice = document.getElementById('save-notice');
    if (saveNotice && page !== 'settings') saveNotice.classList.remove('visible');
  });
}

// Фильтр периода: сброс на первую страницу + перечитывание + запоминание на backend.
function bindPeriodFilter(hPeriod: HTMLElement, loadHistory: () => Promise<void>): void {
  hPeriod.addEventListener('change', async () => {
    histPage = 0;
    await loadHistory();
    try {
      await invoke('set_history_filter', { secs: parseInt(hPeriod.dataset.value || '0') || 0 });
      showToast(i18n.t('toast.saved'), 'success', TOAST_MS_SHORT);
    } catch (e) {
      showToast(`${i18n.t('toast.save_error')}: ${e}`, 'error', TOAST_MS_ERROR);
    }
  });
}

// Восстановление языка интерфейса и периода фильтра истории из конфига.
async function restoreHistoryUiState(hPeriod: HTMLElement): Promise<void> {
  try {
    const cfg = await invoke<any>('load_config');
    if (cfg.language) {
      i18n.setLanguage(cfg.language);
    } else {
      i18n.applyI18n();
    }
    const savedSecs = cfg.history_filter_secs;
    if (savedSecs !== undefined && savedSecs !== null) {
      const opt = hPeriod.querySelector(`[data-value="${savedSecs}"]`);
      if (opt) setCustomSelectValue('h-period', String(savedSecs));
    }
  } catch {
    i18n.applyI18n();
  }
}

// Пагинация: prev/next со сбросом скролла страницы наверх.
function bindPagination(
  historyPageEl: HTMLElement,
  histPrev: HTMLButtonElement,
  histNext: HTMLButtonElement,
  loadHistory: () => Promise<void>,
): void {
  histPrev.addEventListener(EVENT_CLICK, () => {
    if (histPage > 0) {
      histPage--;
      void loadHistory();
      historyPageEl.scrollTop = 0;
    }
  });
  histNext.addEventListener(EVENT_CLICK, () => {
    histPage++;
    void loadHistory();
    historyPageEl.scrollTop = 0;
  });
}

// Кнопка «Очистить историю» с подтверждением.
function bindClearButton(loadHistory: () => Promise<void>): void {
  document.getElementById('h-clear-btn')?.addEventListener(EVENT_CLICK, async () => {
    if (await showConfirm(i18n.t('history.confirm_clear'))) {
      await invoke('clear_history');
      await loadHistory();
    }
  });
}

/**
 * Инициализирует страницу истории транскрибаций: пагинацию, фильтр периода,
 * очистку списка и первичную загрузку с рендером. Если обязательных
 * элементов нет — no-op.
 */
export function mountHistoryPage(): void {
  const historyPageEl = document.getElementById('history-page');
  const historyList = document.getElementById('history-list');
  const historyEmpty = document.getElementById('history-empty');
  const histPagination = document.getElementById('history-pagination');
  const histPrev = document.getElementById('h-prev') as HTMLButtonElement | null;
  const histNext = document.getElementById('h-next') as HTMLButtonElement | null;
  const histPageInfo = document.getElementById('h-page-info');
  const hPeriod = document.getElementById('h-period');
  if (!historyPageEl || !historyList || !historyEmpty || !histPagination
      || !histPrev || !histNext || !histPageInfo || !hPeriod) return;

  async function loadModelAvailability(): Promise<HistoryModelAvailability | undefined> {
    try {
      const [compiled, models] = await Promise.all([getCompiledEngines(), getModels()]);
      return { compiled, models };
    } catch (err) {
      // Старая сборка/сбой списка моделей — не блокируем историю: все опции активны.
      console.warn('history: model availability failed:', err);
      return undefined;
    }
  }

  async function loadHistory(): Promise<void> {
    const sinceSecs = parseInt((hPeriod as HTMLElement).dataset.value || '0');
    const [result, modelAvailability] = await Promise.all([
      invoke<{ entries: any[]; total: number }>('get_history', {
        sinceSecs,
        limit: HIST_PER_PAGE,
        offset: histPage * HIST_PER_PAGE,
      }),
      loadModelAvailability(),
    ]);
    renderHistoryEntries({
      entries: result.entries,
      total: result.total,
      historyList: historyList!,
      historyEmpty: historyEmpty!,
      histPagination: histPagination!,
      histPrev: histPrev!,
      histNext: histNext!,
      histPageInfo: histPageInfo!,
      perPage: HIST_PER_PAGE,
      currentPage: histPage,
      onReload: loadHistory,
      modelAvailability,
    });
  }

  bindHistoryNavigation(loadHistory);

  // Фильтр периода (кастомный select — инициализируем)
  initCustomSelects();
  bindPeriodFilter(hPeriod, loadHistory);

  void restoreHistoryUiState(hPeriod);

  bindPagination(historyPageEl, histPrev, histNext, loadHistory);
  bindClearButton(loadHistory);

  // Подвешиваем экспортный dropdown
  mountHistoryExport();

  // Останавливаем плеер при смене страницы (audio source мог продолжать играть).
  subscribePage(page => {
    if (page !== 'history') stopCurrentPlayer();
  });
}
