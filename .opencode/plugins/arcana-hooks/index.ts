// ПЕРЕНОСИМОСТЬ: заточен под arcanaglyph (набор правил и пути к scripts/);
// структура проводки переносится заменой набора хуков.
// OpenCode-проводка хуков проекта arcanaglyph.
//
// Правила переносятся из ArcanaCodex и адаптируются под наш проект. Плагин
// переводит события OpenCode во входной формат хуков, разбирает ответ и
// доставляет его туда, где OpenCode это позволяет.
//
// Перенесено:
// - уведомление об ошибке выполнения (notify);
// - ворота «кому это полезно?» для вопроса (fork-ownership, порт
//   scripts/agent_fork_ownership_reminder.py);
// - удержание суб-агента в ходе, пока идёт его фоновый прогон (stop-gate:
//   после парковки суб-агента будить некому).

import { Plugin } from "@opencode/plugin";
import { fileURLToPath } from "node:url";

import { classifyForkOwnership } from "./fork-ownership";
import {
  additionalContext,
  crashNote,
  denyReason,
  runHook,
} from "./hook-runner";
import { notify } from "./notify";
import {
  blockParkedSubagent,
  changelogReminder,
  diskWarning,
  dogfoodReminder,
  mcpPreambleProblem,
  pushDenyReason,
  reuseCheckReminder,
  ritualChecklist,
} from "./reminders";

type SetupCtx = Parameters<Parameters<typeof Plugin.define>[0]["setup"]>[0];

// Скрипты правил лежат рядом с плагином, а не в корне проекта: путь строим
// от этого файла, иначе из корня `scripts/` их не видно (там только build-скрипты).
const SCRIPTS_DIR = fileURLToPath(new URL("./scripts/", import.meta.url));

interface ToolCall {
  tool: string;
  input: unknown;
  sessionID: string;
}

export default Plugin.define({
  id: "arcana.codex.hooks",
  async setup(ctx) {
    // Заметки копятся на ход и вливаются в контекст следующего запроса: так
    // вердикт хука видит агент, не ломая сам вызов инструмента.
    const pendingNotes = new Map<string, string[]>();
    const queueNote = (sessionID: string, text: string): void => {
      const notes = pendingNotes.get(sessionID) ?? [];
      notes.push(text);
      pendingNotes.set(sessionID, notes);
    };

    await ctx.session.hook("context", (event) => {
      const notes = pendingNotes.get(event.sessionID);
      if (!notes?.length) return;
      event.system.push({ type: "text", text: notes.join("\n\n") });
      pendingNotes.delete(event.sessionID);
    });

    // Ритуал: правки кода этого хода и признак уже выданного чеклиста.
    const editedPaths = new Map<string, Set<string>>();
    const ritualWarned = new Set<string>();

    await registerToolHooks(ctx, queueNote, editedPaths);

    // Idle приходит часто, а пузырь раз в 30 секунд достаточно.
    await registerIdleNotify(ctx, editedPaths, ritualWarned);

    const events = new AbortController();

    void (async () => {
      try {
        for await (const event of ctx.event.subscribe({
          types: ["session.execution.failed"],
          signal: events.signal,
        })) {
          const sessionID = String((event as any)?.data?.sessionID ?? "");
          // Суб-агент сообщает о сбое отчётом оркестратору, человеку его
          // ошибка не адресована: иначе десять суб-агентов дают десять
          // уведомлений.
          const info = await ctx.session.get({ sessionID }).catch(() => null);
          if (!info?.parentID) {
            notify("Ошибка выполнения в сессии — требуется внимание", "error");
          }
        }
      } catch (error) {
        if (!events.signal.aborted)
          console.error("arcana-hooks: event loop", error);
      }
    })();

    return () => events.abort();
  },
});

// Проверки ПЕРЕД инструментом: каждая ветка — своя функция, чтобы сложность
// не росла в одном теле.
async function preTool(
  ctx: SetupCtx,
  event: ToolCall,
  queueNote: (sessionID: string, text: string) => void,
): Promise<void> {
  const memoryError = memoryGuard(event)
  if (memoryError) throw new Error(memoryError)
  if (event.tool === "question") return questionGuard(ctx, event, queueNote)
  if (event.tool === "edit" || event.tool === "write" || event.tool === "patch") {
    return writeGuard(ctx, event, queueNote)
  }
  if (event.tool === "bash" || event.tool === "shell") {
    return bashBefore(ctx, event, queueNote)
  }
  if (event.tool === "subagent" || event.tool === "task") {
    return subagentGuard(event, queueNote)
  }
}

// Запуск суб-агента: обязательная MCP-first преамбула и предупреждение о
// свободном месте (исполнитель съедает ровно тот запас, на который его пустили).
function subagentGuard(
  event: ToolCall,
  queueNote: (sessionID: string, text: string) => void,
): void {
  const input = (event.input ?? {}) as Record<string, unknown>
  const problem = mcpPreambleProblem(String(input.prompt ?? ""))
  if (problem) throw new Error(problem)
  const disk = diskWarning("/home")
  if (disk) queueNote(event.sessionID, disk)
}

// Память: активный агент на машине один (общий для CLI, MCP и всех окон
// OpenCode), поэтому вызов без agent_id уйдёт в чужой проект. Требуем явный
// идентификатор именно этого проекта.
function memoryGuard(event: ToolCall): string | null {
  if (!/memanto/i.test(event.tool)) return null
  if (!/(remember|recall|answer)/i.test(event.tool)) return null
  const input = (event.input ?? {}) as Record<string, unknown>
  const agent = String(input.agent_id ?? "").trim()
  const expected = "project-arcanaglyph"
  if (!agent) {
    return (
      "🛑 ПАМЯТЬ: agent_id обязателен. Активный агент на машине один, поэтому без " +
      `явного agent_id вызов уйдёт в чужую память. Укажи agent_id: "${expected}".`
    )
  }
  if (agent !== expected) {
    return (
      `🛑 ПАМЯТЬ: agent_id "${agent}" не принадлежит этому проекту ` +
      `(ожидается "${expected}"). Нужна память другого проекта — работай в нём: ` +
      "здесь это смешает контекст."
    )
  }
  return null
}

function questionGuard(
  ctx: SetupCtx,
  event: ToolCall,
  queueNote: (sessionID: string, text: string) => void,
): void {
  const verdict = classifyForkOwnership(event.input)
  // Блокируются только 🔴 «твоя развилка» и 🟡 «разрежь вопрос»:
  // законный человеческий или неопределённый вопрос проходит.
  if (verdict.blocking) throw new Error(verdict.text)
  queueNote(event.sessionID, verdict.text)
  notify("Требуется твоё решение — открыт вопрос в сессии", "question")
}

function writeGuard(
  ctx: SetupCtx,
  event: ToolCall,
  queueNote: (sessionID: string, text: string) => void,
): void {
  const input = (event.input ?? {}) as Record<string, unknown>
  const filePath = String(input.filePath ?? input.file_path ?? input.path ?? "")
  const content = String(input.content ?? input.newString ?? input.new_string ?? "")
  const reuse = reuseCheckReminder(ctx.location.directory, { filePath, content })
  // reuse-check обязан сработать ДО написания нового файла, поэтому он
  // отвергает вызов, а не копит заметку на следующий шаг.
  if (reuse) throw new Error(reuse)
  const changelog = changelogReminder(ctx.location.directory, { filePath, content })
  if (changelog) queueNote(event.sessionID, changelog)
}

async function bashBefore(
  ctx: SetupCtx,
  event: ToolCall,
  queueNote: (sessionID: string, text: string) => void,
): Promise<void> {
  const input = (event.input ?? {}) as Record<string, unknown>
  // push в ветки владельца запрещён жёстко; обычный push спрашивает permissions.
  const pushDeny = pushDenyReason(String(input.command ?? ""))
  if (pushDeny) throw new Error(pushDeny)
  // Для фоновых прогонов ритуал не напоминаем: их форму проверяет guard
  // статуса.
  if (!(input.background ?? input.run_in_background)) {
    const dogfood = dogfoodReminder(ctx.location.directory, String(input.command ?? ""))
    if (dogfood) queueNote(event.sessionID, dogfood)
  }
  await bashGuard(ctx.location.directory, event, queueNote)
}

// Правки кода запоминаются на ход: в конце хода ритуал спросит за них.
function markEdited(event: ToolCall, editedPaths: Map<string, Set<string>>): void {
  if (event.tool !== "edit" && event.tool !== "write" && event.tool !== "patch") return
  const input = (event.input ?? {}) as Record<string, unknown>
  const filePath = String(input.filePath ?? input.file_path ?? input.path ?? "")
  if (!/\.(rs|ts|tsx|py)$/.test(filePath)) return
  const set = editedPaths.get(event.sessionID) ?? new Set<string>()
  set.add(filePath)
  editedPaths.set(event.sessionID, set)
}

// Tool-хуки: проверка вызова ДО инструмента и проверка результата ПОСЛЕ.
async function registerToolHooks(
  ctx: SetupCtx,
  queueNote: (sessionID: string, text: string) => void,
  editedPaths: Map<string, Set<string>>,
): Promise<void> {
  await ctx.tool.hook("execute.before", (event) =>
    preTool(ctx, event, queueNote),
  );

  await ctx.tool.hook("execute.after", async (event) => {
    if (event.status !== "completed") return;
    markEdited(event, editedPaths);
    if (event.tool !== "bash" && event.tool !== "shell") return;
    const input = (event.input ?? {}) as Record<string, unknown>;
    const command = String(input.command ?? "");
    if (!/\bgit\s+commit\b/.test(command)) return;
    const payload = {
      hook_event_name: "PostToolUse",
      session_id: event.sessionID,
      cwd: ctx.location.directory,
      tool_name: "Bash",
      tool_input: { command },
    };
    const warn = await runHook(
      ctx.location.directory,
      `${SCRIPTS_DIR}commit_named_paths_gate.py`,
      payload,
      10000,
    );
    const note = additionalContext(warn);
    if (note) appendToResult(event, note);
    if (warn.code !== 0)
      queueNote(event.sessionID, crashNote(warn.script, warn));
  });
}

// Bash-защита: фоновая команда не должна терять свой статус из-за
// хвостовой печати (echo/tail/...), а остановка процесса по имени запрещена:
// на общей машине это чужие процессы.
async function bashGuard(
  root: string,
  event: ToolCall,
  queueNote: (sessionID: string, text: string) => void,
): Promise<void> {
  const input = (event.input ?? {}) as Record<string, unknown>;
  const background = Boolean(input.background ?? input.run_in_background);
  const payload = {
    hook_event_name: "PreToolUse",
    session_id: event.sessionID,
    cwd: root,
    tool_name: "Bash",
    tool_input: {
      command: String(input.command ?? ""),
      run_in_background: background,
    },
  };
  if (background) {
    await runGate(
      root,
      event.sessionID,
      `${SCRIPTS_DIR}background_exit_status_guard.py`,
      payload,
      5000,
      queueNote,
    );
  }
  // Убийство по имени опасно и в foreground: жертва чужая.
  await runGate(
    root,
    event.sessionID,
    `${SCRIPTS_DIR}name_based_kill_guard.py`,
    payload,
    5000,
    queueNote,
  );
}

// Запуск одного правила: отказ поднимается исключением, падение скрипта
// уходит заметкой (молчание не должно выглядеть как «чисто»).
async function runGate(
  root: string,
  sessionID: string,
  script: string,
  payload: unknown,
  timeoutMs: number,
  queueNote: (sessionID: string, text: string) => void,
): Promise<void> {
  const run = await runHook(root, script, payload, timeoutMs);
  const deny = denyReason(run);
  if (deny) throw new Error(deny);
  if (run.code !== 0) queueNote(sessionID, crashNote(run.script, run));
}

// Idle: сначала ритуал по правкам хода, потом пузырь «Ответ завершён».
async function registerIdleNotify(
  ctx: SetupCtx,
  editedPaths: Map<string, Set<string>>,
  ritualWarned: Set<string>,
): Promise<void> {
  const lastDoneNotify = new Map<string, number>();
  // Блок суб-агента повторяется на каждом простое, пока жив его фоновый
  // прогон: отметка здесь только против спама, а не «до следующего промпта».
  const lastSubagentBlock = new Map<string, number>();
  // Новый ход пользователя снимает отметку: следующая серия правок снова
  // получит чеклист.
  await ctx.session.hook("prompt", (event) => {
    ritualWarned.delete(event.sessionID);
  });
  try {
    await ctx.session.hook("experimental.idle", async (event) => {
      const { sessionID } = event;
      const now = Date.now();
      // Суб-агент с живым фоновым прогоном не имеет права остановиться:
      // после парковки его не будит никто (правило обратно главной сессии,
      // которой ждать работающего агента законно). Без фоновых задач
      // человеку его завершение не адресовано: десять суб-агентов дают
      // десяток пузырей. Логика удержания вынесена в reminders.ts, чтобы
      // её проверяли тестом, а не глазами.
      const park = await blockParkedSubagent(
        ctx.session,
        event,
        lastSubagentBlock,
        now,
      );
      if (park !== "not-subagent") return;
      if (now - (lastDoneNotify.get(sessionID) ?? 0) <= 30_000) return;
      const paths = editedPaths.get(sessionID);
      if (paths?.size) {
        editedPaths.delete(sessionID);
        if (!ritualWarned.has(sessionID)) {
          ritualWarned.add(sessionID);
          // Synthetic-сообщение из idle продолжает исполнение в этой же
          // сессии вместо перехода в idle (контракт SessionIdle).
          await ctx.session.synthetic({
            sessionID,
            text: ritualChecklist([...paths]),
          });
          notify("Ритуал: правки кода без прогона проверок", "block");
          return;
        }
      }
      lastDoneNotify.set(sessionID, now);
      notify("Ответ завершён", "done");
    });
  } catch (error) {
    // Экспериментальный хук может исчезнуть в новой версии OpenCode:
    // остальная проводка обязана остаться рабочей.
    console.error("arcana-hooks: experimental.idle недоступен", error);
  }
}

// Дописать заметку в результат инструмента: PostToolUse-хук возвращает
// предупреждение, а не отказ, поэтому итог вызова не отменяется.
function appendToResult(event: any, text: string): void {
  const result = event.result;
  if (!result) return;
  if (typeof result.content === "string") {
    result.content = `${result.content}\n\n${text}`;
  } else if (Array.isArray(result.content)) {
    result.content = [...result.content, { type: "text", text }];
  } else {
    result.content = text;
  }
}
