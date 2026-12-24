// widgets/portal-banner/portal-banner.ts
//
// Однократный баннер на Wayland-сессии без сохранённого XDG RemoteDesktop
// restore_token. Кнопка «Дать разрешение» вызывает `grant_portal_now` —
// popup появляется в expected момент (по клику пользователя), а не при
// первом Ctrl+Ё.

import { invoke } from '../../shared/lib/tauri';
import { showToast } from '../../shared/ui/toast';

const STORAGE_KEY = 'portalBannerDismissed';

// CSS-класс показа баннера.
const CLASS_VISIBLE = 'visible';

// Длительности toast-уведомлений (мс).
const TOAST_MS_SHORT = 3000;
const TOAST_MS_ERROR = 5000;

/**
 * Показывает однократный баннер на Wayland-сессии без сохранённого
 * restore_token и вешает кнопки «Дать разрешение»/закрыть. После выдачи
 * разрешения баннер больше не появляется.
 */
export async function mountPortalBanner(): Promise<void> {
  if (localStorage.getItem(STORAGE_KEY) === '1') return;

  let needed = false;
  try {
    needed = await invoke<boolean>('check_portal_grant_needed');
  } catch {
    return;
  }
  if (!needed) return;

  const banner = document.getElementById('portal-banner');
  const grantBtn = document.getElementById('portal-banner-grant');
  const closeBtn = document.getElementById('portal-banner-close');
  if (!banner || !grantBtn || !closeBtn) return;

  banner.classList.add(CLASS_VISIBLE);

  grantBtn.addEventListener('click', async () => {
    (grantBtn as HTMLButtonElement).disabled = true;
    grantBtn.textContent = 'Запрос...';
    try {
      await invoke('grant_portal_now');
      banner.classList.remove(CLASS_VISIBLE);
      localStorage.setItem(STORAGE_KEY, '1');
      showToast('Разрешение получено', 'success', TOAST_MS_SHORT);
    } catch (e) {
      (grantBtn as HTMLButtonElement).disabled = false;
      grantBtn.textContent = 'Повторить';
      showToast('Не удалось получить разрешение: ' + e, 'error', TOAST_MS_ERROR);
    }
  });

  closeBtn.addEventListener('click', () => {
    banner.classList.remove(CLASS_VISIBLE);
    localStorage.setItem(STORAGE_KEY, '1');
  });
}
