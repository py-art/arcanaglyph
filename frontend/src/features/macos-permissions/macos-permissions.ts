// features/macos-permissions/macos-permissions.ts
//
// Статусы разрешений macOS (Accessibility для вставки текста, Input Monitoring
// для глобального хоткея). Показываем:
//   - компактный баннер на главном экране, только пока хотя бы одно разрешение
//     не выдано (минимализм главного экрана);
//   - блок в настройках на macOS с отдельными статусами и кнопками открытия
//     нужной панели Privacy & Security + «Проверить снова».
//
// На не-macOS команда `get_macos_permissions` возвращает null — всё скрыто.

import { invoke } from '../../shared/lib/tauri';
import { i18n } from '../../shared/lib/i18n';
import { showToast } from '../../shared/ui/toast';

const TOAST_MS_ERROR = 5000;

interface MacosPermissions {
  accessibility: boolean;
  input_monitoring: boolean;
}

type PermissionKind = 'accessibility' | 'input_monitoring' | 'microphone';

let lastPermissions: MacosPermissions | null = null;

function missingPermissionLabels(p: MacosPermissions): string[] {
  const missing: string[] = [];
  if (!p.accessibility) missing.push(i18n.t('settings.macos_perm_accessibility'));
  if (!p.input_monitoring) missing.push(i18n.t('settings.macos_perm_input_monitoring'));
  return missing;
}

async function fetchPermissions(): Promise<MacosPermissions | null> {
  try {
    return await invoke<MacosPermissions | null>('get_macos_permissions');
  } catch (err) {
    // Старая сборка/не-macOS: команды может не быть — просто не показываем блок.
    console.warn('get_macos_permissions failed:', err);
    return null;
  }
}

async function openPermissionSettings(kind: PermissionKind): Promise<void> {
  try {
    await invoke('open_macos_permission_settings', { kind });
  } catch (err) {
    showToast(`${i18n.t('toast.error')}: ${err}`, 'error', TOAST_MS_ERROR);
  }
}

function setStatusText(el: HTMLElement | null, granted: boolean): void {
  if (!el) return;
  el.textContent = granted
    ? i18n.t('settings.macos_perm_granted')
    : i18n.t('settings.macos_perm_denied');
  el.classList.toggle('macos-perm-status--ok', granted);
  el.classList.toggle('macos-perm-status--bad', !granted);
}

function renderPermissions(p: MacosPermissions | null): void {
  lastPermissions = p;
  const banner = document.getElementById('macos-perm-banner');
  const bannerText = document.getElementById('macos-perm-banner-text');
  const settingsBlock = document.getElementById('s-macos-permissions');

  if (!p) {
    if (banner) banner.hidden = true;
    if (settingsBlock) settingsBlock.hidden = true;
    return;
  }

  const missing = missingPermissionLabels(p);
  if (banner) banner.hidden = missing.length === 0;
  if (bannerText) {
    bannerText.textContent = i18n.t('settings.macos_perm_banner', { list: missing.join(', ') });
  }

  if (settingsBlock) settingsBlock.hidden = false;
  setStatusText(document.getElementById('macos-perm-acc-status'), p.accessibility);
  setStatusText(document.getElementById('macos-perm-im-status'), p.input_monitoring);
}

async function refreshPermissions(): Promise<void> {
  renderPermissions(await fetchPermissions());
}

function bindButton(id: string, handler: () => void): void {
  document.getElementById(id)?.addEventListener('click', handler);
}

/** Инициализирует баннер разрешений на главном экране и блок в настройках. */
export function mountMacosPermissions(): void {
  const banner = document.getElementById('macos-perm-banner');
  const settingsBlock = document.getElementById('s-macos-permissions');
  if (!banner && !settingsBlock) return;

  bindButton('macos-perm-banner-recheck', () => { void refreshPermissions(); });
  bindButton('macos-perm-banner-open', () => {
    const kind: PermissionKind = lastPermissions && !lastPermissions.accessibility
      ? 'accessibility'
      : 'input_monitoring';
    void openPermissionSettings(kind);
  });
  bindButton('macos-perm-settings-recheck', () => { void refreshPermissions(); });
  bindButton('macos-perm-open-acc', () => { void openPermissionSettings('accessibility'); });
  bindButton('macos-perm-open-im', () => { void openPermissionSettings('input_monitoring'); });
  bindButton('macos-perm-open-mic', () => { void openPermissionSettings('microphone'); });

  // Возврат из System Settings — обновляем статусы без перезапуска приложения.
  window.addEventListener('focus', () => { void refreshPermissions(); });
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) void refreshPermissions();
  });

  void refreshPermissions();
}
