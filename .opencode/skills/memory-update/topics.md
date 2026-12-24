# Топики памяти Memanto

`topic_id` стабилен. Переименование или объединение топика меняет только этот
словарь (`alias -> topic_id`); теги в уже записанных воспоминаниях не
переписываются. Удаление = `deprecated` + `merged_into`.

## Топики

- `agent-preferences` — предпочтения владельца: язык, формат ответов, вопросы,
  краткость ритуала.
  Aliases: `owner`, `rules`, `preferences`.
- `hooks` — поведение хуков агента, проводка OpenCode.
  Aliases: `opencode-hooks`, `plugins`, `hooks-migration`.
- `notifications` — системные уведомления, звуки, порядок показа.
  Aliases: `notify`, `attention`, `sound`.
- `memanto-setup` — подключение и настройка агента памяти Memanto.
  Aliases: `memory`, `mcp-memory`, `memanto`.
- `commands` — слэш-команды проекта и их адаптация между харнессами.
  Aliases: `slash-commands`, `aidit`, `refac`.
- `audio-stt` — захват аудио, STT-движки (Vosk, Whisper, GigaAM, Qwen3-ASR),
  DSP/resample.
  Aliases: `stt`, `transcriber`, `dsp`, `audio`.
- `input-insertion` — вставка текста в активное окно: clipboard, XDG portal,
  Wayland/X11, enigo.
  Aliases: `insert`, `clipboard`, `wayland`, `x11`.
- `tauri-app` — Tauri v2: команды, окна, трей, виджет, updater.
  Aliases: `tauri`, `desktop`, `tray`, `updater`.
- `frontend-ui` — фронтенд TypeScript/Vite (FSD), CSS.
  Aliases: `ui`, `frontend`, `css`.
- `build-deb` — сборка `.deb`, bundled-библиотеки (ORT, Vosk), Makefile, CI.
  Aliases: `packaging`, `deb`, `release-build`.
- `arcana-codex` — наш собственный MCP-сервер ArcanaCodex: репозиторий, индексация
  и использование для семантического исследования кода.
  Aliases: `arcanacodex`, `mcp-codex`.

## Синонимы значений

- `sqlite3`, `sqlite` -> `sqlite`
- `opencode` -> `opencode`
- `wayland`, `wl` -> `wayland`
- `x11`, `xorg` -> `x11`
