// ПЕРЕНОСИМОСТЬ: переносимый хук (никакой проектной специфики).
// Запуск хуков плагина: Python/bash-скрипты получают тот же JSON-payload,
// который они уже умеют читать, а плагин разбирает их ответ.
//
// Порт .opencode/plugins/arcana-hooks/bridge.ts из ArcanaCodex: логика правил
// остаётся в скриптах, чтобы не завести вторую, расходящуюся реализацию.

import { spawn } from "node:child_process"

/** JSON-ответ скрипта-хука в формате OpenCode/Claude Code. */
export interface HookJson {
  hookSpecificOutput?: {
    hookEventName?: string
    permissionDecision?: "allow" | "deny" | "ask"
    permissionDecisionReason?: string
    additionalContext?: string
  }
  decision?: string
  reason?: string
  systemMessage?: string
}

/** Результат запуска одного скрипта-хука: код возврата, потоки, таймаут и разобранный JSON. */
export interface HookRun {
  code: number
  stdout: string
  stderr: string
  timedOut: boolean
  json: HookJson | null
  script: string
}

interface ProcessRun {
  code: number
  stdout: string
  stderr: string
  timedOut: boolean
}

interface RunOptions {
  cwd: string
  timeoutMs: number
  env?: Record<string, string | undefined>
}

function runProcess(
  command: string,
  args: string[],
  input: string,
  options: RunOptions,
): Promise<ProcessRun> {
  return new Promise((resolve) => {
    let stdout = ""
    let stderr = ""
    let timedOut = false
    let settled = false
    let timer: ReturnType<typeof setTimeout> | undefined

    const child = spawn(command, args, {
      cwd: options.cwd,
      env: { ...process.env, ...options.env },
    })

    const finish = (code: number): void => {
      if (settled) return
      settled = true
      if (timer) clearTimeout(timer)
      resolve({ code, stdout, stderr, timedOut })
    }

    timer = setTimeout(() => {
      timedOut = true
      child.kill("SIGKILL")
    }, options.timeoutMs)

    child.stdout?.on("data", (chunk) => {
      stdout += chunk.toString()
    })
    child.stderr?.on("data", (chunk) => {
      stderr += chunk.toString()
    })
    child.on("error", (error) => {
      stderr += String(error)
      finish(-1)
    })
    child.on("close", (code) => finish(code ?? -1))
    child.stdin?.on("error", () => {
      // Процесс мог выйти, не прочитав stdin: это не повод падать плагину.
    })
    child.stdin?.end(input)
  })
}

/** Запускает хук из scripts/ и разбирает его JSON-ответ. */
export async function runHook(
  root: string,
  script: string,
  input: unknown,
  timeoutMs: number,
): Promise<HookRun> {
  const path = script.startsWith("/") ? script : `${root}/${script}`
  const isPython = path.endsWith(".py")
  const run = await runProcess(
    isPython ? "python3" : "bash",
    [path],
    JSON.stringify(input),
    {
      cwd: root,
      timeoutMs,
      // Скрипты читают CLAUDE_PROJECT_DIR как корень дерева; в OpenCode его
      // нет, поэтому подставляем каталог проекта явно.
      env: { CLAUDE_PROJECT_DIR: root },
    },
  )
  return { ...run, json: parseHookJson(run.stdout), script }
}

/** JSON-объект из вывода хука: целиком, затем от первой `{` до последней `}`. */
export function parseHookJson(stdout: string): HookJson | null {
  const text = stdout.trim()
  if (!text) return null
  const whole = tryParse(text)
  if (whole) return whole
  // `jq` без `-c` печатает объект несколькими строками, поэтому построчный
  // разбор его не видит. Сначала пробуем непрерывный кусок от первой `{` до
  // последней `}` (это отсекает лог до/после), затем — построчный разбор для
  // случая нескольких компактных объектов в выводе.
  const start = text.indexOf("{")
  const end = text.lastIndexOf("}")
  if (start !== -1 && end > start) {
    const span = tryParse(text.slice(start, end + 1))
    if (span) return span
  }
  const lines = text.split("\n").map((line) => line.trim()).filter(Boolean)
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i]
    if (!line.startsWith("{")) continue
    const parsed = tryParse(line)
    if (parsed) return parsed
  }
  return null
}

function tryParse(text: string): HookJson | null {
  try {
    const parsed = JSON.parse(text)
    if (parsed && typeof parsed === "object") return parsed as HookJson
  } catch {
    // не JSON
  }
  return null
}

/** Причина отказа, если хук вернул `permissionDecision: "deny"`, иначе null. */
export function denyReason(run: HookRun): string | null {
  const out = run.json?.hookSpecificOutput
  if (out?.permissionDecision !== "deny") return null
  return out.permissionDecisionReason || "Хук отказал без текста причины."
}

/** Дополнительный контекст для агента из ответа хука, если он есть. */
export function additionalContext(run: HookRun): string | null {
  return run.json?.hookSpecificOutput?.additionalContext || null
}

/** Текст для агента, когда хук упал: молчание не должно выглядеть как «чисто». */
export function crashNote(script: string, run: HookRun): string {
  const tail = run.stderr.trim().slice(-1500)
  const why = run.timedOut ? "таймаут" : `код ${run.code}`
  return (
    `🛑 ХУК УПАЛ, А НЕ ПРОМОЛЧАЛ: \`${script}\` завершился с ${why}. ` +
    `Правило, которое он держит, сейчас НЕ работает. stderr:\n${tail || "(пусто)"}`
  )
}
