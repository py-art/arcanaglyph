// Тесты напоминаний: область, расширения, существующий файл, бамп версии.

import assert from "node:assert/strict"
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { after, test } from "node:test"

import {
  blockParkedSubagent,
  changelogReminder,
  diskWarning,
  dogfoodReminder,
  freeGb,
  isInsideRoot,
  languagesOf,
  mcpPreambleProblem,
  pushDenyReason,
  reuseCheckReminder,
  ritualChecklist,
  subagentParkReason,
} from "./reminders.ts"

const root = mkdtempSync(join(tmpdir(), "arcana-reminders-"))
after(() => rmSync(root, { recursive: true, force: true }))

test("isInsideRoot различает своё дерево и чужое", () => {
  assert.equal(isInsideRoot(root, join(root, "crates/a.rs")), true)
  assert.equal(isInsideRoot(root, root), true)
  assert.equal(isInsideRoot(root, "/tmp/other/a.rs"), false)
  assert.equal(isInsideRoot(root, ""), false)
})

test("бамп версии в корневом Cargo.toml → напоминание о CHANGELOG", () => {
  const input = { filePath: join(root, "Cargo.toml"), content: 'version = "1.2.3"' }
  assert.match(changelogReminder(root, input) ?? "", /CHANGELOG/)
})

test("правка не версии → молчание", () => {
  const input = { filePath: join(root, "Cargo.toml"), content: 'edition = "2024"' }
  assert.equal(changelogReminder(root, input), null)
})

test("Cargo.toml вне дерева проекта → молчание", () => {
  const input = { filePath: "/tmp/other/Cargo.toml", content: 'version = "1.2.3"' }
  assert.equal(changelogReminder(root, input), null)
})

test("новый файл кода → напоминание о reuse-check", () => {
  const note = reuseCheckReminder(root, { filePath: join(root, "src/new.rs"), content: "" })
  assert.match(note ?? "", /code_for_intent/)
})

test("существующий файл → молчание", () => {
  mkdirSync(join(root, "src"), { recursive: true })
  writeFileSync(join(root, "src/exists.ts"), "")
  const note = reuseCheckReminder(root, { filePath: join(root, "src/exists.ts"), content: "" })
  assert.equal(note, null)
})

test("не код → молчание", () => {
  const note = reuseCheckReminder(root, { filePath: join(root, "notes.md"), content: "" })
  assert.equal(note, null)
})

test("тестовый файл не требует reuse-check", () => {
  const note = reuseCheckReminder(root, {
    filePath: join(root, "src/new.test.ts"),
    content: "",
  })
  assert.equal(note, null)
})

test("dogfood только на git commit со staged кодом", () => {
  // Временный каталог не git-дерево: git недоступен → молчание.
  assert.equal(dogfoodReminder(root, "git commit -m x"), null)
  assert.equal(dogfoodReminder(root, "git status"), null)
})

test("ритуал подбирает гейты по языку правок", () => {
  assert.deepEqual(languagesOf(["a.rs", "b.md"]), ["rust"])
  assert.deepEqual(languagesOf(["a.tsx", "b.rs"]), ["rust", "ts"])
  assert.deepEqual(languagesOf(["a.md"]), [])
  const rustOnly = ritualChecklist(["a.rs"])
  assert.match(rustOnly, /cargo clippy/)
  assert.doesNotMatch(rustOnly, /npm --prefix frontend/)
  const tsOnly = ritualChecklist(["b.ts"])
  assert.match(tsOnly, /npm --prefix frontend/)
  assert.doesNotMatch(tsOnly, /cargo clippy/)
})

test("ритуал без известных языков даёт общую форму", () => {
  assert.match(ritualChecklist(["notes.md"]), /language not recognized/)
})

test("парковка суб-агента: живые фоновые задачи удерживают ход", () => {
  const why = subagentParkReason([{ kind: "shell" }, { kind: "subagent" }])
  assert.ok(why, "ожидалась причина блока")
  assert.match(why, /Background run still in progress \(2\)/)
  // Оба канала вердикта названы: строка EXIT= в логе и уведомление харнесса.
  assert.match(why, /EXIT=/)
  assert.match(why, /harness notifies you/)
})

test("парковка суб-агента: без фоновых задач ход заканчивается штатно", () => {
  assert.equal(subagentParkReason([]), null)
})

// Фейковая сессия для проводки idle: get отдаёт признак родителя, synthetic
// копит вызовы — так проверяется именно решение, а не текст причины.
function fakeIdleSession(parentID?: string) {
  const synthetic: Array<{ sessionID: string; text: string }> = []
  return {
    synthetic,
    session: {
      async get() {
        return parentID ? { parentID } : {}
      },
      async synthetic(input: { sessionID: string; text: string }) {
        synthetic.push(input)
      },
    },
  }
}

test("удержание суб-агента: фоновая задача блокирует остановку", async () => {
  const { session, synthetic } = fakeIdleSession("ses_parent")
  const out = await blockParkedSubagent(
    session,
    { sessionID: "ses_child", background: [{ kind: "shell" }] },
    new Map(),
    1_000,
  )
  assert.equal(out, "blocked")
  assert.equal(synthetic.length, 1)
  assert.match(synthetic[0].text, /Background run still in progress \(1\)/)
})

test("удержание суб-агента: без фоновых задач ход заканчивается", async () => {
  const { session, synthetic } = fakeIdleSession("ses_parent")
  const out = await blockParkedSubagent(
    session,
    { sessionID: "ses_child", background: [] },
    new Map(),
    1_000,
  )
  assert.equal(out, "skipped")
  assert.equal(synthetic.length, 0)
})

test("удержание суб-агента: повтор не спамит, после 30 с блокирует снова", async () => {
  const { session, synthetic } = fakeIdleSession("ses_parent")
  const last = new Map<string, number>()
  const event = { sessionID: "ses_child", background: [{ kind: "shell" }] }
  assert.equal(await blockParkedSubagent(session, event, last, 1_000), "blocked")
  assert.equal(await blockParkedSubagent(session, event, last, 20_000), "skipped")
  assert.equal(await blockParkedSubagent(session, event, last, 31_001), "blocked")
  assert.equal(synthetic.length, 2)
})

test("удержание суб-агента: главную сессию не трогает", async () => {
  const { session, synthetic } = fakeIdleSession()
  const out = await blockParkedSubagent(
    session,
    { sessionID: "ses_main", background: [{ kind: "shell" }] },
    new Map(),
    1_000,
  )
  assert.equal(out, "not-subagent")
  assert.equal(synthetic.length, 0)
})

test("удержание суб-агента: недоступная сессия не ломает ход", async () => {
  const session = {
    async get(): Promise<{ parentID?: string }> {
      throw new Error("session gone")
    },
    async synthetic(): Promise<void> {
      throw new Error("synthetic не должен вызываться")
    },
  }
  const out = await blockParkedSubagent(
    session,
    { sessionID: "ses_x", background: [{ kind: "shell" }] },
    new Map(),
    1_000,
  )
  assert.equal(out, "not-subagent")
})

test("преамбула суб-агента: обязательна, с осознанным обходом", () => {
  assert.match(mcpPreambleProblem("сделай X") ?? "", /MCP-FIRST/)
  assert.equal(mcpPreambleProblem("MCP-first: вызови arcana-codex"), null)
  assert.equal(mcpPreambleProblem("no-mcp-preamble: задача без кода"), null)
})

test("место на диске: живой замер и предупреждение по порогу", () => {
  assert.ok(freeGb("/home") > 0)
  assert.equal(diskWarning("/home"), null)
  assert.match(diskWarning("/home", 1e9) ?? "", /Свободно/)
})

test("push в main запрещён", () => {
  for (const command of [
    "git push origin main",
    "git push -u origin HEAD:main",
    "git push --force origin main:main",
  ]) {
    assert.match(pushDenyReason(command) ?? "", /PUSH ЗАПРЕЩЁН/, command)
  }
})

test("push в dev и feature не запрещён (его решает ask)", () => {
  for (const command of [
    "git push origin dev",
    "git push",
    "git push -u origin HEAD",
    "git push origin feature/x",
    "git status",
  ]) {
    assert.equal(pushDenyReason(command), null, command)
  }
})
