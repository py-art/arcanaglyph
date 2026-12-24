// ПЕРЕНОСИМОСТЬ: смешанный. reuse-check переносим как есть; тексты changelog и
// dogfood заточены под arcanaglyph (имена make-целей и правила проекта) и в
// другом проекте заменяются.
// Напоминания при правке кода и коммите (порт
// scripts/{changelog,reuse_check,dogfood_ritual}_reminder.sh из ArcanaCodex).
//
// В отличие от оригинала, область определяется каталогом проекта, а не
// расположением скрипта: плагин живёт в .opencode/, и «два уровня вверх» от
// него уже не корень репозитория.

import { execSync } from "node:child_process"
import { existsSync, statfsSync } from "node:fs"
import { extname, resolve, sep } from "node:path"

/** Расширения, для которых имеет смысл проверка повторного использования. */
const CODE_SUFFIXES = [".rs", ".ts", ".tsx", ".py"]

/** Тестовый файл не является реинвентом модуля: напоминание ему не нужно. */
const TEST_SUFFIXES = [".test.ts", ".test.tsx", ".spec.ts", ".spec.tsx", "_test.py"]

/** Вход хука записи файла: путь и новое содержимое. */
export interface WriteInput {
  filePath: string
  content: string
}

/** Путь принадлежит дереву проекта (а не стенду в /tmp и не чужому репо). */
export function isInsideRoot(root: string, filePath: string): boolean {
  if (!filePath) return false
  const resolvedRoot = resolve(root)
  const resolved = resolve(filePath)
  return resolved === resolvedRoot || resolved.startsWith(resolvedRoot + sep)
}

/** Бамп версии в корневом Cargo.toml требует записи в CHANGELOG.md. */
export function changelogReminder(root: string, input: WriteInput): string | null {
  if (!isInsideRoot(root, input.filePath)) return null
  if (resolve(input.filePath) !== resolve(root, "Cargo.toml")) return null
  if (!/^[ \t]*version[ \t]*=[ \t]*"/m.test(input.content)) return null
  return (
    "📋 БАМП ВЕРСИИ → ОБНОВИ CHANGELOG.md В ЭТОМ ЖЕ КОММИТЕ. " +
    "Версия в Cargo.toml бампится вместе с изменениями, а CHANGELOG.md — " +
    "единственное место, где записано, ЧТО приехало в этой версии. Формат как " +
    "в существующем файле: новая секция сверху '## v<version> — <YYYY-MM-DD>' " +
    "с подразделами Added / Changed / Fixed / Removed; одна строка = одно " +
    "осмысленное изменение, не дамп коммитов."
  )
}

/** Создание нового файла кода: сначала поискать эквивалент в проекте. */
export function reuseCheckReminder(root: string, input: WriteInput): string | null {
  if (!isInsideRoot(root, input.filePath)) return null
  if (TEST_SUFFIXES.some((suffix) => input.filePath.endsWith(suffix))) return null
  if (!CODE_SUFFIXES.some((suffix) => input.filePath.endsWith(suffix))) return null
  if (existsSync(input.filePath)) return null
  return (
    "♻️ REUSE-CHECK (новый файл — профилактика реинвента). Прежде чем писать " +
    "новую функцию/модуль с нуля — один semantic-запрос по графу, НЕ велосипед: " +
    "(1) mcp__arcana-codex__code_for_intent(\"<что реализуешь, NL-описание>\") — " +
    "есть ли уже такая логика в проекте? (2) либо find_similar(<похожий " +
    'символ-якорь>) против всего индекса. Если эквивалент существует — ' +
    "переиспользовать / расширить, а не дублировать. Это профилактика; " +
    'пост-write дубли всё равно ловит refactor_candidates(scope="staged").'
  )
}

/** Коммит содержательной правки кода: напомнить про dogfood-цикл. */
export function dogfoodReminder(root: string, command: string): string | null {
  if (!/\bgit\s+commit\b/.test(command)) return null
  let staged = ""
  try {
    staged = execSync("git diff --cached --name-only --diff-filter=AM", {
      cwd: root,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    })
  } catch {
    // Не git-дерево или индекс недоступен: молчим, напоминание не гейт.
    return null
  }
  if (!/\.(rs|ts|tsx|py)$/m.test(staged)) return null
  return (
    "🔁 DOGFOOD-РИТУАЛ (CLAUDE.md, раздел «Dogfood-ритуал») — перед " +
    "commit'ом содержательной правки .rs/.ts/.py ОБЯЗАТЕЛЕН полный цикл, не " +
    "урезанный: (1) cargo fmt --all → cargo clippy --workspace --all-targets -- " +
    "-D warnings; для фронта npm --prefix frontend run type-check; " +
    "(2) MCP coverage-check — untested_publics(path_prefix=<изменённый модуль>) " +
    "или test_coverage_overview; новый pub-символ без теста → дописать тест " +
    "СЕЙЧАС; (3) MCP refactor-check — file_health(<изменённый файл>) / " +
    'refactor_candidates(scope="staged"); (4) warning/critical с actionable ' +
    "recommendations → рефакторить сейчас; (5) после рефактора fmt+lint " +
    "ПОВТОРНО, затем cargo test --workspace (+ npm --prefix frontend test, если " +
    "затронут фронт). Шаги 2-4 через НАШ MCP — это dogfood, не optional. Если " +
    "уже всё прогнал — игнорируй."
  )
}

/** Гейты ЯЗЫКА для ритуала: только то, что относится к сделанным правкам. */
const LINT_BY_LANG: Record<string, string> = {
  rust: "   rust: cargo fmt --all -> cargo clippy --workspace --all-targets -- -D warnings",
  ts: "   ts: npm --prefix frontend run type-check",
}
const GATES_BY_LANG: Record<string, string> = {
  rust: "   rust: cargo test --workspace + cargo fmt --all -- --check",
  ts: "   ts: npm --prefix frontend test",
}
const LANG_OF_SUFFIX: Record<string, string> = {
  ".rs": "rust",
  ".ts": "ts",
  ".tsx": "ts",
}

/** Языки, которых касается набор правок. */
export function languagesOf(paths: string[]): string[] {
  const langs = new Set<string>()
  for (const p of paths) {
    const lang = LANG_OF_SUFFIX[extname(p)]
    if (lang) langs.add(lang)
  }
  return ["rust", "ts"].filter((l) => langs.has(l))
}

/** Чеклист в конце хода с правками кода. */
export function ritualChecklist(paths: string[]): string {
  const langs = languagesOf(paths)
  const lint = langs.map((l) => LINT_BY_LANG[l]).join("\n")
  const gates = langs.map((l) => GATES_BY_LANG[l]).join("\n")
  return [
    "🔁 RITUAL (you edited code) - answer each: done, or N/A why.",
    "1 fmt+lint:",
    lint || "   (language not recognized: run the project's fmt and lint)",
    "2 MCP coverage: untested_publics(path_prefix=<module>)",
    '3 MCP refactor: file_health(<file>) + refactor_candidates(scope="staged")',
    "4 flagged warning/critical on YOUR functions -> fix now",
    "5 gates:",
    gates || "   (language not recognized: run the project's tests)",
    "No version bump or deploy: this is dev tooling, not the product.",
    "All done/N/A: `ritual done`; else list only items to act on.",
  ].join("\n")
}

/**
 * Причина блока СУБ-АГЕНТУ: у него ещё идёт фоновый прогон.
 *
 * Правило обратно главной сессии намеренно: главной ждать работающего агента
 * законно (её разбудит уведомление), суб-агента после парковки не будит никто
 * (замер ArcanaCodex 2026-12-23: пять парковок за прогон). Пустой список
 * фоновых задач -> null: ход заканчивается штатно.
 */
export function subagentParkReason(background: readonly unknown[]): string | null {
  if (!background.length) return null
  const count = String(background.length)
  return (
    `Background run still in progress (${count}). Do NOT end the turn: check your run ` +
    "log until the `EXIT=` line appears (or the harness notifies you), then read the " +
    "verdict and continue. A subagent that parks while its command runs loses the " +
    "run: nothing wakes it."
  )
}

/** Минимальный срез ctx.session, нужный удержанию суб-агента. */
export interface IdleSession {
  get(input: {
    sessionID: string
  }): Promise<{ parentID?: string } | null | undefined>
  synthetic(input: { sessionID: string; text: string }): Promise<void>
}

/** Исход попытки удержать остановку суб-агента: не суб-агент, пропущено или заблокировано. */
export type ParkOutcome = "not-subagent" | "skipped" | "blocked"

/**
 * Блокировка остановки суб-агента при живых фоновых задачах.
 *
 * `lastBlock` живёт на сессию и обновляется только при реальном блоке:
 * повторный idle не спамит synthetic чаще раза в 30 секунд, но и не
 * отключает удержание навсегда, как это сделала бы отметка «заблокирован
 * до следующего промпта». Исход `not-subagent` означает, что дальше должна
 * работать обычная логика главной сессии.
 */
export async function blockParkedSubagent(
  session: IdleSession,
  event: { sessionID: string; background?: readonly unknown[] },
  lastBlock: Map<string, number>,
  now: number,
): Promise<ParkOutcome> {
  const info = await session.get({ sessionID: event.sessionID }).catch(() => null)
  if (!info?.parentID) return "not-subagent"
  const why = subagentParkReason(event.background ?? [])
  if (!why) return "skipped"
  const last = lastBlock.get(event.sessionID)
  // Отсутствие отметки — это «ещё не блокировали», а не момент времени 0:
  // иначе первый блок зависел бы от эпохи часов.
  if (last !== undefined && now - last <= 30_000) return "skipped"
  lastBlock.set(event.sessionID, now)
  await session.synthetic({ sessionID: event.sessionID, text: why })
  return "blocked"
}

/**
 * Проверка промпта суб-агента: MCP-first преамбула обязательна (правило
 * CLAUDE.md). Осознанный обход — `no-mcp-preamble: <причина>` в промпте.
 */
export function mcpPreambleProblem(prompt: string): string | null {
  if (/no-mcp-preamble:\s*\S/.test(prompt)) return null
  if (/mcp__arcana-codex|MCP-FIRST|MCP-first|arcana-codex/i.test(prompt)) return null
  return (
    "🛑 ЗАПУСК СУБ-АГЕНТА БЕЗ MCP-FIRST ПРЕАМБУЛЫ. Правило CLAUDE.md: в промпт " +
    "любого подагента вставляется блок-преамбула (MCP-инструменты вызывать " +
    "напрямую, первым шагом ping). Осознанный обход: `no-mcp-preamble: <причина>`."
  )
}

/** Свободное место на разделе в гигабайтах. */
export function freeGb(path: string): number {
  const s = statfsSync(path)
  return (Number(s.bavail) * Number(s.bsize)) / 1024 ** 3
}

/** Предупреждение, если до запуска исполнителя на разделе мало места. */
export function diskWarning(path: string, minFreeGb = 20): string | null {
  const free = freeGb(path)
  if (free >= minFreeGb) return null
  return (
    `⚠️ Свободно ${free.toFixed(1)} ГБ на разделе ${path} (< ${minFreeGb} ГБ). ` +
    "Перед запуском исполнителя убери target/ (make clean-local) или старые кэши."
  )
}

/**
 * Запрет push в ветку владельца. `dev` ему делегирован, поэтому обычный push
 * в dev или feature не запрещается: его спрашивает правило permissions `ask`,
 * а решение остаётся за владельцем. `main` запрещён всегда.
 */
export function pushDenyReason(command: string): string | null {
  const match = command.match(/\bgit\s+push\b([^;&|\n]*)/)
  if (!match) return null
  const args = match[1].trim().split(/\s+/).filter(Boolean)
  const positional = args.filter((a) => !a.startsWith("-"))
  // Первый позиционный аргумент — remote, остальные — refspec'и.
  const refspecs = positional.slice(1)
  // Без refspec'а push идёт в upstream: ветку знает только git, поэтому
  // такой push не запрещаем жёстко, а оставляем на подтверждение.
  const targets = refspecs.length ? refspecs : ["<upstream>"]
  const forbidden = targets.filter((t) =>
    /(^|[:/])main$/.test(t.replace(/^\+/, "")),
  )
  if (forbidden.length) {
    return (
      `🛑 PUSH ЗАПРЕЩЁН: ветка ${forbidden.join(", ")} принадлежит владельцу. ` +
      "В main пушит только он вручную; агент максимум готовит команды."
    )
  }
  return null
}
