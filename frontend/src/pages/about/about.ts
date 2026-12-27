// frontend/src/pages/about/about.ts
//
// Страница «О приложении»: показывает версию из бинарника через
// `get_app_version`. Обновления проверяются в фоне; UI обновления
// (нижний баннер) появляется только когда обновление реально есть —
// постоянной кнопки ручной проверки здесь нет.

import { invoke } from '../../shared/lib/tauri';

/**
 * Заполняет страницу «О приложении»: подставляет версию из бинарника.
 */
export async function mountAboutPage(): Promise<void> {
  // Версия — заменяем плейсхолдер «—» на реальную из бинарника.
  try {
    const v = await invoke<string>('get_app_version');
    const versionEl = document.getElementById('about-version');
    if (versionEl) versionEl.textContent = `v${v}`;
  } catch (err) {
    // оставим '—', но сбой invoke должен быть виден в консоли
    console.warn('get_app_version failed:', err);
  }
}
