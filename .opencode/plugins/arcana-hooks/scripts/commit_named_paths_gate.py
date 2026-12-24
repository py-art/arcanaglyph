#!/usr/bin/env python3
# ПЕРЕНОСИМОСТЬ: переносимый хук (git-специфика общая; скопирован из ArcanaCodex).
"""PreToolUse(Bash): коммит явными путями молча теряет staged-удаление.

    "$CLAUDE_PROJECT_DIR/scripts/hook_guard.py" "$CLAUDE_PROJECT_DIR/scripts/commit_named_paths_gate.py"

ЧТО ЛОВИТ. Ровно одну форму: `git commit … -- <пути>`, у которой в индексе
лежит УДАЛЕНИЕ (`D`) или ПЕРЕИМЕНОВАНИЕ (`R`), чей путь после `--` не назван.
Такое удаление в коммит не попадает, git выходит с кодом 0 и не говорит ни
слова, а `git status` после коммита показывает одиночную строку `D  …`, которую
легко прочесть как остаток чужой сессии, а не как СВОЮ потерю.

ЗАМЕР 2026-08-20 (`01M0EN6N8T7G09H63P42X31N5B`), почему это не гипотеза.
Изолированный репозиторий: `git rm gone.txt` + `git add keep.txt`, затем
`git commit -m … -- keep.txt` → код возврата 0, в коммите 1 путь из 2,
`D  gone.txt` остался в индексе. Воспроизведено 1/1. Популяция: `git log -200
--diff-filter=D` дал 44 коммита из 200 (22 %) с удалениями — ловушка возможна в
каждом пятом коммите. Живой случай стоил половины land-together: `Makefile`
перестал звать скрипт, а сам скрипт уехал бы в push живым.

🛑 ПОЧЕМУ НЕЛЬЗЯ ПОДСТАВЛЯТЬ СПИСОК ПУТЕЙ ИЗ ИНДЕКСА. Напрашивающийся ход —
собрать перечень из `git diff --cached` — ОТВЕРГНУТ, и это не вкусовщина.
Правило «коммитить только явными путями» существует ровно потому, что в
индексе может лежать правка ВТОРОЙ сессии; автогенерация перечня из индекса
отменяет саму защиту, ради которой правило и написано. Поэтому хук читает
индекс ТОЛЬКО чтобы сравнить, и никогда чтобы дописать.

ПОЧЕМУ ПРЕДУПРЕЖДАЕТ, А НЕ БЛОКИРУЕТ. Индекс здесь разделяемый: чужое staged
удаление — законное состояние, и отказ по нему отнял бы у меня возможность
закоммитить СВОЁ. Ущерб обратим одним `--amend`, замеченным по первому же
`git status`, — а вот заблокированный коммит при живой второй сессии не
обратим ничем.

ПОЧЕМУ СВЕРКА УЗКАЯ (только `D`/`R`). Общий индекс делает «staged ⊄ перечень»
нормой: широкая сверка давала бы ложную тревогу на КАЖДОМ коммите. Удаление в
чужой правке редко, поэтому узкая почти свободна от ложных срабатываний.

ЧЕГО НЕ ЛОВИТ — НИЖНЯЯ ГРАНИЦА, названная честно. Коммит без `--` (обычная
форма — там git берёт индекс целиком, сверять нечего), pathspec с magic-
префиксом `:(exclude)` и подобным (разбор не поддержан — хук честно скажет
«НЕ ПРОВЕРЕНО», а не смолчит), команда, которую не разобрал `shlex`, и коммит
в дереве, отличном от `CLAUDE_PROJECT_DIR`.

ОСОЗНАННЫЙ ОБХОД: приписать ` # commit-scope-ok` к команде.

SINGLE SOURCE OF TRUTH: docs/agent_session_contract.md (источник списка путей),
docs/rule_enforcement.md (статус: reminder-soft).
"""

import fnmatch
import json
import os
import re
import shlex
import subprocess
import sys

ESCAPE = "# commit-scope-ok"

# Разделители шагов компаунда: искомый `git commit` может стоять не первым.
_STEP_SEPARATORS = re.compile(r"&&|\|\||[;\n|]")

# Открытие heredoc: `<<EOF`, `<<-'EOF'`, `<< "MSG"`.
_HEREDOC_START = re.compile(r"<<-?\s*(['\"]?)([A-Za-z_][A-Za-z0-9_]*)\1")


def strip_heredocs(command: str) -> str:
    """Вырезать тела heredoc, СКЛЕИВ остаток в одну строку.

    Склейка обязательна: у формы `git commit -F - <<EOF … EOF -- path` перечень
    путей стоит ПОСЛЕ закрывающего маркера, и разбор по строкам оставил бы
    `-- path` в другом шаге — то есть хук решил бы, что путей не назвали вовсе.

    Но склеивается РОВНО продолжение той же команды: перенос строки после
    маркера съедается, только если дальше идёт `--`. Иначе следующая строка —
    самостоятельная команда, и слепив её сюда, хук читал бы ЕЁ аргументы как
    перечень путей коммита.
    """
    out = command
    while True:
        opened = _HEREDOC_START.search(out)
        if not opened:
            return out
        marker = opened.group(2)
        rest = out[opened.end():]
        closing = re.search(r"\n[ \t]*" + re.escape(marker) + r"[ \t]*(?=\n|$)", rest)
        if not closing:
            # Незакрытый heredoc — тело до конца команды; терять нечего.
            return out[: opened.start()]
        tail = rest[closing.end():]
        continued = re.match(r"[ \t]*\n[ \t]*(?=--(\s|$))", tail)
        if continued:
            tail = tail[continued.end():]
        out = out[: opened.start()] + " " + tail


def commit_step(command: str) -> str | None:
    """Шаг компаунда, который РЕАЛЬНО делает `git commit` (не log/status/config)."""
    for step in _STEP_SEPARATORS.split(strip_heredocs(command)):
        try:
            tokens = shlex.split(step)
        except ValueError:
            # Незакрытая кавычка: разобрать нечем. Отдаём шаг сырым — вызывающий
            # отличит «не разобрано» от «нечего сверять» сам.
            tokens = step.split()
        words = [t for t in tokens if not t.startswith("-")]
        if "git" in [os.path.basename(w) for w in words] and "commit" in words:
            return step
    return None


def pathspec_of(step: str) -> tuple[list[str] | None, bool]:
    """Перечень путей после `--`. Возвращает (пути, разобрано_ли).

    `None` в первом элементе = разделителя `--` в команде нет вовсе: git берёт
    индекс целиком, и сверять нечего.
    """
    try:
        tokens = shlex.split(step)
    except ValueError:
        return [], False
    if "--" not in tokens:
        return None, True
    return tokens[tokens.index("--") + 1:], True


def staged_removals(cwd: str) -> list[tuple[str, list[str]]] | None:
    """Записи индекса, у которых путь ИСЧЕЗАЕТ: `D` и `R` первой колонки.

    `None` = git не ответил. Это НЕ пустой список: отказ ресурса, поданный как
    «нечего терять», — ровно тот класс, из-за которого гейты молчали там, где
    обязаны были говорить.
    """
    done = subprocess.run(
        ["git", "status", "--porcelain", "-z"],
        cwd=cwd, capture_output=True, text=True,
    )
    if done.returncode != 0:
        return None
    fields = [f for f in done.stdout.split("\0")]
    out: list[tuple[str, list[str]]] = []
    i = 0
    while i < len(fields):
        entry = fields[i]
        i += 1
        if len(entry) < 4:
            continue
        index_status, path = entry[0], entry[3:]
        if index_status in ("R", "C"):
            old = fields[i] if i < len(fields) else ""
            i += 1
            if index_status == "R":
                # Оба конца: старый путь исчезает, новый появляется — коммит,
                # назвавший половину, разрывает переименование пополам.
                out.append(("R", [p for p in (old, path) if p]))
        elif index_status == "D":
            out.append(("D", [path]))
    return out


def covered(path: str, specs: list[str]) -> bool:
    """Путь покрыт перечнем pathspec: совпадение, префикс каталога или glob."""
    for spec in specs:
        trimmed = spec.rstrip("/") or "."
        if trimmed in (".", ":/", "*"):
            return True
        if path == trimmed or path.startswith(trimmed + "/"):
            return True
        if fnmatch.fnmatch(path, spec):
            return True
    return False


def say(message: str) -> None:
    """Печатает предупреждение хука в additionalContext, не блокируя вызов."""
    print(json.dumps({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "additionalContext": message,
        }
    }, ensure_ascii=False))


def main() -> int:
    """Точка входа хука: сверяет staged-удаления с перечнем путей коммита из stdin."""
    try:
        payload = json.load(sys.stdin)
    except (json.JSONDecodeError, ValueError):
        return 0
    command = (payload.get("tool_input") or {}).get("command") or ""
    if not command or ESCAPE in command or "commit" not in command:
        return 0
    step = commit_step(command)
    if step is None:
        return 0

    specs, parsed = pathspec_of(step)
    if not parsed:
        if "--" in step:
            say("⚠️ КОММИТ ЯВНЫМИ ПУТЯМИ — СВЕРКА НЕ ВЫПОЛНЕНА: команду не удалось "
                "разобрать (незакрытая кавычка?). Это не «чисто»: проверь сам, что "
                "staged-удаления (`git status --porcelain`, первая колонка `D`/`R`) "
                "перечислены после `--`.")
        return 0
    if specs is None or not specs:
        # Форма без перечня: git берёт индекс целиком, терять нечего.
        return 0
    if any(spec.startswith(":") for spec in specs):
        say("⚠️ КОММИТ ЯВНЫМИ ПУТЯМИ — СВЕРКА НЕ ВЫПОЛНЕНА: в перечне есть pathspec "
            "с magic-префиксом (`:(exclude)` и т.п.), его разбор не поддержан. "
            "Проверь вручную, что `D`/`R`-записи индекса попадают в коммит.")
        return 0

    cwd = os.environ.get("CLAUDE_PROJECT_DIR") or os.getcwd()
    removals = staged_removals(cwd)
    if removals is None:
        say(f"⚠️ КОММИТ ЯВНЫМИ ПУТЯМИ — СВЕРКА НЕ ВЫПОЛНЕНА: `git status` в {cwd} "
            "не ответил. Это не «нечего терять» — проверь staged-удаления сам.")
        return 0

    missing = [
        (kind, paths) for kind, paths in removals
        if any(not covered(p, specs) for p in paths)
    ]
    if not missing:
        return 0
    named = "; ".join(f"{kind}  {' -> '.join(paths)}" for kind, paths in missing)
    say("⚠️ STAGED-УДАЛЕНИЕ НЕ НАЗВАНО В ПЕРЕЧНЕ ПУТЕЙ. `git commit … -- <пути>` "
        f"молча оставит его в индексе (код возврата 0, ни слова предупреждения): {named}. "
        "Если это ТВОЯ правка — допиши путь после `--` (иначе половина land-together "
        "уедет в push без второй половины). Если это правка ВТОРОЙ сессии — так и "
        "задумано, коммить как есть. 🛑 Список путей НЕ подставляется автоматически "
        "намеренно: генерация перечня из индекса отменила бы саму защиту от чужой "
        f"правки, ради которой правило «только явные пути» и существует. Обход: {ESCAPE}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
