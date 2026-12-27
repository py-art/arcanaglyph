// crates/arcanaglyph-app/src/setup/macos_permissions.rs
//
// Логирование статуса macOS-разрешений при старте. macOS гейтит ключевые
// возможности приложения тремя отдельными грантами в System Settings →
// Privacy & Security:
//   * Accessibility    — нужен для симуляции вставки текста (enigo) в чужие окна;
//   * Input Monitoring — нужен для глобального хоткея (перехват нажатий клавиш);
//   * Microphone       — нужен для записи; системный промпт всплывает сам при
//                        первом доступе через cpal (описание — в Info.plist,
//                        ключ NSMicrophoneUsageDescription). Статус здесь не
//                        опрашиваем: нет чистого C-API без AVFoundation/objc.
//
// Цикл итераций на macOS медленный (своего Mac нет, тест через друга в другом
// городе), поэтому статус каждого гранта пишем в лог при старте — denied видно
// сразу из лог-файла, не гадаем по симптомам. Опрос — через прямой FFI к
// системным фреймворкам, без новых крейтов и без objc-messaging.

use serde::Serialize;

// FFI к системным фреймворкам — линкуется только на macOS.
#[cfg(target_os = "macos")]
mod ffi {
    // AXIsProcessTrusted (ApplicationServices): возвращает Boolean (unsigned char),
    // != 0 если процессу выдан грант Accessibility.
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        pub fn AXIsProcessTrusted() -> u8;
    }

    // IOHIDCheckAccess (IOKit): статус доступа к HID-событиям (Input Monitoring).
    // request: kIOHIDRequestTypeListenEvent = 1.
    // возврат IOHIDAccessType: 0 = granted, 1 = denied, 2 = unknown.
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        pub fn IOHIDCheckAccess(request: u32) -> u32;
    }
}

// kIOHIDRequestTypeListenEvent — запрашиваем право слушать (а не постить) события.
#[cfg(target_os = "macos")]
const K_IOHID_REQUEST_TYPE_LISTEN_EVENT: u32 = 1;

// Человекочитаемая метка выданного гранта — единый текст лога и статуса.
const STATUS_GRANTED: &str = "granted";

// Человекочитаемая метка для IOHIDAccessType. Чистая функция (без FFI) —
// компилируется и тестируется на всех платформах, не только в macOS-CI; на
// не-macOS её зовёт только тест, поэтому глушим dead_code там.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn hid_access_label(status: u32) -> &'static str {
    match status {
        0 => STATUS_GRANTED,
        1 => "denied — глобальный хоткей не сработает",
        _ => "unknown (ещё не запрашивалось)",
    }
}

/// Логирует статус macOS-разрешений при старте приложения. Вызывается один раз
/// из `run_setup` под `#[cfg(target_os = "macos")]`.
#[cfg(target_os = "macos")]
pub fn log_macos_permission_status() {
    // SAFETY: обе функции — системные C-API фреймворков без аргументов-указателей
    // и без побочных эффектов кроме чтения статуса гранта. Линкуются через
    // `#[link(... kind = "framework")]` в модуле `ffi`.
    let accessibility = unsafe { ffi::AXIsProcessTrusted() } != 0;
    let input_monitoring = unsafe { ffi::IOHIDCheckAccess(K_IOHID_REQUEST_TYPE_LISTEN_EVENT) };

    tracing::info!(
        "[macOS permissions] Accessibility (вставка текста) = {}",
        if accessibility {
            STATUS_GRANTED
        } else {
            "denied — вставка текста не сработает"
        }
    );
    tracing::info!(
        "[macOS permissions] Input Monitoring (глоб. хоткей) = {}",
        hid_access_label(input_monitoring)
    );
    tracing::info!(
        "[macOS permissions] Microphone = системный промпт при первом доступе (cpal); \
         статус не опрашивается (нужен AVFoundation/objc)"
    );
}

/// Статусы разрешений macOS для UI: выдан ли грант Accessibility (симуляция
/// вставки текста) и Input Monitoring (глобальный хоткей). Поля уходят во фронтенд
/// в snake_case (`accessibility`, `input_monitoring`) — как и остальные команды.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MacosPermissions {
    pub accessibility: bool,
    pub input_monitoring: bool,
}

/// Tauri-команда: опросить текущие статусы разрешений macOS.
/// На не-macOS возвращает `None` — фронтенд не показывает macOS-блок настроек.
/// На macOS: Accessibility — `AXIsProcessTrusted() != 0`, Input Monitoring —
/// `IOHIDCheckAccess(kIOHIDRequestTypeListenEvent) == 0` (0 = granted).
#[tauri::command]
pub fn get_macos_permissions() -> Option<MacosPermissions> {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: системные C-API без аргументов-указателей; линкуются через
        // `#[link(... kind = "framework")]` в модуле `ffi` (только macOS).
        let accessibility = unsafe { ffi::AXIsProcessTrusted() } != 0;
        let input_monitoring = unsafe { ffi::IOHIDCheckAccess(K_IOHID_REQUEST_TYPE_LISTEN_EVENT) } == 0;
        Some(MacosPermissions {
            accessibility,
            input_monitoring,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// URL панели System Settings → Privacy & Security для вида разрешения.
/// `x-apple.systempreferences:` открывается утилитой `open` (работает и в
/// свежих macOS, где панель переехала в System Settings). Неизвестный вид
/// разрешения — понятная русская ошибка. Чистая функция — тестируется везде.
pub(crate) fn permission_settings_url(kind: &str) -> Result<&'static str, String> {
    match kind {
        "accessibility" => Ok("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"),
        "input_monitoring" => Ok("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"),
        "microphone" => Ok("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"),
        other => Err(format!(
            "Неизвестный вид разрешения macOS: '{}' (ожидается accessibility, input_monitoring или microphone)",
            other
        )),
    }
}

/// Tauri-команда: открыть нужную панель Privacy & Security в System Settings.
/// `kind`: `"accessibility"` | `"input_monitoring"` | `"microphone"`.
/// На не-macOS возвращает понятную ошибку.
#[tauri::command]
pub fn open_macos_permission_settings(kind: String) -> Result<(), String> {
    let url = permission_settings_url(&kind)?;
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg(url)
            .status()
            .map_err(|e| format!("Не удалось открыть системные настройки: {}", e))?;
        if !status.success() {
            return Err(format!(
                "Не удалось открыть системные настройки (open завершился с кодом {:?})",
                status.code()
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = url;
        Err("Открытие системных настроек macOS доступно только на macOS".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_access_label_maps_known_statuses() {
        assert_eq!(hid_access_label(0), "granted");
        assert!(hid_access_label(1).starts_with("denied"));
        assert!(hid_access_label(2).starts_with("unknown"));
        // любой неизвестный код → ветка unknown
        assert!(hid_access_label(99).starts_with("unknown"));
    }

    #[test]
    fn permission_settings_url_maps_known_kinds_and_rejects_unknown() {
        let acc = permission_settings_url("accessibility").expect("accessibility");
        assert!(acc.starts_with("x-apple.systempreferences:"));
        assert!(acc.ends_with("?Privacy_Accessibility"));

        let im = permission_settings_url("input_monitoring").expect("input_monitoring");
        assert!(im.starts_with("x-apple.systempreferences:"));
        assert!(im.ends_with("?Privacy_ListenEvent"));

        let mic = permission_settings_url("microphone").expect("microphone");
        assert!(mic.starts_with("x-apple.systempreferences:"));
        assert!(mic.ends_with("?Privacy_Microphone"));

        let err = permission_settings_url("unknown").unwrap_err();
        assert!(err.contains("Неизвестный вид разрешения"), "err: {err}");
        assert!(permission_settings_url("").is_err());
    }

    #[test]
    fn macos_permissions_serializes_snake_case_fields() {
        let json = serde_json::to_value(MacosPermissions {
            accessibility: true,
            input_monitoring: false,
        })
        .expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({ "accessibility": true, "input_monitoring": false })
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn macos_permissions_none_and_open_error_outside_macos() {
        // На не-macOS статусов нет — фронтенд получает None.
        assert!(get_macos_permissions().is_none());
        // Валидный kind на не-macOS — понятная ошибка «только на macOS».
        let err = open_macos_permission_settings("accessibility".to_string()).unwrap_err();
        assert!(err.contains("только на macOS"), "err: {err}");
    }
}
