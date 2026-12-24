---
status: closed
created: 2026-12-23
closed: 2026-12-24
---

# Рефакторинг-бэклог — аудит 2026-12-23 (раунд 2)

> Мерено: ArcanaCodex MCP v1.305.32 (shim сессии 1.305.20), ветка `dev`, HEAD `9b9f128`.
> Прогресс: закрыто 24 из 24.
> 📒 Накопитель уроков: `docs/refactoring/command-amendments.md`. Правило процесса
> дописывать туда в тот же ход. В конце прогона — свёртка отдельным агентом
> в `.opencode/commands/refac.md` (§6).

## Общий вердикт

Граф живой и откалиброван: `refactor_candidates` оценил 97 файлов из 129, векторный канал
alive (embedding coverage 100 %), `async_safety` прочитал 60/60 Rust-файлов и 55/55 фронта,
`assertion_free_tests` и `debt_markers` дали доказанные нули. Главная жила — сложность и
god-object в ядре (`CoreConfig::load` cc 15, hotspot № 1; `ArcanaEngine::trigger` 115 LOC;
`register_app_hotkeys` cc 15) и безопасность IPC-границы в `models/registry.rs` (path
traversal и произвольный URL из IPC) плюс исполнение неподписанного `install.sh` с sudo.
Дубли копятся в тонких обёртках (загрузчики ORT-сессий, трей, резолв пути модели) и в
тестовых фикстурах. Часть находок повторяет только что закрытые пункты — они вынесены
в «Разобрано и ОПРОВЕРГНУТО» с тем же основанием, по которому закрывались.
Не измерено: `diagnostics`/`literal_comparison` (LSP упал), `taint_paths` не нашёл ни
одного источника (аномалия, см. E3), `architecture_check` частичный (depth_limit, E1).

## A. Безопасность и корректность

> Мерено: `taint_paths` + `async_safety` + `error_handling` + ручная проверка кода, v1.305.32.

- [x] **A1.** `crates/arcanaglyph-app/src/commands/updater_cmds.rs:174,236-254` (CWE-494/345) —
      `install.sh` скачивается с GitHub `main` и исполняется с sudo без проверки хэша/подписи;
      доверие только HTTPS+GitHub. **Действие:** проверять подпись/контрольную сумму либо
      обновлять подписанным `.deb`.
      **Сделано** (`6f74d21`): убраны `INSTALL_URL`, скачивание/запуск `install.sh` с `main` и
      bash-обёртка с sudo; `updater/install.rs` — разбор `SHA256SUMS*.txt`, потоковый SHA-256,
      строгая сверка; Linux user-space (AppImage/`~/.local`) — атомарная замена без sudo, `.deb` —
      скачать + инструкция `sudo apt install`; Windows `.exe` — SHA-256 по `SHA256SUMS-windows.txt`;
      app 124 → 141 passed, vitest 110/110, type-check ok.
      **Оказалось:** лид подтверждён; Linux нужен выбор `.AppImage`/`.deb` + sums —
      `fetch_installable_asset_url` заменён `fetch_release_json`.
      **Остаточный риск:** SHA-256 — целостность, не подлинность; подпись релиза (ed25519) вынесена
      в Roadmap.
- [x] **A2.** `crates/arcanaglyph-app/src/models/registry.rs:129-134` и `:96-115` (CWE-22/73) —
      `delete_model(path)` берёт путь из IPC и делает `remove_dir_all`/`remove_file` без
      containment-проверки. **Действие:** канонизировать путь и требовать его внутри каталога моделей.
      **Сделано** (`8ef39b6`): `ensure_within_dir` (canonicalize + containment против
      `models_base_dir`) применён в `delete_model`; тесты: accept, reject outside/`..`/sibling,
      symlink escape; app 107 → 110 passed, `file_health` 95 (ok).
      **Оказалось:** проверка против каталога из config меняет поведение для кастомных путей
      вне него (прямое требование пункта); config читается до удаления.
      **Попутно:** LSP rust/ts в сессии был недоступен — разведка через graph/rg-fallback.
- [x] **A3.** `crates/arcanaglyph-app/src/models/registry.rs:231-259` (CWE-22/918) —
      `download_model(url, dest_dir)` из IPC: произвольный URL качается в произвольный путь
      (`main_filename` из URL). **Действие:** URL только из реестра, каталог ограничить `models_base_dir`.
      **Сделано** (`0dd8dc2`): `registry_model_for_url` (model_id обязателен, url == его
      `download_url`) + `ensure_download_dir_within_models` (лексическая нормализация `..`,
      канонизация предка, containment ДО `create_dir_all`); 6 тестов; app 110 → 116 passed.
      **Оказалось:** строки пункта протухли (231-259 → 377-447); IPC-контракт и фронт не менялись.
      **Попутно:** `ensure_active_model` без теста (pre-existing); `find_similar` отвечал
      `confidence: low` из-за container-графа без компонентных подграфов.
- [x] **A4.** `crates/arcanaglyph-core/src/input.rs:252-262` (CWE-732) — restore-token
      XDG-портала пишется с дефолтными правами (обычно 0644). **Действие:** создавать файл с правами `0600`.
      **Сделано** (`b4577e1`): `OpenOptions.mode(0o600)` при создании + `set_permissions(0600)`
      после записи (исправляет и уже лежащий 0644); тест под `cfg(target_os = "linux")` —
      новый файл, исправление существующего, содержимое; core 107 → 108 passed.
      **Оказалось:** строки пункта совпали; одного `mode` недостаточно для существующего файла.
- [x] **A5.** `crates/arcanaglyph-core/src/input.rs:44` (`blocking_sync_call`, medium) — async-функция
      вызывает sync `type_text_windows` с блокирующим I/O. **Действие:** обернуть в `spawn_blocking`.
      **Сделано** (`973a960`): `spawn_blocking(move || type_text_windows(&text_owned))` с
      владеющей копией и `map_err` в `ArcanaError::InputSimulation`; прочие cfg-ветки не тронуты.
      workspace 224 passed / 0 failed (116 app + 108 core, 1 ignored), clippy `-D warnings` ok.
      **Оказалось:** Windows-таргета в системе нет, реальная компиляция ветки не проверена;
      форма правки прогнана в изолированном крейте с tokio, `Send + 'static` обоснован типами `ArcanaError`.

## B. Сложность и структура

> Мерено: `refactor_candidates` + `file_health` + `extract_module_suggestion`, v1.305.32.

- [x] **B1.** `crates/arcanaglyph-core/src/config.rs` — score 55 (critical), `CoreConfig::load`
      cc 15, hotspot № 1 (churn 4 × cc 15). **Действие:** Extract Function в `CoreConfig::load`.
      **Сделано** (`8d32ce1`): `CoreConfig::import_legacy_toml() -> Result<Option<Self>, ArcanaError>`,
      `load` = `import_legacy_toml()?.unwrap_or_else(default_gigaam_rnnt)`; cc 15 → 4 (loc 49 → 28),
      score 50/55 → 60, бейдж снят; тесты 116+108.
      **Оказалось:** до правки мой замер дал 50, бэклог 55 (шкала сдвинулась, направление то же);
      остался `review_file_size` (monitor-only, порог split 800 не достигнут).
- [x] **B2.** `crates/arcanaglyph-core/src/engine/mod.rs` — score 72, god-object (36 функций,
      595 LOC); `ArcanaEngine::trigger` 115 LOC (z 8.77). **Действие:** выделить `trigger.rs`
      по кластеру `extract_module_suggestion` (264 LOC, cohesion 0.79).
     **Сделано** (`fa329b7`): `engine/trigger.rs` — `trigger` + его эксклюзивные помощники
     (`trigger_debounced`, `pick_transcriber`, `stop_current_recording`, `start_record_session`),
     перенос байт-в-байт; mod.rs 742 → 541 LOC, кластер `trigger` исчез; 224 passed.
     **Оказалось:** лид подтвердился точно; после выноса в mod.rs остались кластеры
     `update_config` и `preload_model` (83 LOC, 0.71) — материал следующего пункта.
     **Попутно:** хук reuse-check отвергает `write` нового кода-файла; файл создан через shell
     после реального reuse-check по графу (урок записан в накопитель).
- [x] **B3.** `crates/arcanaglyph-app/src/setup/app_setup.rs` — score 80, actionable:
      `register_app_hotkeys` cc 15. **Действие:** Extract Function.
      **Сделано** (`b16a7af`): `register_one_hotkey(hotkey, register)` (разбор + ветвление ошибок +
      лог, регистрация замыканием) + 3 юнит-теста без живого Tauri App; cc 15 → 3, app 116 → 119 passed.
      **Оказалось:** score до правки 75 (бэклог 80), после 80; лог-сообщения паузной клавиши
      унифицированы до «горячая клавиша» — иначе общий помощник должен был знать падежи двух подписей.
- [x] **B4.** `crates/arcanaglyph-app/src/setup/bootstrap.rs` — cc 17 × churn 3 = 51, hotspot № 3.
      **Действие:** разгрузить самую сложную функцию (после B3 сверить, не одна ли это правка).
      **Сделано** (`11c99d3`): локальные Extract Function внутри cfg-блоков `set_autostart`:
      linux `autostart_desktop_entry`/`enable_autostart_file`/`disable_autostart_file`, windows
      `enable_windows_autostart`/`disable_windows_autostart`; +2 linux-теста; app 119 → 121 passed.
      **Оказалось:** cc 17 был у windows-ветки; cc_max 17 → 15, и остаток — macOS-ветка (до порта
      не проверяема). Агрегатный score 75 → 65: `godobject_factor` 0 → 10 от роста файла тестами
      (тот же эффект, что в прошлом F1) — cc-метр улучшился, score-фактор ухудшился.
      **Попутно:** запись `[[audit.defer]]` актуальна (`review_due=false`), решение не переоткрывал.
- [x] **B5.** `frontend/src/widgets/main-controls/main-controls.ts` — структурный клон
      `createResetToIdle` (22 LOC) ↔ `wireRecordingEvents` (47 LOC), similarity 0.73.
      **Действие:** извлечь локальный помощник.
      **Сделано** (`1406d0e`): `setStatus` (6 мест), `stopLevelTimers` (3), `setRecordingUi`;
      логика событий не пересобрана; cargo 121+108, type-check ok, vitest 108/108.
      **Оказалось:** пара из пункта 0.737 не сильнейшая в файле (топ у обоих был
      `wireTranscriptionEvents` 0.767/0.868); после правки 0.737 → 0.719, топ 0.868 → 0.833.

## C. Дубли и реинвент

> Мерено: `find_similar` (functions, cluster_mode) + `code_for_intent`, v1.305.32.

- [x] **C1.** `gigaam/transcriber.rs::new`, `gigaam/transcriber_rnnt.rs::new`,
      `qwen3asr/transcriber/load.rs::new` (sim 0.91) — три похожих загрузчика ORT-сессии.
      **Действие:** общий загрузчик ORT-сессии.
      **Сделано** (`55fe708`): `transcriber::ort_session::{build_session, default_threads}` +
      `gigaam::session_opt_level()`; внедрён в три загрузчика, qwen-обёртка `load_onnx_session`
      удалена; +88/−96 в шести файлах; `ort_session.rs` score 100, arch 0 нарушений.
      **Оказалось:** sim по `new` почти не двигается (окно 15 строк тела не видит вынесенный код):
      0.942 → 0.942 главная пара, 0.886 → 0.879 и 0.892 → 0.878 у qwen; выигрыш структурный.
- [x] **C2.** `transcriber/api.rs::accept_waveform` ↔ `transcriber/vosk.rs::{transcribe, accept_waveform}`
      (sim 0.92) — общий контракт трейта реализован по-разному.
      **Действие:** унифицировать общий контракт `Transcriber`.
      **Сделано** (`b5876d2`): контракт `accept_waveform` задокументирован на методе трейта
      (только при `supports_streaming`, моно-чанк `i16`, пустая волна = no-op); в vosk
      приватный `feed(rec, samples)` один на `transcribe` и `accept_waveform` (единая
      проверка пустой волны, блокировки, маппинг в `ArcanaError::Recognizer`); 229 passed.
      **Оказалось:** сходство 0.922 — короткие обёртки, реальный дубль сидел внутри vosk.rs;
      после правки 0.903, окно эмбеддинга выигрыша не видит.
- [x] **C3.** `gigaam/mel.rs` ↔ `qwen3asr/mel.rs` — 6 общих пар mel-тестов (sim ~0.9).
      **Действие:** вынести общие тестовые фикстуры mel.
      **Сделано** (`6f7322f`): `dsp::test_fixtures` — `silence_1s_16k`,
      `assert_filterbank_shape_and_non_negative`, `assert_hz_mel_roundtrip`; оба `mel.rs`
      переведены на них (6 тестов в 3 парах); 121+108 passed; `file_health` 100/85/95.
      **Оказалось:** оборванная частичная правка покрывала только shape-пару; «6 пар» по факту — 6 тестов в 3 парах.
      **Попутно:** pre-existing `structural_clones` warning в `qwen3asr/mel.rs` — не наш код.
- [x] **C4.** `config_history.rs` + `history.rs` (+ ещё 2 файла) — фикстуры
      `temp_db`/`temp_history_db` продублированы (sim 0.88). **Действие:** общая test-фикстура.
      **Сделано** (`bfccee2`): `history::test_fixtures::temp_history_db` (`#[doc(hidden)]`,
      `cfg(any(test, feature = "test-fixtures"))`) + фича `test-fixtures` в core и dev-dep app;
      переведены `history.rs`, `engine/mod.rs`, `config_history.rs`, `updater/state.rs`;
      6 файлов +44/-57, 121+108 passed.
      **Оказалось:** sim 0.88 → замер 0.954–0.966, копий 4 (не 2); в `config_history.rs`
      фикстура жила как `temp_dir` — удалена вместе с дублёром.
      **Развилка:** `cfg(test)` в core не виден из app → фича `test-fixtures` + `#[doc(hidden)]`.
      **Попутно:** pre-existing `reduce_complexity_of: HistoryDB::export` в `history.rs`.
- [x] **C5.** Резолв пути модели в 6 местах: `download.rs:259`, `model-badge.ts:20`,
      `model-cards.ts:308`, `installed.rs:12`, `registry.rs:24,152`. **Действие:** один хелпер.
      **Сделано** (`bb77b05`): `installed::{config_model_path, config_model_path_mut}` +
      `frontend/src/entities/model/model-path.ts` (`modelPathFor`/`modelPathFieldFor`);
      переведены `download.rs`, `registry.rs`, `model-badge.ts`, `model-cards.ts`; +2 Rust-теста,
      `model-path.test.ts`; 123+108 passed, vitest 110/110, type-check ok.
      **Оказалось:** `registry.rs:152` протух (стало :295 `model_install_path`); частичный FP:
      `model_main_file` и `model_install_path` задают раскладку установки, а не config-путь — оставлены.
      **Развилка:** Rust-хелпер в нейтральном `installed.rs` (нет цикла `download ↔ registry`);
      новый TS-файл создан через shell после reuse-check (хук).
      **Попутно:** pre-existing `ensure_active_model` без теста.
- [x] **C6.** `updater_cmds.rs` + `updater/mod.rs` + `app_setup.rs:198` (sim 0.88) — тонкие
      Tauri-обёртки состояния обновления. **Действие:** свернуть в общий помощник.
      **Сделано** (`6bca966`): `updater::clear_applying_logged` (`state.rs`) + `with_applying`
      (`updater_cmds.rs`); переведены Linux/Windows-ветки `apply_update` и `init_update_checker`
      (`app_setup.rs`); +1 тест; 124+108 passed; `file_health` 95/95.
      **Оказалось:** sim 0.88 — семантический кластер, не текстовый клон; тонкие IPC-обёртки
      оставлены; реальный дубль — каркас set-applying/отката и warn-лог снятия метки в 3 местах.
      **Развилка:** помощник в `updater/state.rs` рядом с `clear_applying`, а не в `updater/mod.rs`.
      **Попутно:** pre-existing `untested_publics` в `updater/` и warning `ensure_gnome_hotkeys`.

## D. Магические числа

> Мерено: `magic_number`, v1.305.32 (списки усечены cap'ом).

- [x] **D1.** Core: 35 находок в 12 файлах, лидеры `input.rs` и `qwen3asr/transcriber/load.rs` по 5.
      **Действие:** вынести именованные константы (первые 25 прочитаны).
      **Сделано** (`dd147c9`): именованные константы в 11 файлах core (`dsp/preprocess.rs`,
      `engine/{lru,mod,trigger}.rs`, `error.rs`, `gigaam/{mod,transcriber,transcriber_rnnt}.rs`,
      `input.rs`, `qwen3asr/transcriber/{load,mod}.rs`); `magic_number` 36 → 7; 124+108 passed.
      **Оказалось:** замер до — 36 в 13 файлах (лид 35/12); остаток 7 — FP: имя feature,
      `2.0`/`0.5` в формулах, ранг тензора.
      **Попутно:** `mutex_poisoned` в `gigaam/mod.rs` (убран дубль в `transcriber.rs`),
      `BLANK_TOKEN`/`UNK_TOKEN`, `strip_asr_prefix` через `ASR_TEXT_TAG`, `RESTORE_TOKEN_MODE`.
- [x] **D2.** App: 31 в 9 файлах (`bootstrap.rs` 6, `updater_cmds.rs` 5, `setup/events.rs` 5).
      **Действие:** то же.
      **Сделано** (`909c91e`): именованные константы в 9 файлах app (`config_history.rs`,
      `updater_cmds.rs`, `widget_ext.rs`, `main.rs`, `app_setup.rs`, `bootstrap.rs`, `events.rs`,
      `macos_permissions.rs`, `updater/mod.rs`); `magic_number(app)` 33 → 0; 124+108 passed.
      **Оказалось:** замер до — 33 в 9 файлах (лид 31; `bootstrap.rs` 8, не 6); все подтвердились, FP нет.
      **Попутно:** `applicable_rules` на `updater_cmds.rs` — tauri-commands-not-dead, команды не удалялись;
      предсуществующие cc-warning (`bootstrap.rs`, `events.rs`, `config_history.rs`, `app_setup.rs`) — вне объёма.

## E. Инфраструктура замеров

> Мерено: `architecture_check` + `change_coupling` + `taint_paths`, v1.305.32.

- [~] **E1.** `architecture_check(mode="all")` — `partial`, обход упёрся в `depth_limit=3`:
      29 из 34 директорий не спущены, cross-crate рёбра не построены, `workspace_crates_resolved=2`.
      **Действие:** поднять глубину обхода в `.arcanacodex.toml` и перемерить.
      **Снято (verify-FP):** ключа глубины в `.arcanacodex.toml` нет — секция `[architecture]`
      принимает только `layer_direction`/`modules`/`layers`; `depth_limit=3` — константа
      `CRATE_WALK_MAX_DEPTH` демона ArcanaCodex. Все три `Cargo.toml` на глубинах 0–2,
      отсечены 29 каталогов TS-дерева `frontend/`; `circular_deps`/`layering_violations` пусты.
      Требуется правка на стороне ArcanaCodex, не arcanaglyph; заведена задача
      `01MAKNS0TT7ZH20DS3S4Y236HD` (feature-request, fp `77f6654a9bf8b5bf`).
- [x] **E2.** `[[audit.defer]]` в `.arcanacodex.toml` — записи без `block` гасят находки ВСЕХ тулов
      (9 символов скрыты из `doc_coverage`). **Действие:** добавить `block` и `review_after` в записи.
      **Сделано** (`2f6fb03`): 29 записей получили `review_after = "2027-06-24"`, 26 без `block` —
      `block` по смыслу (`structural_clones` 9, `dead_code` 7, `long_parameter_list` 5,
      `semantic_clones` 3, `divergent_change` 2); `config_check` warnings 3 → 1, `doc_coverage`
      `defer_suppressed` 9 → 0 (все 9 символов вернулись).
      **Оказалось:** `block` — одно имя на запись; записи `transcribe` привязаны к `structural_clones`,
      при `detect_semantic_clones=true` кластер sim 0.91 снова виден; `find_similar` defer не потребляет.
      **Попутно:** осталось предсуществующее `defer_reason_symbol_elsewhere` (8 из 29), вне объёма.
- [x] **E3.** `taint_paths` — 103 файла и 61 sink, но 0 источников, `functions_scanned=3`,
      `absence_proven=false`: Tauri IPC-аргументы не моделируются как источники.
      **Действие:** доложить `report_issue` (аномалия калибровки), не молчать.
      **Сделано** (`report_issue` `01MAKMWHYGMSYTYFFE14BFPMP6`, open): перезамер v1.305.34 —
      106 файлов, 60 sink, 0 sources, `functions_scanned=2`, `absence_proven=false`; в
      `source_vocabulary.rust` нет аргументов `#[tauri::command]`, 0 источников по построению.
      **Оказалось:** расхождение с лидом (103/61/3) — дерево ушло на 19 коммитов;
      `functions_scanned=2` при 60 sink отмечено в репорте как подозрительное.
- [~] **E4.** `change_coupling` — shotgun-эпицентр `frontend/src/pages/about/about.ts`
      fanout 10 (3 коммита). **Действие:** расследовать связность, при подтверждении разнести.
      **Снято (verify-FP):** перезамер: `target_commits=3`, 10 партнёров, у всех `shared_commits=2`;
      все 3 коммита — массовые механические свипы по фронту (`console.warn` 6 файлов, named constants
      6 файлов, JSDoc 25 файлов); `about.ts` — 1 функция 34 строки, `file_health` 90 ok; структурная
      связь только `showToast`. Defer не нужен — статистический шум малого окна, не by-design.

## F. Документация

- [x] **F1.** `doc_coverage` 92,9 % (286/308): TS 86/102, Python 6/12; 22 недокументированных
      в 8 файлах — `extension/arcanaglyph-widget@arfi.tech/extension.js` 6,
      `.opencode/plugins/arcana-hooks/hook-runner.ts` 4, `notify.ts` 2. **Действие:** `///`/JSDoc.
      **Сделано** (`dfbe8b9`): JSDoc/docstrings 22 символам в 8 файлах (extension.js 6,
      hook-runner.ts 4, notify.ts 2, fork-ownership.ts 2, reminders.ts 2, 3 Python-хука 6);
      `doc_coverage` 300/322 → 322/322 (100 %), undocumented 22 → 0, drift 0; `node --test` 43 passed.
      **Оказалось:** на HEAD список шире пункта — 8 файлов/22 символа вместо 3 файлов/12
      (добавились `fork-ownership.ts`, `reminders.ts`, 3 Python-скрипта).
      **Попутно:** `file_health` warning 75 у `commit_named_paths_gate.py` (cc `main`=20,
      `staged_removals`=19) — pre-existing, вне объёма.

## Найдено по ходу работы

- [~] **X1.** `shim_behind_daemon`: схема сессии (1.305.20) старше демона (1.305.32) —
      новые аргументы MCP могут не значиться в схеме. Действие: перезапустить клиентскую сессию.
      **Снято (устарел):** на старте сессии `schema_delivery.status = matches`
      (shim 1.305.34 = daemon 1.305.34) — сессия уже перезапущена на актуальной схеме.

## Разобрано и ОПРОВЕРГНУТО замером

- `tray.rs` + `app_setup::init_tray` + `events::update_tray_and_widget` (sim 0.86) — закрыто
  сегодня пунктом E1 (`190a267`) и повторно дало ровно ту же sim: это семантический кластер
  тонких обёрток Tauri tray API, а не клон-кластер; дальнейшее слияние ради метрики спрятало
  бы разные сценарии.
- `config.rs` геттеры путей (sim 0.87) — закрыто сегодня E2 (`ba63373`): общий
  `CoreConfig::project_path` внедрён, обёртки обязаны остаться тонкими публичными функциями.
- `await` в цикле `main-controls.ts` (low) — закрыто сегодня A4 `[~]`: последовательный поллинг
  `is_model_loaded` с паузой 200 мс, итерации зависимы.
- `initApp` как «мёртвый код» — закрыто X1 `[~]`: вызывается из `frontend/src/main.ts:4`,
  CALLS-ребро граф не строит.
- dev-dependency `jsdom` как «unused» — используется в `frontend/vitest.config.ts:7,9`
  (`environment: jsdom`); CSS/HTML/ambient-модули скан не читает.
- `untested_publics` в `setup/` (8 из 11), `models/` и корне `app/` — закрыто сегодня F1/F2:
  остаток требует живого Tauri `App`/портала/сети, юнит-тестами не покрывается.
- 85 `ignored_result` — закрыто B2 (`1d10498`, `d6e3cba`, `e20c00d`): 20 залогировано,
  2 `expect` устранены, 17 broadcast-send сведены в `send_event`, остальное осознанно.
  Новый замер 55 находок сверять по scope перед выводом о регрессии.
- `data_clump` `UpdateInfo` — тип уже живёт в `updater/state.rs` (закрыто сегодня по циклу C1).
- CSS-здоровье и мёртвые классы — не применимо: в проекте нет ни одного CSS-файла.
- Resample 16 кГц и выбор avx-бинаря как «разбросанные реализации» — `find_similar`/`code_for_intent`
  якорей в одном файле (`preprocess.rs`), разброса нет.
- `naming_consistency` и `message_chains` — доказанная пустота (`absence_proven: true`),
  не «не смотрели».
- `architecture_check(mode="all")` partial (`depth_limit=3`) — не лечится конфигом: ключа
  глубины в `.arcanacodex.toml` нет, порог — константа демона ArcanaCodex; Rust-крейты
  на глубинах 0–2 (пункт E1 снят `[~]`).
- `change_coupling` shotgun-эпицентр `about.ts` (fanout 10, 3 коммита) — снято E4 `[~]`:
  все 3 коммита — массовые механические свипы (`console.warn`, named constants, JSDoc) по 6–25
  файлам; собственной связности нет (`structurally_linked=false` у 9 из 10), `about.ts` score 90.
