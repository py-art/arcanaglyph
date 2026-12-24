// features/history-export/history-export.ts
//
// Экспорт истории — dropdown с форматами (csv / json / md / txt). Раньше
// логика жила inline в main.ts; вынесена сюда чтобы history-page.ts не
// держал inline-DOM-биндинги. Backend сам пишет файл и возвращает путь
// (см. invoke('export_history')).

import { invoke } from '../../shared/lib/tauri';
import { i18n } from '../../shared/lib/i18n';
import { showToast } from '../../shared/ui/toast';

// Повторяющееся событие клика и класс показа dropdown'а.
const EVENT_CLICK = 'click';
const CLASS_VISIBLE = 'visible';

// Длительности toast-уведомлений (мс).
const TOAST_MS_SAVED = 5000;
const TOAST_MS_ERROR = 3000;

/**
 * Подключить dropdown «Экспорт» на history-странице. Идемпотентен —
 * безопасно звать один раз при mountHistoryPage.
 */
export function mountHistoryExport(): void {
  const exportMenu = document.getElementById('export-menu');
  const exportBtn = document.getElementById('h-export-btn');
  if (!exportMenu || !exportBtn) return;

  // Открыть/закрыть dropdown по клику на кнопку
  exportBtn.addEventListener(EVENT_CLICK, e => {
    e.stopPropagation();
    exportMenu.classList.toggle(CLASS_VISIBLE);
  });

  // Закрытие по клику вне dropdown'а
  document.addEventListener(EVENT_CLICK, () => exportMenu.classList.remove(CLASS_VISIBLE));
  exportMenu.addEventListener(EVENT_CLICK, e => e.stopPropagation());

  async function exportHistory(format: string): Promise<void> {
    exportMenu!.classList.remove(CLASS_VISIBLE);
    try {
      await invoke('export_history', { format });
      showToast(i18n.t('toast.file_saved'), 'success', TOAST_MS_SAVED);
    } catch (e) {
      showToast(`${i18n.t('toast.error')}: ${e}`, 'error', TOAST_MS_ERROR);
    }
  }

  document.querySelectorAll<HTMLElement>('.export-dropdown-item').forEach(item => {
    item.addEventListener(EVENT_CLICK, () => exportHistory(item.dataset.format || ''));
  });
}
