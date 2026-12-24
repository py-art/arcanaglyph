---
description: Полный аудит ArcanaGlyph через ArcanaCodex MCP (диагностика, без правок)
argument-hint: "[опц. path_prefix/модуль для фокус-аудита или ветка для diff-аудита]"
subagent: false
---

# Полный аудит ArcanaGlyph через ArcanaCodex MCP

> 🧩 **Соответствие инструментов (эта сборка OpenCode).**
> `arcana-codex.<tool>` означает MCP-тул сервера `arcana-codex`; вызывать его в Code Mode:
> `execute` → `await tools["arcana-codex"]["<tool>"]({ ... })`.
> `search({query: …})` заменяет прежний `ToolSearch`.
> Суб-агенты запускаются инструментом `subagent({agent, description, prompt})`.
> Если в тексте встретится `AskUserQuestion` — это инструмент `question`.
>
> - 🧭 **Запускать в основной сессии под агентом `build`.** `general` и `explore` — суб-агенты:
>   `general` не может запускать других суб-агентов и задавать вопросы, поэтому аудит-волна
>   в нём не развернётся.

Проведи **полный аудит кодовой базы**, используя исключительно MCP-сервер
`arcana-codex` (инструменты `arcana-codex.*`). Это persistent граф символов +
LSP fan-out + vector index по Rust / TypeScript. Он заменяет `Read большого файла` +
`rg по символу` + ручную склейку — а НЕ дополняет их. `Read` / `rg` / `grep` / `fd` —
только fallback (см. правила ниже). **Python в репозитории нет** — Python-специфичные
инструменты (`framework_aware_refs` и пр.) не нужны.

Это **dogfood**: мы разрабатываем ArcanaCodex и не имеем права проповедовать MCP-first,
не гоняя свои же analysis-тулы на своём коде. Аудит **только читает** — никаких правок.
Фиксы/рефактор — отдельный шаг, строго по dogfood-ритуалу из `CLAUDE.md`
(fmt → lint → MCP coverage → MCP refactor → тесты → commit без push),
только после согласования.

**Аргумент:** `$ARGUMENTS` — если задан путь/`path_prefix`/модуль, сфокусируй аудит на
нём (передавай в `path_prefix`/`scope` где применимо). Если задана ветка/MR — включи
diff-категорию (см. ниже). Если пусто — аудит всего репо.

**Режим по умолчанию — ВОЛНА СУБ-АГЕНТОВ** (владелец 2026-12-23): аудит лишь ЧИТАЕТ дерево,
поэтому раскладывается на параллельных исполнителей и не забивает контекст основной сессии
сырыми envelope. `solo` в аргументе — ручной режим: всё в одной сессии (для крошечного
фокус-аудита одного модуля или когда суб-агенты недоступны).

## Карта проекта (для прицеливания tools)

Cargo workspace, два крейта + фронтенд:

- **arcanaglyph-core** (`crates/arcanaglyph-core/src/`) — библиотека (`[lib]`):
  - `lib.rs` — публичный API: `ArcanaEngine`, `CoreConfig`, `EngineEvent`, `ArcanaError`
  - `engine.rs` — движок: start/stop записи, broadcast событий
  - `transcriber/` — трейт `Transcriber`, фабрика `build_transcriber`, `vosk.rs`,
    `whisper.rs`; `gigaam/`, `qwen3asr/` (mel.rs, transcriber.rs) — ONNX/CTC-движки
  - `dsp/` — `spectral.rs` (STFT/Hann), `preprocess.rs` (trim_silence/resample) — leaf
  - `audio.rs` — захват через `cpal`; `input.rs` — вставка текста (clipboard + XDG/Ctrl+V/
    Shift+Insert, платформо-зависимо); `config.rs`/`db.rs` — SQLite; `error.rs` — `thiserror`
- **arcanaglyph-app** (`crates/arcanaglyph-app/src/`) — Tauri v2 приложение:
  - `main.rs` — точка входа (logging + panic-hook + Tauri Builder + хоткеи)
  - `setup/` — `bootstrap.rs`, `app_setup.rs`, `events.rs`
  - `commands/` — Tauri-команды (`updater_cmds.rs`, `platform.rs`, history/config/models)
  - `updater.rs` — авто-обновления (GitHub Releases, ETag, asset-проверка); `tray.rs`
- **frontend** (`frontend/src/`) — TypeScript + Vite, FSD-структура, IPC через Tauri.
  Тест-харнесс: vitest + jsdom (`npm --prefix frontend test`).

Примеры `path_prefix`: `crates/arcanaglyph-core/src/`, `crates/arcanaglyph-app/src/`,
`frontend/src/`. Арх-правила и плагины — в `.arcanacodex.toml` (`[architecture]`) и
`.arcanacodex/plugins/*.toml`.

## Правила работы

1. **FIRST ACTION — `ping`.** Без исключений. Только после успешного pong — любая другая
   работа. Зафиксируй `server_version` из ответа.
2. **MCP-FIRST.** Первый инструмент по любому вопросу про код = MCP-tool. К `rg`/`Read`/`fd`
   переходи ТОЛЬКО если: (a) MCP-tool вернул `confidence: low` или пустой scope, (b) файл
   вне индекса (vendor, node_modules, `*.md`, бинарь, язык вне Rust/TS), (c) задача
   тривиально-литеральная (точная подстрока, git/npm/cargo команда).
3. **Читай envelope целиком** — `confidence`, `*_polarity`/`legend`, `partial`-флаги. Не
   интерпретируй score без указанной полярности. Где `confidence: low/medium` — помечай
   вывод как требующий ручной проверки, не подавай как факт.
4. **Ничего не правь.** Этот прогон — диагностика и отчёт.

## 0. Старт (обязательно)

- `arcana-codex.ping` — первое действие, без исключений. Зафиксировать `server_version` и
  блок `components`.
- `arcana-codex.list_issues(status="open")` — глянуть открытые записи (контекст, не блокер).

## 0a. Калибровка инструментов — ПЕРЕД сбором находок

**Пустой отчёт неотличим от чистого кода.** Если инструменты молчат, отчёт напечатает
«нечего рефакторить», и читатель примет это за хорошую новость. Три проверки, секунды работы:

1. **КОМПОНЕНТЫ?** `ping` возвращает блок `components`, когда workspace — контейнер
   Component Model: его собственный граф пуст ПО ПОСТРОЕНИЮ, код живёт в компонентах.
   У arcanaglyph в `components` объявлен `.claude-memory` (память, markdown) — она в аудит
   КОДА не входит; аудит идёт по корневому workspace. Если появится компонент с кодом —
   разворачивать агентов по нему (`workspace=<component path>`), иначе сказать в шапке
   отчёта прямо: «workspace — контейнер, отчёт по нему пуст по построению, компоненты: …».
   Молчаливый пустой отчёт запрещён.
2. **ИНСТРУМЕНТ ЖИВ?** Сверить, сколько граф ЗНАЕТ и сколько тулы реально посмотрели.
   `refactor_candidates` отдаёт `stats.files_scored` и `workspace_files_total`; scope-тулы
   (`taint_paths`, `doc_coverage`, `assertion_free_tests`, `message_chains`,
   `metric_anomalies`, `smell_scan`) несут блок `selection` (`files_selected`, `cap`,
   `excluded {over_cap, ignored_dirs, non_language_ext, symlinks_skipped,
   minified_or_generated}`). 11k символов в графе и 0 кандидатов — это не здоровая кодовая
   база, это мёртвый инструмент. Ненулевой `over_cap`/`ignored_dirs` означает, что
   результат — ВЫБОРКА, а не перепись.
3. **ШАПКА ОТЧЁТА НЕСЁТ ЧИСЛА.** Строка вида «оценено N файлов из M в графе; scope-тулы
   смотрели K файлов, cap срезал L» — обязательна. Без неё читатель не отличит «чисто» от
   «не смотрели».

**Стоп-условие.** Если калибровка не сходится (тулы видят ~0 при непустом графе, или
компоненты не развёрнуты) — **НЕ выдавать бэклог**. Написать, что именно не сошлось и что
сделать (`reindex`, прогон по компонентам, поднять cap). Пустой бэклог сегодня читается
как хорошая новость — ровно тот режим отказа, ради которого заводилась калибровка.

## Покрытие — все тулы, не только сегодняшние

Аудит должен прогнать **каждый** релевантный `arcana-codex.*` analysis-тул,
**включая добавленные в будущем**. НЕ полагайся только на список ниже — MCP-сервер растёт,
фиксированный перечень устаревает. Перед прогоном обнаружь актуальный набор:

```text
search({query: "arcana-codex audit health security coverage dependency debt anomaly"})
```

и аналогичными запросами — включи новые analysis-тулы в подходящую категорию.

> **`db_schema` намеренно НЕ в списке** — у нас нет ORM (SQLite через `rusqlite`/`rusqlite`-
> обёртки напрямую), тул вернёт пусто. Не тратить на него агента. **Route-тулы**
> (`route_index_inspect`/`route_callers`) тоже НЕ нужны — у Tauri-приложения нет HTTP-роутов
> (IPC-команды framework-dispatched, но это не web-маршруты; их FP покрыт плагином
> `tauri-commands-not-dead`).

## Ловушки интерпретации (читать ПЕРЕД выводом находок)

Не выдавать сырой вывод тула за факт. Каждому суб-агенту передать релевантные:

- `dead_code_candidates` — **высокий FP.** Каждого кандидата подтверждать `who_calls` /
  `references` ПЕРЕД «можно удалить». FP на функциях-значениях (`.map(fn)`), cross-language
  вызовах, и особенно на `#[tauri::command]` (регистрируются макросом `generate_handler!`,
  ребро через макрос граф не видит — см. плагин `tauri-commands-not-dead`).
- `architecture_check` — проверять `layers_coverage` / `layering_zero_coverage`: пустой
  `layering_violations:[]` при НУЛЕВОМ coverage — это глоб-промах (globs в `[architecture]`
  не покрыли файлы), НЕ «слои чисты». Напоминание: cross-crate рёбра Rust-резолвер не строит —
  осмысленны только intra-crate инварианты (см. `.arcanacodex.toml`).
- `taint_paths` — confidence обычно ≤ medium → подавать как «к ручной проверке», не как
  подтверждённую уязвимость.
- `validate_edit` — читать массив `violations`, не только `passed`: `passed:true` бывает при
  warn-нарушениях.
- `naming_consistency` / `css_file_health` — confidence medium (динамика не видна) → это
  КАНДИДАТЫ; css-dead подтверждать `css_references` (0 locations).
- `unused_dependencies` — token-presence, не доказательство. Учитывать platform-cfg deps
  (`[target.'cfg(windows)'.dependencies]`) — под текущей платформой выглядят unused ложно.
- `searched_scope` / `selection` (v0.572.0+) — **читать ДО того, как записать пустой
  результат в «чисто»**. `searched_scope.absence_proven: false` означает, что тул ничего
  не искал (пустой граф / компонент / пустой инвентарь), а `selection.excluded` называет,
  сколько файлов отбор потерял и почему. Пустой список находок при `absence_proven: false`
  в отчёт как находку «чисто» НЕ идёт — он идёт в раздел «не измерено».
- Полярности не путать: `recommendation_score` / `file_health` — **HIGHER IS BETTER**
  (<60 critical, 60–85 warning, ≥85 ok); `hotspot_score` / `divergence_score` /
  `metric_anomalies` modified_z — **HIGHER IS WORSE**. Читать `*_polarity`/`legend` из
  envelope, не додумывать.

## Как прогонять — ВОЛНА параллельных суб-агентов (режим по умолчанию)

Оркестратор сам почти ничего не меряет: он раздаёт категории и сводит выжимки. Причина
измерена: сырые envelope одного полного аудита занимают десятки тысяч токенов, а контекст
основной сессии дефицитен и в нём же потом идёт рефакторинг.

**Механика запуска.** В ОДНОМ ответе вызвать несколько инструментов `subagent` сразу
(параллельно), `agent: "general"`, по короткому `description` на категорию. Ориентир — 6–8
исполнителей на прогон. Не ждать первого перед запуском второго: они только читают.

Категории для нашего репозитория (объединять, если категория пуста):

1. **Здоровье и smells** — `refactor_candidates`, `file_health` по топу, `metric_anomalies`,
   `magic_number`, `function_skeleton` подозрительных файлов.
2. **Дубли и реинвент** — `find_similar` (функции/файлы), `naming_consistency`,
   `message_chains`, data-clumps.
3. **Тесты и техдолг** — `test_coverage_overview`, `untested_publics`, `assertion_free_tests`,
   `debt_markers`.
4. **Мёртвый код и зависимости** — `dead_code_candidates` (с подтверждением),
   `unused_dependencies`, `dependency_bloat`, `dependency_audit`, `outdated_dependencies`,
   `license_compliance`.
5. **Безопасность и корректность** — `taint_paths`, `async_safety`, `error_handling`,
   `literal_comparison` (TS, по конкретному литералу).
6. **Архитектура и эволюция** — `architecture_check`, `change_coupling`, `ownership`,
   `doc_coverage`, `architecture_hubs`.
7. **Плагины и фронтенд-CSS** — `applicable_rules` / `validate_edit` по горячим файлам,
   `css_file_health` (если есть css-файлы).

**Контракт промпта каждого исполнителя** (вкладывать целиком, не отсылкой):

- Блок-преамбула MCP-first: тулы `arcana-codex.*` вызывать НАПРЯМУЮ как tool-calls в Code
  Mode (`execute` → `tools["arcana-codex"]["<tool>"]`), схему искать `search({query})`;
  НЕ оборачивать в `skill` (иначе «Unknown skill»). Первым шагом `ping`.
- Его категория и точный список тулов; scope (`path_prefix`) и «include_deferred=false».
- Релевантные ловушки интерпретации из §1a.
- Требование к ответу: **сжатая выжимка** списком/таблицей (находка, файл:строка,
  severity, confidence, одна строка рекомендации). Без сырых JSON.
- 🛑 **Ничего не править** и не создавать файлов: аудит только читает. Отчёт — текстом
  в ответе.
- Если тул вернул пусто при `absence_proven: false` или усечённый `selection` — писать
  это в раздел «не измерено», а не в «чисто».
- Отчёт исполнителя — по-русски (английскими остаются только идентификаторы и имена полей).

**Приёмка волны.** Собрать выжимки, сверить калибровку (§0a) и свести итоговый отчёт §4.
Если какой-то исполнитель вернул пусто при непустом графе или противоречит другому тулу
(см. §1a) — перемерить самому, дешёвым точечным вызовом, прежде чем записывать вывод.

**`solo`** (ручной режим): та же последовательность, но вызовы делает оркестратор сам,
категория за категорией, и в контекст попадают сырые envelope. Годится только для узкого
`path_prefix`, где считается один модуль.

## Учёт defer-list

- Тулы вызывать с `include_deferred=false` (по умолчанию так) — намеренно отложенное в
  `.arcanacodex.toml` (`[[audit.defer]]`) не должно засорять отчёт. _(Сейчас defer-list пуст —
  но механику соблюдать.)_
- Если тул вернул `defer_suppressed > 0` — отдельной строкой отметить, сколько находок
  исключено by-design.

## Категории и тулы

Скоупь каждый tool на target (`$ARGUMENTS`, если задан). CSS-категория — только для frontend.

### 0. Ориентация

- `session_brief` — карта проекта, точки входа, языки.
- `module_tree` — структура модулей обоих крейтов + фронтенда.
- `architecture_hubs` — узлы с наибольшей связностью (god-modules, хабы). Ожидаемые
  подозреваемые: `engine.rs`, `app_setup.rs`, `input.rs`, `updater.rs`.
- `concept_glossary` — доменный словарь (ключевые сущности и где определены).

### 1. Здоровье и рефактор-кандидаты

- `refactor_candidates(scope="workspace", exclude_tiers=["tooling","tests","docs","generated"],
  detect_semantic_clones=true)` — топ-кандидаты (cc-hotspots, god-objects, data-clumps).
  Полярность `recommendation_score` = HIGHER IS BETTER (<60 critical, 60–85 warning, ≥85 ok).
- `file_health(<path>)` для каждого подозрительного файла из топа.
- `function_skeleton(<file>)` / `directory_function_skeleton(<dir>)` — структура вместо
  чтения целиком (особенно `engine.rs`, `gigaam/transcriber.rs`, `setup/app_setup.rs`).
- `extract_module_suggestion(<god-object>)` / `port_module` — предложения по декомпозиции.
- `metric_anomalies(path_prefix=<target>, peer_group="module")` — функции-выбросы по
  cc/loc/param_count/nesting **относительно своего модуля** (robust median+MAD): `cc=18` в
  модуле с медианой 4 всплывёт, даже если ниже глобального порога `refactor_candidates`.
- `magic_number(path_prefix=<target>)` — хардкод-литералы под вынос в именованную конст
  (`* 16000` → `SAMPLE_RATE_HZ`). По умолчанию `scope=staged` — для полного прогона дай
  `path_prefix`.

### 2. Дубли, клоны и реинвент

- `find_similar(cluster_mode=true, scope="functions", exclude_test_functions=true)` —
  кластеры семантически похожих функций (Type-3/-4 клоны). Кандидаты: платформо-ветки в
  `input.rs`, препроцессинг в движках `transcriber/` (vosk/whisper/gigaam/qwen3asr).
- `find_similar(cluster_mode=true, aggregate="file")` — какие ФАЙЛЫ дублируют друг друга.
- `find_similar(symbol="<якорь>")` — точечно по символу из топа hotspot'ов.
- `code_for_intent("<NL-описание>")` — разбросанные реализации одной логики (напр. «resample
  аудио к 16 кГц», «выбор бинаря по CPU avx/noavx»).
- `naming_consistency(path=<target>)` — одна операция под разными глаголами (`get_`/`fetch_`/
  `load_`) — реинвент/реюз-сигнал (confidence medium, кандидаты).
- `message_chains` — нарушения Law of Demeter (длинные цепочки вызовов).
- Data-clumps приходят в `refactor_candidates` — выпиши отдельным списком.

### 3. Тесты, покрытие и техдолг

- `test_coverage_overview` — общая картина (отдельно Rust-крейты и `frontend/`).
- `untested_publics(path_prefix=<модуль>)` по ключевым модулям: `crates/arcanaglyph-core/src/`,
  `crates/arcanaglyph-app/src/commands/`, `frontend/src/`. Публичные символы без тестов.
- `assertion_free_tests` — тесты без ассертов (фиктивное покрытие).
- `test_impact` — какие тесты затрагивают критичные пути (DSP, transcriber, updater).
- `debt_markers(path_prefix=<target>, min_age_days=180)` — застоявшийся техдолг
  (TODO/FIXME/HACK/XXX только в комментариях) с git-blame: возраст, автор, плотность.
  severity: FIXME/XXX=high, HACK=medium, TODO=low. Полярность: СТАРШЕ = тревожнее.

### 4. Мёртвый код и зависимости

- `dead_code_candidates` — кандидаты. **🛑 Высокий FP:** каждый подтверждай `references` /
  `who_calls` ПЕРЕД «можно удалить». Держи в уме FP на `#[tauri::command]` (макрос-регистрация).
- `unused_dependencies` — объявленные, но неиспользуемые (token-presence, помечай confidence;
  учти platform-cfg deps). Проверь `Cargo.lock` и `frontend/package-lock.json`.
- `dependency_bloat(path=<target>)` — какие прямые deps тянут самое тяжёлое дерево
  (`exclusive_total`). Offline.
- `dependency_audit(path=<target>)` — supply-chain CVE (OSV.dev + EPSS/KEV). **Network.**
- `outdated_dependencies(path=<target>)` — отставание от latest (major/minor/patch). **Network.**
- `license_compliance(path=<target>)` — copyleft/AGPL/GPL риск для закрытого продукта. **Network.**

### 5. Безопасность и корректность

- `taint_paths(inter_procedural=true)` — пути source→sink, 8 классов + CWE. Прицельные зоны:
  `input.rs` (вставка в чужое окно), `updater.rs` (скачивание/применение апдейтов — asset/
  подпись), `config.rs`/`db.rs` (SQLite). Confidence обычно ≤medium — «к ручной проверке».
- `async_safety(path_prefix=<target>)` — блокирующие вызовы в async / забытые await
  (Tauri-команды, updater, audio-поток).
- `error_handling` — проглоченные ошибки, `unwrap`/`expect` на горячих путях. Кодекс ошибок —
  `ArcanaError` через `thiserror`.
- `literal_comparison` — подозрительные сравнения с литералами (TS-фронт).
- `diagnostics(file_path=<file>)` — LSP-ошибки/предупреждения (типы, компилятор) по тронутым файлам.

### 6. Архитектура и эволюция

- `architecture_check(mode="all")` — циклы + нарушения слоёв (правила в `.arcanacodex.toml`
  `[architecture]`: intra-crate изоляция `gigaam`⊥`qwen3asr`, `dsp` — leaf). **🛑 Проверяй
  `layers_coverage` / `layering_zero_coverage`** — пустой список при нулевом coverage = промах.
- `change_coupling` / `change_risk` — модули, меняющиеся вместе (скрытая связность).
- `ownership` — bus-factor (solo-разработчик → сигнал условен, отмечай).
- `doc_coverage` — покрытие документацией + drift (рассинхрон сигнатур и доков).

### 7. Соответствие командным правилам (плагины)

Свежий код против командных правил, не только метрик. Плагины — в `.arcanacodex/plugins/*.toml`:

- `applicable_rules(file_path=<файл>)` — какие плагин-правила применимы к файлу
  (whisper abort-callback, платформо-вставка, changelog version-bump, tauri dead-code).
- `validate_edit(file_path=<файл>, content=<содержимое>)` — прогнать тронутые файлы против
  плагинов. Смотри массив `violations` (`rule`/`line`/`severity`), не только `passed`.

### 8. CSS-здоровье (только frontend)

- `css_file_health(file_path="frontend/src/.../*.css")` — мёртвые селекторы, неиспользуемые
  `--vars`, дубли. Confidence medium (динамические `className` не видны) → кандидаты.
- `css_references(class_name=<кандидат>)` — подтвердить dead-селектор (0 locations → удалять).

### 9. Diff-аудит (если фокус на ветке/MR)

- `changed_symbols` / `diff_since` — что реально изменилось.
- `semantic_diff` — семантические изменения по тронутым символам.
- `breaking_changes` — поехали ли публичные сигнатуры/контракты.
- `affected_by(<symbol>)` — радиус поражения тронутого символа.

## Формат итогового отчёта

Собери всё в один markdown-отчёт (соблюдай `.markdownlint.yaml`: пустые строки вокруг
заголовков/списков/таблиц, язык в кодовых блоках, line_length 120), **от критичного к
низкоприоритетному**:

```text
# Аудит ArcanaGlyph — <дата>
server_version: <из ping>
калибровка: оценено N файлов из M в графе; scope-тулы смотрели K файлов, cap срезал L;
топология: контейнер / компонент / обычный репозиторий

## Сводка (TL;DR)
- 3–5 главных проблем по убыванию серьёзности.

## 1. Рефактор-приоритеты
| Файл/символ | Проблема | score/cc | Рекомендация | confidence |
- Плюс: metric_anomalies (выбросы по модулю), magic_number (хардкод-литералы).

## 2. Дубли и реинвент
- Кластеры клонов (function/file), naming-реинвент, data-clumps — с путями.

## 3. Тесты и техдолг
- Покрытие, untested publics (топ), assertion-free тесты, debt_markers (старый TODO/FIXME).

## 4. Мёртвый код и зависимости
- Только ПОДТВЕРЖДённые кандидаты (доказательство references/who_calls). unused/bloat/CVE/outdated.

## 5. Безопасность
- taint / async / error-handling / diagnostics. Каждая запись — confidence + «нужна ручная проверка».

## 6. Архитектура
- Циклы, нарушения слоёв (.arcanacodex.toml [architecture]), coupling, bus-factor, doc-drift.

## 7. Соответствие правилам (плагины)
- Нарушения applicable_rules / validate_edit по свежим файлам.

## 8. CSS (frontend)
- Мёртвые селекторы/переменные (подтверждённые css_references).

## Не измерено
- Тулы, вернувшие пусто при `absence_proven: false` или усечённом `selection`: это дыры
  покрытия аудита, а не «чисто».

## Предлагаемый план действий
- Упорядоченный список: что чинить первым, оценка усилий, риск.
```

Для каждой находки указывай **инструмент-источник**, **confidence** и **где именно**
(`file:line` / qualified-name). Honesty-сигналы не прятать: `layering_zero_coverage`,
`confidence: low`, `available: false`, `defer_suppressed` — выносить явно (пустой результат
≠ «чисто»). Low/medium не выдавай за факт. Ничего не правь — только диагностируй и предложи план.

$ARGUMENTS
