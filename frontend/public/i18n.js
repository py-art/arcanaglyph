// dist/i18n.js
// Локализация интерфейса: русский (ru) и английский (en).
// Использование:
//   - Статические элементы: атрибуты data-i18n, data-i18n-title, data-i18n-placeholder
//   - Динамические строки: i18n.t('key.path', {param: value})
//   - Смена языка: i18n.setLanguage('en') → автоматически пересобирает тексты

(function () {
  const DICTS = {
    ru: {
      status: {
        loading: 'Загрузка модели...',
        loading_model: 'Загрузка модели {model}…',
        downloading_model: 'Скачивается модель: {percent}%',
        ready: 'Готов к записи',
        recording: 'Запись...',
        paused: 'Пауза',
        transcribing: 'Транскрибация...',
      },
      titlebar: {
        minimize: 'Свернуть',
        maximize: 'Развернуть',
        close: 'Закрыть',
        back: '← Назад',
      },
      mic: {
        pause: 'Пауза',
        resume: 'Продолжить',
        stop: 'Остановить',
        copy: 'Копировать',
      },
      menu: {
        title: 'Меню',
        settings: 'Настройки',
        history: 'История',
        about: 'О приложении',
      },
      about: {
        desc: 'Голосовой ввод текста',
      },
      history: {
        title: 'История',
        period: 'Период',
        empty: 'Записей нет',
        prev: '← Пред',
        next: 'След →',
        clear: 'Очистить историю',
        export: 'Экспорт',
        page: 'Стр. {current} из {total}',
        recognize_btn: 'Распознать этой моделью',
        recognizing: 'Распознавание...',
        not_recognized: '(не распознано)',
        audio_deleted: 'Аудиофайл удалён',
        play: 'Воспроизвести',
        copy: 'Копировать',
        delete: 'Удалить',
        confirm_clear: 'Удалить всю историю?',
      },
      period: {
        '30min': '30 минут',
        '1h': '1 час',
        '12h': '12 часов',
        '24h': '24 часа',
        '2d': '2 дня',
        '7d': '7 дней',
        '15d': '15 дней',
        '30d': '30 дней',
        '2m': '2 месяца',
        '6m': '6 месяцев',
        '1y': '1 год',
        all: 'Все записи',
      },
      settings: {
        title: 'Настройки',
        tabs: { general: 'Основное', models: 'Модели', hotkeys: 'Клавиши' },
        transcriber: 'Движок транскрибации',
        t_vosk: 'Vosk — быстрый, менее точный',
        t_whisper: 'Whisper — точный, медленнее',
        t_whisper_tiny: 'Whisper Tiny — для слабых CPU',
        t_whisper_large: 'Whisper Large V3 Turbo — точнее, нужен AVX2',
        t_gigaam_rnnt: 'GigaAM v3 RNN-T — предыдущая версия, русский',
        t_gigaam: 'GigaAM v3 CTC — предыдущая версия, быстрее RNN-T',
        t_gigaam_v4_rnnt: 'GigaAM v4 RNN-T — по умолчанию, русский и английский',
        t_gigaam_v4_ctc: 'GigaAM v4 CTC — быстрее RNN-T, русский и английский',
        t_qwen3asr: 'Qwen3-ASR — мультиязычный',
        slow_model_warning: 'На вашем CPU нет AVX2 — эта модель будет работать в 10-30× медленнее обычного, и прервать транскрибацию можно только убийством приложения. Лучше GigaAM v3 или Whisper Tiny.',
        engine_unavailable: 'не собрано',
        model_not_installed: 'нет модели',
        preload_vosk: 'Предзагрузка Vosk',
        preload_whisper: 'Предзагрузка Whisper',
        preload_gigaam_rnnt: 'Предзагрузка GigaAM RNN-T',
        preload_gigaam: 'Предзагрузка GigaAM CTC',
        preload_gigaam_v4_rnnt: 'Предзагрузка GigaAM v4 RNN-T',
        preload_gigaam_v4_ctc: 'Предзагрузка GigaAM v4 CTC',
        preload_qwen3asr: 'Предзагрузка Qwen3-ASR',
        sample_rate: 'Частота дискретизации (Гц)',
        max_record: 'Таймаут тишины (секунды)',
        max_record_hint: 'Останавливает запись, если звук не поступает указанное время. Длительность записи не ограничивается.',
        macos_permissions_title: 'Разрешения macOS',
        macos_perm_accessibility: 'Доступность (вставка текста)',
        macos_perm_input_monitoring: 'Мониторинг ввода (горячие клавиши)',
        macos_perm_microphone: 'Микрофон (запись)',
        macos_perm_granted: 'Разрешено',
        macos_perm_denied: 'Не разрешено',
        macos_perm_open: 'Открыть настройки',
        macos_perm_recheck: 'Проверить снова',
        macos_perm_banner: 'Для работы на macOS нужно разрешить: {list}. Откройте Системные настройки → Конфиденциальность и безопасность.',
        vad_enabled: 'Авто-стоп при тишине',
        vad_silence: 'Тишина для авто-стопа (секунды)',
        retention: 'Автоочистка записей',
        retention_never: 'Хранить вечно',
        retention_1h: '1 час',
        retention_12h: '12 часов',
        retention_1d: '1 день',
        retention_1w: '1 неделя',
        retention_30d: '30 дней',
        retention_6m: 'Полгода',
        retention_1y: '1 год',
        auto_type: 'Авто-вставка текста',
        debug: 'Режим отладки',
        remove_fillers: 'Удалять слова-паразиты',
        mic_gain: 'Усиление микрофона',
        mic_gain_hint: '1.0 = без усиления, 2.0 = +6 дБ, 5.0 = +14 дБ. Сохраняется отдельно для каждого микрофона.',
        mic_refresh: 'Обновить активный микрофон',
        autostart: 'Автозапуск при входе',
        start_minimized: 'Запуск в трей',
        show_tray: 'Иконка в трее',
        show_widget: 'Виджет записи',
        widget_position: 'Расположение виджета',
        widget_position_hint: 'На Wayland система может проигнорировать выбор',
        widget_ext: 'Точное позиционирование на Wayland (GNOME)',
        widget_ext_hint: 'Установит и активирует GNOME-расширение для точного размещения виджета. После активации потребуется выйти и войти заново.',
        language: 'Язык интерфейса',
        lang_ru: 'Русский',
        lang_en: 'English',
        hotkey_trigger: 'Запись (старт/стоп)',
        hotkey_pause: 'Пауза',
        hotkey_key_placeholder: 'клавиша',
        hotkey_record_title: 'Записать клавишу',
        hotkey_clear_title: 'Очистить',
        hotkey_mac_hint: 'На Mac клавиша с ` и Ё расположена по-разному на разных раскладках. Выберите пресет или запишите своё сочетание.',
        hotkey_presets: 'Пресеты:',
        wayland_warning:
          'Wayland: горячие клавиши регистрируются через GNOME Settings (gsettings). При сохранении комбинации автоматически применяются в системе.',
        models_base_dir: 'Базовый путь к моделям',
        models_title: 'Доступные модели',
        cancel: 'Отменить',
        save: 'Сохранить',
        save_notice: 'Настройки сохранены. Применятся при следующей записи.',
        pick_base_title: 'Выбрать директорию',
      },
      model: {
        installed: 'Установлена',
        missing: 'Не найдена',
        not_available: 'Недоступна в этой сборке',
        download: 'Скачать',
        downloading: 'Скачивание...',
        extracting: 'Распаковка...',
        delete: 'Удалить',
        delete_confirm: 'Удалить модель {name} с диска? ({size})',
        deleted: 'Модель удалена',
        delete_error: 'Не удалось удалить',
        load_error: 'Не удалось загрузить список моделей',
        pick_placeholder: 'Нажмите 📁 для выбора',
        pick_dir_title: 'Выбрать директорию модели',
        pick_base_title: 'Выбрать базовую директорию моделей',
        download_error: 'Ошибка скачивания',
      },
      model_rec: {
        title: 'Доступна новая модель {name}',
        detail: '{provider} · {description}',
        download: 'Потребуется скачать {size}',
        apply: 'Переключиться',
        dismiss: 'Не сейчас',
        applying: 'Переключение…',
        error: 'Не удалось переключиться: {err}',
      },
      modal: {
        cancel: 'Отмена',
        confirm_delete: 'Удалить',
        widget_ext_logout_question: 'Расширение установлено и добавлено в автозагрузку GNOME Shell. Чтобы оно реально применилось к виджету, нужно выйти из системы и войти заново (Wayland не умеет перезагружать shell на лету). Выйти сейчас?',
        logout_now: 'Выйти сейчас',
        later: 'Позже',
      },
      toast: {
        saved: 'Сохранено',
        save_error: 'Ошибка сохранения',
        file_saved: 'Файл сохранён в папку Загрузки',
        error: 'Ошибка',
        engine_fallback: 'Движок «{original}» не включён в сборку — используется «{fallback}»',
        model_fallback: 'Модель «{original}» недоступна — используется запасная «{fallback}»',
        widget_ext_installed: 'Расширение установлено и активировано',
        widget_ext_already_enabled: 'Расширение уже активно',
        widget_ext_disabled: 'Расширение отключено',
      },
      result: {
        empty: '(пустой результат)',
        unknown_error: 'Неизвестная ошибка',
      },
      engine_error: {
        retry: 'Повторить загрузку',
        retry_failed: 'Не удалось повторить загрузку',
      },
      widget: {
        not_ready_loading: 'Модель загружается…',
        not_ready_error: 'Модель не загружена — нажмите «Повторить» на главном экране',
      },
      hotkey: {
        trigger_conflict: 'Trigger ({hotkey}): занята — {holder}',
        pause_conflict: 'Pause ({hotkey}): занята — {holder}',
        conflicts_prompt: 'Обнаружены конфликты клавиш:\n\n{list}\n\nВсё равно сохранить?',
        hint: 'Запись: {hotkey}. Клавишу можно поменять в Настройках → Клавиши.',
        change: 'Изменить',
        ok: 'Понятно',
      },
      update: {
        banner_text: 'Доступно обновление',
        btn_apply: 'Обновить',
        btn_notes: 'Что нового',
        btn_restart: 'Перезапустить',
        applying_text: 'Установка идёт…',
        toast_terminal_started: 'Обновление установлено. Перезапустите ArcanaGlyph.',
        toast_apply_failed: 'Обновление не применено: {err}',
        toast_restart_failed: 'Не удалось перезапустить: {err}',
      },
    },
    en: {
      status: {
        loading: 'Loading model...',
        loading_model: 'Loading model {model}…',
        downloading_model: 'Downloading model: {percent}%',
        ready: 'Ready to record',
        recording: 'Recording...',
        paused: 'Paused',
        transcribing: 'Transcribing...',
      },
      titlebar: {
        minimize: 'Minimize',
        maximize: 'Maximize',
        close: 'Close',
        back: '← Back',
      },
      mic: {
        pause: 'Pause',
        resume: 'Resume',
        stop: 'Stop',
        copy: 'Copy',
      },
      menu: {
        title: 'Menu',
        settings: 'Settings',
        history: 'History',
        about: 'About',
      },
      about: {
        desc: 'Voice text input',
      },
      history: {
        title: 'History',
        period: 'Period',
        empty: 'No records',
        prev: '← Prev',
        next: 'Next →',
        clear: 'Clear history',
        export: 'Export',
        page: 'Page {current} of {total}',
        recognize_btn: 'Recognize with this model',
        recognizing: 'Recognizing...',
        not_recognized: '(not recognized)',
        audio_deleted: 'Audio file deleted',
        play: 'Play',
        copy: 'Copy',
        delete: 'Delete',
        confirm_clear: 'Delete all history?',
      },
      period: {
        '30min': '30 minutes',
        '1h': '1 hour',
        '12h': '12 hours',
        '24h': '24 hours',
        '2d': '2 days',
        '7d': '7 days',
        '15d': '15 days',
        '30d': '30 days',
        '2m': '2 months',
        '6m': '6 months',
        '1y': '1 year',
        all: 'All records',
      },
      settings: {
        title: 'Settings',
        tabs: { general: 'General', models: 'Models', hotkeys: 'Hotkeys' },
        transcriber: 'Transcription engine',
        t_vosk: 'Vosk — fast, less accurate',
        t_whisper: 'Whisper — accurate, slower',
        t_whisper_tiny: 'Whisper Tiny — for slow CPUs',
        t_whisper_large: 'Whisper Large V3 Turbo — better, needs AVX2',
        slow_model_warning: 'Your CPU lacks AVX2 — this model will be 10-30× slower than usual, and the only way to interrupt transcription is to kill the app. Prefer GigaAM v3 or Whisper Tiny.',
        t_gigaam_rnnt: 'GigaAM v3 RNN-T — previous version, Russian',
        t_gigaam: 'GigaAM v3 CTC — previous version, faster than RNN-T',
        t_gigaam_v4_rnnt: 'GigaAM v4 RNN-T — default, Russian and English',
        t_gigaam_v4_ctc: 'GigaAM v4 CTC — faster than RNN-T, Russian and English',
        t_qwen3asr: 'Qwen3-ASR — multilingual',
        engine_unavailable: 'not built',
        model_not_installed: 'no model',
        preload_vosk: 'Preload Vosk',
        preload_whisper: 'Preload Whisper',
        preload_gigaam_rnnt: 'Preload GigaAM RNN-T',
        preload_gigaam: 'Preload GigaAM CTC',
        preload_gigaam_v4_rnnt: 'Preload GigaAM v4 RNN-T',
        preload_gigaam_v4_ctc: 'Preload GigaAM v4 CTC',
        preload_qwen3asr: 'Preload Qwen3-ASR',
        sample_rate: 'Sample rate (Hz)',
        max_record: 'Silence timeout (seconds)',
        max_record_hint: 'Stops recording if no sound is received for this time. Recording duration is not limited.',
        macos_permissions_title: 'macOS permissions',
        macos_perm_accessibility: 'Accessibility (text insertion)',
        macos_perm_input_monitoring: 'Input Monitoring (hotkeys)',
        macos_perm_microphone: 'Microphone (recording)',
        macos_perm_granted: 'Allowed',
        macos_perm_denied: 'Not allowed',
        macos_perm_open: 'Open Settings',
        macos_perm_recheck: 'Check again',
        macos_perm_banner: 'ArcanaGlyph needs permission on macOS: {list}. Open System Settings → Privacy & Security.',
        vad_enabled: 'Auto-stop on silence',
        vad_silence: 'Silence for auto-stop (seconds)',
        retention: 'Auto-cleanup records',
        retention_never: 'Keep forever',
        retention_1h: '1 hour',
        retention_12h: '12 hours',
        retention_1d: '1 day',
        retention_1w: '1 week',
        retention_30d: '30 days',
        retention_6m: '6 months',
        retention_1y: '1 year',
        auto_type: 'Auto-insert text',
        debug: 'Debug mode',
        remove_fillers: 'Remove filler words',
        mic_gain: 'Microphone gain',
        mic_gain_hint: '1.0 = no boost, 2.0 = +6 dB, 5.0 = +14 dB. Saved separately per microphone.',
        mic_refresh: 'Refresh active microphone',
        autostart: 'Start on login',
        start_minimized: 'Start in tray',
        show_tray: 'Tray icon',
        show_widget: 'Recording widget',
        widget_position: 'Widget position',
        widget_position_hint: 'Wayland may ignore this choice',
        widget_ext: 'Precise placement on Wayland (GNOME)',
        widget_ext_hint: 'Installs and enables a small GNOME extension to place the widget at the chosen position. Logout/login required after enabling.',
        language: 'Interface language',
        lang_ru: 'Русский',
        lang_en: 'English',
        hotkey_trigger: 'Record (start/stop)',
        hotkey_pause: 'Pause',
        hotkey_key_placeholder: 'key',
        hotkey_record_title: 'Record key',
        hotkey_clear_title: 'Clear',
        hotkey_mac_hint: 'On Mac the ` key is located differently across layouts. Pick a preset or record your own shortcut.',
        hotkey_presets: 'Presets:',
        wayland_warning:
          'Wayland: hotkeys are registered via GNOME Settings (gsettings). They apply to the system automatically when saved.',
        models_base_dir: 'Base path for models',
        models_title: 'Available models',
        cancel: 'Cancel',
        save: 'Save',
        save_notice: 'Settings saved. Will apply to the next recording.',
        pick_base_title: 'Pick directory',
      },
      model: {
        installed: 'Installed',
        missing: 'Not found',
        not_available: 'Not available in this build',
        download: 'Download',
        downloading: 'Downloading...',
        extracting: 'Extracting...',
        delete: 'Delete',
        delete_confirm: 'Delete model {name} from disk? ({size})',
        deleted: 'Model deleted',
        delete_error: 'Failed to delete',
        load_error: 'Failed to load model list',
        pick_placeholder: 'Click 📁 to pick',
        pick_dir_title: 'Pick model directory',
        pick_base_title: 'Pick base model directory',
        download_error: 'Download error',
      },
      model_rec: {
        title: 'New model available: {name}',
        detail: '{provider} · {description}',
        download: 'Download needed: {size}',
        apply: 'Switch',
        dismiss: 'Not now',
        applying: 'Switching…',
        error: 'Switch failed: {err}',
      },
      modal: {
        cancel: 'Cancel',
        confirm_delete: 'Delete',
        widget_ext_logout_question: 'Extension installed and added to GNOME Shell autostart. To actually apply it to the widget, you need to log out and back in (Wayland cannot reload shell on the fly). Log out now?',
        logout_now: 'Log out now',
        later: 'Later',
      },
      toast: {
        saved: 'Saved',
        save_error: 'Save error',
        file_saved: 'File saved to Downloads folder',
        error: 'Error',
        engine_fallback: 'Engine "{original}" is not enabled in this build — using "{fallback}"',
        model_fallback: 'Model "{original}" is unavailable — using fallback "{fallback}"',
        widget_ext_installed: 'Extension installed and enabled',
        widget_ext_already_enabled: 'Extension is already active',
        widget_ext_disabled: 'Extension disabled',
      },
      result: {
        empty: '(empty result)',
        unknown_error: 'Unknown error',
      },
      engine_error: {
        retry: 'Retry loading',
        retry_failed: 'Failed to retry loading',
      },
      widget: {
        not_ready_loading: 'Model is loading…',
        not_ready_error: 'Model not loaded — click "Retry loading" on the main screen',
      },
      hotkey: {
        trigger_conflict: 'Trigger ({hotkey}): taken — {holder}',
        pause_conflict: 'Pause ({hotkey}): taken — {holder}',
        conflicts_prompt: 'Hotkey conflicts detected:\n\n{list}\n\nSave anyway?',
        hint: 'Recording: {hotkey}. You can change it in Settings → Hotkeys.',
        change: 'Change',
        ok: 'Got it',
      },
      update: {
        banner_text: 'Update available:',
        btn_apply: 'Update',
        btn_notes: "What's new",
        btn_restart: 'Restart',
        applying_text: 'Installing…',
        toast_terminal_started: 'Update installed. Restart ArcanaGlyph to finish.',
        toast_apply_failed: 'Update not applied: {err}',
        toast_restart_failed: 'Restart failed: {err}',
      },
    },
  };

  function detectDefault() {
    const locale = (navigator.language || 'ru').toLowerCase();
    return locale.startsWith('ru') ? 'ru' : 'en';
  }

  let currentLang = detectDefault();

  function lookup(path, lang) {
    const parts = path.split('.');
    let node = DICTS[lang] || DICTS.ru;
    for (const part of parts) {
      if (node == null) return null;
      node = node[part];
    }
    return typeof node === 'string' ? node : null;
  }

  function interpolate(str, params) {
    if (!params) return str;
    return str.replace(/\{(\w+)\}/g, (_, k) => (k in params ? params[k] : `{${k}}`));
  }

  function t(key, params) {
    const val = lookup(key, currentLang) || lookup(key, 'ru') || key;
    return interpolate(val, params);
  }

  function applyI18n(root) {
    const scope = root || document;
    scope.querySelectorAll('[data-i18n]').forEach((el) => {
      const key = el.dataset.i18n;
      el.textContent = t(key);
    });
    scope.querySelectorAll('[data-i18n-title]').forEach((el) => {
      const key = el.dataset.i18nTitle;
      el.title = t(key);
    });
    scope.querySelectorAll('[data-i18n-placeholder]').forEach((el) => {
      const key = el.dataset.i18nPlaceholder;
      el.placeholder = t(key);
    });

    // Обновляем триггер для уже открытых custom-select (чтобы показать перевод выбранной опции)
    scope.querySelectorAll('.custom-select').forEach((sel) => {
      const val = sel.dataset.value;
      if (val == null) return;
      const opt = sel.querySelector(`.custom-select-option[data-value="${CSS.escape(val)}"]`);
      const trigger = sel.querySelector('.custom-select-trigger');
      if (opt && trigger && !trigger.dataset.i18nCustom) {
        trigger.textContent = opt.textContent;
      }
    });
  }

  function setLanguage(lang) {
    if (!DICTS[lang]) lang = 'ru';
    currentLang = lang;
    document.documentElement.lang = lang;
    applyI18n();
  }

  function getLanguage() {
    return currentLang;
  }

  window.i18n = { t, applyI18n, setLanguage, getLanguage };
})();
