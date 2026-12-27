// crates/arcanaglyph-core/src/input.rs
//
// Вставка распознанного текста в активное окно.
//
// На Linux: ветвление по сессии.
//   Wayland — wl-copy + XDG RemoteDesktop portal (Shift+Insert).
//   X11    — arboard (clipboard) + enigo (Shift+Insert).
// На Windows: буфер обмена + Ctrl+V (SendInput-Unicode теряет символы в Edit-контролах).
// На macOS: буфер обмена + ⌘V (единое поведение со всеми ОС; посимвольный enigo.text()
// убран как основной способ — он медленный и ненадёжен в части приложений).
//
// Почему на X11 не enigo.text(): enigo на X11 для каждого не-ASCII символа
// делает XKB keysym remap (XChangeKeyboardMapping → XkbMapNotify по всем клиентам).
// На слабом CPU без AVX (Intel Celeron N5095) это даёт задержки 20-40с на 75 символов,
// фризит сессию и периодически портит часть символов из-за гонок раскладки.
// Clipboard + Shift+Insert использует только 2 стабильных keysym'а (Shift_L, Insert),
// которые есть в любой раскладке — никакого ремаппинга, вставка мгновенная.
//
// Linux-only зависимости (`ashpd`, `wl-copy`, `arboard`, evdev keycodes) изолированы
// за `cfg`, чтобы крейт компилировался под Windows/macOS без изменений.

use crate::error::ArcanaError;

/// Общее сообщение об ошибке создания Enigo (одинаково на всех платформах).
fn enigo_init_error<E: std::fmt::Display>(e: E) -> ArcanaError {
    ArcanaError::InputSimulation(format!("Не удалось создать Enigo: {}", e))
}

/// Вставляет текст туда, где стоит курсор.
pub async fn type_text(text: &str) -> Result<(), ArcanaError> {
    if text.is_empty() {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        if is_wayland() {
            type_text_wayland(text).await
        } else {
            type_text_x11(text).await
        }
    }

    #[cfg(target_os = "windows")]
    {
        // Вставка на Windows блокирующая (буфер обмена + SendInput) — уводим её
        // в пул блокирующих потоков, чтобы не держать async-исполнитель.
        // `text: &str` не 'static, поэтому в замыкание передаём владеющую копию.
        let text_owned = text.to_string();
        tokio::task::spawn_blocking(move || type_text_windows(&text_owned))
            .await
            .map_err(|e| ArcanaError::InputSimulation(format!("spawn_blocking (windows paste): {}", e)))?
    }

    #[cfg(target_os = "macos")]
    {
        // Вставка на macOS тоже блокирующая (буфер обмена + CGEvent) — уводим её
        // в пул блокирующих потоков, чтобы не держать async-исполнитель.
        // `text: &str` не 'static, поэтому в замыкание передаём владеющую копию.
        let text_owned = text.to_string();
        tokio::task::spawn_blocking(move || type_text_macos(&text_owned))
            .await
            .map_err(|e| ArcanaError::InputSimulation(format!("spawn_blocking (macos paste): {}", e)))?
    }
}

/// Windows: буфер обмена + Ctrl+V. Посимвольный `enigo.text()` на Windows
/// ненадёжен — классический Edit-control (Блокнот) теряет/искажает быстрый
/// поток SendInput-Unicode (в Word/RichEdit проходит, в Notepad — нет). Ctrl+V
/// из буфера работает одинаково во всех приложениях (как Shift+Insert на X11).
/// На Windows буфер «владеет» копией данных, поэтому Clipboard можно дропнуть
/// сразу — вставка переживёт закрытие хэндла.
#[cfg(target_os = "windows")]
fn type_text_windows(text: &str) -> Result<(), ArcanaError> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    {
        let mut cb = arboard::Clipboard::new()
            .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось открыть буфер обмена: {}", e)))?;
        cb.set_text(text.to_string())
            .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось скопировать в буфер: {}", e)))?;
    }

    // Небольшая пауза, чтобы буфер успел обновиться до Ctrl+V.
    const CLIPBOARD_SETTLE_MS: u64 = 30;
    std::thread::sleep(std::time::Duration::from_millis(CLIPBOARD_SETTLE_MS));

    let mut enigo = Enigo::new(&Settings::default()).map_err(enigo_init_error)?;
    enigo
        .key(Key::Control, Direction::Press)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка нажатия Ctrl: {}", e)))?;
    // VK_V (0x56) — раскладко-НЕзависимый virtual-key код физической клавиши V.
    // `Key::Unicode('v')` был раскладко-зависим: при русской (и любой не-латинской)
    // активной раскладке enigo не находил VK для символа 'v', фолбэчился в Unicode-
    // ввод буквы (лог: "Unable to enter the key as a virtual key / Falling back to
    // text") — Ctrl+V не срабатывал, в Блокнот печаталась голая «v», в Word — ничего.
    const VK_V: u32 = 0x56;
    enigo
        .key(Key::Other(VK_V), Direction::Click)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка V: {}", e)))?;
    enigo
        .key(Key::Control, Direction::Release)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка отпускания Ctrl: {}", e)))?;

    tracing::info!("Текст вставлен через буфер обмена + Ctrl+V ({} символов)", text.len());
    Ok(())
}

/// macOS: буфер обмена + ⌘V. Единое поведение со всеми ОС (как Windows):
/// посимвольный `enigo.text()` на macOS убран как основной способ — ⌘V из
/// буфера работает одинаково во всех приложениях. Буфер на macOS (NSPasteboard)
/// хранит копию данных, поэтому Clipboard arboard можно дропнуть сразу.
#[cfg(target_os = "macos")]
fn type_text_macos(text: &str) -> Result<(), ArcanaError> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    {
        let mut cb = arboard::Clipboard::new()
            .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось открыть буфер обмена: {}", e)))?;
        cb.set_text(text.to_string())
            .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось скопировать в буфер: {}", e)))?;
    }

    // Небольшая пауза, чтобы буфер успел обновиться до ⌘V.
    const CLIPBOARD_SETTLE_MS: u64 = 30;
    std::thread::sleep(std::time::Duration::from_millis(CLIPBOARD_SETTLE_MS));

    let mut enigo = Enigo::new(&Settings::default()).map_err(enigo_init_error)?;
    // Command (⌘) на macOS: enigo мапит Key::Meta → KeyCode::COMMAND и выставляет
    // CGEventFlagCommand на последующих событиях клавиш.
    enigo
        .key(Key::Meta, Direction::Press)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка нажатия Command: {}", e)))?;
    // kVK_ANSI_V = 0x09 — физический keycode клавиши V (раскладко-независимо);
    // Key::Unicode('v') ищет клавишу через текущую раскладку и промахивается
    // на не-латинской/нестандартной раскладке. Key::Other на macOS — это CGKeyCode.
    const KVK_ANSI_V: u32 = 0x09;
    enigo
        .key(Key::Other(KVK_ANSI_V), Direction::Click)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка V: {}", e)))?;
    enigo
        .key(Key::Meta, Direction::Release)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка отпускания Command: {}", e)))?;

    tracing::info!("Текст вставлен через буфер обмена + ⌘V ({} символов)", text.len());
    Ok(())
}

// =====================================================================
// Linux-only: общие импорты для Wayland/X11 путей
// =====================================================================

#[cfg(target_os = "linux")]
use std::process::Command;
#[cfg(target_os = "linux")]
use std::sync::OnceLock;
#[cfg(target_os = "linux")]
use tokio::sync::Mutex;

/// Определяет, работаем ли мы на Wayland.
/// Единственный источник истины — app-команда `is_wayland` делегирует сюда.
#[cfg(target_os = "linux")]
pub fn is_wayland() -> bool {
    const SESSION_TYPE_ENV: &str = "XDG_SESSION_TYPE";
    const WAYLAND_SESSION: &str = "wayland";
    std::env::var(SESSION_TYPE_ENV)
        .map(|v| v == WAYLAND_SESSION)
        .unwrap_or(false)
}

// =====================================================================
// Linux X11: arboard (clipboard) + enigo (Shift+Insert)
// =====================================================================

/// Глобальный Clipboard arboard. arboard на X11 держит фоновый поток,
/// который отвечает на SelectionRequest от целевого приложения. Если уронить
/// Clipboard, поток умрёт и приложение не сможет прочитать данные. Поэтому
/// держим инстанс на всё время жизни процесса.
#[cfg(target_os = "linux")]
static X11_CLIPBOARD: OnceLock<std::sync::Mutex<Option<arboard::Clipboard>>> = OnceLock::new();

/// Копирует текст в X11 CLIPBOARD и PRIMARY selections через arboard. Блокирующая
/// (arboard sync) — вызывать внутри `spawn_blocking`. Вынесено из `type_text_x11`.
/// ⛔ X11-механизм: arboard + Shift+Insert (плагин input-platform-insertion), НЕ `enigo.text()`.
#[cfg(target_os = "linux")]
fn copy_to_x11_clipboards(text: String) -> Result<(), ArcanaError> {
    use arboard::{LinuxClipboardKind, SetExtLinux};

    let mutex = X11_CLIPBOARD.get_or_init(|| std::sync::Mutex::new(None));
    let mut guard = mutex
        .lock()
        .map_err(|e| ArcanaError::InputSimulation(format!("X11 clipboard mutex poisoned: {}", e)))?;

    if guard.is_none() {
        *guard = Some(
            arboard::Clipboard::new()
                .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось инициализировать clipboard: {}", e)))?,
        );
    }
    let cb = guard
        .as_mut()
        .ok_or_else(|| ArcanaError::InputSimulation("clipboard не инициализирован".to_string()))?;

    // CLIPBOARD selection — Ctrl+V и Shift+Insert в GTK/Qt/WebKit GUI.
    cb.set_text(text.clone())
        .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось скопировать в clipboard: {}", e)))?;
    // PRIMARY selection — Shift+Insert в xterm/urxvt/некоторых терминалах
    // вставляет именно из PRIMARY, не из CLIPBOARD.
    cb.set()
        .clipboard(LinuxClipboardKind::Primary)
        .text(text)
        .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось скопировать в primary: {}", e)))?;
    Ok(())
}

/// Отправляет Shift+Insert через enigo — вставка из selection в активное окно.
/// В отличие от `.text()` здесь только 2 стабильных keysym'а: никакого XKB-ремаппинга,
/// мгновенно даже на N5095. Блокирующая — вызывать внутри `spawn_blocking`. Вынесено
/// из `type_text_x11`.
#[cfg(target_os = "linux")]
fn send_shift_insert() -> Result<(), ArcanaError> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    let mut enigo = Enigo::new(&Settings::default()).map_err(enigo_init_error)?;
    enigo
        .key(Key::Shift, Direction::Press)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка нажатия Shift: {}", e)))?;
    enigo
        .key(Key::Insert, Direction::Click)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка Insert: {}", e)))?;
    enigo
        .key(Key::Shift, Direction::Release)
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка отпускания Shift: {}", e)))?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn type_text_x11(text: &str) -> Result<(), ArcanaError> {
    let text_owned = text.to_string();
    let len = text_owned.len();

    // arboard блокирующий — копируем selections в spawn_blocking.
    tokio::task::spawn_blocking(move || copy_to_x11_clipboards(text_owned))
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("spawn_blocking (clipboard): {}", e)))??;

    // Небольшая пауза, чтобы X-сервер успел зарегистрировать смену владельца selection.
    const CLIPBOARD_SETTLE_MS: u64 = 30;
    tokio::time::sleep(std::time::Duration::from_millis(CLIPBOARD_SETTLE_MS)).await;

    // Shift+Insert через enigo (блокирующий) — вставка из selection.
    tokio::task::spawn_blocking(send_shift_insert)
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("spawn_blocking (paste): {}", e)))??;

    tracing::info!(
        "Текст вставлен в активное окно через clipboard + Shift+Insert ({} символов)",
        len
    );
    Ok(())
}

// =====================================================================
// Linux Wayland: XDG RemoteDesktop portal + wl-copy
// =====================================================================

/// Состояние RemoteDesktop сессии (переиспользуется между вызовами)
#[cfg(target_os = "linux")]
struct RdSession {
    proxy: ashpd::desktop::remote_desktop::RemoteDesktop,
    session: ashpd::desktop::Session<ashpd::desktop::remote_desktop::RemoteDesktop>,
}

/// Глобальная сессия RemoteDesktop (создаётся один раз)
#[cfg(target_os = "linux")]
static RD_SESSION: OnceLock<Mutex<Option<RdSession>>> = OnceLock::new();

/// Путь к файлу с restore_token для сохранения разрешения между запусками
#[cfg(target_os = "linux")]
fn restore_token_path() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("com", "arcanaglyph", "ArcanaGlyph")
        .map(|dirs| dirs.data_dir().join("rd_restore_token"))
}

/// Загружает restore_token из файла
#[cfg(target_os = "linux")]
async fn load_restore_token() -> Option<String> {
    let path = restore_token_path()?;
    tokio::fs::read_to_string(&path).await.ok().filter(|s| !s.is_empty())
}

/// Сохраняет restore_token в файл с правами 0600 (доступ только владельцу).
///
/// `mode(0o600)` действует только при создании файла, поэтому права
/// выставляются ещё раз через `set_permissions`: файл, успевший полежать
/// с дефолтными 0644, тоже будет исправлен (CWE-732).
#[cfg(target_os = "linux")]
async fn save_restore_token(token: &str) {
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::AsyncWriteExt;

    // Права restore-token: доступ только владельцу.
    const RESTORE_TOKEN_MODE: u32 = 0o600;

    if let Some(path) = restore_token_path() {
        if let Some(parent) = path.parent()
            && let Err(e) = tokio::fs::create_dir_all(parent).await
        {
            tracing::warn!("Не удалось создать каталог для restore-token: {}", e);
        }
        let result = async {
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(RESTORE_TOKEN_MODE)
                .open(&path)
                .await?;
            file.write_all(token.as_bytes()).await?;
            file.set_permissions(std::fs::Permissions::from_mode(RESTORE_TOKEN_MODE))
                .await
        }
        .await;
        if let Err(e) = result {
            tracing::warn!("Не удалось сохранить restore-token: {}", e);
        }
    }
}

/// Существует ли сохранённый restore_token RemoteDesktop сессии.
/// На X11 / non-Linux всегда true (там portal не нужен).
pub fn has_restore_token() -> bool {
    #[cfg(target_os = "linux")]
    {
        restore_token_path().map(|p| p.exists()).unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Вероятно ли потребуется portal-popup при первом нажатии Ctrl+Ё.
/// Условие: Linux + Wayland + нет сохранённого restore_token.
/// UI использует это, чтобы показать пользователю предупреждение однократно.
pub fn needs_portal_grant() -> bool {
    #[cfg(target_os = "linux")]
    {
        is_wayland() && !has_restore_token()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Eager-инициализация XDG RemoteDesktop сессии. После успеха popup
/// больше не появится — restore_token сохранён и будет переиспользован.
/// Используется CLI-флагом `arcanaglyph --grant-portal` из install.sh:
/// popup всплывает в момент инсталляции (где пользователь ожидает диалогов),
/// а не при первом Ctrl+Ё внутри приложения.
/// На X11 / non-Linux — noop, возвращает Ok(()).
pub async fn warmup_remote_desktop() -> Result<(), ArcanaError> {
    #[cfg(target_os = "linux")]
    {
        if !is_wayland() {
            return Ok(());
        }
        let mutex = RD_SESSION.get_or_init(|| Mutex::new(None));
        let mut guard = mutex.lock().await;
        if guard.is_some() {
            return Ok(());
        }
        let session = init_rd_session().await?;
        *guard = Some(session);
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(())
    }
}

/// Инициализирует RemoteDesktop сессию.
/// При первом вызове GNOME покажет диалог подтверждения.
/// При последующих запусках используется сохранённый restore_token.
#[cfg(target_os = "linux")]
async fn init_rd_session() -> Result<RdSession, ArcanaError> {
    use ashpd::desktop::PersistMode;
    use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
    use ashpd::enumflags2::BitFlags;

    tracing::info!("Инициализация XDG RemoteDesktop сессии...");

    let proxy = RemoteDesktop::new()
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось подключиться к RemoteDesktop порталу: {}", e)))?;

    let session = proxy
        .create_session(Default::default())
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось создать RemoteDesktop сессию: {}", e)))?;

    // Загружаем сохранённый токен для восстановления без диалога
    let restore_token = load_restore_token().await;
    let mut opts = SelectDevicesOptions::default()
        .set_devices(BitFlags::from(DeviceType::Keyboard))
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    if let Some(ref token) = restore_token {
        tracing::info!("Восстанавливаю RemoteDesktop сессию из сохранённого токена");
        opts = opts.set_restore_token(token.as_str());
    }

    proxy
        .select_devices(&session, opts)
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось выбрать устройства: {}", e)))?;

    let response = proxy
        .start(&session, None, Default::default())
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось запустить RemoteDesktop сессию: {}", e)))?
        .response()
        .map_err(|e| ArcanaError::InputSimulation(format!("Пользователь отклонил запрос RemoteDesktop: {}", e)))?;

    // Сохраняем новый restore_token для будущих запусков
    if let Some(token) = response.restore_token() {
        save_restore_token(token).await;
        tracing::info!("RemoteDesktop restore_token сохранён");
    }

    tracing::info!("RemoteDesktop сессия успешно создана");
    Ok(RdSession { proxy, session })
}

/// Симулирует Shift+Insert через XDG RemoteDesktop portal.
/// Shift+Insert — универсальная вставка из clipboard на Linux,
/// работает и в терминалах, и в GUI-приложениях (GTK, Qt, браузеры).
#[cfg(target_os = "linux")]
async fn simulate_paste(rd: &RdSession) -> Result<(), ArcanaError> {
    use ashpd::desktop::remote_desktop::KeyState;

    // KEY_LEFTSHIFT = 42, KEY_INSERT = 110 (Linux evdev keycodes)
    const SHIFT: i32 = 42;
    const INSERT: i32 = 110;

    rd.proxy
        .notify_keyboard_keycode(&rd.session, SHIFT, KeyState::Pressed, Default::default())
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка нажатия Shift: {}", e)))?;
    rd.proxy
        .notify_keyboard_keycode(&rd.session, INSERT, KeyState::Pressed, Default::default())
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка нажатия Insert: {}", e)))?;
    rd.proxy
        .notify_keyboard_keycode(&rd.session, INSERT, KeyState::Released, Default::default())
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка отпускания Insert: {}", e)))?;
    rd.proxy
        .notify_keyboard_keycode(&rd.session, SHIFT, KeyState::Released, Default::default())
        .await
        .map_err(|e| ArcanaError::InputSimulation(format!("Ошибка отпускания Shift: {}", e)))?;

    Ok(())
}

/// Копирует текст в Wayland clipboard (CLIPBOARD + PRIMARY selection) через wl-copy.
/// PRIMARY нужен потому что Shift+Insert в некоторых терминалах вставляет из PRIMARY.
#[cfg(target_os = "linux")]
fn copy_to_clipboard(text: &str) -> Result<(), ArcanaError> {
    use std::io::Write;

    // CLIPBOARD (основной буфер)
    let mut child = Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            ArcanaError::InputSimulation(format!(
                "Не удалось запустить wl-copy: {} (установите: sudo apt install wl-clipboard)",
                e
            ))
        })?;
    if let Some(stdin) = child.stdin.as_mut() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось передать текст в wl-copy: {}", e)))?;
    }
    child
        .wait()
        .map_err(|e| ArcanaError::InputSimulation(format!("wl-copy завершился с ошибкой: {}", e)))?;

    // PRIMARY selection (буфер выделения, используется Shift+Insert в некоторых терминалах)
    let mut child_primary = Command::new("wl-copy")
        .arg("--primary")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| ArcanaError::InputSimulation(format!("Не удалось запустить wl-copy --primary: {}", e)))?;
    if let Some(stdin) = child_primary.stdin.as_mut() {
        stdin.write_all(text.as_bytes()).map_err(|e| {
            ArcanaError::InputSimulation(format!("Не удалось передать текст в wl-copy --primary: {}", e))
        })?;
    }
    child_primary
        .wait()
        .map_err(|e| ArcanaError::InputSimulation(format!("wl-copy --primary завершился с ошибкой: {}", e)))?;

    Ok(())
}

/// Вставка через clipboard на Wayland: wl-copy → XDG RemoteDesktop Ctrl+V
#[cfg(target_os = "linux")]
async fn type_text_wayland(text: &str) -> Result<(), ArcanaError> {
    // Копируем текст в clipboard
    copy_to_clipboard(text)?;

    // Небольшая пауза, чтобы clipboard успел обновиться
    const CLIPBOARD_SETTLE_MS: u64 = 50;
    tokio::time::sleep(std::time::Duration::from_millis(CLIPBOARD_SETTLE_MS)).await;

    // Симулируем Ctrl+V через RemoteDesktop portal
    let mutex = RD_SESSION.get_or_init(|| Mutex::new(None));
    let mut guard = mutex.lock().await;

    // Если сессии нет — создаём новую
    if guard.is_none() {
        match init_rd_session().await {
            Ok(session) => *guard = Some(session),
            Err(e) => {
                tracing::warn!(
                    "RemoteDesktop недоступен: {}. Текст скопирован в буфер — нажмите Ctrl+V.",
                    e
                );
                return Ok(());
            }
        }
    }

    if let Some(rd) = guard.as_ref() {
        if let Err(e) = simulate_paste(rd).await {
            tracing::warn!("Ошибка RemoteDesktop: {}. Пересоздаю сессию...", e);
            *guard = None;
            tracing::info!("Текст скопирован в буфер обмена — нажмите Ctrl+V для вставки");
        } else {
            tracing::info!("Текст вставлен через RemoteDesktop ({} символов)", text.len());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    //! Покрываем чистые предикаты (`is_wayland`, `has_restore_token`,
    //! `needs_portal_grant`) и ранние выходы (`type_text("")`, warmup на X11).
    //! Реальная вставка, портал и wl-copy требуют живого окружения → live-verify.
    use super::*;

    /// Mutex, сериализующий тесты, которые меняют переменные окружения процесса:
    /// `set_var` глобальна, параллельные env-тесты гонялись бы друг с другом.
    #[cfg(target_os = "linux")]
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Временная подмена env-переменной с восстановлением прежнего значения на
    /// `Drop` (в том числе при панике теста). Вызывать только под `ENV_LOCK`.
    #[cfg(target_os = "linux")]
    struct EnvGuard {
        key: &'static str,
        original: Option<std::ffi::OsString>,
    }

    #[cfg(target_os = "linux")]
    impl EnvGuard {
        fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let original = std::env::var_os(key);
            // SAFETY: все тесты, меняющие env, держат ENV_LOCK, окно подмены
            // минимально; параллельные читатели env проверяют лишь форму путей.
            unsafe { std::env::set_var(key, value) };
            Self { key, original }
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // SAFETY: см. EnvGuard::set.
            unsafe {
                match &self.original {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    /// Временный каталог под тест (без dev-зависимости `tempfile`).
    #[cfg(target_os = "linux")]
    fn temp_dir(test_id: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("arcanaglyph_input_test_{}_{}", test_id, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("временный каталог");
        dir
    }

    /// Пустой текст — ранний `Ok` до платформенных веток: ни clipboard, ни enigo,
    /// ни портала не трогаем.
    #[tokio::test]
    async fn test_type_text_empty_is_noop() {
        assert!(type_text("").await.is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_is_wayland_reads_xdg_session_type() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = EnvGuard::set("XDG_SESSION_TYPE", "x11");
        // SAFETY: держим ENV_LOCK; EnvGuard восстановит исходное значение.
        unsafe { std::env::set_var("XDG_SESSION_TYPE", "wayland") };
        assert!(is_wayland());
        unsafe { std::env::set_var("XDG_SESSION_TYPE", "x11") };
        assert!(!is_wayland());
        unsafe { std::env::remove_var("XDG_SESSION_TYPE") };
        assert!(!is_wayland(), "незаданная переменная → не Wayland");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_has_restore_token_follows_token_file() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_dir("token");
        let _env = EnvGuard::set("XDG_DATA_HOME", &dir);

        let token_path = restore_token_path().expect("ProjectDirs под XDG_DATA_HOME");
        assert!(
            token_path.starts_with(&dir),
            "токен живёт под XDG_DATA_HOME: {:?}",
            token_path
        );
        assert!(!has_restore_token(), "файла токена ещё нет");
        std::fs::create_dir_all(token_path.parent().expect("parent")).expect("каталог токена");
        std::fs::write(&token_path, b"token").expect("запись токена");
        assert!(has_restore_token(), "файл токена существует");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Права файла restore-token (CWE-732): новый файл создаётся 0600,
    /// а уже лежащий с дефолтными 0644 исправляется при следующей записи.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_save_restore_token_permissions_0600() {
        use std::os::unix::fs::PermissionsExt;

        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_dir("token_perms");
        let _env = EnvGuard::set("XDG_DATA_HOME", &dir);

        let token_path = restore_token_path().expect("ProjectDirs под XDG_DATA_HOME");
        let read_mode = || {
            std::fs::metadata(&token_path)
                .expect("метаданные токена")
                .permissions()
                .mode()
                & 0o777
        };

        // block_on, а не #[tokio::test]: std-MutexGuard нельзя держать через await.
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("текущий tokio runtime");

        // Нового файла нет: создаётся сразу с правами владельца.
        rt.block_on(save_restore_token("token-1"));
        assert_eq!(read_mode(), 0o600, "новый restore-token создаётся с 0600");

        // Файл уже лежит с дефолтными 0644: mode(0o600) при создании его не
        // исправит, поэтому проверяем именно set_permissions для существующего.
        std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o644)).expect("chmod 0644");
        rt.block_on(save_restore_token("token-2"));
        assert_eq!(read_mode(), 0o600, "существующий restore-token с 0644 исправляется");
        assert_eq!(
            std::fs::read_to_string(&token_path).expect("чтение токена"),
            "token-2",
            "токен перезаписан"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_needs_portal_grant_only_on_wayland_without_token() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_dir("portal_grant");
        let _data = EnvGuard::set("XDG_DATA_HOME", &dir);
        let _session = EnvGuard::set("XDG_SESSION_TYPE", "wayland");

        // Wayland + нет токена → грант нужен.
        assert!(needs_portal_grant());
        // Токен появился → грант не нужен.
        let token_path = restore_token_path().expect("ProjectDirs под XDG_DATA_HOME");
        std::fs::create_dir_all(token_path.parent().expect("parent")).expect("каталог токена");
        std::fs::write(&token_path, b"token").expect("запись токена");
        assert!(!needs_portal_grant());
        // X11 → не нужен даже без токена.
        std::fs::remove_file(&token_path).expect("удаление токена");
        // SAFETY: держим ENV_LOCK.
        unsafe { std::env::set_var("XDG_SESSION_TYPE", "x11") };
        assert!(!needs_portal_grant());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// На X11 warmup не трогает ни портал, ни мьютекс RD-сессии и сразу даёт `Ok`.
    /// Wayland-ветка (реальный портал) требует живого окружения → live-verify.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_warmup_remote_desktop_noop_on_x11() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::set("XDG_SESSION_TYPE", "x11");
        // block_on, а не #[tokio::test]: std-MutexGuard нельзя держать через await.
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("текущий tokio runtime");
        let result = rt.block_on(warmup_remote_desktop());
        assert!(result.is_ok(), "на X11 warmup — noop Ok");
    }
}
