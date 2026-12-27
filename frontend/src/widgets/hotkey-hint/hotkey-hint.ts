// widgets/hotkey-hint/hotkey-hint.ts
//
// Однократная подсказка на macOS при первом запуске: показывает текущую
// горячую клавишу в mac-обозначении (⌃`, ⌥Space, …) и даёт сразу перейти
// в Настройки → Клавиши, чтобы поменять её под свою раскладку.

import { invoke } from '../../shared/lib/tauri';
import { i18n } from '../../shared/lib/i18n';
import { isMacPlatform } from '../../shared/lib/platform';
import { formatHotkeyDisplay } from '../../features/hotkey-config/hotkey-config';

const STORAGE_KEY = 'macHotkeyHintSeenV1';

function dismiss(banner: HTMLElement): void {
  banner.hidden = true;
  localStorage.setItem(STORAGE_KEY, '1');
}

function openHotkeysSettings(): void {
  document.getElementById('menu-settings')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  document.querySelector<HTMLElement>('.settings-tab[data-tab="hotkeys"]')?.click();
}

/** Показывает подсказку о хоткее один раз на macOS, если она ещё не показывалась. */
export async function mountHotkeyHint(): Promise<void> {
  if (!isMacPlatform()) return;
  if (localStorage.getItem(STORAGE_KEY) === '1') return;

  const banner = document.getElementById('hotkey-hint');
  const textEl = document.getElementById('hotkey-hint-text');
  const changeBtn = document.getElementById('hotkey-hint-change');
  const okBtn = document.getElementById('hotkey-hint-ok');
  if (!banner || !textEl || !changeBtn || !okBtn) return;

  let hotkey = '';
  try {
    const cfg = await invoke<{ hotkey?: string }>('load_config');
    hotkey = cfg?.hotkey || '';
  } catch (err) {
    console.warn('hotkey hint: load_config failed:', err);
    return;
  }
  if (!hotkey) return;

  textEl.textContent = i18n.t('hotkey.hint', {
    hotkey: formatHotkeyDisplay(hotkey, true),
  });
  banner.hidden = false;

  changeBtn.addEventListener('click', () => {
    dismiss(banner);
    openHotkeysSettings();
  });
  okBtn.addEventListener('click', () => dismiss(banner));
}
