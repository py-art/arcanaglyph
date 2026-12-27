// features/settings/settings.ts
//
// Главный entry settings-страницы. Регистрирует обработчики на форму,
// подписывается на нужные tray-команды, инициализирует custom-selects /
// hotkey-композеры / model-cards. Идемпотентен — должен зваться один раз
// при загрузке приложения (из app/init.ts).
//
// mountSettings — тонкий оркестратор: guard + общие замыкания (checkChanges/
// reloadSettings) + последовательный вызов init-хелперов, каждый из которых
// вешает одну группу обработчиков. Тела групп — module-private функции ниже.

import { invoke, listen } from '../../shared/lib/tauri';
import { i18n } from '../../shared/lib/i18n';
import { showToast } from '../../shared/ui/toast';
import { showConfirm } from '../../shared/ui/confirm';
import {
  bindCustomSelect,
  closeAllCustomSelects,
  ensureGlobalCloseOnClick,
  initCustomSelects,
  setCustomSelectValue,
} from '../../shared/ui/custom-select';
import { showPage } from '../page-navigation/page-navigation';
import { initHotkeyComposer, setHotkeyValue } from '../hotkey-config/hotkey-config';
import { initModelCardsHandlers, renderModelCards } from '../model-management/model-cards';
import { updateModelBadge } from '../../widgets/model-badge/model-badge';
import { applyEngineAvailability, preloadChangedEngines, updatePreloadLocks } from './engine-availability';
import { refreshMicDevice } from './mic-device';
import { loadSettings, setWidgetPositionPicker } from './load-config';
import { getFormConfig, saveConfig } from './save-config';
import { settingsState } from './state';
import { isMacPlatform } from '../../shared/lib/platform';

// Движки с отдельными preload-тумблерами (порядок = порядок строк в UI).
const PRELOAD_ENGINES = [
  'vosk', 'whisper', 'gigaam-rnnt', 'gigaam', 'gigaam-v4-rnnt', 'gigaam-v4-ctc', 'qwen3asr',
] as const;

// DOM-события, на которые подписываются обработчики страницы.
const EVENT_CLICK = 'click';
const EVENT_INPUT = 'input';

// CSS-классы состояний.
const CLASS_VISIBLE = 'visible';
const CLASS_ACTIVE = 'active';

// Тип toast-уведомления и длительности показа (мс).
const TOAST_SUCCESS = 'success';
const TOAST_MS_SHORT = 1500;
const TOAST_MS_DEFAULT = 3000;
const TOAST_MS_LONG = 4000;
const TOAST_MS_ERROR = 5000;
const TOAST_MS_WARNING = 7000;

// Id элементов, к которым обращаются из нескольких обработчиков.
const EL_MODELS_BASE_DIR = 's-models-base-dir';
const EL_TRANSCRIBER = 's-transcriber';
const EL_WIDGET_EXT = 's-widget-ext';

// Маппинг полей конфига → DOM элементов для подсветки
const fieldMap: Record<string, { el: string; type: 'group' | 'row' }> = {
  transcriber:       { el: 's-transcriber',  type: 'group' },
  models_base_dir:   { el: 's-models-base-dir', type: 'group' },
  sample_rate:       { el: 's-sample-rate',  type: 'group' },
  max_record_secs:   { el: 's-max-record',   type: 'group' },
  hotkey:            { el: 'hk-trigger',      type: 'group' },
  hotkey_pause:      { el: 'hk-pause',        type: 'group' },
  auto_type:         { el: 's-auto-type',     type: 'row' },
  debug:             { el: 's-debug',          type: 'row' },
  vad_enabled:       { el: 's-vad-enabled',    type: 'row' },
  vad_silence_secs:  { el: 's-vad-silence',    type: 'group' },
  remove_fillers:    { el: 's-remove-fillers',  type: 'row' },
  // Изменения gain пишутся в mic_gain_per_device (не в global mic_gain).
  // Подсвечивается визуально на ползунке s-mic-gain.
  mic_gain_per_device: { el: 's-mic-gain',       type: 'group' },
  retention_hours:   { el: 's-retention',       type: 'group' },
  autostart:         { el: 's-autostart',        type: 'row' },
  start_minimized:   { el: 's-start-minimized', type: 'row' },
  show_widget:       { el: 's-show-widget',     type: 'row' },
  widget_position:   { el: 's-widget-position', type: 'group' },
  show_tray:         { el: 's-show-tray',       type: 'row' },
  // preload_models НЕ здесь: это один логический ключ, но 4 отдельных
  // тумблера-строки — подсветка изменений делается по-тумблерно в checkChanges
  // (модель «один ключ → один элемент» этого fieldMap для него не подходит).
};

// Три save-related элемента формы, разделяемые между checkChanges / cancel / save.
interface SaveUi {
  saveBtn: HTMLButtonElement;
  cancelBtn: HTMLButtonElement;
  saveNotice: HTMLElement;
}

// Подсветка одного fieldMap-поля: сравнивает current/orig по ключу, вешает/снимает
// .changed на .setting-group|.setting-row контейнере. Возвращает: изменилось ли поле.
function highlightField(
  key: string,
  info: { el: string; type: 'group' | 'row' },
  current: unknown,
  orig: unknown,
): boolean {
  const changed = JSON.stringify((current as any)[key]) !== JSON.stringify((orig as any)[key]);
  const el = document.getElementById(info.el);
  if (!el) return false;
  const container = info.type === 'group'
    ? el.closest('.setting-group')
    : el.closest('.setting-row');
  if (container) container.classList.toggle('changed', changed);
  return changed;
}

// Проверка изменений + подсветка изменённых полей. Включает/выключает save/cancel
// по факту наличия расхождений между текущей формой и оригиналом.
function highlightChanges(ui: SaveUi): void {
  const orig = settingsState.getOriginal();
  if (!orig) return;
  const current = getFormConfig();
  let anyChanged = false;

  for (const [key, info] of Object.entries(fieldMap)) {
    if (highlightField(key, info, current, orig)) anyChanged = true;
  }

  // preload_models — один логический ключ, но 4 отдельных тумблера-строки.
  // Подсвечиваем КАЖДУЮ строку независимо (изменилось ли членство именно этого
  // движка), иначе .changed всегда вешалась бы на первую строку (s-preload-vosk).
  const curPreload: string[] = (current as any).preload_models || [];
  const origPreload: string[] = (orig as any).preload_models || [];
  const changedEngines = preloadChangedEngines(curPreload, origPreload, PRELOAD_ENGINES);
  for (const eng of PRELOAD_ENGINES) {
    const row = document.getElementById(`s-preload-${eng}`)?.closest('.setting-row');
    if (row) row.classList.toggle('changed', changedEngines.includes(eng));
  }
  if (changedEngines.length) anyChanged = true;

  ui.saveBtn.disabled = !anyChanged;
  ui.cancelBtn.disabled = !anyChanged;
  ui.saveNotice.classList.remove(CLASS_VISIBLE);
}

// Input/select change-detection + вспомогательные кнопки (mic-refresh, number-input
// стрелки, выбор базовой директории моделей).
function initInputHandlers(checkChanges: () => void): void {
  // === Input/select handlers (change-detection) ===
  [EL_MODELS_BASE_DIR, 's-max-record', 's-vad-silence', 's-mic-gain']
    .forEach(id => document.getElementById(id)?.addEventListener(EVENT_INPUT, checkChanges));

  // Кнопка ↻ Обновить — пере-запрашивает активный микрофон у backend и
  // подставляет соответствующий override в ползунок. Полезно когда пользователь
  // переключает мик в системе (Bluetooth headset, USB, встроенный) без перезапуска UI.
  document.getElementById('s-mic-refresh')?.addEventListener(EVENT_CLICK, async () => {
    await refreshMicDevice(settingsState.getOriginal());
    checkChanges();  // ползунок мог поменять значение → обновить dirty-state
  });
  // Кастомные стрелки для number-input
  document.querySelectorAll<HTMLElement>('.number-input-wrap').forEach(wrap => {
    const input = wrap.querySelector<HTMLInputElement>('input[type="number"]');
    if (!input) return;
    wrap.querySelector('.arrow-up')?.addEventListener(EVENT_CLICK, () => {
      input.stepUp();
      input.dispatchEvent(new Event(EVENT_INPUT));
    });
    wrap.querySelector('.arrow-down')?.addEventListener(EVENT_CLICK, () => {
      input.stepDown();
      input.dispatchEvent(new Event(EVENT_INPUT));
    });
  });
  // Кнопка выбора базовой директории моделей
  document.getElementById('pick-base-dir')?.addEventListener(EVENT_CLICK, async () => {
    const baseInput = document.getElementById(EL_MODELS_BASE_DIR) as HTMLInputElement;
    const currentPath = baseInput.value || '';
    const selected = await (window as any).__TAURI__.dialog.open({
      directory: true,
      title: i18n.t('model.pick_base_title'),
      defaultPath: currentPath,
    });
    if (selected) {
      baseInput.value = selected;
      checkChanges();
    }
  });
  [EL_TRANSCRIBER, 's-sample-rate', 's-retention']
    .forEach(id => document.getElementById(id)?.addEventListener('change', checkChanges));
}

// Смена модели по умолчанию: обновить блокировки предзагрузки + предупредить если
// выбрана тяжёлая модель и у CPU нет AVX2 (Whisper Large без AVX2 крайне медленный).
function initTranscriberChange(): void {
  document.getElementById(EL_TRANSCRIBER)?.addEventListener('change', () => {
    const v = (document.getElementById(EL_TRANSCRIBER) as HTMLElement).dataset.value || '';
    updatePreloadLocks(v);
    const cpu = settingsState.getCpuFeatures();
    const heavyOnNoAvx2 =
      (v === 'whisper-large' || v === 'qwen3asr') &&
      cpu && cpu.avx2 === false;
    if (heavyOnNoAvx2) {
      showToast(i18n.t('settings.slow_model_warning'), 'warning', TOAST_MS_WARNING);
    }
  });
}

// Смена языка — применяется сразу и сохраняется автоматически.
function initLanguageSelect(): void {
  bindCustomSelect('s-language', {
    onChange: async lang => {
      i18n.setLanguage(lang as any);
      try {
        await invoke('set_language', { lang });
        showToast(i18n.t('toast.saved'), TOAST_SUCCESS, TOAST_MS_SHORT);
      } catch (e) {
        showToast(`${i18n.t('toast.save_error')}: ${e}`, 'error', TOAST_MS_DEFAULT);
      }
    },
  });
}

// Проверяем Wayland и показываем предупреждение + хинт под widget-position picker'ом.
function initWaylandHints(): void {
  void invoke<boolean>('is_wayland')
    .then(wayland => {
      if (wayland) {
        const w = document.getElementById('wayland-warning');
        if (w) w.style.display = 'block';
        // Хинт под picker'ом — mutter может проигнорировать выбор позиции
        const hint = document.getElementById('s-widget-position-hint');
        if (hint) hint.hidden = false;
      }
    })
    .catch(err => console.error('is_wayland failed:', err));
}

// GNOME-Wayland: показываем toggle GNOME-расширения для точного позиционирования.
// На X11 / KDE / sway / Cinnamon — расширение не применимо, ряд скрыт.
function initWidgetExtRow(): void {
  Promise.all([
    invoke<boolean>('is_wayland'),
    invoke<boolean>('is_gnome'),
    invoke<{ available: boolean; enabled: boolean }>('widget_extension_status'),
  ])
    .then(([wayland, gnome, status]) => {
      if (!(wayland && gnome && status.available)) return;
      const row = document.getElementById('s-widget-ext-row');
      const hint = document.getElementById('s-widget-ext-hint');
      const ext = document.getElementById(EL_WIDGET_EXT);
      if (row) row.hidden = false;
      if (hint) hint.hidden = false;
      // Текущее состояние toggle = enabled в gsettings (status.enabled).
      // Если установлено но не enabled — toggle off (пользователь выключил вручную).
      if (ext) ext.classList.toggle('on', status.enabled);
    }).catch(() => { /* gsettings/non-GNOME — игнорируем */ });
}

// Click-handler на toggle расширения: install + enable + предложить logout, либо disable.
function bindWidgetExtToggle(): void {
  document.getElementById(EL_WIDGET_EXT)?.addEventListener(EVENT_CLICK, async () => {
    const toggle = document.getElementById(EL_WIDGET_EXT)!;
    const wantOn = !toggle.classList.contains('on');
    // Оптимистично переключаем визуально; откатим если бэкенд вернёт ошибку.
    toggle.classList.toggle('on', wantOn);
    try {
      if (wantOn) {
        // backend возвращает true если уже было включено — тогда не предлагаем relogin
        const wasAlreadyEnabled = await invoke<boolean>('install_widget_extension');
        if (wasAlreadyEnabled) {
          showToast(i18n.t('toast.widget_ext_already_enabled'), TOAST_SUCCESS, TOAST_MS_DEFAULT);
        } else {
          showToast(i18n.t('toast.widget_ext_installed'), TOAST_SUCCESS, TOAST_MS_LONG);
          const wantsLogout = await showConfirm(
            i18n.t('modal.widget_ext_logout_question'),
            i18n.t('modal.logout_now'),
            i18n.t('modal.later'),
          );
          if (wantsLogout) {
            await invoke('request_logout').catch(() => {});
          }
        }
      } else {
        await invoke('disable_widget_extension');
        showToast(i18n.t('toast.widget_ext_disabled'), TOAST_SUCCESS, TOAST_MS_DEFAULT);
      }
    } catch (e) {
      // Откатываем визуально и сообщаем об ошибке
      toggle.classList.toggle('on', !wantOn);
      showToast(`${i18n.t('toast.error')}: ${e}`, 'error', TOAST_MS_ERROR);
    }
  });
}

// Picker позиции виджета: клик по точке выставляет её активной + триггерит changed.
function initWidgetPositionPicker(checkChanges: () => void): void {
  document.querySelectorAll<HTMLElement>('#s-widget-position .position-picker-dot').forEach(dot => {
    dot.addEventListener(EVENT_CLICK, () => {
      setWidgetPositionPicker(dot.dataset.pos || 'bottom-center');
      checkChanges();
    });
  });
}

// macOS: показываем подсказку про раскладку и пресеты горячей клавиши записи.
function initHotkeyPresets(checkChanges: () => void): void {
  const mac = isMacPlatform();
  const hint = document.getElementById('hk-mac-hint');
  const presets = document.getElementById('hk-presets');
  if (hint) hint.hidden = !mac;
  if (presets) presets.hidden = !mac;
  if (!mac || !presets) return;
  presets.querySelectorAll<HTMLElement>('.hotkey-preset').forEach(btn => {
    btn.addEventListener(EVENT_CLICK, () => {
      setHotkeyValue('hk-trigger', btn.dataset.hotkey || '');
      checkChanges();
    });
  });
}

// Переключение табов настроек.
function initSettingsTabs(): void {
  document.querySelectorAll<HTMLElement>('.settings-tab').forEach(tab => {
    tab.addEventListener(EVENT_CLICK, () => {
      document.querySelectorAll('.settings-tab').forEach(t => t.classList.remove(CLASS_ACTIVE));
      document.querySelectorAll('.settings-tab-content').forEach(c => c.classList.remove(CLASS_ACTIVE));
      tab.classList.add(CLASS_ACTIVE);
      document.getElementById('tab-' + tab.dataset.tab)?.classList.add(CLASS_ACTIVE);
      closeAllCustomSelects();
    });
  });
}

// Toggle-переключатели (bool-настройки + preload-тумблеры).
function initToggleSwitches(checkChanges: () => void): void {
  ['s-auto-type', 's-debug', 's-vad-enabled', 's-remove-fillers',
   's-autostart', 's-start-minimized', 's-show-tray', 's-show-widget',
   's-preload-vosk', 's-preload-whisper', 's-preload-gigaam-rnnt', 's-preload-gigaam',
   's-preload-gigaam-v4-rnnt', 's-preload-gigaam-v4-ctc', 's-preload-qwen3asr',
  ].forEach(id => {
    const el = document.getElementById(id);
    if (!el) return;
    el.addEventListener(EVENT_CLICK, () => {
      el.classList.toggle('on');
      checkChanges();
    });
  });
}

// Отмена изменений — восстанавливаем оригинальные значения.
// Async чтобы дождаться refreshMicDevice (он делает invoke get_default_input_device_name).
// Без await checkChanges() видел старое значение ползунка и не сбрасывал dirty-state
// с первого клика — приходилось жать дважды.
function bindCancelButton(ui: SaveUi, checkChanges: () => void): void {
  ui.cancelBtn.addEventListener(EVENT_CLICK, async () => {
    const orig = settingsState.getOriginal();
    if (!orig) return;
    setCustomSelectValue(EL_TRANSCRIBER, orig.transcriber);
    (document.getElementById(EL_MODELS_BASE_DIR) as HTMLInputElement).value = orig.models_base_dir || '';
    await renderModelCards();
    setCustomSelectValue('s-sample-rate', String(orig.sample_rate));
    (document.getElementById('s-max-record') as HTMLInputElement).value = String(orig.max_record_secs);
    setHotkeyValue('hk-trigger', orig.hotkey);
    setHotkeyValue('hk-pause', orig.hotkey_pause || '');
    document.getElementById('s-auto-type')!.classList.toggle('on', orig.auto_type);
    document.getElementById('s-debug')!.classList.toggle('on', orig.debug);
    document.getElementById('s-vad-enabled')!.classList.toggle('on', orig.vad_enabled !== false);
    (document.getElementById('s-vad-silence') as HTMLInputElement).value = String(orig.vad_silence_secs || 7);
    document.getElementById('s-remove-fillers')!.classList.toggle('on', orig.remove_fillers !== false);
    // Ждём пока refreshMicDevice реально обновит ползунок ДО checkChanges.
    await refreshMicDevice(orig);
    setCustomSelectValue('s-retention', String(orig.retention_hours || 0));
    document.getElementById('s-autostart')!.classList.toggle('on', orig.autostart || false);
    document.getElementById('s-start-minimized')!.classList.toggle('on', orig.start_minimized || false);
    document.getElementById('s-show-widget')!.classList.toggle('on', orig.show_widget !== false);
    setWidgetPositionPicker(orig.widget_position || 'bottom-center');
    document.getElementById('s-show-tray')!.classList.toggle('on', orig.show_tray !== false);
    const preloadOrig = orig.preload_models || [];
    document.getElementById('s-preload-vosk')!.classList.toggle('on', preloadOrig.includes('vosk'));
    document.getElementById('s-preload-whisper')!.classList.toggle('on', preloadOrig.includes('whisper'));
    document.getElementById('s-preload-gigaam')!.classList.toggle('on', preloadOrig.includes('gigaam'));
    document.getElementById('s-preload-gigaam-rnnt')!.classList.toggle('on', preloadOrig.includes('gigaam-rnnt'));
    document.getElementById('s-preload-gigaam-v4-rnnt')!.classList.toggle('on', preloadOrig.includes('gigaam-v4-rnnt'));
    document.getElementById('s-preload-gigaam-v4-ctc')!.classList.toggle('on', preloadOrig.includes('gigaam-v4-ctc'));
    document.getElementById('s-preload-qwen3asr')!.classList.toggle('on', preloadOrig.includes('qwen3asr'));
    checkChanges();
  });
}

// Сохранение конфига + показ notice + обновление model-badge.
function bindSaveButton(ui: SaveUi, checkChanges: () => void): void {
  ui.saveBtn.addEventListener(EVENT_CLICK, async () => {
    const cfg = getFormConfig();
    await saveConfig(cfg);
    settingsState.setOriginal(JSON.parse(JSON.stringify(cfg)));
    checkChanges();
    ui.saveNotice.classList.add(CLASS_VISIBLE);
    void updateModelBadge();
  });
}

/**
 * Инициализирует settings-страницу: кнопки save/cancel, карточки моделей,
 * custom-select'ы, обработчики полей и подписку на открытие из трея/меню.
 * Если обязательных элементов нет — no-op.
 */
export function mountSettings(): void {
  const saveBtn = document.getElementById('save-btn') as HTMLButtonElement | null;
  const cancelBtn = document.getElementById('cancel-btn') as HTMLButtonElement | null;
  const saveNotice = document.getElementById('save-notice');
  if (!saveBtn || !cancelBtn || !saveNotice) return;

  const ui: SaveUi = { saveBtn, cancelBtn, saveNotice };
  const checkChanges = (): void => highlightChanges(ui);
  const resetSaveButtons = (): void => {
    saveBtn.disabled = true;
    saveNotice.classList.remove(CLASS_VISIBLE);
  };
  const reloadSettings = (): Promise<void> => loadSettings({ resetSaveButtons });

  // Inject зависимости в model-cards (handlers download/delete + listen).
  initModelCardsHandlers({
    onChange: checkChanges,
    reloadSettings,
  });

  // Tray → settings + меню → settings
  void listen('tray://open-settings', async () => {
    showPage('settings');
    await reloadSettings();
  });

  document.getElementById('menu-settings')?.addEventListener(EVENT_CLICK, async () => {
    showPage('settings');
    await reloadSettings();
  });

  // === Custom-selects ===
  ensureGlobalCloseOnClick();
  initCustomSelects();

  initInputHandlers(checkChanges);
  initTranscriberChange();
  initLanguageSelect();

  // === Hotkey composers ===
  initHotkeyComposer('hk-trigger', checkChanges);
  initHotkeyComposer('hk-pause', checkChanges);
  initHotkeyPresets(checkChanges);

  initWaylandHints();
  initWidgetExtRow();
  bindWidgetExtToggle();
  initWidgetPositionPicker(checkChanges);
  initSettingsTabs();
  initToggleSwitches(checkChanges);
  bindCancelButton(ui, checkChanges);
  bindSaveButton(ui, checkChanges);
}

// Re-export для использования в init.ts (запрос availability при старте)
export { applyEngineAvailability };
