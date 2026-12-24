// shared/ui/toast.ts
//
// Глобальный toast: короткое всплывающее сообщение внизу экрана.
// CSS живёт в index.html (`.toast` + `.toast--success/error/warning`).

/** Визуальный вариант toast'а: задаёт цвет и иконку (`.toast--success/error/warning`). */
export type ToastType = 'success' | 'error' | 'warning';

// Длительность показа по умолчанию (мс).
const DEFAULT_TOAST_MS = 2000;

let toastTimer: ReturnType<typeof setTimeout> | null = null;

/**
 * Показывает toast на `ms` миллисекунд, сбрасывая таймер предыдущего;
 * без элемента `#toast` в DOM — no-op.
 */
export function showToast(
  msg: string,
  type: ToastType = 'success',
  ms = DEFAULT_TOAST_MS,
): void {
  const toastEl = document.getElementById('toast');
  if (!toastEl) return;
  toastEl.textContent = msg;
  toastEl.className = `toast toast--${type} visible`;
  if (toastTimer) clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toastEl.classList.remove('visible'), ms);
}
