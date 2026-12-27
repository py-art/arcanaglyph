// features/hotkey-config/hotkey-config.ts
//
// Композер горячих клавиш: модификаторы кнопками + рекордер основной
// клавиши. Super на Wayland не доходит до WebView, поэтому модификаторы
// — кнопки, не keydown. Используется для двух полей: hk-trigger
// (запись/стоп) и hk-pause (пауза).

import { isMacPlatform } from '../../shared/lib/platform';

// Селектор и классы композера, повторяющиеся в обработчиках.
const SEL_KEY_INPUT = '.hotkey-key-input';
const CLASS_ACTIVE = 'active';
const CLASS_RECORDING = 'recording';

// DOM-события.
const EVENT_CLICK = 'click';
const EVENT_KEYDOWN = 'keydown';

// Mac-обозначения модификаторов для отображения в превью и на кнопках.
const MAC_MOD_LABELS: Record<string, string> = {
  Super: '⌘', Control: '⌃', Alt: '⌥', Shift: '⇧',
};

/** Форматирует строку хоткея для показа: на macOS заменяет имена модификаторов
 *  на символы ⌘⌃⌥⇧ и убирает `+`; на остальных ОС возвращает строку как есть. */
export function formatHotkeyDisplay(value: string, mac: boolean): string {
  if (!value) return '';
  if (!mac) return value;
  return value
    .split('+')
    .map(part => MAC_MOD_LABELS[part] ?? part)
    .join('');
}

// Маппинг JS event.code → Tauri-формат
function mapKeyCode(event: KeyboardEvent): string {
  const code = event.code;
  if (code.startsWith('Key')) return code.slice(3);
  if (code.startsWith('Digit')) return code.slice(5);
  if (/^F\d+$/.test(code)) return code;
  const map: Record<string, string> = {
    Space: 'Space', Enter: 'Return', Tab: 'Tab',
    Backspace: 'Backspace', Delete: 'Delete', Insert: 'Insert',
    ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right',
    Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
    Minus: '-', Equal: '=', BracketLeft: '[', BracketRight: ']',
    Semicolon: ';', Quote: "'", Backquote: '`', Backslash: '\\',
    Comma: ',', Period: '.', Slash: '/',
  };
  return map[code] || event.key;
}

function composeHotkey(composer: HTMLElement): string {
  const mods: string[] = [];
  composer.querySelectorAll<HTMLElement>('.hotkey-mod.active').forEach(btn => {
    if (btn.dataset.mod) mods.push(btn.dataset.mod);
  });
  const keyInput = composer.querySelector<HTMLInputElement>(SEL_KEY_INPUT);
  const key = keyInput?.dataset.key || '';
  if (!key) return '';
  return [...mods, key].join('+');
}

function updateHotkeyPreview(composer: HTMLElement): void {
  const combo = composeHotkey(composer);
  const preview = composer.querySelector<HTMLElement>('.hotkey-preview');
  if (!preview) return;
  preview.dataset.value = combo;
  preview.textContent = formatHotkeyDisplay(combo, isMacPlatform());
}

/** Собирает комбинацию из композера по id: активные модификаторы + клавиша в формате Tauri (`Super+Shift+G`). Пустая строка, если элемента нет или клавиша не выбрана. */
export function getHotkeyValue(id: string): string {
  const composer = document.getElementById(id);
  return composer ? composeHotkey(composer) : '';
}

/** Программно выставляет комбинацию в композер: сбрасывает прежнее состояние и разбирает строку вида `Super+Shift+G`. Пустая строка очищает поле. */
export function setHotkeyValue(id: string, value: string): void {
  const composer = document.getElementById(id);
  if (!composer) return;
  // Сбрасываем всё
  composer.querySelectorAll<HTMLElement>('.hotkey-mod').forEach(btn => btn.classList.remove(CLASS_ACTIVE));
  const keyInput = composer.querySelector<HTMLInputElement>(SEL_KEY_INPUT);
  if (!keyInput) return;
  keyInput.value = '';
  keyInput.dataset.key = '';

  if (!value) {
    updateHotkeyPreview(composer);
    return;
  }

  // Парсим "Super+Shift+G" → mods + key
  const parts = value.split('+');
  const modNames = ['Super', 'Control', 'Alt', 'Shift'];
  for (const part of parts) {
    if (modNames.includes(part)) {
      const btn = composer.querySelector<HTMLElement>(`.hotkey-mod[data-mod="${part}"]`);
      if (btn) btn.classList.add(CLASS_ACTIVE);
    } else {
      keyInput.value = part;
      keyInput.dataset.key = part;
    }
  }
  updateHotkeyPreview(composer);
}

/**
 * Инициализация одного композера. onChange зовётся когда юзер меняет
 * комбинацию (toggle модификатора, recording новой клавиши, clear).
 */
export function initHotkeyComposer(composerId: string, onChange?: () => void): void {
  const composer = document.getElementById(composerId);
  if (!composer) return;

  // На macOS показываем привычные символы модификаторов ⌘⌃⌥⇧ (data-mod остаётся
  // строковым форматом Tauri, его читает composeHotkey).
  const mac = isMacPlatform();
  if (mac) {
    composer.querySelectorAll<HTMLElement>('.hotkey-mod').forEach(btn => {
      const symbol = MAC_MOD_LABELS[btn.dataset.mod || ''];
      if (!symbol || btn.dataset.macLabelSet === '1') return;
      btn.title = btn.textContent || '';
      btn.textContent = symbol;
      btn.dataset.macLabelSet = '1';
    });
  }

  // Toggle модификаторов
  composer.querySelectorAll<HTMLElement>('.hotkey-mod').forEach(btn => {
    btn.addEventListener(EVENT_CLICK, () => {
      btn.classList.toggle(CLASS_ACTIVE);
      updateHotkeyPreview(composer);
      onChange?.();
    });
  });

  // Рекордер основной клавиши
  const keyInput = composer.querySelector<HTMLInputElement>(SEL_KEY_INPUT);
  const recordBtn = composer.querySelector<HTMLElement>('.hotkey-record-btn');
  const clearBtn = composer.querySelector<HTMLElement>('.hotkey-clear-btn');
  if (!keyInput || !recordBtn || !clearBtn) return;

  recordBtn.addEventListener(EVENT_CLICK, () => {
    keyInput.classList.add(CLASS_RECORDING);
    keyInput.value = 'Нажмите клавишу...';
    keyInput.focus();

    const handler = (e: KeyboardEvent): void => {
      e.preventDefault();
      e.stopPropagation();

      // Пропускаем модификаторы — они управляются кнопками
      if (['Control', 'Alt', 'Shift', 'Meta', 'Super', 'OS'].includes(e.key)) return;

      // Escape — отмена
      if (e.key === 'Escape') {
        keyInput.classList.remove(CLASS_RECORDING);
        keyInput.value = keyInput.dataset.key || '';
        document.removeEventListener(EVENT_KEYDOWN, handler, true);
        return;
      }

      const mapped = mapKeyCode(e);
      keyInput.dataset.key = mapped;
      keyInput.value = mapped;
      keyInput.classList.remove(CLASS_RECORDING);
      document.removeEventListener(EVENT_KEYDOWN, handler, true);
      updateHotkeyPreview(composer);
      onChange?.();
    };

    document.addEventListener(EVENT_KEYDOWN, handler, true);
  });

  // Очистка
  clearBtn.addEventListener(EVENT_CLICK, () => {
    setHotkeyValue(composerId, '');
    onChange?.();
  });
}
