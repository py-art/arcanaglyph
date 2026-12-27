// crates/arcanaglyph-app/src/commands/hotkeys.rs
//
// GNOME custom-keybindings через gsettings: проверка конфликтов, регистрация
// trigger/pause и кириллических дублей. На Wayland tauri-plugin-global-shortcut
// не работает, на X11+GNOME mutter перехватывает event'ы — это единственный
// надёжный путь. На Win/macOS — no-op.

use std::sync::Mutex;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

/// Распарсенные сочетания глобальных хоткеев приложения (trigger + опциональная
/// пауза). `PartialEq` нужен, чтобы не дёргать перерегистрацию неизменных слотов.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HotkeyBindings {
    pub trigger: Option<Shortcut>,
    pub pause: Option<Shortcut>,
}

/// Managed Tauri state с действующими сочетаниями: `handle_global_shortcut`
/// читает его на каждом событии, а `save_config` заменяет после успешной
/// перерегистрации в tauri-plugin-global-shortcut.
pub struct HotkeyState(Mutex<HotkeyBindings>);

impl HotkeyState {
    /// Создаёт состояние из начальных сочетаний (на старте — из конфига).
    pub fn new(bindings: HotkeyBindings) -> Self {
        Self(Mutex::new(bindings))
    }

    /// Текущие действующие сочетания (копия — `Shortcut` реализует `Copy`).
    pub fn snapshot(&self) -> HotkeyBindings {
        // Отравленный мьютекс не должен ронять обработчик хоткея: данные — пара
        // Copy-значений, поэтому берём внутреннее состояние как есть.
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Заменяет действующие сочетания после перерегистрации.
    pub fn replace(&self, bindings: HotkeyBindings) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = bindings;
    }
}

/// Нестрогий разбор хоткеев из конфига (старт приложения): невалидная строка
/// даёт `None` (ошибку регистрации залогирует `register_one_hotkey`), пустой
/// `hotkey_pause` — пауза не назначена. Сравнение строк с Display плагина не
/// работает (канонизация регистра и имени клавиши: "Control+`" → "control+Backquote"),
/// поэтому сравниваем распарсенные `Shortcut` (mods + key).
pub fn parse_shortcuts(hotkey: &str, hotkey_pause: &str) -> HotkeyBindings {
    HotkeyBindings {
        trigger: hotkey.parse().ok(),
        pause: if hotkey_pause.is_empty() {
            None
        } else {
            hotkey_pause.parse().ok()
        },
    }
}

/// Строгий разбор хоткеев для сохранения настроек: невалидная строка или
/// пустая основная клавиша — понятная русская ошибка для UI (конфиг с ней не
/// сохраняется). Пустой `hotkey_pause` допустим (пауза не назначена).
/// Совпадающие trigger и pause отвергаются: одно сочетание не может значить
/// два действия. Чистая функция — тестируется без tauri.
pub fn parse_shortcuts_strict(hotkey: &str, hotkey_pause: &str) -> Result<HotkeyBindings, String> {
    if hotkey.is_empty() {
        return Err("Не задана основная горячая клавиша".to_string());
    }
    let trigger: Shortcut = hotkey
        .parse()
        .map_err(|e| format!("Невалидная основная горячая клавиша '{}': {}", hotkey, e))?;
    let pause = if hotkey_pause.is_empty() {
        None
    } else {
        Some(
            hotkey_pause
                .parse::<Shortcut>()
                .map_err(|e| format!("Невалидная горячая клавиша паузы '{}': {}", hotkey_pause, e))?,
        )
    };
    if pause == Some(trigger) {
        return Err("Горячая клавиша паузы совпадает с основной горячей клавишей".to_string());
    }
    Ok(HotkeyBindings {
        trigger: Some(trigger),
        pause,
    })
}

/// Фатальна ли ошибка регистрации в плагине глобальных клавиш. На не-Linux
/// плагин — единственный источник событий хоткея, ошибку нужно вернуть в UI.
/// На Linux Wayland плагин событий не получает вовсе (GNOME-хоткеи идут через
/// gsettings / `register_gnome_hotkeys`), поэтому там ошибка не фатальна.
fn plugin_hotkey_error_is_fatal() -> bool {
    #[cfg(target_os = "linux")]
    {
        !arcanaglyph_core::input::is_wayland()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Применяет смену глобальных хоткеев к tauri-plugin-global-shortcut: снимает
/// только изменившиеся старые сочетания и регистрирует только изменившиеся
/// новые (неизменный слот не дёргаем). Возвращает `Err` с понятным русским
/// текстом, если новое сочетание не удалось зарегистрировать (занято другим
/// приложением или системой); перед возвратом ошибки старые сочетания
/// восстанавливаются. На Linux Wayland ошибка не фатальна — только лог.
pub fn apply_plugin_hotkeys(app: &tauri::AppHandle, old: HotkeyBindings, new: HotkeyBindings) -> Result<(), String> {
    let trigger_changed = old.trigger != new.trigger;
    let pause_changed = old.pause != new.pause;
    if !trigger_changed && !pause_changed {
        return Ok(());
    }
    let gs = app.global_shortcut();

    // Сначала снимаем изменившиеся старые слоты.
    if trigger_changed
        && let Some(s) = old.trigger
        && let Err(e) = gs.unregister(s)
    {
        tracing::warn!("Не удалось снять старую горячую клавишу {}: {}", s, e);
    }
    if pause_changed
        && let Some(s) = old.pause
        && let Err(e) = gs.unregister(s)
    {
        tracing::warn!("Не удалось снять старую горячую клавишу паузы {}: {}", s, e);
    }

    // Регистрируем изменившиеся новые слоты; при ошибке запоминаем первое.
    let mut failure: Option<(Shortcut, String)> = None;
    if trigger_changed
        && let Some(s) = new.trigger
        && let Err(e) = gs.register(s)
    {
        failure = Some((s, e.to_string()));
    }
    if failure.is_none()
        && pause_changed
        && let Some(s) = new.pause
        && let Err(e) = gs.register(s)
    {
        failure = Some((s, e.to_string()));
    }

    let Some((bad, detail)) = failure else {
        tracing::info!(
            "Глобальные хоткеи обновлены: trigger={:?}, pause={:?}",
            new.trigger,
            new.pause
        );
        return Ok(());
    };

    let msg = format!(
        "Не удалось назначить горячую клавишу '{}': она занята другим приложением или системой ({})",
        bad, detail
    );
    if !plugin_hotkey_error_is_fatal() {
        // Wayland: GNOME-хоткеи регистрируются отдельно (gsettings), plugin не
        // источник событий — не откатываем и не ломаем сохранение настроек.
        tracing::warn!("{} (Wayland: не фатально, GNOME-хоткеи идут через gsettings)", msg);
        return Ok(());
    }

    // Откат: снимаем то, что успели зарегистрировать из нового, и возвращаем старые.
    if trigger_changed && let Some(s) = new.trigger {
        let _ = gs.unregister(s);
    }
    if pause_changed && let Some(s) = new.pause {
        let _ = gs.unregister(s);
    }
    if trigger_changed
        && let Some(s) = old.trigger
        && let Err(e) = gs.register(s)
    {
        tracing::error!("Не удалось восстановить старую горячую клавишу {}: {}", s, e);
    }
    if pause_changed
        && let Some(s) = old.pause
        && let Err(e) = gs.register(s)
    {
        tracing::error!("Не удалось восстановить старую горячую клавишу паузы {}: {}", s, e);
    }
    tracing::warn!("{}", msg);
    Err(msg)
}

/// Конвертация формата хоткея из Tauri ("Super+Alt+Control+Space") в gsettings ("<Super><Alt><Control>space")
#[cfg(target_os = "linux")]
pub(crate) fn tauri_hotkey_to_gsettings(hotkey: &str) -> String {
    if hotkey.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = hotkey.split('+').collect();
    let mut mods = String::new();
    let mut key = String::new();
    for part in &parts {
        match *part {
            "Super" => mods.push_str("<Super>"),
            "Alt" => mods.push_str("<Alt>"),
            "Control" => mods.push_str("<Control>"),
            "Shift" => mods.push_str("<Shift>"),
            "`" => key = "grave".to_string(),
            k => key = k.to_lowercase(),
        }
    }
    format!("{}{}", mods, key)
}

/// Классифицирует значение gsettings binding как «пусто/нужно регистрировать».
/// Пустая строка, `''` (пустой GVariant) или текст ошибки `No such` → true.
/// Чистая функция (вынесена из `run_setup` ради тестируемости без tauri).
#[cfg(target_os = "linux")]
pub(crate) fn binding_is_empty(value: &str) -> bool {
    value.is_empty() || value == "''" || value.contains("No such")
}

/// Классифицирует `command` custom-keybinding'а как «старого формата»: указывает
/// на bash-скрипт ag-trigger/ag-pause (UDP :9002) вместо нового прямого вызова
/// `<exe> --trigger`/`--pause` (Unix-сокет). Используется для авто-миграции при
/// старте у обновившихся пользователей. Пустой/несозданный slot legacy НЕ считаем
/// — его подхватит `probe()`. Чистая функция (тестируется без gsettings).
#[cfg(target_os = "linux")]
pub(crate) fn command_is_legacy(command: &str) -> bool {
    let command = command.trim();
    !binding_is_empty(command) && !command.contains("--trigger") && !command.contains("--pause")
}

/// Парсит вывод `setxkbmap -query` → `(layout, variant)`.
/// Отсутствующие поля → пустые строки. Чистая функция.
#[cfg(target_os = "linux")]
pub(crate) fn parse_setxkbmap_query(stdout: &str) -> (String, String) {
    let mut layout = String::new();
    let mut variant = String::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("layout:") {
            layout = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("variant:") {
            variant = rest.trim().to_string();
        }
    }
    (layout, variant)
}

/// Аргумент `setxkbmap` для раскладки.
#[cfg(target_os = "linux")]
const SETXKBMAP_LAYOUT_ARG: &str = "-layout";
/// Аргумент `setxkbmap` для варианта раскладки.
#[cfg(target_os = "linux")]
const SETXKBMAP_VARIANT_ARG: &str = "-variant";

/// Собирает argv для повторного `setxkbmap` (триггерит XKB-reload).
/// `variant` добавляется только если непустой. Чистая функция.
#[cfg(target_os = "linux")]
pub(crate) fn build_setxkbmap_args(layout: &str, variant: &str) -> Vec<String> {
    let mut args = vec![SETXKBMAP_LAYOUT_ARG.to_string(), layout.to_string()];
    if !variant.is_empty() {
        args.push(SETXKBMAP_VARIANT_ARG.to_string());
        args.push(variant.to_string());
    }
    args
}

/// Пинок XKB на X11+GNOME: заставляем mutter пере-grab'ить keysym'ы.
/// Без этого на свежезагруженной системе кириллические keybindings
/// (`<Control>Cyrillic_io` для Ё) НЕ срабатывают пока пользователь
/// не переключит раскладку хотя бы раз вручную (Super+Space).
/// setxkbmap с теми же параметрами триггерит XKB-reload и mutter
/// пересоздаёт grabs, включая Cyrillic_io. На не-X11 — no-op.
#[cfg(target_os = "linux")]
pub(crate) fn kick_xkb_on_x11() {
    let is_x11 = std::env::var("XDG_SESSION_TYPE").map(|v| v == "x11").unwrap_or(false);
    if is_x11 && let Ok(query) = std::process::Command::new("setxkbmap").arg("-query").output() {
        let (layout, variant) = parse_setxkbmap_query(&String::from_utf8_lossy(&query.stdout));
        if !layout.is_empty() {
            let args = build_setxkbmap_args(&layout, &variant);
            match std::process::Command::new("setxkbmap").args(&args).output() {
                Ok(out) if out.status.success() => tracing::info!(
                    "XKB пнут (layout={}, variant={}) — mutter пере-grab'ит cyr keysym'ы",
                    layout,
                    variant
                ),
                Ok(out) => tracing::warn!("setxkbmap завершился с кодом {:?} — XKB не пнут", out.status.code()),
                Err(e) => tracing::warn!("Не удалось запустить setxkbmap: {}", e),
            }
        }
    }
}

/// Таблица раскладочных дублей: латинская клавиша QWERTY → XKB keysym кириллицы
/// (ЙЦУКЕН), для GNOME gsettings. Спец-клавиша `grave` (клавиша слева от 1, `/~)
/// на русской раскладке даёт Ё; без неё keybinding `<Control>grave` не срабатывает
/// на ru-раскладке — GNOME ищет `<Control>Cyrillic_io` и не находит его.
#[cfg(target_os = "linux")]
const LATIN_TO_CYRILLIC_KEYSYMS: &[(&str, &str)] = &[
    ("q", "Cyrillic_shorti"),   // й
    ("w", "Cyrillic_tse"),      // ц
    ("e", "Cyrillic_u"),        // у
    ("r", "Cyrillic_ka"),       // к
    ("t", "Cyrillic_ie"),       // е
    ("y", "Cyrillic_en"),       // н
    ("u", "Cyrillic_ghe"),      // г
    ("i", "Cyrillic_sha"),      // ш
    ("o", "Cyrillic_shcha"),    // щ
    ("p", "Cyrillic_ze"),       // з
    ("a", "Cyrillic_ef"),       // ф
    ("s", "Cyrillic_yeru"),     // ы
    ("d", "Cyrillic_ve"),       // в
    ("f", "Cyrillic_a"),        // а
    ("g", "Cyrillic_pe"),       // п
    ("h", "Cyrillic_er"),       // р
    ("j", "Cyrillic_o"),        // о
    ("k", "Cyrillic_el"),       // л
    ("l", "Cyrillic_de"),       // д
    ("z", "Cyrillic_ya"),       // я
    ("x", "Cyrillic_che"),      // ч
    ("c", "Cyrillic_es"),       // с
    ("v", "Cyrillic_em"),       // м
    ("b", "Cyrillic_i"),        // и
    ("n", "Cyrillic_te"),       // т
    ("m", "Cyrillic_softsign"), // ь
    ("grave", "Cyrillic_io"),   // Ё (спец-клавиша, см. док выше)
];

#[cfg(target_os = "linux")]
fn latin_to_cyrillic_keysym(key: &str) -> Option<&'static str> {
    LATIN_TO_CYRILLIC_KEYSYMS
        .iter()
        .find_map(|&(k, v)| (k == key).then_some(v))
}

/// Кириллический дубль gsettings-binding'а: берёт keysym после последнего `>`,
/// мапит латиницу→кириллицу, склеивает обратно с модификаторами. `None` — если
/// для клавиши нет кириллического дубля. Чистая функция (тестируема).
#[cfg(target_os = "linux")]
fn cyrillic_binding(binding: &str) -> Option<String> {
    let key = binding.rsplit('>').next().unwrap_or("");
    let cyrillic = latin_to_cyrillic_keysym(key)?;
    let mods = &binding[..binding.len() - key.len()];
    Some(format!("{}{}", mods, cyrillic))
}

/// Парсит gsettings-список путей `['p1', 'p2']` (или `@as []` / пусто) в `Vec`.
/// Чистая функция — общий парсер для register и check_hotkey_conflict.
#[cfg(target_os = "linux")]
fn parse_gsettings_paths(raw: &str) -> Vec<String> {
    if raw == EMPTY_GVARIANT_ARRAY || raw.is_empty() {
        return vec![];
    }
    raw.trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .map(|s| s.trim().trim_matches('\'').trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Базовая schema custom-keybinding'а GNOME (per-path).
#[cfg(target_os = "linux")]
const KEYBINDING_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
/// Бинарь gsettings — единый источник имени вызываемой команды.
#[cfg(target_os = "linux")]
const GSETTINGS: &str = "gsettings";
/// Схема media-keys (для чтения/записи списка `custom-keybindings`).
#[cfg(target_os = "linux")]
const MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
/// Ключ со списком путей пользовательских комбинаций в схеме media-keys.
#[cfg(target_os = "linux")]
const CUSTOM_KEYBINDINGS_KEY: &str = "custom-keybindings";
/// Пустой GVariant-массив, который `gsettings get` печатает для пустого списка путей.
#[cfg(target_os = "linux")]
const EMPTY_GVARIANT_ARRAY: &str = "@as []";
/// Подкоманда `gsettings get`.
#[cfg(target_os = "linux")]
const GS_GET: &str = "get";
/// Ключ пользовательского keybinding'а: отображаемое имя.
#[cfg(target_os = "linux")]
const KEYBINDING_KEY_NAME: &str = "name";
/// Ключ пользовательского keybinding'а: команда запуска.
#[cfg(target_os = "linux")]
const KEYBINDING_KEY_COMMAND: &str = "command";
/// Ключ пользовательского keybinding'а: комбинация клавиш.
#[cfg(target_os = "linux")]
const KEYBINDING_KEY_BINDING: &str = "binding";
/// Заглушка имени настройки, если gsettings не вернул второе слово.
#[cfg(target_os = "linux")]
const UNKNOWN_SETTING_NAME: &str = "???";

/// `gsettings set <schema>:<path> <key> <val>`. `val` передаётся сырым —
/// GVariant-кавычки добавляет здесь. Ошибка только при сбое запуска
/// процесса (не при non-zero exit) — как и было в исходном inline-замыкании.
#[cfg(target_os = "linux")]
fn gs_set(path: &str, key: &str, val: &str) -> Result<(), String> {
    let schema_path = format!("{}:{}", KEYBINDING_SCHEMA, path);
    let quoted = format!("'{}'", val);
    std::process::Command::new(GSETTINGS)
        .args(["set", &schema_path, key, &quoted])
        .output()
        .map_err(|e| format!("gsettings set {} '{}': {}", key, val, e))?;
    Ok(())
}

/// `gsettings get <keybinding-schema>:/…/custom-keybindings/<slot>/ <key>`.
/// Возвращает сырой stdout (без trim — вызыватель решает сам) или None при
/// сбое запуска процесса. Убирает дублирование gsettings-get-блока между
/// probe/cmd_outdated в `ensure_gnome_hotkeys`.
#[cfg(target_os = "linux")]
pub(crate) fn gsettings_get_keybinding(slot: &str, key: &str) -> Option<String> {
    let schema_path = format!(
        "{}:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/{}/",
        KEYBINDING_SCHEMA, slot
    );
    std::process::Command::new(GSETTINGS)
        .args([GS_GET, &schema_path, key])
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).to_string())
}

/// Слоты GNOME custom-keybinding одного хоткея: сам хоткей и пути латинского и
/// кириллического дублей. Тройка всегда передаётся вместе (регистрация слотов и
/// обновление списка путей) — параметр-объект вместо трёх однотипных `&str`.
#[cfg(target_os = "linux")]
struct HotkeySlots<'a> {
    hotkey: &'a str,
    latin_path: &'a str,
    cyr_path: &'a str,
}

/// Регистрирует пару слотов (латинский + кириллический дубль) одного хоткея.
/// Пустой `hotkey` → no-op. Кириллический слот создаётся только если у клавиши
/// есть кириллический дубль. Вынесено из `register_gnome_hotkeys_linux` —
/// убирает дублирование trigger/pause-блоков.
#[cfg(target_os = "linux")]
fn register_hotkey_pair(slots: HotkeySlots<'_>, name: &str, name_ru: &str, command: &str) -> Result<(), String> {
    let HotkeySlots {
        hotkey,
        latin_path,
        cyr_path,
    } = slots;
    if hotkey.is_empty() {
        return Ok(());
    }
    let binding = tauri_hotkey_to_gsettings(hotkey);
    gs_set(latin_path, KEYBINDING_KEY_NAME, name)?;
    gs_set(latin_path, KEYBINDING_KEY_COMMAND, command)?;
    gs_set(latin_path, KEYBINDING_KEY_BINDING, &binding)?;

    if let Some(cyr_binding) = cyrillic_binding(&binding) {
        gs_set(cyr_path, KEYBINDING_KEY_NAME, name_ru)?;
        gs_set(cyr_path, KEYBINDING_KEY_COMMAND, command)?;
        gs_set(cyr_path, KEYBINDING_KEY_BINDING, &cyr_binding)?;
    }
    Ok(())
}

/// Добавляет в `paths` слоты (латинский + кириллический, если применим) для
/// хоткея, если их там ещё нет. Пустой `hotkey` → no-op.
#[cfg(target_os = "linux")]
fn append_keybinding_paths(paths: &mut Vec<String>, slots: HotkeySlots<'_>) {
    let HotkeySlots {
        hotkey,
        latin_path,
        cyr_path,
    } = slots;
    if hotkey.is_empty() {
        return;
    }
    if !paths.iter().any(|p| p == latin_path) {
        paths.push(latin_path.to_string());
    }
    let binding = tauri_hotkey_to_gsettings(hotkey);
    if cyrillic_binding(&binding).is_some() && !paths.iter().any(|p| p == cyr_path) {
        paths.push(cyr_path.to_string());
    }
}

/// Tauri-команда: проверить, занята ли комбинация клавиш в GNOME.
/// На Win/macOS возвращает None — там GNOME отсутствует.
#[tauri::command]
pub fn check_hotkey_conflict(hotkey: String) -> Result<Option<String>, String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = hotkey;
        return Ok(None);
    }
    #[cfg(target_os = "linux")]
    check_hotkey_conflict_gnome(hotkey)
}

/// Встроенные схемы GNOME, сканируемые на занятость комбинации.
#[cfg(target_os = "linux")]
const BUILTIN_KEYBINDING_SCHEMAS: [&str; 3] = [
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.shell.keybindings",
    "org.gnome.mutter.keybindings",
];

/// Оркестратор: пустой хоткей или пустой binding → нет конфликта; иначе
/// сначала встроенные схемы, затем custom-keybindings. Логика вынесена в
/// тонкие I/O-обёртки + чистые матчеры (тестируемы).
#[cfg(target_os = "linux")]
fn check_hotkey_conflict_gnome(hotkey: String) -> Result<Option<String>, String> {
    if hotkey.is_empty() {
        return Ok(None);
    }
    let binding = tauri_hotkey_to_gsettings(&hotkey);
    if binding.is_empty() {
        return Ok(None);
    }
    if let Some(conflict) = scan_builtin_keybinding_schemas(&binding) {
        return Ok(Some(conflict));
    }
    scan_custom_keybinding_conflict(&binding)
}

/// Снимает обёртку gsettings-вывода: trim + strip `'…'`. Чистая (тестируема).
#[cfg(target_os = "linux")]
fn unquote_gsettings_value(raw: &str) -> String {
    raw.trim().trim_matches('\'').to_string()
}

/// Чистый матчер: первая строка `list-recursively`, содержащая `binding`,
/// → имя настройки (второе слово, `???` если нет). Тестируема.
#[cfg(target_os = "linux")]
fn builtin_conflict_name(text: &str, binding: &str) -> Option<String> {
    text.lines().find(|line| line.contains(binding)).map(|line| {
        line.split_whitespace()
            .nth(1)
            .unwrap_or(UNKNOWN_SETTING_NAME)
            .to_string()
    })
}

/// Сканирует встроенные схемы на занятость `binding`. Сбой запуска gsettings
/// для одной схемы → пропуск (как было в исходном inline-цикле), не ошибка.
#[cfg(target_os = "linux")]
fn scan_builtin_keybinding_schemas(binding: &str) -> Option<String> {
    for schema in &BUILTIN_KEYBINDING_SCHEMAS {
        let Ok(out) = std::process::Command::new(GSETTINGS)
            .args(["list-recursively", schema])
            .output()
        else {
            continue;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(name) = builtin_conflict_name(&text, binding) {
            return Some(format!("{} ({})", name, schema));
        }
    }
    None
}

/// Проверяет custom-keybindings (кроме наших `arcanaglyph-*`) на занятость
/// `binding`. Ошибка только при сбое первичного `get custom-keybindings`.
#[cfg(target_os = "linux")]
fn scan_custom_keybinding_conflict(binding: &str) -> Result<Option<String>, String> {
    let output = std::process::Command::new(GSETTINGS)
        .args([GS_GET, MEDIA_KEYS_SCHEMA, CUSTOM_KEYBINDINGS_KEY])
        .output()
        .map_err(|e| e.to_string())?;
    let paths_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if paths_str == EMPTY_GVARIANT_ARRAY || paths_str.is_empty() {
        return Ok(None);
    }
    for path in parse_gsettings_paths(&paths_str) {
        // Пропускаем наши собственные слоты
        if path.contains("arcanaglyph-") {
            continue;
        }
        if let Some(name) = custom_path_conflict_name(&path, binding) {
            return Ok(Some(format!("{} (custom keybinding)", name)));
        }
    }
    Ok(None)
}

/// Для одного custom-path: если его `binding` совпадает с искомым — вернуть
/// `name` слота (`???` если не прочиталось). Сбой gsettings → `None` (пропуск).
#[cfg(target_os = "linux")]
fn custom_path_conflict_name(path: &str, binding: &str) -> Option<String> {
    let schema_path = format!("{}:{}", KEYBINDING_SCHEMA, path);
    let out = std::process::Command::new(GSETTINGS)
        .args([GS_GET, &schema_path, KEYBINDING_KEY_BINDING])
        .output()
        .ok()?;
    let existing = unquote_gsettings_value(&String::from_utf8_lossy(&out.stdout));
    if existing != binding {
        return None;
    }
    let name = std::process::Command::new(GSETTINGS)
        .args([GS_GET, &schema_path, KEYBINDING_KEY_NAME])
        .output()
        .map(|o| unquote_gsettings_value(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_else(|_| UNKNOWN_SETTING_NAME.to_string());
    Some(name)
}

/// Tauri-команда: зарегистрировать глобальные хоткеи через gsettings (Wayland/GNOME).
/// На Win/macOS — no-op.
#[tauri::command]
pub fn register_gnome_hotkeys(hotkey_trigger: String, hotkey_pause: String) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (hotkey_trigger, hotkey_pause);
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    register_gnome_hotkeys_linux(hotkey_trigger, hotkey_pause)
}

#[cfg(target_os = "linux")]
fn register_gnome_hotkeys_linux(hotkey_trigger: String, hotkey_pause: String) -> Result<(), String> {
    // Получаем текущий список custom keybindings
    let output = std::process::Command::new(GSETTINGS)
        .args([GS_GET, MEDIA_KEYS_SCHEMA, CUSTOM_KEYBINDINGS_KEY])
        .output()
        .map_err(|e| format!("Не удалось вызвать gsettings: {}", e))?;
    let current = String::from_utf8_lossy(&output.stdout).trim().to_string();

    // Слоты ArcanaGlyph: латинский + кириллический дубль для trigger и pause.
    let ag_trigger_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/arcanaglyph-trigger/";
    let ag_trigger_cyr_path =
        "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/arcanaglyph-trigger-cyr/";
    let ag_pause_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/arcanaglyph-pause/";
    let ag_pause_cyr_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/arcanaglyph-pause-cyr/";

    // Команда хоткея — запуск самого бинаря с флагом. Раньше тут был путь к
    // bash-скрипту ag-trigger, который слал UDP через `nc`; теперь короткоживущий
    // `arcanaglyph --trigger` пишет напрямую в Unix-сокет основного процесса
    // (см. `bootstrap::send_trigger_and_exit`). `current_exe()` после exec
    // wrapper'а указывает на реальный бинарь (avx/noavx) без пробелов в пути.
    let exe = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к исполняемому файлу: {}", e))?
        .display()
        .to_string();
    let trigger_cmd = format!("{} --trigger", exe);
    let pause_cmd = format!("{} --pause", exe);

    // Регистрируем слоты (латиница + кириллический дубль для русской раскладки).
    register_hotkey_pair(
        HotkeySlots {
            hotkey: &hotkey_trigger,
            latin_path: ag_trigger_path,
            cyr_path: ag_trigger_cyr_path,
        },
        "ArcanaGlyph Trigger",
        "ArcanaGlyph Trigger (RU)",
        &trigger_cmd,
    )?;
    register_hotkey_pair(
        HotkeySlots {
            hotkey: &hotkey_pause,
            latin_path: ag_pause_path,
            cyr_path: ag_pause_cyr_path,
        },
        "ArcanaGlyph Pause",
        "ArcanaGlyph Pause (RU)",
        &pause_cmd,
    )?;

    // Обновляем список custom-keybindings — добавляем наши пути если их нет.
    let mut paths = parse_gsettings_paths(&current);
    append_keybinding_paths(
        &mut paths,
        HotkeySlots {
            hotkey: &hotkey_trigger,
            latin_path: ag_trigger_path,
            cyr_path: ag_trigger_cyr_path,
        },
    );
    append_keybinding_paths(
        &mut paths,
        HotkeySlots {
            hotkey: &hotkey_pause,
            latin_path: ag_pause_path,
            cyr_path: ag_pause_cyr_path,
        },
    );

    let paths_str = format!(
        "[{}]",
        paths.iter().map(|p| format!("'{}'", p)).collect::<Vec<_>>().join(", ")
    );
    std::process::Command::new(GSETTINGS)
        .args(["set", MEDIA_KEYS_SCHEMA, CUSTOM_KEYBINDINGS_KEY, &paths_str])
        .output()
        .map_err(|e| format!("Не удалось обновить список keybindings: {}", e))?;

    tracing::info!(
        "GNOME хоткеи зарегистрированы: trigger='{}', pause='{}'",
        hotkey_trigger,
        hotkey_pause
    );
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn test_tauri_hotkey_to_gsettings() {
        // Пустой хоткей → пустая строка (не задан).
        assert_eq!(tauri_hotkey_to_gsettings(""), "");
        // Backtick → grave (главный кейс: Ctrl+Ё).
        assert_eq!(tauri_hotkey_to_gsettings("Control+`"), "<Control>grave");
        // Полный набор модификаторов + именованная клавиша (lowercase).
        assert_eq!(
            tauri_hotkey_to_gsettings("Super+Alt+Control+Space"),
            "<Super><Alt><Control>space"
        );
        // Shift + буква.
        assert_eq!(tauri_hotkey_to_gsettings("Shift+A"), "<Shift>a");
        // Одна клавиша без модификаторов.
        assert_eq!(tauri_hotkey_to_gsettings("F1"), "f1");
    }

    #[test]
    fn test_command_is_legacy() {
        // Старый формат — путь к bash-скрипту ag-trigger/ag-pause.
        assert!(command_is_legacy("'/home/u/.config/arcanaglyph/scripts/ag-trigger'"));
        assert!(command_is_legacy("'/home/u/.config/arcanaglyph/scripts/ag-pause'"));
        // Новый формат — прямой вызов бинаря с флагом (любой вариант пути).
        assert!(!command_is_legacy("'/usr/lib/arcanaglyph/arcanaglyph-noavx --trigger'"));
        assert!(!command_is_legacy("'/usr/bin/arcanaglyph --pause'"));
        // Пустой/несозданный slot — НЕ legacy (его поймает probe()).
        assert!(!command_is_legacy("''"));
        assert!(!command_is_legacy(""));
        assert!(!command_is_legacy("   "));
    }

    #[test]
    fn test_latin_to_cyrillic_keysym() {
        // Раскладочные дубли: латинская клавиша → кириллический keysym.
        assert_eq!(latin_to_cyrillic_keysym("q"), Some("Cyrillic_shorti"));
        assert_eq!(latin_to_cyrillic_keysym("a"), Some("Cyrillic_ef"));
        assert_eq!(latin_to_cyrillic_keysym("m"), Some("Cyrillic_softsign"));
        // Спец-кейс Ё: grave → Cyrillic_io (иначе Ctrl+Ё не ловится на ru-раскладке).
        assert_eq!(latin_to_cyrillic_keysym("grave"), Some("Cyrillic_io"));
        // Неизвестная клавиша → None (нет кириллического дубля).
        assert_eq!(latin_to_cyrillic_keysym("1"), None);
        assert_eq!(latin_to_cyrillic_keysym("space"), None);
    }

    #[test]
    fn test_cyrillic_binding() {
        // Ctrl+grave → кириллический дубль с теми же модификаторами.
        assert_eq!(
            cyrillic_binding("<Control>grave").as_deref(),
            Some("<Control>Cyrillic_io")
        );
        // Несколько модификаторов сохраняются.
        assert_eq!(
            cyrillic_binding("<Super><Alt>q").as_deref(),
            Some("<Super><Alt>Cyrillic_shorti")
        );
        // Клавиша без кириллического дубля → None.
        assert_eq!(cyrillic_binding("<Control>space"), None);
        assert_eq!(cyrillic_binding("f1"), None);
    }

    #[test]
    fn test_parse_gsettings_paths() {
        // Пустой список GVariant и пустая строка → пусто.
        assert!(parse_gsettings_paths("@as []").is_empty());
        assert!(parse_gsettings_paths("").is_empty());
        // Один путь.
        assert_eq!(parse_gsettings_paths("['/a/b/']"), vec!["/a/b/".to_string()]);
        // Несколько путей с пробелами и кавычками.
        assert_eq!(
            parse_gsettings_paths("['/a/', '/b/', '/c/']"),
            vec!["/a/".to_string(), "/b/".to_string(), "/c/".to_string()]
        );
    }

    #[test]
    fn test_binding_is_empty() {
        assert!(binding_is_empty(""));
        assert!(binding_is_empty("''"));
        assert!(binding_is_empty("No such schema"));
        assert!(!binding_is_empty("'<Control>grave'"));
    }

    #[test]
    fn test_parse_setxkbmap_query() {
        let out = "rules:      evdev\nmodel:      pc105\nlayout:     us,ru\nvariant:    ,\n";
        let (layout, variant) = parse_setxkbmap_query(out);
        assert_eq!(layout, "us,ru");
        assert_eq!(variant, ",");
    }

    #[test]
    fn test_build_setxkbmap_args() {
        assert_eq!(build_setxkbmap_args("us,ru", ""), ["-layout", "us,ru"]);
        assert_eq!(
            build_setxkbmap_args("us,ru", "colemak"),
            ["-layout", "us,ru", "-variant", "colemak"]
        );
    }

    #[test]
    fn test_unquote_gsettings_value() {
        // Снимает пробелы-обёртку и одинарные кавычки.
        assert_eq!(unquote_gsettings_value("  '<Control>grave'  "), "<Control>grave");
        // Без кавычек — только trim.
        assert_eq!(unquote_gsettings_value(" foo "), "foo");
        // Пустой вывод.
        assert_eq!(unquote_gsettings_value(""), "");
    }

    #[test]
    fn test_builtin_conflict_name() {
        let text = "org.gnome.desktop.wm.keybindings switch-windows ['<Control>grave']\n\
                    org.gnome.desktop.wm.keybindings close ['<Alt>F4']";
        // Совпадение по binding → второе слово строки (имя настройки).
        assert_eq!(
            builtin_conflict_name(text, "<Control>grave").as_deref(),
            Some("switch-windows")
        );
        // Нет совпадения → None.
        assert_eq!(builtin_conflict_name(text, "<Super>p"), None);
        // Строка без второго слова → "???".
        assert_eq!(
            builtin_conflict_name("<Control>grave", "<Control>grave").as_deref(),
            Some("???")
        );
    }
}

/// Тесты разбора/сравнения хоткеев и managed state (без Tauri-рантайма).
#[cfg(test)]
mod binding_tests {
    use super::*;

    #[test]
    fn parse_shortcuts_empty_pause_is_none() {
        let bindings = parse_shortcuts("Control+`", "");
        assert!(bindings.pause.is_none());
        assert!(bindings.trigger.is_some());
    }

    #[test]
    fn parse_shortcuts_parses_trigger_and_pause() {
        let bindings = parse_shortcuts("Control+`", "Alt+Space");
        assert!(bindings.trigger.is_some());
        assert!(bindings.pause.is_some());
        // Сравнение распарсенных Shortcut'ов: эквивалентная запись с другим регистром
        // модификатора даёт то же сочетание (строки Display при этом различаются).
        let same = parse_shortcuts("control+`", "");
        assert_eq!(bindings.trigger, same.trigger);
    }

    #[test]
    fn parse_shortcuts_strict_accepts_valid_and_empty_pause() {
        let bindings = parse_shortcuts_strict("Control+`", "").expect("валидная пара");
        assert!(bindings.trigger.is_some());
        assert!(bindings.pause.is_none());

        let with_pause = parse_shortcuts_strict("Control+`", "Alt+Space").expect("валидная пара с паузой");
        assert!(with_pause.trigger.is_some());
        assert!(with_pause.pause.is_some());
        // Наличие паузы не влияет на распарсенный trigger.
        assert_eq!(with_pause.trigger, bindings.trigger);
    }

    #[test]
    fn parse_shortcuts_strict_rejects_empty_trigger() {
        let err = parse_shortcuts_strict("", "Alt+Space").unwrap_err();
        assert!(err.contains("Не задана основная горячая клавиша"), "err: {err}");
    }

    #[test]
    fn parse_shortcuts_strict_rejects_invalid_trigger_and_pause() {
        let err = parse_shortcuts_strict("не-хоткей", "").unwrap_err();
        assert!(err.contains("Невалидная основная горячая клавиша"), "err: {err}");

        let err = parse_shortcuts_strict("Control+`", "не-хоткей").unwrap_err();
        assert!(err.contains("Невалидная горячая клавиша паузы"), "err: {err}");
    }

    #[test]
    fn parse_shortcuts_strict_rejects_equal_trigger_and_pause() {
        let err = parse_shortcuts_strict("Control+`", "Control+`").unwrap_err();
        assert!(err.contains("совпадает с основной"), "err: {err}");
    }

    #[test]
    fn hotkey_state_snapshot_and_replace() {
        let old = parse_shortcuts("Control+`", "");
        let state = HotkeyState::new(old);
        assert_eq!(state.snapshot(), old);

        let new = parse_shortcuts("Alt+Space", "Control+`");
        state.replace(new);
        assert_eq!(state.snapshot(), new);
        assert_ne!(state.snapshot(), old);
    }
}
