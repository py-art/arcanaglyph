#!/usr/bin/env python3
# ПЕРЕНОСИМОСТЬ: переносимый хук (скопирован из ArcanaCodex как есть).
"""PreToolUse(Bash): не дать остановить процесс ПО ИМЕНИ — на этой машине оно чужое.

    "$CLAUDE_PROJECT_DIR/scripts/hook_guard.py" "$CLAUDE_PROJECT_DIR/scripts/name_based_kill_guard.py"

ЧТО ЛОВИТ — ПЕРЕЧЕНЬ, А НЕ «ПОХОЖЕЕ». Остановку процесса, выбранного НЕ по
своему PID, а по селектору, который принадлежит всей машине:

  1. глагол, у которого формы «по PID» нет вообще: `pkill …`, `killall …`,
     в том числе с make-префиксом `-pkill` (гасит код возврата) и под `sudo`;
  2. PID, добытый из ИМЕНИ: `kill $(pgrep …)`, `pgrep … | while read p; do
     kill $p; done`, `pgrep … | xargs kill`, `pidof`;
  3. PID, добытый из `ps` в паре с `grep`/`awk`/`xargs` — то же имя, другим
     инструментом;
  4. PID, добытый из ПОРТА или ФАЙЛА: `kill $(lsof -t -i:7171)`, `fuser -k
     7171/tcp` — порт держит не обязательно твой процесс;
  5. любое из перечисленного внутри `bash -c '…'` — обёртка не прячет глагол.

ЧЕГО НЕ ЛОВИТ — НИЖНЯЯ ГРАНИЦА, названная честно. Убийство через API языка
(`os.kill` в python-скрипте, `subprocess` изнутри файла), тело heredoc,
скормленное НЕ шеллу, чужой pidfile (снаружи неотличим от своего),
`systemctl kill <unit>` / `docker kill <name>` (менеджер владеет своими
процессами сам — у нас так работает `make restart`), `kill -- -<PGID>` по
группе. Границу двигать ЗАМЕРОМ на реально написанной команде.

ЗАМЕР 2026-08-10 (issue `01KZMHHR2PGJKS8CCDY69X8BB4`), почему это не гипотеза.
Исполнитель убирал за собой генератор нагрузки формой
`pgrep -f "[a]rcana-codex-mcp" | while read p; do kill $p; done` — ловушка
самосовпадения была обезврежена ПРАВИЛЬНО (bracket-трюк), и команда всё равно
убила ТРИ процесса вместо одного: свой шим, шим другого клиента и ещё один.
`ps -eo pid,ppid,comm` в тот момент показал три живых `arcana-codex-mcp` с ТРЕМЯ
разными родителями. MCP-сервер сессии отвалился и был поднят харнессом заново.
В том же прогоне класс сработал ВТОРОЙ раз, и второй жертвой стал MCP-клиент
ОРКЕСТРАТОРА, то есть процесса, который вёл весь прогон.

ПОЧЕМУ СУЩЕСТВУЮЩЕЕ ПРАВИЛО НЕ ЗАКРЫВАЛО ЭТО. Оно написано против ДРУГОЙ
ловушки — самосовпадения: «`pgrep -f` матчит собственную командную строку, и
цикл ожидания не кончается никогда», лекарство — `pgrep -f "[p]ytest"` /
`pgrep -x`. ЗАМЕР 2026-08-13 по тексту инструкций: в `~/.claude/CLAUDE.md`
слово `pgrep` встречается 6 раз, `pkill` и `killall` — НИ РАЗУ; в
`.claude/poehali-executor-prompt.md` `pkill` назван, но причиной названо
«убивает твою же bash-команду», то есть снова самосовпадение. Обезвредив
самосовпадение, агент считает себя в безопасности — а шаблон продолжает
матчить процессы ВСЕХ остальных агентов. Демон здесь синглтон, и у каждого
клиента свой шим, поэтому машина разделяемая ПО ПОСТРОЕНИЮ.

ПРАВИЛО, КОТОРОЕ ЭТО ОБОБЩАЕТ. Процесс, который ты не запускал, — не твой,
чтобы его останавливать. Единственный идентификатор ТВОЕГО экземпляра — PID,
который shell отдал при запуске (`$!` фонового задания) либо pidfile, который
написал сам запускающий. Имя бинаря (`arcanacodex`, `arcana-codex-mcp`, `node`,
`cargo`) выбирает копии всех.

ПОЧЕМУ БЛОКИРУЕТ, А НЕ НАПОМИНАЕТ. Ущерб мгновенный и наносится ЧУЖОЙ сессии,
которая о нём не узнает; напоминание же читают уже после запуска команды.
Условие узкое и синтаксическое — глагол убийства, а не всякое упоминание
процесса.

ЧТО НАМЕРЕННО ПРОПУСКАЕТСЯ. Любое ЧТЕНИЕ по имени (`pgrep`, `pidof`, `ps`,
`pkill --help`) — это измерительные инструменты, и `scripts/agent_stall_watch.py`
пользуется `pgrep -x` по назначению. Огульный запрет на глагол наблюдения ради
запрета глагола убийства — ровно то «огульное послабление наоборот», из-за
которого гейт слепнет там, где допущение неверно. Пропускается и остановка по
PID (`kill 12345`, `kill $!`, `kill $(cat file.pid)`), и job-спеки (`kill %1`).

ОСОЗНАННЫЙ ОБХОД: приписать ` # kill-by-name-ok` к команде.

SINGLE SOURCE OF TRUTH (обоснование + правильные формы):
  docs/agent_session_contract.md — «Останавливать процесс — только по PID»
  docs/rule_enforcement.md (статус: enforced-hard)
"""

import json
import re
import sys
from collections.abc import Iterator

# Глаголы, которые ПО ПОСТРОЕНИЮ выбирают жертву по имени/шаблону: у них нет
# формы «по PID» вообще. Список короткий намеренно — расширять по замеру на
# реально написанной команде, а не по догадке.
KILL_BY_NAME_VERBS = ("pkill", "killall", "killall5")

# Инструменты, превращающие имя/шаблон в PID. Сами по себе безвредны (чтение),
# опасны ровно в паре с глаголом убийства в той же команде.
NAME_TO_PID_TOOLS = ("pgrep", "pidof")

# Селекторы, добывающие PID не из имени, а из ПОРТА или открытого файла. Класс
# тот же: порт :7171 держит не обязательно мой процесс.
PORT_TO_PID_TOOLS = ("lsof",)

# `ps` — читалка, но в паре с фильтром она ровно тот же «выбор по имени».
# Требуется именно ПАРА: `ps aux > /tmp/snapshot` рядом с законным
# `kill $(cat my.pid)` не должен давать отказ.
PS_FILTERS = ("grep", "rg", "awk", "sed", "xargs", "cut")

ESCAPE = "# kill-by-name-ok"

SAFE_FORMS = (
    "запуск:  <команда> & echo $! > /tmp/<моё>.pid\n"
    "  остановка:  kill $(cat /tmp/<моё>.pid)\n"
    "  фоновая задача харнесса:  TaskStop(task_id)  — не Bash вообще"
)

# Разделители шагов компаунда. `|` входит: пайп из `pgrep` в `kill` — ровно та
# форма, которой был убит чужой шим.
_STEP_SEPARATORS = ";\n|()&"

# `bash -c '<команда>'` — обёртка, за которой глагол убийства не виден разбору
# по шагам: head шага равен `bash`. Тело вынимается и разбирается наравне.
_SHELL_C = re.compile(r"\b(?:ba|z|k|da)?sh\s+(?:-[a-z]+\s+)*-c\s+('[^']*'|\"[^\"]*\")")

# Начало heredoc: `<<EOF`, `<<-'EOF'`, `<< "PY"`.
_HEREDOC_START = re.compile(r"<<-?\s*(['\"]?)([A-Za-z_][A-Za-z0-9_]*)\1")

# Интерпретаторы, которым heredoc-тело скармливают КАК КОМАНДЫ. Для них тело
# разбирается; для `python3 - <<EOF` / `cat <<EOF` — нет, там это данные.
_SHELL_HEADS = ("sh", "bash", "zsh", "ksh", "dash")


def _strip_heredoc_bodies(command: str) -> str:
    """Убрать тела heredoc, которые НЕ идут шеллу на исполнение.

    Без этого любой пробник, перечисляющий опасные формы как СТРОКИ питона,
    получает отказ — ровно то ложное срабатывание, из-за которого гейт,
    красный на правильном коде, начинают чинить огульным послаблением.
    """
    lines = command.split("\n")
    out: list[str] = []
    terminator: str | None = None
    for line in lines:
        if terminator is not None:
            if line.strip() == terminator:
                terminator = None
            continue
        out.append(line)
        match = _HEREDOC_START.search(line)
        if match and _head_of(line) not in _SHELL_HEADS:
            terminator = match.group(2)
    return "\n".join(out)


def _scan_protected(text: str) -> Iterator[tuple[str, bool]]:
    """Символы строки с признаком «защищён»: внутри кавычек или экранирован."""
    quote: str | None = None
    escaped = False
    for ch in text:
        if escaped:
            escaped = False
            yield ch, True
        elif ch == "\\":
            escaped = True
            yield ch, True
        elif quote is not None:
            quote = None if ch == quote else quote
            yield ch, True
        elif ch in "'\"":
            quote = ch
            yield ch, True
        else:
            yield ch, False


def _split_outside_quotes(text: str) -> list[str]:
    """Разрезать по разделителям шагов, НЕ трогая содержимое кавычек.

    ЗАМЕР 2026-08-13: сплит без этого условия резал `rg -n 'pkill|killall'`
    по `|` ВНУТРИ шаблона и отказывал в обычном поиске по репозиторию —
    поиске, которым это же правило и проверяют.
    """
    parts: list[str] = []
    buf: list[str] = []
    for ch, protected in _scan_protected(text):
        if not protected and ch in _STEP_SEPARATORS:
            parts.append("".join(buf))
            buf = []
        else:
            buf.append(ch)
    parts.append("".join(buf))
    return [p.strip() for p in parts if p.strip()]


def _steps(command: str) -> list[str]:
    text = _strip_heredoc_bodies(command)
    inner = [m.group(1)[1:-1] for m in _SHELL_C.finditer(text)]
    if inner:
        text = "\n".join([text, *inner])
    return _split_outside_quotes(text)


def _head_of(step: str) -> str:
    """Имя команды шага, без ведущих присваиваний и sudo-обёрток."""
    for token in step.split():
        if "=" in token and not token.startswith("="):
            continue  # префиксное присваивание окружения
        if token in ("sudo", "command", "exec", "time", "nohup", "-"):
            continue
        return token.strip("{}").lstrip("-")
    return ""


def _kills_by_verb(command: str) -> str:
    """Шаг, чей глагол сам по себе выбирает жертву по имени."""
    for step in _steps(command):
        head = _head_of(step)
        if head in KILL_BY_NAME_VERBS:
            # `pkill --help` / `man pkill` ничего не убивают.
            if "--help" in step or step.split()[0] == "man":
                continue
            return step
    return ""


def _kill_verb_present(steps: list[str]) -> bool:
    """Есть ли среди шагов тот, который УБИВАЕТ (а не просто ищет)."""
    for step in steps:
        head = _head_of(step)
        if head == "kill" or head in KILL_BY_NAME_VERBS:
            return True
        # `xargs kill`, `xargs -r kill -9`
        if head == "xargs" and re.search(r"\bkill\b", step):
            return True
        # `while read p; do kill $p; done` — глагол внутри тела цикла.
        if re.match(r"^(do\s+)?kill\b", step):
            return True
    return False


def _heads(steps: list[str]) -> set[str]:
    return {_head_of(s) for s in steps}


def _fuser_kills(steps: list[str]) -> str:
    """`fuser -k <порт|файл>` — глагол убийства, спрятанный во флаг."""
    for step in steps:
        if _head_of(step) == "fuser" and re.search(r"(?:^|\s)-[a-zA-Z]*k", step):
            return step
    return ""


def _pid_taken_from_a_selector(command: str, steps: list[str]) -> str:
    """Чем выбрана жертва, если убивают по добытому PID. Пусто — форма чистая."""
    if not _kill_verb_present(steps):
        return ""
    heads = _heads(steps)
    for tool in NAME_TO_PID_TOOLS:
        if tool in heads:
            return f"`{tool}` — это то же имя"
    if "ps" in heads and heads & set(PS_FILTERS):
        return "`ps` + фильтр — то же имя, добытое другим инструментом"
    for tool in PORT_TO_PID_TOOLS:
        if tool in heads:
            return f"`{tool}` выбирает по ПОРТУ/файлу, а держит их не обязательно твой процесс"
    return ""


def verdict(command: str) -> tuple[str, str] | None:
    """`(что найдено, чем именно выбрана жертва)` либо None, если форма безопасна."""
    step = _kills_by_verb(command)
    if step:
        return (step, f"`{_head_of(step)}` выбирает жертву ТОЛЬКО по имени/шаблону")
    steps = _steps(command)
    fuser = _fuser_kills(steps)
    if fuser:
        return (fuser, "`fuser -k` убивает всех, кто держит этот порт/файл")
    why = _pid_taken_from_a_selector(command, steps)
    if why:
        return (command.strip(), f"PID добыт не из своего запуска: {why}")
    return None


def main() -> int:
    """Точка входа хука: читает JSON из stdin и блокирует Bash, выбирающий жертву не по своему PID."""
    try:
        data = json.load(sys.stdin)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        print(
            f"name_based_kill_guard: stdin не JSON ({exc}); гейт пропускает вызов",
            file=sys.stderr,
        )
        return 0

    if (data.get("tool_name") or "") != "Bash":
        return 0

    command = (data.get("tool_input") or {}).get("command") or ""
    if ESCAPE in command:
        return 0

    found = verdict(command)
    if not found:
        return 0
    step, why = found

    reason = (
        "🛑 ОСТАНОВКА ПРОЦЕССА ПО ИМЕНИ — на этой машине ты убьёшь ЧУЖОЙ процесс.\n\n"
        f"Найдено: `{step}`\nПочему это опасно: {why}.\n\n"
        "ЗАМЕР 2026-08-10 (`01KZMHHR2PGJKS8CCDY69X8BB4`): такая форма — с ПРАВИЛЬНО "
        "обезвреженным самосовпадением — убила три процесса вместо одного (три живых "
        "`arcana-codex-mcp` с тремя разными родителями), MCP-сервер сессии отвалился. "
        "В том же прогоне класс сработал второй раз и снёс MCP-клиент ОРКЕСТРАТОРА.\n"
        "Правило, о котором ты, возможно, думаешь («`-f` матчит мою же команду»), — про "
        "ДРУГУЮ ловушку: обезвредив её, ты убираешь из выборки ровно один процесс, свой, "
        "и оставляешь в ней процессы всех остальных агентов.\n\n"
        f"Безопасные формы:\n  {SAFE_FORMS}\n\n"
        "Искать и считать процессы по имени МОЖНО (`pgrep`, `pidof`, `ps`) — запрещено "
        f"только убивать по нему. Осознанный обход: припиши к команде `{ESCAPE}`."
    )
    print(
        json.dumps(
            {
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": reason,
                }
            },
            ensure_ascii=False,
        )
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
