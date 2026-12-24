// crates/arcanaglyph-app/src/setup/bootstrap.rs
//
// Подготовка окружения до старта Tauri: выбор libonnxruntime.so для ORT,
// установка g_prgname (WM_CLASS для GNOME Dash), autostart .desktop файл,
// очистка legacy-скриптов ag-trigger/ag-pause, CLI-подкоманды
// `arcanaglyph --grant-portal` и `arcanaglyph --trigger`/`--pause`.

#[cfg(target_os = "linux")]
use arcanaglyph_core::CoreConfig;

/// Имя env-переменной, которой `ort` указывают путь к libonnxruntime/onnxruntime.dll.
#[cfg(any(target_os = "linux", target_os = "windows"))]
const ORT_DYLIB_PATH_ENV: &str = "ORT_DYLIB_PATH";

/// Имя приложения/бинаря для fallback-пути автозапуска.
#[cfg(target_os = "linux")]
const APP_NAME: &str = "arcanaglyph";

/// C-литерал имени приложения для glib `g_set_prgname` (NUL-терминатор на компиляции).
#[cfg(target_os = "linux")]
const APP_NAME_C: &std::ffi::CStr = c"arcanaglyph";

/// Путь к бинарю для строки `Exec=` в autostart .desktop. Установленная `.deb`:
/// стабильный wrapper `/usr/bin/arcanaglyph` (сам выбирает avx/noavx по CPU).
/// Dev (`make run`): `current_exe()` (target/debug/...). Через один лишь
/// `current_exe()` нельзя: при сохранении галочки в dev-режиме путь залипал на
/// `target/debug`, и после установки `.deb` автозапуск вёл на несуществующий
/// dev-бинарь (тот же класс, что был у GNOME-хоткеев со скриптами).
#[cfg(target_os = "linux")]
fn autostart_exec_path() -> String {
    // Стабильный путь wrapper'а из установленного .deb.
    const INSTALLED_BIN_PATH: &str = "/usr/bin/arcanaglyph";
    let installed = std::path::Path::new(INSTALLED_BIN_PATH);
    if installed.exists() {
        return INSTALLED_BIN_PATH.to_string();
    }
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| APP_NAME.to_string())
}

/// Содержимое autostart-файла `.desktop`. Чистая функция: проверяется юнитом
/// без диска и без env процесса.
#[cfg(target_os = "linux")]
fn autostart_desktop_entry(exec_path: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ArcanaGlyph\n\
         Comment=Голосовой ввод текста\n\
         Exec={}\n\
         Icon=arcanaglyph\n\
         Terminal=false\n\
         Categories=Utility;Audio;\n\
         X-GNOME-Autostart-enabled=true\n",
        exec_path
    )
}

/// Включает автозапуск: создаёт каталог и пишет `.desktop` с путём к бинарю.
#[cfg(target_os = "linux")]
fn enable_autostart_file(autostart_dir: &std::path::Path, desktop_file: &std::path::Path) {
    // Ошибку создания каталога не логируем отдельно: запись файла ниже
    // вернёт её с контекстом.
    let _ = std::fs::create_dir_all(autostart_dir);

    let content = autostart_desktop_entry(&autostart_exec_path());

    if let Err(e) = std::fs::write(desktop_file, content) {
        tracing::warn!("Не удалось создать autostart: {}", e);
    } else {
        tracing::info!("Автозапуск включён: {}", desktop_file.display());
    }
}

/// Выключает автозапуск: удаляет `.desktop`, если он есть.
#[cfg(target_os = "linux")]
fn disable_autostart_file(desktop_file: &std::path::Path) {
    if !desktop_file.exists() {
        return;
    }
    if let Err(e) = std::fs::remove_file(desktop_file) {
        tracing::warn!("Не удалось удалить autostart {}: {}", desktop_file.display(), e);
    } else {
        tracing::info!("Автозапуск отключён");
    }
}

/// Управляет автозапуском через .desktop файл в ~/.config/autostart/
#[cfg(target_os = "linux")]
pub(crate) fn set_autostart(enabled: bool) {
    let home = match std::env::var("HOME") {
        Ok(h) => std::path::PathBuf::from(h),
        Err(_) => return,
    };
    let autostart_dir = home.join(".config/autostart");
    let desktop_file = autostart_dir.join("arcanaglyph.desktop");

    if enabled {
        enable_autostart_file(&autostart_dir, &desktop_file);
    } else {
        disable_autostart_file(&desktop_file);
    }
}

/// Включает автозапуск на Windows: пишет путь к exe в значение ключа Run.
#[cfg(target_os = "windows")]
fn enable_windows_autostart(run: &winreg::RegKey, value_name: &str) {
    let exe = match std::env::current_exe() {
        Ok(p) => p.display().to_string(),
        Err(e) => {
            tracing::warn!("Автозапуск: не удалось определить путь к .exe: {}", e);
            return;
        }
    };
    let value = format!("\"{}\"", exe);
    if let Err(e) = run.set_value(value_name, &value) {
        tracing::warn!("Автозапуск: не удалось записать ключ реестра: {}", e);
    } else {
        tracing::info!("Автозапуск включён (реестр Run): {}", value);
    }
}

/// Выключает автозапуск на Windows: удаляет значение из ключа Run.
#[cfg(target_os = "windows")]
fn disable_windows_autostart(run: &winreg::RegKey, value_name: &str) {
    // delete_value на отсутствующем значении возвращает NotFound — это не ошибка.
    match run.delete_value(value_name) {
        Ok(()) => tracing::info!("Автозапуск отключён (реестр Run)"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("Автозапуск: не удалось удалить ключ реестра: {}", e),
    }
}

/// Автозапуск на Windows: значение в `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
/// `current_exe()` здесь корректен — на Windows один бинарь (NSIS-установщик, без
/// avx/noavx wrapper'а как на Linux). Путь в кавычках: `Program Files` содержит пробелы.
#[cfg(target_os = "windows")]
pub(crate) fn set_autostart(enabled: bool) {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "ArcanaGlyph";

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let run = match hkcu.create_subkey(RUN_KEY) {
        Ok((key, _)) => key,
        Err(e) => {
            tracing::warn!("Автозапуск: не удалось открыть ключ реестра Run: {}", e);
            return;
        }
    };

    if enabled {
        enable_windows_autostart(&run, VALUE_NAME);
    } else {
        disable_windows_autostart(&run, VALUE_NAME);
    }
}

/// Автозапуск на macOS: LaunchAgent plist в `~/Library/LaunchAgents/`.
/// `current_exe()` указывает на бинарь внутри `.app/Contents/MacOS/` — корректный
/// `ProgramArguments[0]` для launchd. НЕ протестировано на железе (нет своего Mac);
/// ветка изолирована `#[cfg]`, на Linux/Windows не компилируется и не влияет.
#[cfg(target_os = "macos")]
pub(crate) fn set_autostart(enabled: bool) {
    let home = match std::env::var("HOME") {
        Ok(h) => std::path::PathBuf::from(h),
        Err(_) => return,
    };
    let agents_dir = home.join("Library/LaunchAgents");
    // Label = bundle identifier из tauri.conf.json (com.arcanaglyph.dev).
    let plist_file = agents_dir.join("com.arcanaglyph.dev.plist");

    if enabled {
        let exe = match std::env::current_exe() {
            Ok(p) => p.display().to_string(),
            Err(e) => {
                tracing::warn!("Автозапуск: не удалось определить путь к бинарю: {}", e);
                return;
            }
        };
        // Ошибку создания каталога не логируем отдельно: запись plist ниже
        // вернёт её с контекстом.
        let _ = std::fs::create_dir_all(&agents_dir);

        let content = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>\n\
             \t<string>com.arcanaglyph.dev</string>\n\
             \t<key>ProgramArguments</key>\n\
             \t<array>\n\
             \t\t<string>{}</string>\n\
             \t</array>\n\
             \t<key>RunAtLoad</key>\n\
             \t<true/>\n\
             </dict>\n\
             </plist>\n",
            exe
        );

        if let Err(e) = std::fs::write(&plist_file, content) {
            tracing::warn!("Не удалось создать LaunchAgent: {}", e);
        } else {
            tracing::info!("Автозапуск включён: {}", plist_file.display());
        }
    } else if plist_file.exists() {
        if let Err(e) = std::fs::remove_file(&plist_file) {
            tracing::warn!("Не удалось удалить LaunchAgent {}: {}", plist_file.display(), e);
        } else {
            tracing::info!("Автозапуск отключён");
        }
    }
}

// Прочие ОС (не linux/windows/macos): автозапуск не реализован — no-op,
// чтобы безусловный вызов из save_config компилировался на любой платформе.
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub(crate) fn set_autostart(_enabled: bool) {}

/// Удаляет legacy-скрипты ag-trigger/ag-pause, оставшиеся от прежнего механизма
/// (GNOME-хоткей → bash-скрипт → `nc` → UDP :9002). Теперь хоткей запускает
/// `arcanaglyph --trigger` напрямую (см. `send_trigger_and_exit` + Unix-сокет в
/// `events.rs`), поэтому скрипты больше не нужны. Чистим при старте, чтобы у
/// обновившихся пользователей не осталось мёртвых файлов.
#[cfg(target_os = "linux")]
pub(crate) fn cleanup_legacy_scripts() {
    let Some(bin_dir) = CoreConfig::scripts_dir() else {
        return;
    };
    cleanup_legacy_scripts_in(&bin_dir);
}

/// Файловая часть `cleanup_legacy_scripts`: каталог передан явно, поэтому
/// проверяется юнитом на tempfile-каталоге без глобального env процесса.
#[cfg(target_os = "linux")]
fn cleanup_legacy_scripts_in(bin_dir: &std::path::Path) {
    // Имена legacy-скриптов прежнего механизма UDP-триггера.
    const LEGACY_SCRIPTS: [&str; 2] = ["ag-trigger", "ag-pause"];
    for name in LEGACY_SCRIPTS {
        let path = bin_dir.join(name);
        if path.exists() && std::fs::remove_file(&path).is_ok() {
            tracing::info!("Удалён legacy-скрипт: {}", path.display());
        }
    }
    // Директорию scripts/ удаляем, только если пуста (не трогаем чужие файлы);
    // ошибка (не пуста / уже нет) ожидаема и ничего не ломает.
    let _ = std::fs::remove_dir(bin_dir);
}

// На Windows/macOS legacy-скриптов не было — no-op.
#[cfg(not(target_os = "linux"))]
pub(crate) fn cleanup_legacy_scripts() {}

/// Клиентская часть IPC-триггера. Запускается нативным GNOME-хоткеем как
/// `arcanaglyph --trigger` / `--pause`: подключается к Unix-сокету основного
/// процесса, шлёт одну датаграмму ("trigger" | "pause") и сразу завершается —
/// НЕ поднимая Tauri/трей/engine/ORT. Вызывать из `main()` ДО любой инициализации.
#[cfg(target_os = "linux")]
pub(crate) fn send_trigger_and_exit(command: &str) -> ! {
    use std::os::unix::net::UnixDatagram;

    let code = match CoreConfig::trigger_socket_path() {
        Some(path) => match UnixDatagram::unbound().and_then(|s| s.send_to(command.as_bytes(), &path)) {
            Ok(_) => 0,
            Err(e) => {
                eprintln!("arcanaglyph --{command}: не удалось отправить триггер ({e}) — приложение запущено?");
                1
            }
        },
        None => {
            eprintln!("arcanaglyph --{command}: не удалось определить путь IPC-сокета");
            1
        }
    };
    std::process::exit(code);
}

/// Выбирает путь к `libonnxruntime.so` для load-dynamic backend ORT и записывает его в
/// `ORT_DYLIB_PATH`. ВАЖНО: вызывать ДО первого касания `ort` (первый вызов —
/// `Session::builder()` в `gigaam/transcriber.rs`). Не имеет эффекта если ORT_DYLIB_PATH
/// уже выставлена (например, Makefile при `make run`).
///
/// Приоритет:
/// 1. `ORT_DYLIB_PATH` в env — оставляем как есть (dev override).
/// 2. `/usr/local/lib/libonnxruntime.so` — self-build пользователя (десктоп с самосборкой ORT).
/// 3. Bundled в `.deb` — `/usr/lib/arcanaglyph/libonnxruntime-{avx2,noavx}.so`,
///    выбор по runtime AVX-detection.
///
/// Если ничего не нашли — оставляем env пустой и ort попробует системный dlopen
/// (LD_LIBRARY_PATH, /usr/lib, /etc/ld.so.cache). Это путь dev-сборки на машине без
/// нашего pre-arrangement'а — fallback логика ничего не ломает.
#[cfg(target_os = "linux")]
pub fn setup_ort_dylib_path() {
    use std::path::Path;

    let local_lib = Path::new("/usr/local/lib/libonnxruntime.so");
    #[cfg(target_arch = "x86_64")]
    let bundled = if std::is_x86_feature_detected!("avx") {
        "/usr/lib/arcanaglyph/libonnxruntime-avx2.so"
    } else {
        "/usr/lib/arcanaglyph/libonnxruntime-noavx.so"
    };
    #[cfg(not(target_arch = "x86_64"))]
    let bundled = "/usr/lib/arcanaglyph/libonnxruntime.so";

    match choose_ort_dylib(
        std::env::var_os(ORT_DYLIB_PATH_ENV).is_some(),
        local_lib,
        Path::new(bundled),
    ) {
        OrtDylibSource::AlreadySet => {
            tracing::info!(
                "ORT_DYLIB_PATH = {} (взят из env)",
                std::env::var(ORT_DYLIB_PATH_ENV).unwrap_or_default()
            );
        }
        OrtDylibSource::LocalBuild(path) => {
            // SAFETY: вызывается в main() до спавна тредов, до загрузки ort.
            unsafe { std::env::set_var(ORT_DYLIB_PATH_ENV, path) };
            tracing::info!("ORT_DYLIB_PATH = {} (self-build override)", path.display());
        }
        OrtDylibSource::Bundled(path) => {
            // SAFETY: вызывается в main() до спавна тредов, до загрузки ort.
            unsafe { std::env::set_var(ORT_DYLIB_PATH_ENV, path) };
            tracing::info!("ORT_DYLIB_PATH = {} (bundled .deb)", path.display());
        }
        OrtDylibSource::NotFound => {
            tracing::warn!(
                "ORT_DYLIB_PATH не выставлена и libonnxruntime.so не найдена ни в /usr/local/lib, \
                 ни в /usr/lib/arcanaglyph. ORT попробует загрузить через системный dlopen — \
                 если в LD_LIBRARY_PATH нет нужной либы, GigaAM/Qwen3-ASR упадут при инициализации."
            );
        }
    }
}

/// Источник `libonnxruntime.so` для `ORT_DYLIB_PATH` на Linux. Явный тип вместо
/// `Option<&Path>`: «уже выставлена» и «ничего не нашли» отличаются только
/// логированием, но различать их нужно вызывающему.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
enum OrtDylibSource<'a> {
    /// `ORT_DYLIB_PATH` уже в env (dev override / Makefile) — не перезаписываем.
    AlreadySet,
    /// `/usr/local/lib/libonnxruntime.so` — самосборка пользователя.
    LocalBuild(&'a std::path::Path),
    /// bundled-либа из `.deb`.
    Bundled(&'a std::path::Path),
    /// Ничего не нашли: env остаётся пустой, ORT попробует системный dlopen.
    NotFound,
}

/// Чистое решение о приоритете источников (env → self-build → bundled).
/// Существование файлов передано аргументами: тестируется без env и без диска.
#[cfg(target_os = "linux")]
fn choose_ort_dylib<'a>(
    env_set: bool,
    local_lib: &'a std::path::Path,
    bundled: &'a std::path::Path,
) -> OrtDylibSource<'a> {
    if env_set {
        return OrtDylibSource::AlreadySet;
    }
    if local_lib.exists() {
        return OrtDylibSource::LocalBuild(local_lib);
    }
    if bundled.exists() {
        return OrtDylibSource::Bundled(bundled);
    }
    OrtDylibSource::NotFound
}

/// Windows-аналог: выбирает `onnxruntime.dll` для load-dynamic backend ORT.
/// Зеркалит Linux-логику, но под раскладку NSIS-инсталлятора.
///
/// Приоритет:
/// 1. `ORT_DYLIB_PATH` в env — оставляем как есть (dev override / `cargo run`).
/// 2. `onnxruntime.dll` рядом с exe — стандартное место для DLL на Windows
///    (загрузчик и так нашёл бы её сам, но выставляем явно для предсказуемости).
/// 3. `libs/onnxruntime.dll` рядом с exe — раскладка Tauri-ресурса
///    (`bundle.resources = ["libs/onnxruntime.dll"]` в `tauri.windows.conf.json`).
/// 4. `resources/libs/onnxruntime.dll` — запасной вариант, если Tauri положит
///    ресурсы в поддиректорию `resources/`.
///
/// Если ничего не нашли — оставляем env пустой, ORT попробует загрузить DLL
/// из системного PATH (то же поведение, что dlopen на Linux).
#[cfg(target_os = "windows")]
pub fn setup_ort_dylib_path() {
    use std::path::PathBuf;

    if std::env::var_os(ORT_DYLIB_PATH_ENV).is_some() {
        tracing::info!(
            "ORT_DYLIB_PATH = {} (взят из env)",
            std::env::var(ORT_DYLIB_PATH_ENV).unwrap_or_default()
        );
        return;
    }

    let exe_dir = match std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) {
        Some(dir) => dir,
        None => {
            tracing::warn!("Не удалось определить каталог exe — ORT_DYLIB_PATH не выставлена");
            return;
        }
    };

    // Имя DLL, которую ищем рядом с exe (см. приоритеты выше).
    const ONNXRUNTIME_DLL: &str = "onnxruntime.dll";
    let candidates = [
        exe_dir.join(ONNXRUNTIME_DLL),
        exe_dir.join("libs").join(ONNXRUNTIME_DLL),
        exe_dir.join("resources").join("libs").join(ONNXRUNTIME_DLL),
    ];

    for path in &candidates {
        if path.exists() {
            // SAFETY: вызывается в main() до спавна тредов, до загрузки ort.
            unsafe { std::env::set_var(ORT_DYLIB_PATH_ENV, path) };
            tracing::info!("ORT_DYLIB_PATH = {} (bundled рядом с exe)", path.display());
            return;
        }
    }

    tracing::warn!(
        "onnxruntime.dll не найдена рядом с exe (искал: onnxruntime.dll, libs/, \
         resources/libs/). ORT попробует загрузить через системный PATH — если \
         там её нет, GigaAM/Qwen3-ASR упадут при инициализации."
    );
}

/// macOS-заглушка: ORT-крейт ищет динамическую библиотеку через системные
/// механизмы, поэтому `ORT_DYLIB_PATH` не выставляется. Реальный выбор либы
/// делают Linux- и Windows-реализации выше в этом файле.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn setup_ort_dylib_path() {
    // На macOS ORT крейт ищет либу через системные механизмы — ничего не делаем.
}

/// Проставляет glib `g_prgname` в "arcanaglyph", чтобы GTK/GDK выставили `WM_CLASS`
/// в "arcanaglyph" вне зависимости от физического имени бинаря.
///
/// Зачем: в self-contained `.deb` у нас два бинаря — `arcanaglyph-avx` и
/// `arcanaglyph-noavx` (см. `assets/scripts/arcanaglyph-wrapper.sh`). По умолчанию
/// GTK берёт `g_prgname` из `argv[0]` → `WM_CLASS = "arcanaglyph-noavx"`. Это не
/// совпадает со `StartupWMClass=arcanaglyph` в `assets/arcanaglyph.desktop`, и
/// GNOME shell не привязывает работающее окно к ярлыку приложения — в Dash
/// появляется отдельная иконка с именем бинаря. После явной установки `g_prgname`
/// `WM_CLASS = "arcanaglyph"` и Dash корректно группирует окно с ярлыком.
///
/// Вызывать ДО любого GTK/GDK init (т.е. до `tauri::Builder::new()`).
#[cfg(target_os = "linux")]
pub fn setup_program_name() {
    unsafe extern "C" {
        fn g_set_prgname(prgname: *const std::ffi::c_char);
    }
    // C-литерал гарантирует NUL-терминатор на этапе компиляции: падать нечему.
    // SAFETY: glib `g_set_prgname` копирует строку в свой буфер; срок жизни
    // литерала не важен. Вызывается до спавна потоков и до GTK init.
    unsafe { g_set_prgname(APP_NAME_C.as_ptr()) };
}

/// Не-Linux заглушка: `g_prgname` и `WM_CLASS` — понятия GTK/GDK, на Windows и
/// macOS привязка окна к ярлыку решается иначе, поэтому делать нечего.
#[cfg(not(target_os = "linux"))]
pub fn setup_program_name() {}

/// CLI: `arcanaglyph --grant-portal` — запускает только XDG RemoteDesktop
/// warmup и выходит. Используется install.sh после установки .deb/.AppImage:
/// popup от GNOME Shell всплывает в момент инсталляции (где пользователь
/// ожидает диалогов), а не при первом Ctrl+Ё. На X11 / non-Linux — noop.
pub fn run_grant_portal_and_exit() -> ! {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Не удалось запустить async runtime: {e}");
            std::process::exit(2);
        }
    };
    match rt.block_on(arcanaglyph_core::input::warmup_remote_desktop()) {
        Ok(()) => {
            println!("XDG RemoteDesktop permission получен.");
            println!("При следующем запуске приложения popup больше не появится.");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("Не удалось получить XDG RemoteDesktop permission: {e}");
            eprintln!("Это не блокирует работу — popup появится при первом Ctrl+Ё.");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::{
        ORT_DYLIB_PATH_ENV, OrtDylibSource, autostart_desktop_entry, choose_ort_dylib, cleanup_legacy_scripts,
        cleanup_legacy_scripts_in, disable_autostart_file, enable_autostart_file, setup_ort_dylib_path,
        setup_program_name,
    };
    #[cfg(target_os = "linux")]
    use std::path::Path;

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

    /// Файл-заглушка: проверяется только существование, содержимое не читается.
    #[cfg(target_os = "linux")]
    fn touch(path: &Path) {
        std::fs::write(path, b"stub").unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_autostart_desktop_entry_has_exec_and_autostart_flag() {
        let entry = autostart_desktop_entry("/usr/bin/arcanaglyph");
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("Exec=/usr/bin/arcanaglyph\n"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true\n"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_enable_then_disable_autostart_file() {
        let dir = tempfile::tempdir().unwrap();
        let autostart_dir = dir.path().join("autostart");
        let desktop_file = autostart_dir.join("arcanaglyph.desktop");

        // enable создаёт каталог и файл, disable удаляет файл.
        enable_autostart_file(&autostart_dir, &desktop_file);
        assert!(desktop_file.exists());
        disable_autostart_file(&desktop_file);
        assert!(!desktop_file.exists());

        // Повторный disable на отсутствующем файле — no-op, без паники.
        disable_autostart_file(&desktop_file);
        assert!(!desktop_file.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_choose_ort_dylib_env_wins_over_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local.so");
        let bundled = dir.path().join("bundled.so");
        touch(&local);
        touch(&bundled);
        // env-override главнее даже существующих файлов.
        assert_eq!(choose_ort_dylib(true, &local, &bundled), OrtDylibSource::AlreadySet);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_choose_ort_dylib_prefers_self_build() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local.so");
        let bundled = dir.path().join("bundled.so");
        touch(&local);
        touch(&bundled);
        // Оба файла есть → побеждает self-build из /usr/local/lib.
        assert_eq!(
            choose_ort_dylib(false, &local, &bundled),
            OrtDylibSource::LocalBuild(&local)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_choose_ort_dylib_falls_back_to_bundled() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local.so");
        let bundled = dir.path().join("bundled.so");
        touch(&bundled);
        // self-build нет → bundled из .deb.
        assert_eq!(
            choose_ort_dylib(false, &local, &bundled),
            OrtDylibSource::Bundled(&bundled)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_choose_ort_dylib_none_found() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local.so");
        let bundled = dir.path().join("bundled.so");
        // Ничего нет → env не выставляем (ORT попробует системный dlopen).
        assert_eq!(choose_ort_dylib(false, &local, &bundled), OrtDylibSource::NotFound);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_cleanup_legacy_scripts_removes_only_legacy_files() {
        let dir = tempfile::tempdir().unwrap();
        let scripts = dir.path().join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let trigger = scripts.join("ag-trigger");
        let pause = scripts.join("ag-pause");
        let foreign = scripts.join("user-script.sh");
        touch(&trigger);
        touch(&pause);
        touch(&foreign);

        cleanup_legacy_scripts_in(&scripts);

        assert!(!trigger.exists());
        assert!(!pause.exists());
        // Чужой файл не тронут, непустой каталог не удалён.
        assert!(foreign.exists());
        assert!(scripts.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_cleanup_legacy_scripts_removes_empty_dir() {
        let dir = tempfile::tempdir().unwrap();
        let scripts = dir.path().join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        touch(&scripts.join("ag-trigger"));

        cleanup_legacy_scripts_in(&scripts);

        // После удаления единственного файла каталог пуст → удалён.
        assert!(!scripts.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_cleanup_legacy_scripts_missing_dir_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        // Каталога нет: функция не паникует и ничего не создаёт.
        cleanup_legacy_scripts_in(&dir.path().join("missing"));
        assert!(!dir.path().join("missing").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_public_cleanup_legacy_scripts_uses_config_scripts_dir() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvGuard::set("XDG_CONFIG_HOME", dir.path());
        let scripts = arcanaglyph_core::CoreConfig::scripts_dir().expect("scripts_dir под XDG_CONFIG_HOME");
        assert!(scripts.starts_with(dir.path()));
        std::fs::create_dir_all(&scripts).unwrap();
        touch(&scripts.join("ag-trigger"));

        cleanup_legacy_scripts();

        // Публичная обёртка берёт каталог из конфига и чистит его целиком.
        assert!(!scripts.join("ag-trigger").exists());
        assert!(!scripts.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_public_setup_ort_dylib_path_keeps_existing_env() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let override_path = "/nonexistent/dev-override.so";
        let _env = EnvGuard::set(ORT_DYLIB_PATH_ENV, override_path);

        setup_ort_dylib_path();

        // Уже выставленная env не перезаписывается ни self-build, ни bundled.
        assert_eq!(std::env::var(ORT_DYLIB_PATH_ENV).as_deref(), Ok(override_path));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_setup_program_name_sets_glib_prgname() {
        // glib копирует имя в свой буфер — читаем обратно через g_get_prgname.
        unsafe extern "C" {
            fn g_get_prgname() -> *const std::ffi::c_char;
        }
        setup_program_name();
        let name = unsafe { g_get_prgname() };
        assert!(!name.is_null());
        assert_eq!(
            unsafe { std::ffi::CStr::from_ptr(name) }.to_str().unwrap(),
            "arcanaglyph"
        );
    }
}
