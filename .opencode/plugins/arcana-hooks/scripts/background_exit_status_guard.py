#!/usr/bin/env python3
# ПЕРЕНОСИМОСТЬ: переносимый хук (скопирован из ArcanaCodex как есть).
"""PreToolUse(Bash): не дать фоновой команде проглотить собственный статус.

    "$CLAUDE_PROJECT_DIR/scripts/hook_guard.py" "$CLAUDE_PROJECT_DIR/scripts/background_exit_status_guard.py"

ЧТО ЛОВИТ. Компаунд, запускаемый с `run_in_background: true`, чей ПОСЛЕДНИЙ шаг
— безобидная печать (`echo "EXIT=$?" >> log`, `tail`, `wc`). Статус компаунда в
shell'е равен статусу последней команды, поэтому в уведомление харнесса уходит
код `echo`, а он всегда 0. Прогон падает — агент читает «completed (exit code
0)» и принимает работу.

ЗАМЕР 2026-08-10 (issue 01KZNGVD55NX86MAE3XC4XJJ72), 8 фоновых прогонов:
  - `cmd > log 2>&1; echo "EXIT=$?" >> log`  → 4/4 `completed (exit code 0)`
    при последней строке лога `EXIT=2`. Воспроизводимость расхождения 100 %.
  - `cmd > log 2>&1; rc=$?; echo "EXIT=$rc" >> log; exit $rc`
                                              → `failed with exit code 2` И лог
    по-прежнему кончается `EXIT=2` — оба свойства держатся одновременно.
  - голый `bash -c '...; exit 2'` без хвостовой печати → `failed with exit code 2`.

ПОЧЕМУ ЭТО НЕ ДЕФЕКТ ХАРНЕССА. Негативный контроль выше показывает, что код
возврата пробрасывается честно. Ноль создаёт форма, которую пишем МЫ САМИ —
первичный диагноз записи («уведомления врут») был ПЕРЕВЁРНУТ. Чинить поэтому
нечего, кроме собственной формы, и она предписана текстом в
`docs/agent_session_contract.md` и `.claude/poehali-executor-prompt.md`. Хук
существует потому, что текст ДЕГРАДИРУЕТ: форма нигде в дереве не была записана
вовсе, и каждый автор промпта сочинял её из головы — сочинял с хвостовым `echo`.

ПОЧЕМУ БЛОКИРУЕТ, А НЕ НАПОМИНАЕТ. Условие синтаксическое и узкое: фон + `;` +
последний шаг из короткого списка печатающих команд. Смысла в такой форме нет
ни одного (нужен именно ноль — пиши `exit 0` явно), а цена пропуска — принятая
красная работа. Осознанный обход: приписать ` # status-ok` к команде.

ПОЧЕМУ ТОЛЬКО ФОН. В foreground агент видит вывод и код сразу же; вред создаёт
именно уведомление, которое читают ВМЕСТО вывода.

ВТОРАЯ ПОЛОВИНА: ЛОГ ОБЯЗАН ПРИНАДЛЕЖАТЬ ЭТОМУ ЗАПУСКУ. Форма выше пишет в лог
строку `EXIT=<rc>`, и ожидание завершения читает лог по ней
(`until grep -q "EXIT=" <лог>; do sleep 30; done`). Такое ожидание
удовлетворяется ЛЮБЫМ файлом, где эта строка уже есть, — включая лог чужой
сессии, лежащий под тем же именем. ЗАМЕР 2026-08-23 (issue
`01M0QV72S6JXZ1B07EHQ7SN0KE`): ожидание на `/tmp/t3.log` вернулось МГНОВЕННО с
`EXIT=0` и 46 зелёными тестами, тогда как прогон до `make test` не дошёл вовсе —
файл остался от сессии 22 августа. Ошибка направлена в благополучную сторону:
агент принимает работу по прогону, которого не было.

Поэтому запуск в УЖЕ СУЩЕСТВУЮЩИЙ лог отвергается. Проверяется не форма имени, а
факт: хук выполняется ДО команды, поэтому существование целевого файла — прямое
измерение, а не соглашение. Уникальное имя (метка времени, id задачи) делает
ожидание корректным по построению: пока запуск не создал файл, ждать нечего, и
случай «команда не стартовала вовсе» перестаёт выглядеть зелёным. Осознанная
перезапись пишется явным обнулением первым звеном (`: > <лог>;` или
`rm -f <лог>;`) — оно стирает чужие `EXIT=` в момент старта, и хук его признаёт.

SINGLE SOURCE OF TRUTH (обоснование + форма):
  docs/agent_session_contract.md — «Тесты не запускать молча»
  docs/rule_enforcement.md (статус: enforced-hard)
"""

import json
import os
import re
import sys

# Команды, которые в конце компаунда почти наверняка стоят ради печати, а не
# ради результата: их нулевой статус и подменяет статус работы. Список нарочно
# короткий — расширять его следует по замеру на реально написанной команде, а не
# по догадке, иначе гейт начнёт краснеть на правильном коде.
SILENCING_HEADS = (
    "echo",
    "printf",
    "date",
    "tail",
    "head",
    "cat",
    "wc",
    "ls",
    "tee",
    "true",
    ":",
)

ESCAPE = "# status-ok"

FIXED_SHAPE = '<команда> > <лог> 2>&1; rc=$?; echo "EXIT=$rc" >> <лог>; exit $rc'

# Цели перенаправления, которые файлами-логами не являются: их существование
# ничего не говорит о происхождении вывода.
NON_LOG_TARGETS = ("/dev/null", "/dev/stdout", "/dev/stderr", "/dev/tty")

# `> путь`, `>> путь`, `2> путь`. Дубль `2>&1` отсеивается по ведущему `&`.
REDIRECT_RE = re.compile(r"""(?:^|[\s;&|(])\d?>>?\s*([^\s;&|)<>'"]+)""")


def _last_step(command: str) -> str:
    """Последний шаг компаунда.

    Разделителем считается только `;` и перевод строки. `&&` и `||` НЕ
    разделители в этом смысле: `a && b` при упавшем `a` возвращает статус `a`,
    то есть цепочка через `&&` статус как раз сохраняет.
    """
    # Хвостовой `&` (сам по себе фон внутри фона) на разбор не влияет.
    tail = re.split(r"[;\n]", command.strip().rstrip("&"))
    for step in reversed(tail):
        if step.strip():
            return step.strip()
    return ""


def _head_of(step: str) -> str:
    """Имя команды шага, без ведущих присваиваний вида `VAR=1 cmd`."""
    for token in step.split():
        if "=" in token and not token.startswith("="):
            continue  # префиксное присваивание окружения
        return token.strip("(){}")
    return ""


def swallows_status(command: str) -> bool:
    """Последний шаг команды печатает/читает, а не возвращает статус (кроме `exit`)."""
    step = _last_step(command)
    if not step:
        return False
    head = _head_of(step)
    if head.startswith("exit"):
        return False
    return head in SILENCING_HEADS


def _redirect_targets(command: str) -> list[str]:
    """Абсолютные пути, в которые команда перенаправляет вывод, без повторов.

    Относительные пути пропускаются намеренно: рабочий каталог команды хуку
    неизвестен, и проверка существования по чужому cwd врала бы в обе стороны.
    """
    targets: list[str] = []
    for raw in REDIRECT_RE.findall(command):
        target = raw.strip("'\"")
        if not target.startswith("/"):
            continue
        if target in NON_LOG_TARGETS:
            continue
        if "$" in target or "*" in target or "?" in target:
            continue  # значение станет известно только в момент запуска
        if target not in targets:
            targets.append(target)
    return targets


def _truncated_by_command(command: str, target: str) -> bool:
    """Команда сама обнуляет или удаляет этот файл — чужих `EXIT=` не останется."""
    path = re.escape(target)
    zeroing = re.compile(r"(?:^|[\s;&|(]):\s*>\s*" + path + r"(?:[\s;&|)]|$)")
    removing = re.compile(r"(?:^|[\s;&|(])rm\s+(?:-\S+\s+)*" + path + r"(?:[\s;&|)]|$)")
    return bool(zeroing.search(command) or removing.search(command))


def stale_log_targets(command: str) -> list[str]:
    """Логи, которые СУЩЕСТВУЮТ до запуска и командой не обнуляются."""
    return [
        target
        for target in _redirect_targets(command)
        if os.path.exists(target) and not _truncated_by_command(command, target)
    ]


def _guard_log_ownership(command: str) -> int:
    """Отказать запуску, чей лог существовал ДО него: ожидание по `EXIT=` в
    таком файле удовлетворяется чужой строкой."""
    stale = stale_log_targets(command)
    if not stale:
        return 0
    named = ", ".join(f"`{path}`" for path in stale)
    reason = (
        "🛑 ЛОГ ФОНОВОЙ КОМАНДЫ СУЩЕСТВУЕТ ДО ЗАПУСКА — ожидание по строке `EXIT=` "
        f"в нём может быть удовлетворено ЧУЖИМ прогоном.\n\nУже на диске: {named}.\n\n"
        "ЗАМЕР 2026-08-23 (`01M0QV72S6JXZ1B07EHQ7SN0KE`): ожидание на `/tmp/t3.log` "
        "вернулось мгновенно с `EXIT=0` и 46 зелёными тестами, а прогон до `make test` "
        "не дошёл вовсе — файл остался от сессии предыдущего дня. Ошибка направлена в "
        "благополучную сторону: принимается работа по прогону, которого не было.\n\n"
        "Возьми имя лога, УНИКАЛЬНОЕ для этого запуска (метка времени, id задачи) — "
        "тогда до старта ждать нечего, и «команда не стартовала» перестаёт выглядеть "
        "зелёным. Нужна именно перезапись — обнули лог первым звеном:\n"
        f"  : > <лог>; {FIXED_SHAPE}\n"
        f"Осознанный обход целиком — приписка `{ESCAPE}` к команде."
    )
    return _deny(reason)


def _deny(reason: str) -> int:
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


def main() -> int:
    """Точка входа хука: читает JSON из stdin и блокирует фоновый Bash, глушащий статус."""
    try:
        data = json.load(sys.stdin)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        print(
            f"background_exit_status_guard: stdin не JSON ({exc}); гейт пропускает вызов",
            file=sys.stderr,
        )
        return 0

    tool_input = data.get("tool_input") or {}
    if not tool_input.get("run_in_background"):
        return 0

    command = tool_input.get("command") or ""
    if ESCAPE in command:
        return 0
    if not swallows_status(command):
        return _guard_log_ownership(command)

    reason = (
        "🛑 ФОНОВАЯ КОМАНДА ГЛУШИТ СВОЙ СТАТУС — уведомление придёт зелёным даже на "
        f"упавшем прогоне.\n\nПоследний шаг компаунда — `{_last_step(command)}`, и "
        "именно ЕГО код возврата (всегда 0) харнесс покажет как результат работы. "
        "ЗАМЕР 2026-08-10 (`01KZNGVD55NX86MAE3XC4XJJ72`): такая форма дала 4/4 ложных "
        "`completed (exit code 0)` при логе, кончающемся `EXIT=2`.\n\n"
        f"Готовая форма — она СОХРАНЯЕТ статус и при этом пишет `EXIT=` в лог:\n"
        f"  {FIXED_SHAPE}\n\n"
        "Проверено обеими сторонами: на падающей команде даёт `failed with exit code 2` "
        "И лог, кончающийся `EXIT=2`; на успешной — `completed (exit code 0)`. "
        "Харнесс код возврата пробрасывает честно, ноль создаёт именно эта форма.\n"
        "Нужен нулевой статус НАМЕРЕННО — напиши `exit 0` явным шагом либо припиши к "
        f"команде `{ESCAPE}`."
    )
    return _deny(reason)


if __name__ == "__main__":
    sys.exit(main())
