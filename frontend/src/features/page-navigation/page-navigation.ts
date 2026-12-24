// features/page-navigation/page-navigation.ts
//
// Простой router для single-page app: переключение между main /
// menu / settings / history / about секциями. Использует .visible
// на корневых элементах и data-active на menuBtn.
//
// Pub/sub: feature-модули могут подписаться на смену страницы
// через `subscribePage(listener)` — это позволяет history-странице
// перезагружать список при показе, settings — закрывать save-notice
// при уходе и т. п. Ранее main.ts делал `showPage = function(...)`
// reassignment чтобы добавить логику для history; ESM import-binding
// immutable, поэтому переехали на event-based extension.

import { closeAllCustomSelects } from '../../shared/ui/custom-select';

/** Идентификаторы страниц SPA, между которыми переключает router. */
export type PageName = 'main' | 'menu' | 'settings' | 'history' | 'about';

// Значения PageName, повторяемые в навигационных ветках.
const PAGE_MAIN = 'main';
const PAGE_MENU = 'menu';

// CSS-класс показа страницы.
const CLASS_VISIBLE = 'visible';

interface NavRefs {
  menuBtn: HTMLElement;
  menuPage: HTMLElement;
  settingsPage: HTMLElement;
  historyPage: HTMLElement | null;
  aboutPage: HTMLElement | null;
  contentEl: HTMLElement;
}

let refs: NavRefs | null = null;
let currentPage: PageName = PAGE_MAIN;
const pageListeners = new Set<(page: PageName) => void>();

/**
 * Находит корневые DOM-элементы страниц и вешает обработчик кнопки «Назад»
 * в titlebar (трёхуровневая навигация: main ↔ menu ↔ settings/history/about).
 * Если обязательных элементов нет — no-op.
 */
export function initPageNavigation(): void {
  const menuBtn = document.getElementById('menu-btn');
  const menuPage = document.getElementById('menu-page');
  const settingsPage = document.getElementById('settings-page');
  const historyPage = document.getElementById('history-page');
  const aboutPage = document.getElementById('about-page');
  const contentEl = document.querySelector('.content') as HTMLElement | null;
  if (!menuBtn || !menuPage || !settingsPage || !contentEl) return;
  refs = { menuBtn, menuPage, settingsPage, historyPage, aboutPage, contentEl };

  // Кнопка ↩ Назад в titlebar: трёхуровневая навигация.
  //   main                          → menu (открыть меню)
  //   menu                          → main (вернуться на главный)
  //   settings / history / about    → menu (на один уровень вверх)
  menuBtn.addEventListener('click', () => {
    if (currentPage === PAGE_MAIN) {
      showPage(PAGE_MENU);
    } else if (currentPage === PAGE_MENU) {
      showPage(PAGE_MAIN);
    } else {
      showPage(PAGE_MENU);
    }
  });
}

/**
 * Переключает видимость страниц (`.visible`), обновляет состояние кнопки
 * «Назад», закрывает открытые dropdown'ы и уведомляет подписчиков
 * (`subscribePage`). До `initPageNavigation` — no-op.
 */
export function showPage(page: PageName): void {
  if (!refs) return;
  refs.contentEl.style.display = page === PAGE_MAIN ? '' : 'none';
  refs.menuPage.classList.toggle(CLASS_VISIBLE, page === PAGE_MENU);
  refs.settingsPage.classList.toggle(CLASS_VISIBLE, page === 'settings');
  if (refs.historyPage) refs.historyPage.classList.toggle(CLASS_VISIBLE, page === 'history');
  if (refs.aboutPage) refs.aboutPage.classList.toggle(CLASS_VISIBLE, page === 'about');
  refs.menuBtn.classList.toggle('back', page !== PAGE_MAIN);
  // Закрываем все открытые dropdown'ы при смене страницы — иначе portal-менюшка
  // зависнет в body после перехода (legacy main.ts делал closeAllDropdowns()
  // прямо в showPage-reassignment).
  closeAllCustomSelects();
  currentPage = page;
  pageListeners.forEach(l => {
    // Ошибка одного listener'а не должна ломать навигацию, но должна быть
    // видна в консоли: без лога сбой подписчика теряется молча.
    try { l(page); } catch (err) { console.error(`page listener failed (page: ${page}):`, err); }
  });
}

/** Текущая показанная страница; навигационные тесты проверяют состояние только через него. */
export function getCurrentPage(): PageName {
  return currentPage;
}

/**
 * Подписка на смену страницы. Возвращает unsubscribe-функцию.
 * Listener вызывается ПОСЛЕ изменения DOM-видимости.
 */
export function subscribePage(listener: (page: PageName) => void): () => void {
  pageListeners.add(listener);
  return () => pageListeners.delete(listener);
}
