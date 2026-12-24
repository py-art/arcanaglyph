// crates/arcanaglyph-app/src/updater/mod.rs
//
// Авто-обновления ArcanaGlyph: фоновая проверка GitHub Releases,
// баннер «Доступно обновление» в UI, безопасная установка скачанного
// артефакта с проверкой SHA-256 (без sudo и без install.sh из main).
//
// Persistence — через существующий HistoryDB::set_setting/get_setting
// (ключ "update_state", значение — JSON UpdateState). То же самое
// что делает CoreConfig — никаких новых файлов в data_dir.
//
// Версия читается через env!(CARGO_PKG_VERSION) этого крейта (app),
// а не core: именно версия arcanaglyph-app фигурирует в .deb / AppImage
// (tauri.conf.json синхронизируется с app/Cargo.toml). У core своя
// версия, и она может разойтись.
//
// Модуль разбит на подмодули по концернам (символы реэкспортированы, чтобы
// путь `updater::*` для внешних потребителей не менялся):
//   version.rs — APP_VERSION + разбор/сравнение версий (parse_release_tag, is_newer)
//   asset.rs   — отбор устанавливаемого asset'а под платформу (.deb/.AppImage/.exe)
//   install.rs — проверка SHA-256 и безопасное скачивание артефактов (Linux/Windows)
//   state.rs   — UpdateState/UpdateInfo persistence + флаги dismissed/applying
// Здесь остаётся HTTP-оркестрация: fetch_latest_release + check_for_update.

use arcanaglyph_core::error::ArcanaError;
use arcanaglyph_core::history::HistoryDB;

mod asset;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) mod install;
mod state;
mod version;

pub use asset::*;
pub use state::*;
pub use version::*;

use self::state::pending_info_from_state;

const RELEASES_API: &str = "https://api.github.com/repos/py-art/arcanaglyph/releases/latest";
const CHECK_TIMEOUT_SECS: u64 = 10;
/// HTTP-статус 304 Not Modified — ETag не изменился, тело ответа пустое.
const HTTP_NOT_MODIFIED: u16 = 304;
/// Значение Cache-Control/Pragma для обхода залипшего CDN-кэша.
const NO_CACHE: &str = "no-cache";
/// Условный заголовок ETag-кэша GitHub Releases API.
const IF_NONE_MATCH: &str = "If-None-Match";

/// Навешивает на GET-запрос к GitHub Releases API общие заголовки + cache-buster.
/// Cache-buster (уникальный query `_` + `no-cache` заголовки): GitHub-CDN edge и
/// промежуточные прокси иногда залипают на старом снимке релиза (поймали на
/// ноутбуке без AVX: релиз уже с готовым .deb, а API отдавал версию без него →
/// баннер молчал, install.sh падал на «.deb asset not found»). ETag (If-None-Match)
/// продолжает работать: GitHub считает ETag по ресурсу, query `_` игнорит.
/// Дублировался в `fetch_latest_release` и `fetch_installable_asset_url`.
pub(super) fn with_github_cache_bust(req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    req.query(&[("_", unix_now().to_string())])
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("Cache-Control", NO_CACHE)
        .header("Pragma", NO_CACHE)
}

/// Результат запроса к GitHub Releases API. Разделяет три состояния,
/// чтобы `check_for_update` мог корректно вести ETag-кэш и при этом НЕ
/// показывать баннер, пока обновление реально нельзя установить.
#[derive(Debug, Clone)]
pub enum ReleaseFetch {
    /// 304 Not Modified — состояние релиза не изменилось с прошлого ETag.
    NotModified,
    /// Релиз получен И в нём есть готовый к установке `.deb` asset.
    Available { info: UpdateInfo, etag: Option<String> },
    /// Релиз получен, но устанавливать нечего: либо `.deb` ещё не залит
    /// (CI всё ещё собирает пакеты), либо tag нестандартный/pre-release.
    /// ETag всё равно возвращаем — caller его сохранит, чтобы следующая
    /// проверка получила 304/200 корректно (заливка asset'а меняет
    /// представление релиза → ETag сменится → 200 с готовым `.deb`).
    Unavailable { etag: Option<String> },
}

/// Запрашивает GitHub Releases API. Возвращает:
/// - `Ok(ReleaseFetch::Available { info, etag })` — релиз есть И в нём
///   лежит готовый к установке `.deb`.
/// - `Ok(ReleaseFetch::Unavailable { etag })` — релиз есть, но `.deb` ещё
///   не залит (CI собирает) ЛИБО tag pre-release / нестандартный.
/// - `Ok(ReleaseFetch::NotModified)` — 304 Not Modified.
/// - `Err(_)` — сетевая/HTTP ошибка. Caller применяет exponential backoff.
pub async fn fetch_latest_release(etag: Option<&str>) -> Result<ReleaseFetch, ArcanaError> {
    let Some(resp) = fetch_release_response(etag).await? else {
        return Ok(ReleaseFetch::NotModified);
    };

    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let text = resp
        .text()
        .await
        .map_err(|e| ArcanaError::Internal(format!("GitHub API read: {}", e)))?;
    let body = parse_release_body(&text)?;

    let tag_name = body.get("tag_name").and_then(|v| v.as_str()).unwrap_or_default();

    if parse_release_tag(tag_name).is_none() {
        // Нестандартный / pre-release tag — обновлением не считаем, но
        // ETag сохраняем (Unavailable), чтобы следующий запрос был 304.
        return Ok(ReleaseFetch::Unavailable { etag: new_etag });
    }

    // Ключевая проверка: показываем обновление ТОЛЬКО когда в релизе уже
    // лежит готовый asset под текущую платформу (.deb/.exe). Иначе релиз
    // опубликован, но CI ещё собирает пакеты (см. `release_has_installable_asset`).
    if !release_has_installable_asset(&body) {
        return Ok(ReleaseFetch::Unavailable { etag: new_etag });
    }

    Ok(ReleaseFetch::Available {
        info: update_info_from_body(&body, tag_name),
        etag: new_etag,
    })
}

/// Отправляет запрос к GitHub Releases API и отсеивает неинформативные ответы:
/// `Ok(None)` — 304 Not Modified, `Ok(Some(resp))` — успешный ответ,
/// `Err` — сеть/HTTP-статус.
async fn fetch_release_response(etag: Option<&str>) -> Result<Option<reqwest::Response>, ArcanaError> {
    let req = build_release_request(etag)?;
    let resp = req
        .send()
        .await
        .map_err(|e| ArcanaError::Internal(format!("update fetch: {}", e)))?;

    let status = resp.status();
    if status.as_u16() == HTTP_NOT_MODIFIED {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(ArcanaError::Internal(format!("GitHub API status {}", status.as_u16())));
    }
    Ok(Some(resp))
}

/// Собирает GET-запрос к GitHub Releases API: HTTP-клиент с таймаутом, общие
/// заголовки/cache-buster и условный `If-None-Match` при наличии ETag.
fn build_release_request(etag: Option<&str>) -> Result<reqwest::RequestBuilder, ArcanaError> {
    // User-Agent обязателен (его проставляет build_http_client): без него
    // GitHub возвращает 403 + "Request forbidden by administrative rules".
    let client = crate::net::build_http_client(CHECK_TIMEOUT_SECS)?;
    let req = with_github_cache_bust(client.get(RELEASES_API));
    Ok(match etag {
        Some(etag) => req.header(IF_NONE_MATCH, etag),
        None => req,
    })
}

/// Парсит тело ответа GitHub Releases API. reqwest у нас собран с
/// features = ["stream"] без "json", поэтому JSON разбираем вручную через
/// serde_json. Не добавляем "json" фичу — она тянет лишние deps (mime).
fn parse_release_body(text: &str) -> Result<serde_json::Value, ArcanaError> {
    serde_json::from_str(text).map_err(|e| ArcanaError::Internal(format!("GitHub API parse: {}", e)))
}

/// Достаёт из тела релиза поля для `UpdateInfo`: URL релиза, дату публикации
/// и версию без префикса `v`.
fn update_info_from_body(body: &serde_json::Value, tag_name: &str) -> UpdateInfo {
    UpdateInfo {
        latest_version: tag_name.strip_prefix('v').unwrap_or(tag_name).to_string(),
        release_url: body
            .get("html_url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        published_at: body
            .get("published_at")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
    }
}

/// Полный цикл проверки: GitHub fetch → state update → возврат
/// `UpdateInfo` если есть newer и не dismissed. Используется и фоновым
/// checker'ом (`force == false`), и manual-кнопкой «Проверить обновления»
/// (`force == true`).
///
/// `force` пропускает ETag-кэш: ручная проверка всегда запрашивает полный
/// 200 со свежим состоянием релиза вместо 304. Это лечит залипание на старом
/// ETag, когда GitHub однажды отдал снимок без готового `.deb` (CI ещё заливал
/// пакеты / залипший CDN edge) — иначе последующие 304 держали бы баннер
/// молчащим, пока релиз давно установим.
pub async fn check_for_update(db: &HistoryDB, force: bool) -> Result<Option<UpdateInfo>, ArcanaError> {
    let mut state = read_state(db);
    let etag = if force { None } else { state.etag.as_deref() };
    let fetch = fetch_latest_release(etag).await?;

    state.last_check_at = Some(unix_now());

    let info = match fetch {
        ReleaseFetch::Available { info, etag } => {
            state.latest_known = Some(info.latest_version.clone());
            state.latest_release_url = Some(info.release_url.clone());
            state.latest_published_at = Some(info.published_at.clone());
            if let Some(etag) = etag {
                state.etag = Some(etag);
            }
            Some(info)
        }
        ReleaseFetch::Unavailable { etag } => {
            // Релиз есть, но устанавливать пока нечего (.deb не залит /
            // pre-release tag). ETag сохраняем — politeness к rate-limit,
            // но `latest_known` НЕ трогаем, чтобы баннер не появился, пока
            // обновление реально не станет устанавливаемым.
            if let Some(etag) = etag {
                state.etag = Some(etag);
            }
            None
        }
        ReleaseFetch::NotModified => {
            // 304: содержимое релиза не изменилось с прошлого fetch. Берём уже
            // зафиксированный `latest_known` из кэша — иначе известное обновление
            // «пропадало» на первом же 304 (баг: «Установлена последняя версия»
            // при наличии newer установимого .deb). Актуальность отсеет общий
            // фильтр is_newer/dismissed/applying ниже.
            pending_info_from_state(&state)
        }
    };

    write_state(db, &state)?;

    Ok(info.filter(|i| {
        is_newer(&i.latest_version, APP_VERSION)
            && state.dismissed_version.as_deref() != Some(i.latest_version.as_str())
            && state.applying_version.as_deref() != Some(i.latest_version.as_str())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cache-buster навешивает уникальный query `_` и no-cache-заголовки, но не
    /// ломает ETag-путь: `If-None-Match`, выставленный caller'ом, остаётся в
    /// запросе (GitHub считает ETag по ресурсу и query `_` игнорирует).
    #[test]
    fn github_cache_bust_adds_query_and_headers_keeping_etag() {
        let req = with_github_cache_bust(
            reqwest::Client::new().get("https://api.github.com/repos/py-art/arcanaglyph/releases/latest"),
        )
        .header("If-None-Match", "W/\"etag-1\"")
        .build()
        .expect("request строится без сети");

        let query = req.url().query().expect("query с cache-buster");
        assert!(
            query.starts_with("_=") && query.len() > 2,
            "ожидали непустой `_`-параметр, получили: {query}"
        );

        let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        assert_eq!(header("Accept"), Some("application/vnd.github+json"));
        assert_eq!(header("X-GitHub-Api-Version"), Some("2022-11-28"));
        assert_eq!(header("Cache-Control"), Some("no-cache"));
        assert_eq!(header("Pragma"), Some("no-cache"));
        assert_eq!(header("If-None-Match"), Some("W/\"etag-1\""), "ETag не должен теряться");
    }
}
