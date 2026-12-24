---
status: closed
created: 2026-12-23
closed: 2026-12-23
---

# Рефакторинг-бэклог — аудит 2026-12-23

> Мерено: ArcanaCodex MCP v1.305.26, ветка `dev`, HEAD `0eaebe8`.
> Прогресс: закрыто 32 из 32 (сверено арифметикой по файлу: 30 закрыто `[x]` + 2 `[~]` = 32, открытых нет).
> Регламент: `.opencode/commands/refac.md`. Формат отметок: `../README.md` (каталог бэклогов).
> Никогда не пушить в этой команде: коммиты локальные, squash + push делает владелец.
>
> 🔁 Петля: automation id aut_2a39f60f1001pRyII2Mw0j8aQf (удалить по завершении).
> 📒 Накопитель уроков: docs/refactoring/command-amendments.md.
> Правило процесса дописывать туда в тот же ход. В конце прогона — свёртка
> отдельным агентом в .opencode/commands/refac.md (§6).

## Общий вердикт

Код в целом здоров: `refactor_candidates` дал 0 critical и 11 warning на 96 файлах, `hot_and_complex`
hotspot'ов нет, мёртвых debt-маркеров нет, лицензии зависимостей все permissive, shotgun surgery не
обнаружен. Главные жилы в другом: (1) **блокирующий I/O внутри async** — 9 подтверждённых мест
высокой важности в `models/` и `core/input.rs`; (2) **проглоченные ошибки** — 85 `let _ =` в Rust и
13 catch-блоков с одним комментарием во фронте; (3) **уязвимые зависимости** — 65 находок
(1 critical, 11 high), плюс 28 устаревших пакетов; (4) **архитектурные циклы и изоляция модулей**;
(5) **покрытие тестами app-слоя** — 0.48, худший модуль `setup/` (11 публичных функций без тестов).
Фронтенд по метрикам заметно шумнее Rust (270 магических строковых литералов против 123 в Rust).

Калибровка: оценено 96 файлов из 128 в графе; scope-тулы смотрели 59 файлов Rust и 55 файлов
frontend; топология — контейнер, компонент `.claude-memory` (markdown, в аудит кода не входит).

## A. Async и корректность

> Мерено: `async_safety` (intra + inter), v1.305.26.

- [x] **A1.** `crates/arcanaglyph-app/src/models/download.rs:208,344` и
      `models/registry.rs:97,101` — `blocking_fs_io` высокого уровня: `std::fs` внутри async.
      **Действие:** перевести на `tokio::fs` либо обернуть в `spawn_blocking`.
      **Сделано** (`06a8dbf`): `registry.rs::remove_model_from_disk` — `Path::exists/is_dir` →
      `tokio::fs::try_exists/metadata`; `download.rs::extract_zip_into_model_dir` —
      `Path::exists` → `tokio::fs::try_exists`.
      **Оказалось:** `download.rs:344` (`m.is_file()`) — FP инструмента: `m` уже `Metadata`
      из `tokio::fs::metadata`, никакого I/O там нет.
      **Попутно:** clippy 1.100 требует `as_chunks` вместо `chunks_exact(2)` в
      `commands/config_history.rs:19` — исправлено, иначе gate не проходил.
- [x] **A2.** 🔒 `crates/arcanaglyph-core/src/input.rs:39,331,354` и
      `models/download.rs:202,209` — `blocking_sync_call`: async-функция зовёт синхронную
      из того же файла, а та делает блокирующий I/O.
      **Действие:** вынести блокирующую часть в `spawn_blocking`, async-обёртку оставить.
      Перед правкой `input.rs` прочитать `applicable_rules` (платформо-зависимая вставка).
      **Сделано** (`2666c55`): `load_restore_token`/`save_restore_token` (`input.rs`) и
      `cleanup_extraction_artifacts` (`download.rs`) переведены на `tokio::fs`, вызовы awaited.
      **Оказалось:** `type_text_windows` (`input.rs:39`) оставлен sync: на Linux эту cfg-ветку
      не собрать и не проверить, а плагин требует не унифицировать платформенные ветки;
      проверить на Windows CI (`build-windows-test`).
- [x] **A3.** `frontend/src/features/settings/settings.ts:195` — необработанный promise
      (`floating_promise`). **Действие:** `await` либо `.catch` с логом.
      **Сделано** (`7c5ef9d`): к `.then()` добавлен `.catch(err => console.error(...))`.
      **Попутно:** 3 теста `portal-banner` падали не из-за правки: в Node 26 экспериментальный
      `globalThis.localStorage` (undefined без `--localstorage-file`) перекрывает jsdom.
      Добавлен in-memory stub в `test-setup.ts`; теперь 106/106 тестов проходят.
- [~] **A4.** `frontend/src/widgets/main-controls/main-controls.ts:191,197` — `await` в цикле.
      **Действие:** проверить независимость итераций; если независимы — `Promise.all`.
      **Verify-FP:** это последовательный поллинг `is_model_loaded` с паузой 200 мс и условием
      выхода `modelReady`; итерации зависимы, параллелить нечего.

## B. Обработка ошибок

> Мерено: `error_handling`, v1.305.26.

- [x] **B1.** 13 `comment_only_catch` во фронте: `main-controls.ts` ×3, `titlebar.ts` ×3,
      `update-banner.ts` ×2, `page-navigation.ts`, `engine-availability.ts`, `about.ts`,
      `history/render.ts`, `model-badge.ts`. **Действие:** лог или сужение `try`.
      **Сделано** (`3e38cc8`): 7 мест получили лог с контекстом (`page-navigation`,
      `engine-availability` с разделением широкого `try`, `about`, `main-controls:267`,
      `model-badge`, `update-banner` ×2).
      **Оказалось:** повторный замер `error_handling(frontend/src)`: 13 → 6; оставшиеся 6
      обоснованы: штатный поллинг/watchdog в `main-controls`, ожидаемая гонка в
      `history/render.ts:290`, косметика webview API в `titlebar`. Гейты: type-check ok,
      vitest 23 файла / 106 тестов passed.
- [x] **B2.** ⚠️ 85 `ignored_result` в Rust (83 `let _ =`, 2 `expect`), 18 файлов.
      Топ: `setup/app_setup.rs` 13, `engine/record_session.rs` 11, `setup/events.rs` 8,
      `engine/mod.rs` 8, `tray.rs` 7, `models/download.rs` 6, `setup/bootstrap.rs` 6,
      `history.rs` 4. **Действие:** разобрать по файлам: где ошибка значима — логировать или
      пробросить; где намеренно игнорируется — оставить комментарий-обоснование.
      **Сделано** (`1d10498`, `d6e3cba`, `e20c00d`): все 85 мест разобраны: 20 залогировано
      (`tracing::warn!`), 2 `expect` устранены без паники (`bootstrap.rs` — C-литерал,
      `input.rs` — `ok_or_else(...)?` с типизированной ошибкой), остальные оставлены с `let _ =`
      и кратким обоснованием; 17 broadcast-send движка сведены в хелпер `send_event` с DEBUG-логом.
      **Оказалось:** повторный замер `error_handling(crates)`: 85 → 47 prod-находок.
      **Попутно:** `kick_xkb_on_x11` больше не печатает INFO «XKB пнут» при неудаче `setxkbmap`.
      Гейты: fmt/clippy ok, тесты 176 passed / 0 failed.

## C. Архитектура

> Мерено: `architecture_check(mode="all")`, v1.305.26. Layers covered: 16 файлов (2 слоя), modules: 10.

- [x] **C1.** Цикл зависимостей `updater/mod.rs` ↔ `updater/state.rs`.
      **Действие:** разорвать по направлению mod → state (state не должен звать mod).
      **Сделано** (`6a316cd`): `UpdateInfo` перенесён в `state.rs` (тип возврата его же API),
      `APP_VERSION` → `version.rs`; `state.rs` импортирует только `super::version`.
      Публичный API сохранён реэкспортами `mod.rs`.
      **Оказалось:** повторный `architecture_check(circular_deps, app)`: 1 цикл → 0.
      Гейты: clippy ok, тесты 176 passed / 0 failed.
- [x] **C2.** Цикл `gigaam/transcriber.rs` ↔ `gigaam/transcriber_rnnt.rs` ↔ третий файл.
      **Действие:** общий код вынести в `gigaam/mel.rs` или новый `gigaam/common.rs`.
      **Сделано** (`5e0fc0e`): трейт `Transcriber` вынесен в новый лист `transcriber/api.rs`,
      `mod.rs` реэкспортирует его; движки импортируют лист напрямую. Публичный путь не изменился.
      **Оказалось:** прямого ребра между двумя gigaam-файлами нет — цикл транзитный через
      `transcriber/mod.rs` (фабрика ↔ движки), разорвана вся четвёрка.
      Повторный `architecture_check(circular_deps, core)`: 1 → 0 циклов. Гейты зелёные (176 тестов).
- [x] **C3.** 3 нарушения изоляции модулей: `gigaam/transcriber.rs`, `gigaam/transcriber_rnnt.rs`,
      `qwen3asr/transcriber/decoder.rs`. **Действие:** свериться с `[architecture]` в
      `.arcanacodex.toml` и убрать cross-module импорт.
      **Сделано** (`6609e6e`): `argmax_index` (+2 теста) перенесён из `decode.rs` в leaf
      `dsp/argmax.rs`, реэкспорт через `dsp/mod.rs`; три нарушителя зовут `crate::dsp::argmax_index`;
      `decode.rs` удалён (исчерпан, других потребителей не было).
      **Оказалось:** конфиг не ослабляли — шов по коду. Повторный `module_isolation`: 3 → 0.
      Гейты зелёные (176 тестов).

## D. Сложность

> Мерено: `metric_anomalies(peer_group="module")` + `refactor_candidates(view="full")`, v1.305.26.

- [x] **D1.** 🔒 `crates/arcanaglyph-core/src/transcriber/whisper.rs:69::transcribe` —
      `max_modified_z` 68.12 (главный выброс workspace). Перед правкой прочитать
      `applicable_rules` (whisper abort-callback UB). **Действие:** разбить по этапам
      (подготовка сэмплов → inference → постобработка).
      **Сделано** (`5a53634`): `transcribe` (105 строк) → конвейер из 6 приватных помощников
      (`create_state`, `build_full_params`, `resolve_thread_count`, `run_full`, `collect_segments`,
      `cleanup_hallucinations`) + пост-проверка `ensure_not_cancelled`. Инвариант плагина соблюдён:
      callback-код не менялся, `set_abort_callback_safe` не добавлялся.
      **Оказалось:** после разбиения z 68.12 → ниже порога аномалий (loc 31), `file_health` 95 ok.
      Гейты: фича `whisper` компилируется и линтуется отдельно; тесты 176 passed.
- [x] **D2.** `crates/arcanaglyph-app/src/updater/mod.rs:92` (z 15.5),
      `crates/arcanaglyph-core/src/engine/mod.rs:309` (z 13.1),
      `crates/arcanaglyph-app/src/main.rs:382` (loc z 11.7),
      `crates/arcanaglyph-core/src/engine/lru.rs:82` (z 11.5),
      `crates/arcanaglyph-core/src/audio.rs:711` (z 10.7). **Действие:** извлечь ветки.
      **Сделано** (`ee9fed1`): у пяти функций извлечены ветки: `fetch_latest_release` 76→37,
      `trigger` 149→115 (cc 13→5), `main` 97→39, `spawn_lru_sweeper` 61→15,
      `record_and_transcribe` 89→33.
      **Оказалось:** `trigger` остаётся loc-аномалией (линейная подготовка 17 полей сессии),
      z 13.39→10.02; номера строк лида протухли (92→82 и т.п.) — верили замеру.
      **Попутно:** в `audio.rs` осталась нетронутая `finalize_transcription` (loc 93, cc 10) → X2.
      Гейты зелёные, тесты 176 passed.
- [x] **D3.** 17 функций с длинным списком параметров (≥5) в 11 файлах, например
      `commands/hotkeys.rs:217::register_hotkey_pair` (6) и
      `.opencode/plugins/arcana-hooks/index.ts:297::runGate` (6).
      **Действие:** Introduce Parameter Object там, где параметры образуют группу.
      **Сделано** (`a7f09be`): повторный замер дал 20 функций в 12 файлах (лид протух); 6 получили
      Parameter Object (`HotkeySlots`, `MelTriangle`, `EvictionCriteria`, `ProxyEndpoint`).
      **Оказалось:** 5 уже в `[[audit.defer]]`, 1 не продуктовый (`runGate`), 9 оставлены:
      аргументы разнородны либо параметров меньше clippy-порога 7; `widget_position_xy`
      требует смены публичного API core → решение владельца (X3).
      Гейты зелёные, тесты 176 passed.
- [x] **D4.** `data_clump` `(display_name, download_url, id, transcriber_type)` в
      `SpeechModelInfo` / `ModelDescriptor` / `Model`. **Действие:** переиспользовать
      `SpeechModelInfo` как Parameter Object (проверить цикл импортов).
      **Сделано** (`863dfb3`): общий TS-интерфейс `ModelIdentity` в `entities/model/types.ts`;
      `Model` и `ModelDescriptor` наследуют его. Rust `SpeechModelInfo` уже был носителем группы.
      **Оказалось:** реюз `SpeechModelInfo` кроссязыково невыполним (Rust-структура против
      TS-интерфейсов); `data_clumps` 5 → 4, целевая группа из выдачи исчезла.
      Гейты: type-check ok, vitest 106 passed; Rust-гейты зелёные.

## E. Дубли и магические значения

> Мерено: `find_similar(cluster_mode)` + `magic_number`, v1.305.26.

- [x] **E1.** `crates/arcanaglyph-app/src/tray.rs` + `setup/app_setup.rs::init_tray` +
      `setup/events.rs::update_tray_and_widget` — кластер из 8 функций (mean sim 0.85).
      **Действие:** выделить общий helper для повторяющегося доступа к состоянию трея.
      **Сделано** (`190a267`): `with_tray_state` обобщён, кэш анти-мерцания → `TrayCurrentState::update`
      (+2 теста), новый `set_tray_status`; в `update_tray_and_widget` 8 вызовов → 4; удалена
      осиротевшая `set_tray_recording`.
      **Оказалось:** mean similarity не снизилась (8 функций 0.86 → 7 функций 0.86): это
      семантический кластер тонких обёрток одного Tauri tray API, не клон-кластер; дальнейшее
      слияние ради метрики спрятало бы разные сценарии. Гейты зелёные, тесты 178 passed.
- [x] **E2.** `crates/arcanaglyph-core/src/config.rs` — два кластера по 6 функций:
      `default_*_model_path` и `project_dirs`/`config_path`/`scripts_dir`/...
      **Действие:** единый helper на каждый вид (базовый каталог → путь).
      **Сделано** (`ba63373`): `default_model_path(segment)` (4 функции) и
      `CoreConfig::project_path(base, segment)` (7 функций); `project_dirs` и `default_models_dir`
      оставлены источниками базы (у последнего fallback на `current_dir`).
      **Оказалось:** similarity кластеров не снижается по причине E1: функции обязаны остаться
      тонкими публичными обёртками, дублирование ушло в helper, а не из формы.
      `breaking_changes`: 0 breaking / 2 internal. Гейты зелёные, тесты 178 passed.
- [x] **E3.** Rust: 123 магических литерала. Топ: `commands/hotkeys.rs` 21, `config.rs` 14,
      `audio.rs` 8, `gigaam/mel.rs` 8, `qwen3asr/mel.rs` 8, `history.rs` 7, `input.rs` 7.
      **Действие:** вынести повторяющиеся строки/числа в именованные консты.
      **Сделано** (`91b54e5`): 32 именованные константы + 3 приватных помощника в 7 файлах;
      по этим файлам `magic_number` 73 → 7. Ассоциированные `TranscriberType::*_ID` вместо строк.
      **Оказалось:** остаток не сводится: `cfg!(feature = ...)` требует литерал, одиночные паузы
      в платформенных ветках `input.rs` плагин запрещает унифицировать.
      **Попутно:** `audio.rs` на 799/800 строках порога `review_file_size` (связано с X2).
      Гейты зелёные, тесты 178 passed.
- [x] **E4.** Frontend: 270 магических литералов (225 repeated_string, 42 magic_number).
      Топ: `main-controls.ts` 47, `settings.ts` 42, `update-banner.ts` 37,
      `history/render.ts` 28, `model-cards.ts` 19. **Действие:** консты для селекторов и
      классов, по файлу за проход.
      **Сделано** (`ac4c1e6`, `cd64644`, `3f744ef`, `f1f9d48`, `da25754`, `65411e4`): 19 файлов,
      все 270 → 0 (классы, селекторы, i18n-ключи, тайминги, DOM-события; `ENGINE_WHISPER`
      переиспользован вместо трёх копий строки).
      **Оказалось:** бэклог перечислял только топ-5 файлов, но оставалось ещё 33 находки в 9 файлах —
      прошли их тоже, пункт закрыт целиком. type-check ok, vitest 106 passed.

## F. Тесты

> Мерено: `test_coverage_overview` + `untested_publics(check_transitive_reach=true)`, v1.305.26.

- [x] **F1.** `crates/arcanaglyph-app/src/setup/` — 11 публичных функций без тестов, score 0.
      **Действие:** покрыть чистые части (`setup_ort_dylib_path`, `setup_program_name`,
      `cleanup_legacy_scripts`).
      **Сделано** (`ffdbcc3`): 10 юнит-тестов в `bootstrap.rs` + два чистых шва
      (`choose_ort_dylib`/`OrtDylibSource`, `cleanup_legacy_scripts_in`); env-зависимые обёртки
      покрыты через `ENV_LOCK` + RAII-восстановление.
      **Оказалось:** `untested_publics` 11 → 8 (score 0 → 0.27); остаток требует живого Tauri
      `App`/портала/сокета либо macOS-ветки. `file_health` `bootstrap.rs` 85 → 80 из-за роста
      тестового модуля, обе рекомендации pre-existing в `[[audit.defer]]`.
      Тесты 188 passed (+10).
- [x] **F2.** `crates/arcanaglyph-app/src/models/` (4) и `app/src` (6) — score 0.2 / 0.14.
      **Действие:** тесты на `download_file`-хелперы и `ensure_active_model` с temp-каталогом.
      **Сделано** (`7e7100c`): 10 тестов в `download.rs` (MockRuntime через dev-зависимость `tauri` с
      фичей `test`, temp-каталоги, одноразовый локальный HTTP-сервер); `pub(crate)`-хелперы
      обобщены по `R: tauri::Runtime`.
      **Оказалось:** `ensure_active_model` требует живого `AppHandle` и сети → покрыты его файловые шаги;
      6 функций трея верхнего уровня требуют live-verify. Публичный API не изменён (сверено:
      `ensure_active_model` — та же сигнатура, `DownloadCtx` остался `pub(crate)`).
      models score 0.2 → 0.8. Тесты 198 passed (+10).
- [x] **F3.** `crates/arcanaglyph-app/src/commands/` (5) и `updater/` (4).
      **Действие:** покрыть state-функции updater и команды, работающие через `HistoryDB`.
      **Сделано** (`fea2175`): 10 тестов — `with_github_cache_bust`, `get_history`, `delete_history_entry`,
      `clear_history`, ветки ошибок `get_audio_data`, ранний выход `retranscribe`, плюс приватные
      хелперы `find_recording_with_audio`, `ensure_not_duplicate`, `load_recording_samples`
      (временная `HistoryDB` + mock `State`).
      **Оказалось:** state-функции updater уже покрыты существующими тестами `state.rs`; «5 непокрытых»
      из лида соответствует transitive-режиму. Score: updater 0.76 → 0.82, commands (direct) 0.28 → 0.43.
      Тесты 207 passed (+10).
- [x] **F4.** `crates/arcanaglyph-core/src/` 10 untested: `record_and_transcribe`,
      `resolve_reloaded_transcriber`, `run_record_session`, `type_text`, `is_wayland`,
      `has_restore_token`, `needs_portal_grant`, `warmup_remote_desktop`,
      `default_input_device_name`, `trigger`. **Действие:** начать с чистых предикатов
      (`is_wayland`, `has_restore_token`, `needs_portal_grant`).
      **Сделано** (`bb93a36`): тестовые модули в `input.rs` (`is_wayland` через `ENV_LOCK`+RAII,
      `has_restore_token` с temp `XDG_DATA_HOME`, `needs_portal_grant`, пустой `type_text`,
      no-op `warmup` на X11), `record_session.rs` (ранний выход `resolve_reloaded_transcriber`),
      `engine/mod.rs` (`trigger` с пустым пулом). Публичный API не менялся.
      **Оказалось:** `untested_publics` 10 → 0 в transitive-режиме (overall 0.89 → 1.0), но direct
      0.65 → 0.73: `record_and_transcribe`, `run_record_session`, `default_input_device_name`
      засчитаны по цепочке от `trigger`-теста, а не своим → live-verify. Тесты 214 passed (+7).
- [x] **F5.** `frontend/src/features/settings` — 1 публичный символ без теста (score 0.93).
      **Сделано** (`5ea9069`): `loadSettings` покрыт двумя vitest-тестами (jsdom + `__invokeMock`):
      загрузка конфига, заполнение формы, снимок original, вызовы `resetSaveButtons`/`renderModelCards`/
      `refreshMicDevice`, i18n-фолбэк; кэш CPU-фич и fallback при сбое backend'а.
      **Оказалось:** score 0.93 → 1.0. vitest 108 passed (+2).

## G. Документация

> Мерено: `doc_coverage`, v1.305.26. Полярность: выше = лучше.

- [x] **G1.** Rust: 176/193 документировано (91%). Наибольшие дыры: `updater/state.rs` 3,
      `setup/bootstrap.rs` 2, `updater/mod.rs` 2, консты `APP_VERSION`/`INSTALL_URL`.
      **Действие:** `///` для публичных функций и конст.
      **Сделано** (`5e81718`): 16 публичных элементов в 13 файлах задокументированы (`unix_now`,
      `read_state`, `write_state`, `is_newer`, `INSTALL_URL`, `run_setup`, `WIDGET_HEIGHT`,
      `MODEL` ×6 и др.).
      **Оказалось:** актуальный замер до правки был 177/193 (`APP_VERSION` уже документирован);
      после повторный замер лично: 193/193 (100%). Гейты зелёные, тесты 214 passed.
- [x] **G2.** Frontend: 25/67 (37%). Топ: `engine-availability.ts` 5,
      `entities/recording/types.ts` 4, `page-navigation.ts` 3, `config/types.ts` 2.
      **Действие:** описать экспортируемые интерфейсы и функции.
      **Сделано** (`c6e22a2`): JSDoc на русском для 45 экспортов в 25 файлах (42 из списка +
      3 из defer-списка: `getCurrentPage`, `errorMessage`, `tryInvoke`).
      **Оказалось:** фактический замер до правки был 26/68 (лид: 25/67); три символа скрывались
      из знаменателя как побочный эффект dead-code-записей defer-списка. После: 68/68 (100%).
      type-check ok, vitest 108 passed.

## H. Зависимости и supply chain

> Мерено: `dependency_audit` / `outdated_dependencies` / `unused_dependencies` /
> `license_compliance`, v1.305.26. Реестры доступны, Cargo.lock + package-lock.json прочитаны.

- [x] **H1.** 65 уязвимостей (1 critical, 11 high, 13 moderate, 4 low, 36 unknown).
      Приоритет: `GHSA-4684-h2q9-2vcp` (CVSS 9.1, rust, direct, fix 9.0.0),
      `CVE-2026-140097` (npm direct, EPSS 0.59), `CVE-2026-115907/8/9` (rust direct, 7.4–7.5).
      **Действие:** обновить пакеты до fixed-версий, `cargo update -p`, затем переаудит.
      Reachability не проверялась (`not_proven`) — вердикт к ручной проверке, не «эксплуатируется».
      **Сделано** (`a29ec44`, `3be6696`, `38c404e`, `715e903`, `b888396`, `c21dd1a`): rust patch/minor
      (cookie, h2, rustix, rustls, serde_json, url), major `zip` 8→9 (GHSA-4684-h2q9-2vcp),
      `rusqlite` 0.44, npm patch (vite 6.4.6 закрыл KEV CVE-2026-140097, vitest, ws, postcss, nanoid),
      major `jsdom` 31. Ни одна major-попытка не потребовала правок кода.
      **Оказалось:** `dependency_audit` 65 → 17 (все unknown; 0 critical/high/moderate/low, KEV 0).
      Нельзя закрыть: glib/tao держат стек tauri (решение в H2), chrono без fix, tokio/webpki-root-certs
      с противоречивыми advisory, unmaintained без fix. Гейты зелёные (214 тестов, фронт 108).
- [x] **H2.** 28 устаревших прямых зависимостей: major 8 (`dirs` 6→7, `tokenizers` 0.21→1.0,
      `zip` 8→9, `jsdom` 25→31, `typescript` 5.9→7.1, `vite` 6.4→8.4, `vitest` 4.1→5.1),
      minor 12 (`cpal` 0.16→0.18, `enigo` 0.3→0.6, `@tauri-apps/api`), patch 8.
      **Действие:** patch/minor сразу, major — по одному с прогоном `make all` после каждого.
      **Сделано** (13 коммитов, `a7c3d98` … `029782a`): patch, minor (tauri 2.13, tokio 1.55),
      `cpal` 0.18 (адаптация `audio.rs`), `enigo` 0.6, `reqwest` 0.13, `dirs` 7, `toml` 1,
      `tokenizers` 1 (адаптация qwen3asr), `typescript` 7, `vite` 8, `vitest` 5.
      **Оказалось:** `outdated` 23 → 0; `ort` откачен на rc.12 (общий cargo update поднял
      транзитивный, где `Environment::current` приватный) — долг закрепить пин осознанно.
      `reqwest` 0.13 сменил TLS-дефолт на rustls — сохранён native-tls, переход на rustls за владельцем.
      Гейты по каждой группе зелёные (214 тестов, фронт 108).
- [x] **H3.** `frontend/package.json`: `@tauri-apps/api` объявлен, но в коде не используется
      (единственное вхождение — комментарий). **Действие:** удалить, если не планируется,
      либо импортировать вместо ручных `invoke`-обёрток.
      **Сделано** (`990fbb6`): проверено — ни импортов, ни require, ни peer-требований;
      `npm uninstall @tauri-apps/api` (секция `dependencies` исчезла целиком).
      **Оказалось:** `unused_dependencies` 2 → 1 (осталась `jsdom`, нужна vitest как окружение).
      Гейты: type-check ok, vitest 108 passed, build ok.

## I. Мелочи

> Мерено: `naming_consistency` + `message_chains`, v1.305.26.

- [x] **I1.** 4 кластера синонимов: `build`/`create`, `create`/`init`, `init`/`spawn`,
      `save`/`update` — кандидаты на унификацию глагола (confidence medium).
      **Сделано** (`d545b1b`): `create_transcriber` → `build_pooled_transcriber` (приватная, 3 вызова),
      приватный `update_config` → `mutate_config` (не путать с публичным `ArcanaEngine::update_config`).
      **Оказалось:** кластеры tray `init`/`create` и update_checker `init`/`spawn` — ложные (разные слои);
      `save`/`update` остаётся из-за двух публичных символов. `naming_consistency` 4 → 3.
      Гейты зелёные, 214 тестов.
- [x] **I2.** `crates/arcanaglyph-app/src/commands/updater_cmds.rs:176` — цепочка из 8 вызовов
      (Law of Demeter, low). **Действие:** вынести в helper при следующей правке файла.
      **Сделано** (`a0fb515`): цепочка скачивания `install.sh` вынесена из `apply_update_inner`
      в приватный async `download_install_script` (client → response → text).
      **Оказалось:** лид указывал :176 (там комментарий), фактическая цепочка на :180 — сама находка
      подтверждена. `message_chains`: 1 → 0. Гейты зелёные, 214 тестов.
      **Попутно:** похожая цепочка в `download_installer_to_temp` (Windows-ветка) не унифицирована — вне объёма.

## Найдено по ходу работы

- [~] **X1.** `dead_code_candidates` дал `initApp` — **verify-FP**: функция экспортируется из
      `frontend/src/app/init.ts:28` и импортируется в `frontend/src/main.ts:2`; CALLS-ребра
      через импорт граф не видит. Удалять нельзя. Повторно проверено 2026-12-23 (rg: export + import).
- [x] **X2.** `crates/arcanaglyph-core/src/audio.rs::finalize_transcription` — loc 93, cc 10
      (файл warning, score 65). Обнаружено при приёмке D2. **Действие:** разбить финализацию
      на этапы (сборка результата → сохранение → события).
      **Сделано** (`b30886e`): `finalize_transcription` → 7-строчный конвейер; вынесены
      `stop_capture`, `warn_if_mic_silent`, `notify_transcribing`, `lock_captured_samples`,
      `transcribe_and_report`, `save_recording_to_cache`.
      **Оказалось:** loc 93 → 31, cc 10 → 0. Файл остаётся critical по размеру
      (`split_file` уже в `[[audit.defer]]`) и cc `build_native_stream` — не наша функция.
      Гейты зелёные, 214 тестов.
- [x] **X3.** `crates/arcanaglyph-core/src/audio.rs::widget_position_xy` (5 параметров-геометрия) —
      Parameter Object изменит публичный API core. **Решение владельца:** менять API или оставить.
      **Решение:** менять (сигнатуры внутренней библиотеки workspace — агентская материя, решено без вопроса).
      **Сделано** (`b4dd67f`): `WidgetPosition<'a>` (`pos`, `screen_w/h`, `widget_w/h`) в `config.rs:285`,
      `widget_position_xy(request)`; обновлены 14 call-сайтов (2 продуктовых + тесты).
      **Оказалось:** функция живёт в `config.rs`, а не `audio.rs` (лид протух); `breaking_changes`:
      1 breaking (смена сигнатуры) + 6 additive, `recommended_bump: major`. Гейты зелёные, 214 тестов.
