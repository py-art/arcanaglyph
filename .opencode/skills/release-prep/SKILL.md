---
name: release-prep
description: Use when the owner says "подготовь к релизу", "релизь", "в main", "пора в публичный репо" or asks to squash release commits. Prepares the version bump and CHANGELOG; NEVER pushes or merges to main.
---

# Подготовка релиза ArcanaGlyph

## Главное правило

`main` и публичный GitHub обновляет ТОЛЬКО владелец вручную. Агент не выполняет
`git push` в `main`, merge или squash-merge в `main` и не вызывает `git tag`
(теги создаёт CI). Максимум агента: довести подготовку до `dev`, показать
команды и остановиться.

Подготовка к релизу включает коммит изменений подготовки (bump, CHANGELOG,
lock-файлы) в локальную ветку `dev`: фраза владельца «подготовь к релизу» —
прямое разрешение на этот коммит. Все изменения задачи должны оказаться в
`dev` (не в отдельной feature-ветке). Push `dev`, MR и всё, что касается
`main`, — по-прежнему только владелец.

## Шаги

1. **Собрать состояние (только чтение):**
   - `git fetch origin`;
   - `git status`, `git branch --show-current` (работаем на `dev`);
   - `git log --oneline origin/main -5` и `git log --oneline origin/dev -5`;
   - текущая версия — `crates/arcanaglyph-app/tauri.conf.json`.
2. **Согласовать целевую версию.** Целевая = последняя ЗАПУШЕННАЯ в `main` + 1
   (patch для фиксов/инфраструктуры, minor для фич). Не брать просто последнюю
   локальную: часть промежуточных версий могла уже уйти в публичный репо.
   Если тип изменений неясен — спросить владельца.
3. **Bump в 6 точках** (sed-шаблон — `.claude-memory/version-bump.md`):
   - `crates/arcanaglyph-app/tauri.conf.json` — `"version"`;
   - `crates/arcanaglyph-app/Cargo.toml` и `crates/arcanaglyph-core/Cargo.toml` —
     `[package] version` (должны совпадать);
   - `frontend/package.json` — `"version"`;
   - `README.public.md` — `VERSION=X.Y.Z` в install-команде;
   - `install.sh` — `VERSION=X.Y.Z` в шапке.
4. **Обновить lock-файлы:**
   - `LIBRARY_PATH=/usr/local/lib cargo check --workspace`;
   - `npm --prefix frontend install --package-lock-only`.
5. **CHANGELOG.md:**
   - `## [Unreleased]` оставить пустой, ВЫШЕ добавить `## [<version>] - <дата>`;
   - только user-facing: 1-3 коротких строки на запись, связанное группировать;
   - слово «Удалено», не «Убрано»;
   - никаких dev-сущностей в released-секции: `Makefile`, `scripts/`, `CLAUDE.md`,
     `.opencode/`, GitLab job'ы, `version-bump.md` и т.п. Публично значимые имена
     (крейты, `tauri.conf.json`, `assets/`, `migrations/`) допустимы;
   - dev-детали можно держать в `[Unreleased]` — mirror её удаляет.
6. **Проверить полноту bump** (команда из `.claude-memory/version-bump.md`):
   после замены старой версии нигде не должно остаться, кроме исторической
   секции CHANGELOG.
7. **Прогнать проверки** по dogfood-ритуалу: минимум `cargo check` и
   `npm --prefix frontend run type-check`.
8. **Проверить и снять конфликт MR `dev → main` из-за squash-истории —
   делать автоматически, без вопросов:**
   - `git fetch origin`; затем
     `git merge-tree --write-tree origin/main dev >/dev/null 2>&1; echo $?`
     (`0` — конфликта нет, шаг пропустить);
   - если код ≠ `0` (GitLab пометит MR «заблокирован / conflict»), проверить,
     что это ложный конфликт squash-истории, а не реальные правки в `main`:
     дерево `origin/main` должно совпадать с деревом одного из коммитов `dev`,
     не входящих в `origin/main`:

     ```bash
     main_tree=$(git rev-parse 'origin/main^{tree}')
     git rev-list dev --not origin/main | while read -r c; do
       if [ "$(git rev-parse "$c^{tree}")" = "$main_tree" ]; then
         echo "MATCH $c"; break
       fi
     done
     ```

   - если `MATCH` найден — влить `main` в `dev` стратегией `ours` и
     закоммитить (это не меняет файлов `dev`):
     `git merge -s ours origin/main -m "chore: merge main into dev to resolve MR conflicts"`;
     повторно убедиться, что `git merge-tree --write-tree origin/main dev` даёт
     `0`;
   - если `MATCH` не найден — `-s ours` НЕ применять (в `main` могут быть
     правки, которых нет в `dev`): остановиться и сообщить владельцу;
   - push не выполнять — это делает владелец (вместе с остальными командами
     публикации). Подробности — `WORKFLOW_AND_RELEASE.md`, раздел «Если MR
     заблокирован конфликтом».
9. **Показать владельцу, что готово к публикации:**
   - сводку изменений;
   - команды squash `dev → main` (НЕ выполнять):

     ```bash
     git checkout main
     git merge --squash dev
     git commit -m "feat(X.Y.Z): <суть под user-facing углом>"
     git push
     ```

   - напомнить: squash нужен, иначе dev-коммиты уйдут в публичную историю;
   - напомнить: теги поставит CI.
10. **Коммит подготовки на `dev`** выполняется автоматически в рамках подготовки к
    релизу: после прохождения проверок закоммитить конкретные файлы подготовки
    (bump, CHANGELOG, lock-файлы) в `dev` — `git add <конкретные файлы>` →
    `git commit` (английское сообщение, без версии в сообщении, без
    Co-Authored-By). Фраза владельца «подготовь к релизу» — явное разрешение
    на этот коммит. Push `dev` и merge в `main` не делать — это делает владелец.

## Источники истины в памяти проекта

- `.claude-memory/project_release_workflow.md` — теги создаёт CI.
- `.claude-memory/feedback_no_push_to_main.md` — main только владельцу.
- `.claude-memory/version-bump.md` — 6 точек + lock-файлы.
- `.claude-memory/feedback_changelog.md` и `feedback_compact_release_notes.md` —
  правила CHANGELOG.
- `.claude-memory/feedback_squash_dev_to_main.md` и `feedback_squash_check_target.md` —
  squash и сверка запушенной версии.
- `WORKFLOW_AND_RELEASE.md` — раздел «Если MR заблокирован конфликтом».
