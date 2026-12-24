# Разработка и релиз ArcanaGlyph

> **Dev-only.** Файл живёт только в GitLab-репозитории; при зеркалировании в
> публичный GitHub вырезается (`.gitlab-ci.yml`, job `mirror-to-github`).

Короткая инструкция: как вести разработку, подготовить и опубликовать релиз и
проверить обновление. Внизу — справочник «под капотом».

## Разработка

- Рабочая ветка — `dev`. Коммиты в неё делаются свободно, история `dev` не
  сквошится и не чистится.
- Каждое значимое изменение (фича, заметный фикс, изменение поведения)
  записывается в `CHANGELOG.md` в раздел `## [Unreleased]`: 1–3 короткие строки
  с точки зрения пользователя, связанное группируется, слово «Удалено» (не
  «Убрано»). Dev-сущности (`Makefile`, `scripts/`, `CLAUDE.md`, `.opencode/`,
  GitLab job'ы и т.п.) в записи не упоминать — подробности в разделе ниже.
- Нельзя: пушить в `main` (только владелец), ставить теги руками (их ставит CI),
  оставлять новый dev-only файл без исключения из зеркала (см. ниже).
- Новый dev-only файл в корне → добавить его в `for f in …` job'а
  `mirror-to-github` в `.gitlab-ci.yml` и в список исключений в `CLAUDE.md`,
  иначе зеркало упадёт на allowlist-проверке.

## Подготовка к релизу

Когда изменения в `dev` готовы — сказать агенту «подготовь к релизу». Выполняется
скилл `release-prep` (`.opencode/skills/release-prep/SKILL.md`). Он:

- согласует версию (последняя запушенная в `main` + 1; `patch` — фиксы и
  инфраструктура, `minor` — новые возможности);
- поднимет версию в 6 местах и обновит lock-файлы;
- актуализирует `CHANGELOG.md`: перенесёт записи из `## [Unreleased]` в новую
  секцию `## [X.Y.Z] - дата`, объединит и сократит дубли, оставит `Unreleased`
  пустым;
- проверит полноту bump и прогонит проверки.

Версия и `CHANGELOG` после подготовки коммитятся в `dev`.

## Публикация

1. Запушить `dev` в GitLab: `git push origin dev`.
2. Создать Merge Request `dev → main` в веб-интерфейсе GitLab.
3. Заголовок — осмысленный, суть релиза (`feat: …`, `fix(updater): …`,
   `refactor: …`).
4. Описание — скопировать секцию `## [X.Y.Z]` из `CHANGELOG.md` целиком.
5. **Обязательно** поставить галочку **Squash commits when merge request is
   accepted** — иначе все dev-коммиты уйдут в публичный GitHub.
6. Нажать **Merge**.
   Если GitLab пишет, что MR заблокирован / показывает конфликт — см. раздел
   «Если MR заблокирован конфликтом» ниже.

Дальше всё автоматически: GitLab CI создаст тег `vX.Y.Z`, зазеркалит `main` в
GitHub и создаст GitLab/GitHub Release; GitHub Actions соберёт `.deb`,
`.AppImage`, `.exe`, `.dmg`, `SHA256SUMS*.txt` и прикрепит к GitHub Release.
Вручную ничего делать не нужно.

## Если MR заблокирован конфликтом

Симптом: MR `dev → main` открыт, но в GitLab помечен как заблокированный
(конфликт слияния), хотя содержимое `dev` включает весь `main`.

**Причина.** `main` на GitLab собирается squash-слияниями, поэтому его коммиты
не являются предками `dev`: одна и та же работа лежит в истории двумя
независимыми копиями. Git видит, что обе ветки «трогали» одни и те же файлы
относительно общей базы, и считает это конфликтом, даже если содержимое
совпадает.

**Решение** — влить `main` в `dev` стратегией `ours` и запушить `dev`:

```bash
git fetch origin
git checkout dev
git merge -s ours origin/main -m "chore: merge main into dev to resolve MR conflicts"
git push origin dev
```

`-s ours` добавляет `main` предком `dev` (конфликт снимается), но не меняет ни
одного файла в `dev` — вся наша работа остаётся как есть. После push
GitLab пересчитает MR, и он станет доступен для слияния.

- Проверка до push: `git merge-tree --write-tree origin/main dev >/dev/null; echo $?`
  (должен напечатать `0`).
- Не делать обычный `git merge origin/main`: он даст конфликты и потребует
  ручного разрешения.
- Не делать `rebase` и `force-push` `dev` — перепишется история, это не нужно.

## Следить за сборкой

- Статус сборок — GitHub Actions: <https://github.com/py-art/arcanaglyph/actions>
  (репозиторий на GitHub открывается редко — ссылка здесь, чтобы не искать).
- GitHub Actions может упасть. Следить за сборкой — это часть релиза.
- Если действие упало — дать агенту ссылку на упавшее действие и попросить
  разобраться в причине. Смотреть через `gh` (установлен), не через WebFetch.
- Если исправляли код/сборку — **обязательно снова поднять версию** (новый
  патч). Без нового версии следующий релиз не запустится, и в репозитории
  останутся сломанные или несобранные пакеты. Затем повторить цикл: коммит в
  `dev` → подготовка к релизу → push → MR → merge → ждать CI.

## Проверка обновления

1. После публикации релиза со всеми сборками полностью выйти из установленного
   приложения и запустить его заново — чтобы проверка обновления сработала
   быстрее.
2. Если обновление не появилось — в приложении нажать «Проверить обновления»
   и установить.
3. Если при обновлении что-то сломалось — разобраться, починить, снова поднять
   версию и повторить цикл: исправить → релиз → MR → merge → дождаться зелёных
   GitHub Actions → снова проверить обновление из приложения.

## Чего нельзя

- Пушить в `main` и ставить теги вручную (теги ставит CI).
- Сливать `dev → main` без галочки Squash (dev-история уедет в публичный GitHub).
- Оставлять `## [Unreleased]` непустым при релизе: mirror удаляет только строку
  заголовка, содержимое ушло бы в публичный CHANGELOG без заголовка.
- Писать dev-сущности в секцию релиза `CHANGELOG.md` (она публикуется).
- Не поднять версию после исправления упавшей сборки.

---

## Под капотом (справочно)

### Ветки и зеркало

- `dev` — разработка; `main` — релизный канал.
- Публичный GitHub (`py-art/arcanaglyph`) — зеркало `main`: на каждый push в
  `main` job `mirror-to-github` делает `git push --force` истории `main`,
  предварительно вырезав dev-файлы.
- При push в `main` GitLab CI автоматически:
  1. `create-tag` — берёт версию из `crates/arcanaglyph-app/tauri.conf.json` и
     создаёт тег `v<версия>`, если его ещё нет;
  2. `mirror-to-github` — `README.public.md` → `README.md`, чистка dev-файлов,
     allowlist-проверка, коммит `ci: prepare public release`, force-push в GitHub;
  3. `create-gitlab-release` и `create-github-release` — релизы с notes из
     секции `## [<версия>]` файла `CHANGELOG.md`;
  4. GitHub Actions `.github/workflows/release.yml` (`on: release published`)
     собирает `.deb`, `.AppImage`, `.exe` (NSIS), `.dmg`, `SHA256SUMS*.txt` и
     прикрепляет к GitHub Release.
- GitLab job `build-windows-test` — ручной полигон на feature-ветках, не релиз.

### Подготовка (`release-prep`) подробно

- **Целевая версия** = последняя запушенная в `main` + 1
  (`git log origin/main -1`). `patch` — фиксы/инфраструктура, `minor` — фичи.
- **Bump в 6 точках**: `crates/arcanaglyph-app/tauri.conf.json` (`"version"`),
  `crates/arcanaglyph-app/Cargo.toml`, `crates/arcanaglyph-core/Cargo.toml`,
  `frontend/package.json`, `README.public.md` (`VERSION=X.Y.Z`), `install.sh`
  (пример `VERSION=X.Y.Z` в шапке).
- **Lock-файлы**: `LIBRARY_PATH=/usr/local/lib cargo check --workspace`;
  `npm --prefix frontend install --package-lock-only`.
- **CHANGELOG.md**: `## [Unreleased]` пустой; между ним и предыдущим релизом —
  `## [X.Y.Z] - YYYY-MM-DD`; записи только user-facing, 1–3 короткие строки,
  связанное группировать; «Удалено», не «Убрано»; никаких dev-сущностей:
  `Makefile`/`make`, `scripts/`, `CLAUDE.md`, `AGENTS.md`, `NOTE.md`,
  `Roadmap.md`, `README.public.md`, `.gitlab-ci.yml` и имена GitLab job'ов,
  `.opencode/`, `.claude/`, `docs/refactoring/`, `.markdownlint.yaml`,
  `.taplo.toml`, `rustfmt.toml`, `version-bump.md`. Допустимы публичные имена:
  крейты, `tauri.conf.json`, `assets/`, `migrations/`, `.github/workflows/`,
  зависимости, теги релизов.
- **Проверка полноты bump** (старая версия остаётся только в исторической секции
  CHANGELOG):

  ```bash
  grep -rn --include="*.toml" --include="*.json" --include="*.md" --include="*.sh" \
    -E '\b<OLD_VERSION>\b' . 2>/dev/null \
    | grep -v target/ | grep -v node_modules | grep -v frontend/dist \
    | grep -v Cargo.lock | grep -v package-lock.json
  ```

- **Проверки**: `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `npm --prefix frontend run type-check`,
  `npm --prefix frontend test`; полезно `make dist` (`.deb` + `.AppImage`).
- Коммит подготовки на `dev` — только по прямой команде владельца; сообщение на
  английском, без версии, без `Co-Authored-By`.

### Память проекта (`.claude-memory/`)

- В основном репозитории этой папки нет: `.claude-memory/` внесена в `.gitignore`
  и живёт отдельным git-репозиторием.
- Remote: `git@gitlab.com:py-art/claude-memory-arcanaglyph.git` (ветка `main`).
- На новой машине после клонирования основного репозитория выполнить из его
  корня:

  ```bash
  git clone git@gitlab.com:py-art/claude-memory-arcanaglyph.git .claude-memory
  ```

- Автосинк (`~/.claude/scripts/{pull,sync}-memory.sh`, настройки в
  `~/.claude/settings.json`) относится к Claude Code и на новой машине
  настраивается отдельно; для OpenCode это просто каталог с прежней памятью,
  который ищут через `rg`.
- Симлинк `~/.claude/projects/-home-py-art-projects-ArFi-Tech-arcanaglyph/memory`
  → `.claude-memory/` нужен только Claude Code.

### Частые грабли

- Версия не поднята — `create-tag` пропустит существующий тег, а
  `create-github-release` получит 422; новый релиз не появится.
- Забыли Squash — вся dev-история попадёт в публичный GitHub.
- Непустой `Unreleased` — содержимое (без заголовка) попадёт в публичный
  CHANGELOG, потому что mirror удаляет только строку `## [Unreleased]`.
- Dev-сущность в released-секции CHANGELOG — уйдёт публично.
- Новый dev-only файл не добавлен в `for f in …` mirror-джоба — зеркало упадёт
  на allowlist-проверке.
- MR `dev → main` помечен «заблокирован» (конфликт) после squash-релиза —
  влить `main` в `dev` через `git merge -s ours origin/main` и запушить `dev`
  (см. «Если MR заблокирован конфликтом»).
- Ручной `git tag` не нужен — теги ставит CI.

### Связанные места

- `.opencode/skills/release-prep/SKILL.md` — шаги и запреты агента.
- `.gitlab-ci.yml` — `create-tag`, `mirror-to-github`, `create-gitlab-release`,
  `create-github-release`.
- `.github/workflows/release.yml` — сборка и загрузка артефактов релиза.
- `.claude-memory/` (отдельный репозиторий `git@gitlab.com:py-art/claude-memory-arcanaglyph.git`,
  клонируется в корень проекта) — `feedback_changelog.md`,
  `feedback_compact_release_notes.md`, `version-bump.md`,
  `feedback_squash_dev_to_main.md`, `feedback_squash_check_target.md`,
  `project_release_workflow.md`.
- `CHANGELOG.md`, `README.public.md`, `install.sh`.
