// crates/arcanaglyph-app/src/updater/install.rs
//
// Безопасная загрузка и проверка артефактов обновления: разбор SHA256SUMS,
// потоковое скачивание с одновременным подсчётом SHA-256, сверка хеша и
// определение способа установки на Linux (user-space AppImage vs системный .deb).

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// Таймаут HTTP-клиента для скачивания файла контрольных сумм, секунды.
pub(crate) const SUMS_DOWNLOAD_TIMEOUT_SECS: u64 = 30;
/// Таймаут HTTP-клиента для скачивания артефакта обновления (.deb/.AppImage/.exe), секунды.
pub(crate) const ARTIFACT_DOWNLOAD_TIMEOUT_SECS: u64 = 600;

/// Достаёт ожидаемый SHA-256 для `file_name` из текста SHA256SUMS.
///
/// Формат строк: `<hex>  <путь>`, причём путь может быть префиксован каталогом
/// (`deb/ArcanaGlyph_x.y.z_amd64.deb`) или быть просто basename (Windows-файл
/// `SHA256SUMS-windows.txt`). Сравниваем именно basename; хеш нормализуем в
/// нижний регистр (PowerShell `Get-FileHash` пишет верхний).
pub(crate) fn parse_sha256_for(sums_text: &str, file_name: &str) -> Option<String> {
    sums_text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let path = parts.next()?;
        let base = path.rsplit('/').next().unwrap_or(path);
        if base == file_name {
            Some(hash.to_ascii_lowercase())
        } else {
            None
        }
    })
}

/// Кодирует байты в hex-строку нижнего регистра.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Запись в String не может упасть.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Сверяет фактический SHA-256 с ожидаемым (без учёта регистра hex).
pub(crate) fn verify_checksum(actual_hex: &str, expected_hex: &str) -> Result<(), String> {
    if actual_hex.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(format!(
            "SHA-256 не совпадает: получено {actual_hex}, ожидалось {expected_hex}"
        ))
    }
}

/// Извлекает безопасное имя файла из URL asset'а (последний сегмент пути без
/// query/fragment). Возвращает None для пустых/служебных имён и имён с
/// разделителями — чтобы путь сохранения не мог выйти за выбранный каталог.
pub(crate) fn file_name_from_url(url: &str) -> Option<String> {
    let raw = url.rsplit('/').next()?;
    let raw = raw.split(['?', '#']).next().unwrap_or(raw);
    if raw.is_empty() || raw == "." || raw == ".." || raw.contains('\\') || raw.contains('\0') {
        return None;
    }
    Some(raw.to_string())
}

/// Скачивает текст SHA256SUMS и возвращает ожидаемый хеш для `file_name`.
/// Отсутствие файла сумм или строки для нужного артефакта — ошибка (строгая
/// проверка целостности: без сверки обновление не устанавливаем).
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) async fn fetch_expected_sha256(sums_url: &str, file_name: &str) -> Result<String, String> {
    let client = crate::net::build_http_client(SUMS_DOWNLOAD_TIMEOUT_SECS).map_err(|e| format!("HTTP client: {e}"))?;
    let text = client
        .get(sums_url)
        .send()
        .await
        .map_err(|e| {
            let msg = format!("Скачивание SHA256SUMS: {e}");
            tracing::warn!("{msg}");
            msg
        })?
        .error_for_status()
        .map_err(|e| format!("SHA256SUMS HTTP: {e}"))?
        .text()
        .await
        .map_err(|e| format!("Чтение SHA256SUMS: {e}"))?;
    parse_sha256_for(&text, file_name).ok_or_else(|| format!("В SHA256SUMS нет контрольной суммы для {file_name}"))
}

/// Резервирует уникальный путь для временного файла в `dir` (сам файл после
/// `keep()` уже не удаляется автоматически — его чистит вызывающий код).
pub(crate) fn reserve_temp_path(dir: &Path, suffix: &str) -> Result<PathBuf, String> {
    let tmp = tempfile::Builder::new()
        .prefix(".arcanaglyph-update-")
        .suffix(suffix)
        .tempfile_in(dir)
        .map_err(|e| format!("tempfile: {e}"))?;
    tmp.into_temp_path().keep().map_err(|e| format!("temp keep: {e}"))
}

/// Скачивает файл по `url` в `dest` потоково (не держа весь артефакт в памяти),
/// одновременно считая SHA-256, и сверяет его с `expected_sha256`. При ошибке
/// скачивания или несовпадении хеша удаляет `dest`.
pub(crate) async fn download_to_file_verified(url: &str, dest: &Path, expected_sha256: &str) -> Result<(), String> {
    let client =
        crate::net::build_http_client(ARTIFACT_DOWNLOAD_TIMEOUT_SECS).map_err(|e| format!("HTTP client: {e}"))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| {
            let msg = format!("Скачивание артефакта: {e}");
            tracing::warn!("{msg}");
            msg
        })?
        .error_for_status()
        .map_err(|e| format!("Артефакт HTTP: {e}"))?;

    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Создание файла {}: {e}", dest.display()))?;
    let mut stream = response.bytes_stream();
    let mut hasher = Sha256::new();

    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(dest).await;
                return Err(format!("Чтение артефакта: {e}"));
            }
        };
        hasher.update(&chunk);
        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(dest).await;
            return Err(format!("Запись артефакта: {e}"));
        }
    }
    if let Err(e) = file.sync_all().await {
        drop(file);
        let _ = tokio::fs::remove_file(dest).await;
        return Err(format!("Сброс файла на диск: {e}"));
    }
    drop(file);

    let actual = hex_encode(&hasher.finalize());
    if let Err(e) = verify_checksum(&actual, expected_sha256) {
        let _ = tokio::fs::remove_file(dest).await;
        return Err(e);
    }
    Ok(())
}

/// Способ установки приложения на Linux, определяющий сценарий обновления без sudo.
#[cfg(target_os = "linux")]
pub(crate) enum LinuxInstallMode {
    /// User-space установка: AppImage (переменная `APPIMAGE`) или бинарь под
    /// `$HOME/.local` — заменяем файл атомарно без sudo.
    UserAppImage { target: PathBuf },
    /// Системная установка (.deb из `/usr/bin`): ставим скачанный .deb через
    /// pkexec (polkit-диалог), а если pkexec недоступен — показываем инструкцию.
    SystemDeb,
}

/// Цель для user-space замены AppImage или None → системная установка.
/// Приоритет: явный `APPIMAGE` (запущенный AppImage), затем `current_exe()`
/// внутри `$HOME/.local` (установка install.sh) → `$HOME/.local/bin/arcanaglyph`.
#[cfg(target_os = "linux")]
pub(crate) fn user_space_target(
    current_exe: Option<&Path>,
    home: Option<&Path>,
    appimage_env: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(appimage) = appimage_env.filter(|p| !p.as_os_str().is_empty()) {
        return Some(appimage.to_path_buf());
    }
    let home = home?;
    let exe = current_exe?;
    if exe.starts_with(home.join(".local")) {
        Some(home.join(".local/bin/arcanaglyph"))
    } else {
        None
    }
}

/// Определяет способ установки текущего процесса на Linux.
#[cfg(target_os = "linux")]
pub(crate) fn linux_install_mode() -> LinuxInstallMode {
    let current = std::env::current_exe().ok();
    let home = dirs::home_dir();
    let appimage = std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    match user_space_target(current.as_deref(), home.as_deref(), appimage.as_deref()) {
        Some(target) => LinuxInstallMode::UserAppImage { target },
        None => LinuxInstallMode::SystemDeb,
    }
}

/// Каталог для скачивания .deb в сценарии ручной установки: XDG Downloads,
/// а если он не задан — `$HOME/Downloads`.
#[cfg(target_os = "linux")]
pub(crate) fn downloads_dir() -> Result<PathBuf, String> {
    if let Some(dir) = dirs::download_dir() {
        return Ok(dir);
    }
    let home = dirs::home_dir().ok_or_else(|| "Не удалось определить домашний каталог".to_string())?;
    Ok(home.join("Downloads"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sha256_matches_basename_with_dir_prefix() {
        let sums = "aaa111  deb/ArcanaGlyph_1.7.8_amd64.deb\nbbb222  appimage/ArcanaGlyph_1.7.8_amd64.AppImage\n";
        assert_eq!(
            parse_sha256_for(sums, "ArcanaGlyph_1.7.8_amd64.deb").as_deref(),
            Some("aaa111")
        );
        assert_eq!(
            parse_sha256_for(sums, "ArcanaGlyph_1.7.8_amd64.AppImage").as_deref(),
            Some("bbb222")
        );
    }

    #[test]
    fn parse_sha256_windows_basename_uppercase_is_normalized() {
        let sums = "ABCDEF0123  ArcanaGlyph_1.7.8_x64-setup.exe\r\n";
        assert_eq!(
            parse_sha256_for(sums, "ArcanaGlyph_1.7.8_x64-setup.exe").as_deref(),
            Some("abcdef0123")
        );
    }

    #[test]
    fn parse_sha256_none_when_missing_name() {
        let sums = "aaa111  deb/ArcanaGlyph_1.7.8_amd64.deb\n";
        assert!(parse_sha256_for(sums, "ArcanaGlyph_1.7.8_amd64.AppImage").is_none());
        assert!(parse_sha256_for("", "anything.deb").is_none());
    }

    #[test]
    fn hex_encode_matches_known_sha256_vector() {
        let digest = Sha256::digest(b"abc");
        assert_eq!(
            hex_encode(&digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn verify_checksum_accepts_equal_and_rejects_mismatch() {
        assert!(verify_checksum("abc123", "abc123").is_ok());
        assert!(verify_checksum("ABC123", "abc123").is_ok());
        let err = verify_checksum("deadbeef", "abc123").expect_err("должно не совпасть");
        assert!(err.contains("SHA-256 не совпадает"), "err: {err}");
    }

    #[test]
    fn file_name_from_url_extracts_safe_basename() {
        assert_eq!(
            file_name_from_url("https://example.com/dl/ArcanaGlyph_1.7.8_amd64.deb").as_deref(),
            Some("ArcanaGlyph_1.7.8_amd64.deb")
        );
        assert_eq!(
            file_name_from_url("https://example.com/dl/app.deb?token=1#frag").as_deref(),
            Some("app.deb")
        );
        assert!(file_name_from_url("https://example.com/dl/").is_none());
        assert!(file_name_from_url("https://example.com/dl/..").is_none());
        assert!(file_name_from_url("https://example.com/dl/a\\b").is_none());
    }

    #[test]
    fn reserve_temp_path_creates_unique_nonexistent_path_in_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a = reserve_temp_path(dir.path(), ".deb.tmp").expect("path a");
        let b = reserve_temp_path(dir.path(), ".deb.tmp").expect("path b");
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(dir.path()));
    }

    /// Однократный локальный HTTP-сервер для тестов скачивания: отвечает на
    /// один запрос заданным статусом и телом в фоне, возвращает URL.
    fn spawn_http_server(status_line: &'static str, body: Vec<u8>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let header = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{addr}/asset")
    }

    #[tokio::test]
    async fn fetch_expected_sha256_reads_sums_and_finds_name() {
        let body = b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  app.bin\n".to_vec();
        let url = spawn_http_server("200 OK", body);
        let got = fetch_expected_sha256(&url, "app.bin").await.expect("ожидали хеш");
        assert_eq!(got, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[tokio::test]
    async fn fetch_expected_sha256_errors_when_name_absent() {
        let body = b"deadbeef  other.bin\n".to_vec();
        let url = spawn_http_server("200 OK", body);
        let err = fetch_expected_sha256(&url, "app.bin")
            .await
            .expect_err("без строки для файла должно быть ошибкой");
        assert!(err.contains("нет контрольной суммы"), "err: {err}");
    }

    #[tokio::test]
    async fn download_to_file_verified_writes_matching_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("app.bin");
        let url = spawn_http_server("200 OK", b"abc".to_vec());
        let expected = hex_encode(&Sha256::digest(b"abc"));
        download_to_file_verified(&url, &dest, &expected)
            .await
            .expect("скачивание и сверка");
        assert_eq!(tokio::fs::read(&dest).await.expect("read"), b"abc");
    }

    #[tokio::test]
    async fn download_to_file_verified_removes_file_on_hash_mismatch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("app.bin");
        let url = spawn_http_server("200 OK", b"abc".to_vec());
        let err = download_to_file_verified(&url, &dest, "00000000")
            .await
            .expect_err("несовпадение SHA-256 должно быть ошибкой");
        assert!(err.contains("SHA-256 не совпадает"), "err: {err}");
        assert!(!dest.exists(), "файл с неверным хешем должен быть удалён");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_install_mode_and_downloads_dir_return_usable_values() {
        // Зависит от окружения запуска, поэтому проверяем только валидность
        // варианта и непустой абсолютный путь загрузок.
        match linux_install_mode() {
            LinuxInstallMode::UserAppImage { target } => assert!(!target.as_os_str().is_empty()),
            LinuxInstallMode::SystemDeb => {}
        }
        let dir = downloads_dir().expect("каталог загрузок");
        assert!(dir.is_absolute());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn user_space_target_prefers_appimage_env() {
        let home = Path::new("/home/user");
        let appimage = Path::new("/opt/apps/ArcanaGlyph.AppImage");
        let target = user_space_target(Some(Path::new("/usr/bin/arcanaglyph")), Some(home), Some(appimage));
        assert_eq!(target.as_deref(), Some(appimage));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn user_space_target_detects_home_local_exe() {
        let home = Path::new("/home/user");
        let exe = Path::new("/home/user/.local/bin/arcanaglyph");
        let target = user_space_target(Some(exe), Some(home), None);
        assert_eq!(target.as_deref(), Some(Path::new("/home/user/.local/bin/arcanaglyph")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn user_space_target_none_for_system_deb() {
        let home = Path::new("/home/user");
        let exe = Path::new("/usr/bin/arcanaglyph");
        assert!(user_space_target(Some(exe), Some(home), None).is_none());
        // Соседний каталог `.local2` не должен считаться user-space `.local`.
        let exe2 = Path::new("/home/user/.local2/arcanaglyph");
        assert!(user_space_target(Some(exe2), Some(home), None).is_none());
        assert!(user_space_target(None, Some(home), None).is_none());
    }
}
