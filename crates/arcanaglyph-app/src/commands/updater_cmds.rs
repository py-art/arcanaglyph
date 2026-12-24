// crates/arcanaglyph-app/src/commands/updater_cmds.rs
//
// Команды UI-баннера обновлений: ручная проверка, dismiss, открытие release
// notes, безопасная установка скачанного артефакта (проверка SHA-256, без
// install.sh; системный .deb — через системный polkit-диалог pkexec, с
// fallback на ручную команду), restart_app.
// Реальное обновление state крутится в `crate::updater` — здесь только Tauri-обёртки.

use crate::updater;
use arcanaglyph_core::history::HistoryDB;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

/// Имя asset'а с контрольными суммами Linux-артефактов в релизе GitHub.
#[cfg(target_os = "linux")]
const SUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
/// Имя asset'а с контрольными суммами Windows-установщика в релизе GitHub.
#[cfg(target_os = "windows")]
const SUMS_ASSET_NAME: &str = "SHA256SUMS-windows.txt";

/// Tauri-команда: ручная проверка обновлений (кнопка в About). Делает
/// HTTP-запрос к GitHub API, обновляет state, возвращает UpdateInfo
/// если есть newer (and not dismissed).
#[tauri::command]
pub async fn check_updates_now(
    history_db: tauri::State<'_, Arc<HistoryDB>>,
) -> Result<Option<updater::UpdateInfo>, String> {
    let db = history_db.inner().clone();
    // force=true: ручная проверка идёт в обход ETag-кэша — всегда свежий релиз.
    updater::check_for_update(&db, true).await.map_err(|e| e.to_string())
}

/// Tauri-команда: записать `version` в `dismissed_version`. Баннер
/// для этой версии больше не появится, пока не выйдет ещё более новая.
#[tauri::command]
pub fn dismiss_update(version: String, history_db: tauri::State<'_, Arc<HistoryDB>>) -> Result<(), String> {
    updater::dismiss(history_db.inner(), &version).map_err(|e| e.to_string())
}

/// Открывает URL в системном браузере. Кроссплатформенно: `xdg-open` на Linux,
/// `cmd /C start` на Windows (пустой "" — обязательный аргумент-заголовок для
/// `start`), `open` на macOS.
fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let (program, args): (&str, Vec<&str>) = ("cmd", vec!["/C", "start", "", url]);
    #[cfg(target_os = "macos")]
    let (program, args): (&str, Vec<&str>) = ("open", vec![url]);
    #[cfg(target_os = "linux")]
    let (program, args): (&str, Vec<&str>) = ("xdg-open", vec![url]);

    std::process::Command::new(program)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{program}: {e}"))
}

/// Tauri-команда: открыть URL в браузере. Используется кнопкой
/// «Что нового» — ведёт на release page.
#[tauri::command]
pub fn open_release_notes(url: String) -> Result<(), String> {
    open_url(&url)
}

/// Общий каркас установки: выставляет applying-метку ДО любых сетевых/IO
/// операций и откатывает её при ошибке, чтобы баннер не залип в
/// applying-режиме без реально начавшейся установки. Используется Linux- и
/// Windows-ветками `apply_update`.
#[cfg(any(target_os = "linux", target_os = "windows"))]
async fn with_applying<F>(db: &HistoryDB, version: &str, apply: F) -> Result<(), String>
where
    F: std::future::Future<Output = Result<(), String>>,
{
    updater::set_applying(db, version).map_err(|e| e.to_string())?;
    let result = apply.await;
    if result.is_err() {
        updater::clear_applying_logged(db);
    }
    result
}

/// Tauri-команда: запустить установку новой версии.
///
/// Windows: скачивает .exe последнего релиза, сверяет SHA-256 с
/// `SHA256SUMS-windows.txt`, запускает установщик и выходит из приложения.
/// Linux user-space (AppImage / `$HOME/.local`): без sudo скачивает свежий
/// AppImage, сверяет SHA-256 с `SHA256SUMS.txt`, атомарно заменяет файл и
/// ставит ready-флаг. Linux системная (.deb): скачивает .deb в ~/Downloads с
/// проверкой SHA-256 и устанавливает через `pkexec apt-get install -y <путь>`
/// (системный polkit-диалог с паролем); если pkexec недоступен — показывает
/// инструкцию ручной установки (`sudo apt install <путь>`).
/// macOS: открывает страницу релиза в браузере.
#[tauri::command]
pub async fn apply_update(
    latest_version: String,
    app: tauri::AppHandle,
    history_db: tauri::State<'_, Arc<HistoryDB>>,
) -> Result<(), String> {
    // Windows: авто-скачивание .exe-установщика с проверкой SHA-256 и запуск,
    // затем выход из приложения — NSIS (currentUser, без админ-прав) заменит
    // файлы запущенного процесса. applying-метку выставляем как на Linux:
    // переживёт в SQLite и очистится после апдейта, когда APP_VERSION догонит её.
    #[cfg(target_os = "windows")]
    {
        return with_applying(history_db.inner(), &latest_version, async {
            apply_update_windows().await?;
            // Установщик запущен (независимый процесс — переживёт exit).
            // Выходим, чтобы разблокировать файлы для установки.
            app.exit(0);
            Ok(())
        })
        .await;
    }

    // macOS: in-app установки пока нет — открываем страницу релиза в браузере,
    // пользователь скачивает и ставит вручную. applying НЕ выставляем (нет
    // процесса установки, который его снимет — иначе баннер залипнет).
    #[cfg(target_os = "macos")]
    {
        let _ = (&history_db, &app);
        let url = format!("https://github.com/py-art/arcanaglyph/releases/tag/v{latest_version}");
        return open_url(&url);
    }

    // Linux: user-space AppImage заменяем сами без sudo, системный .deb
    // ставим через pkexec (polkit-диалог), с проверкой SHA-256 и fallback на
    // ручную установку.
    #[cfg(target_os = "linux")]
    {
        return apply_update_linux(&app, &latest_version, history_db.inner()).await;
    }
}

/// Linux-ветка `apply_update`: выбирает сценарий по способу установки.
#[cfg(target_os = "linux")]
async fn apply_update_linux(app: &tauri::AppHandle, latest_version: &str, db: &HistoryDB) -> Result<(), String> {
    match updater::install::linux_install_mode() {
        updater::install::LinuxInstallMode::UserAppImage { target } => {
            with_applying(db, latest_version, apply_update_linux_appimage(target)).await
        }
        // Системный .deb: ставим через pkexec (polkit-диалог). applying-метку
        // ведём через with_applying: успех оставляет её (UI ждёт ready-флаг и
        // «Перезапустить»), ошибка/отмена снимает через clear_applying_logged.
        updater::install::LinuxInstallMode::SystemDeb => {
            with_applying(db, latest_version, apply_update_linux_deb(app)).await
        }
    }
}

/// Скачивает свежий JSON релиза и достаёт URL asset'а с расширением `suffix`
/// вместе с ожидаемым SHA-256 из файла контрольных сумм релиза. Отсутствие
/// asset'а или контрольных сумм — ошибка (обновление без сверки не ставим).
#[cfg(any(target_os = "linux", target_os = "windows"))]
async fn release_asset_with_checksum(suffix: &str, missing_msg: &str) -> Result<(String, String), String> {
    let release = updater::fetch_release_json()
        .await
        .map_err(|e| format!("Не удалось получить релиз: {e}"))?;
    let url = updater::asset_url_by_suffix(&release, suffix).ok_or_else(|| missing_msg.to_string())?;
    let sums_url = updater::asset_url_by_name(&release, SUMS_ASSET_NAME)
        .ok_or_else(|| format!("В релизе нет {SUMS_ASSET_NAME} — проверка SHA-256 невозможна"))?;
    let file_name =
        updater::install::file_name_from_url(&url).ok_or_else(|| format!("Некорректный URL артефакта: {url}"))?;
    let expected = updater::install::fetch_expected_sha256(&sums_url, &file_name).await?;
    Ok((url, expected))
}

/// User-space обновление AppImage без sudo: скачиваем свежий AppImage с
/// проверкой SHA-256, атомарно подменяем целевой файл (temp в том же каталоге →
/// rename) и ставим ready-флаг для UI. Вызывается под `with_applying`.
#[cfg(target_os = "linux")]
async fn apply_update_linux_appimage(target: std::path::PathBuf) -> Result<(), String> {
    let (url, expected) = release_asset_with_checksum(".AppImage", "В релизе нет AppImage для обновления").await?;
    let parent = target
        .parent()
        .ok_or_else(|| format!("Некорректный путь установки: {}", target.display()))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| format!("Создание каталога {}: {e}", parent.display()))?;

    // Флаг успешной установки: UI ждёт его перед разблокировкой «Перезапустить».
    // Снимаем stale-флаг прошлой попытки перед стартом.
    let ready_flag = update_ready_flag_path();
    if let Err(e) = tokio::fs::remove_file(&ready_flag).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("Не удалось снять stale ready-флаг {}: {}", ready_flag.display(), e);
    }

    let tmp = updater::install::reserve_temp_path(parent, ".AppImage.tmp")?;
    if let Err(e) = updater::install::download_to_file_verified(&url, &tmp, &expected).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("chmod временного AppImage: {e}"));
    }
    if let Err(e) = tokio::fs::rename(&tmp, &target).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("Замена {}: {e}", target.display()));
    }
    if let Err(e) = tokio::fs::write(&ready_flag, b"").await {
        return Err(format!(
            "AppImage установлен в {}, но ready-флаг не записан: {e}",
            target.display()
        ));
    }
    tracing::info!("Linux: AppImage обновлён атомарно ({})", target.display());
    Ok(())
}

/// Исход запуска `pkexec apt-get install -y <путь>`.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
enum PkexecOutcome {
    /// Пакет установлен (код возврата 0).
    Installed,
    /// Пользователь отменил ввод пароля в polkit-диалоге (код 126).
    Cancelled,
    /// Нет агента polkit / аутентификация не прошла / процесс убит сигналом /
    /// любой иной код — показываем ручную инструкцию `sudo apt install`.
    Fallback,
}

/// Классифицирует код возврата `pkexec apt-get install`: 0 — установлено,
/// 126 — пользователь отменил диалог, 127 (нет агента polkit / отказ
/// аутентификации), `None` (сигнал) и любые прочие коды — fallback.
#[cfg(target_os = "linux")]
fn pkexec_install_outcome(exit_code: Option<i32>) -> PkexecOutcome {
    match exit_code {
        Some(0) => PkexecOutcome::Installed,
        Some(126) => PkexecOutcome::Cancelled,
        _ => PkexecOutcome::Fallback,
    }
}

/// Пытается установить скачанный .deb через `pkexec apt-get install -y <путь>`.
/// pkexec открывает системный polkit-диалог аутентификации (не терминал) и
/// ждёт ввода пароля, поэтому запуск блокирующий и уходит в `spawn_blocking`,
/// чтобы не блокировать async-рантайм. Путь к пакету передаётся отдельным
/// аргументом (без shell) — пробелы и кавычки в пути безопасны. `Err` —
/// процесс pkexec вообще не запустился (не найден и т.п.).
#[cfg(target_os = "linux")]
async fn install_deb_via_pkexec(deb_path: &std::path::Path) -> Result<PkexecOutcome, String> {
    let path = deb_path.to_path_buf();
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new("pkexec")
            .arg("apt-get")
            .arg("install")
            .arg("-y")
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
    })
    .await
    .map_err(|e| format!("Ожидание установки через pkexec: {e}"))?
    .map_err(|e| format!("Запуск pkexec: {e}"))?;
    Ok(pkexec_install_outcome(status.code()))
}

/// Fallback, если pkexec недоступен или не смог аутентифицировать: нативный
/// диалог с сообщением и командой `sudo apt install "<путь>"`. Возвращает
/// Err (обновление не применено автоматически), файл .deb остаётся в
/// ~/Downloads; applying-метка снимается в `with_applying`.
#[cfg(target_os = "linux")]
fn manual_deb_install_fallback(app: &tauri::AppHandle, dest: &std::path::Path) -> Result<(), String> {
    let command = format!("sudo apt install \"{}\"", dest.display());
    let message = format!(
        "Пакет обновления скачан и проверен (SHA-256):\n{}\n\n\
         Автоматическая установка через pkexec не удалась.\n\
         Установите его вручную в терминале:\n\n    {}\n\n\
         После установки перезапустите ArcanaGlyph.",
        dest.display(),
        command
    );
    app.dialog()
        .message(message)
        .title("ArcanaGlyph")
        .kind(MessageDialogKind::Info)
        .show(|_| {});
    tracing::info!("Linux: .deb оставлен в {}, требуется ручная установка", dest.display());
    Err(format!(
        "пакет скачан в {} — установите вручную: {}",
        dest.display(),
        command
    ))
}

/// Системная (.deb) установка: скачиваем .deb в каталог загрузок, сверяем
/// SHA-256, затем устанавливаем через `pkexec apt-get install -y <путь>`
/// (системный polkit-диалог). Успех ставит ready-флаг для UI; отмена
/// пользователем (код 126) возвращает Err «Установка отменена»; недоступный
/// pkexec / нет агента / иной код — fallback на ручную инструкцию.
/// Вызывается под `with_applying`.
#[cfg(target_os = "linux")]
async fn apply_update_linux_deb(app: &tauri::AppHandle) -> Result<(), String> {
    let (url, expected) = release_asset_with_checksum(".deb", "В релизе нет .deb для обновления").await?;
    let file_name =
        updater::install::file_name_from_url(&url).ok_or_else(|| format!("Некорректный URL .deb: {url}"))?;
    let dir = updater::install::downloads_dir()?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Создание каталога {}: {e}", dir.display()))?;
    let dest = dir.join(&file_name);
    let tmp = updater::install::reserve_temp_path(&dir, ".deb.tmp")?;
    if let Err(e) = updater::install::download_to_file_verified(&url, &tmp, &expected).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    if let Err(e) = tokio::fs::rename(&tmp, &dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("Сохранение {}: {e}", dest.display()));
    }

    // Флаг успешной установки: UI ждёт его перед разблокировкой «Перезапустить».
    // Снимаем stale-флаг прошлой попытки перед стартом (как в AppImage-ветке).
    let ready_flag = update_ready_flag_path();
    if let Err(e) = tokio::fs::remove_file(&ready_flag).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("Не удалось снять stale ready-флаг {}: {}", ready_flag.display(), e);
    }

    // Абсолютный путь обязателен: pkexec сбрасывает окружение, а apt-get
    // отвергает относительные пути к .deb.
    let deb_path = tokio::fs::canonicalize(&dest).await.unwrap_or_else(|_| dest.clone());
    match install_deb_via_pkexec(&deb_path).await {
        Ok(PkexecOutcome::Installed) => {
            if let Err(e) = tokio::fs::write(&ready_flag, b"").await {
                return Err(format!(
                    "Пакет {} установлен, но ready-флаг не записан: {e}",
                    dest.display()
                ));
            }
            tracing::info!("Linux: .deb установлен через pkexec ({})", dest.display());
            Ok(())
        }
        Ok(PkexecOutcome::Cancelled) => {
            tracing::info!("Linux: установка .deb отменена пользователем (pkexec код 126)");
            Err("Установка отменена".to_string())
        }
        Ok(PkexecOutcome::Fallback) => {
            tracing::warn!("Linux: pkexec не смог установить .deb — показываем ручную инструкцию");
            manual_deb_install_fallback(app, &dest)
        }
        Err(e) => {
            tracing::warn!("Linux: pkexec недоступен ({e}) — показываем ручную инструкцию");
            manual_deb_install_fallback(app, &dest)
        }
    }
}

/// Windows: скачивает .exe-установщик последнего релиза во временный файл,
/// сверяет SHA-256 с `SHA256SUMS-windows.txt` и только после успешной сверки
/// запускает его (NSIS-визард, без админ-прав). После успешного запуска
/// вызывающий код выходит из приложения, чтобы установщик мог заменить файлы
/// запущенного процесса.
#[cfg(target_os = "windows")]
async fn apply_update_windows() -> Result<(), String> {
    // 1. URL .exe-asset'а и ожидаемый SHA-256 из SHA256SUMS-windows.txt.
    let (url, expected) = release_asset_with_checksum(".exe", "В релизе нет готового установщика .exe").await?;

    // 2. Скачиваем установщик во временный .exe и проверяем SHA-256 ДО запуска.
    let path = updater::install::reserve_temp_path(&std::env::temp_dir(), ".exe")?;
    updater::install::download_to_file_verified(&url, &path, &expected).await?;

    // 3. Запускаем установщик (независимый процесс — переживёт выход приложения).
    std::process::Command::new(&path)
        .spawn()
        .map_err(|e| format!("Запуск установщика: {e}"))?;

    tracing::info!(
        "Windows: установщик скачан, SHA-256 проверен и запущен ({})",
        path.display()
    );
    Ok(())
}

/// Путь к флаг-файлу «установка успешно завершена». User-space Linux-ветка
/// (`apply_update_linux_appimage`) создаёт его после атомарной замены AppImage;
/// UI ждёт его перед разблокировкой «Перезапустить». Кроссплатформенно
/// (temp_dir), но реально пишется только на Linux — на Windows `apply_update`
/// выходит из приложения.
fn update_ready_flag_path() -> std::path::PathBuf {
    std::env::temp_dir().join("arcanaglyph-update-ready")
}

/// Tauri-команда: завершилась ли установка обновления успехом. UI в
/// applying-режиме держит «Перезапустить» disabled, пока здесь не вернётся
/// `true` (флаг от установки) — чтобы не перезапустить старую версию до
/// конца установки (баг #3 из UPDATER-UX-BUGS).
#[tauri::command]
pub fn update_install_ready() -> bool {
    update_ready_flag_path().exists()
}

/// Tauri-команда: сбросить applying-метку (пользователь нажал × в
/// applying-баннере). Не отменяет уже запущенную установку — только
/// прячет UI; при следующем check available-баннер вернётся если
/// версия всё ещё > APP_VERSION и не dismissed.
#[tauri::command]
pub fn clear_update_applying(history_db: tauri::State<'_, Arc<HistoryDB>>) -> Result<(), String> {
    updater::clear_applying(history_db.inner()).map_err(|e| e.to_string())
}

/// Tauri-команда: текущее значение `applying_version` из state.
/// Фронт зовёт на mount баннера, чтобы восстановить applying-режим
/// без ожидания emit'а из setup hook.
#[tauri::command]
pub fn get_update_applying(history_db: tauri::State<'_, Arc<HistoryDB>>) -> Option<String> {
    updater::applying_version(history_db.inner())
}

/// Tauri-команда: перезапустить приложение. Спавним новый процесс
/// (новая версия из PATH после успешной установки .deb) и выходим
/// из текущего. Если бинарь не найден в PATH — возвращаем Err, фронт
/// показывает toast.
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) -> Result<(), String> {
    // ВАЖНО: НЕ запускаем новый процесс сразу. Пока старый экземпляр ещё жив,
    // tauri-plugin-single-instance заставляет новый отдать фокус старому и тут
    // же выйти — в итоге оба завершаются и приложение «не перезапускается»
    // (прежний код спавнил сразу + спал 150мс → гарантированно ловил эту гонку).
    // Решение: detached-хелпер ждёт ~1с (старый успевает выйти и освободить
    // single-instance lock), затем запускает новый `arcanaglyph` из PATH
    // (wrapper выберет свежий бинарь после установки .deb).
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("sh")
            .arg("-c")
            .arg("sleep 1; exec arcanaglyph")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0) // своя process-group — переживёт exit родителя
            .spawn()
            .map_err(|e| format!("Запуск перезапуска: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        std::process::Command::new("arcanaglyph")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Запуск перезапуска: {e}"))?;
    }
    app.exit(0);
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn pkexec_outcome_zero_is_installed() {
        assert_eq!(pkexec_install_outcome(Some(0)), PkexecOutcome::Installed);
    }

    #[test]
    fn pkexec_outcome_126_is_cancelled() {
        assert_eq!(pkexec_install_outcome(Some(126)), PkexecOutcome::Cancelled);
    }

    #[test]
    fn pkexec_outcome_127_and_none_fall_back() {
        assert_eq!(pkexec_install_outcome(Some(127)), PkexecOutcome::Fallback);
        assert_eq!(pkexec_install_outcome(None), PkexecOutcome::Fallback);
    }

    #[test]
    fn pkexec_outcome_other_codes_fall_back() {
        assert_eq!(pkexec_install_outcome(Some(1)), PkexecOutcome::Fallback);
        assert_eq!(pkexec_install_outcome(Some(100)), PkexecOutcome::Fallback);
        assert_eq!(pkexec_install_outcome(Some(-1)), PkexecOutcome::Fallback);
    }
}
