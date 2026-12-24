// Тесты раннера хуков: разбор ответа, отказ, заметка, падение и запуск .sh.

import assert from "node:assert/strict"
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { after, test } from "node:test"

import {
  additionalContext,
  crashNote,
  denyReason,
  parseHookJson,
  runHook,
  type HookRun,
} from "./hook-runner.ts"

const root = mkdtempSync(join(tmpdir(), "arcana-hook-runner-"))
after(() => rmSync(root, { recursive: true, force: true }))

function hookRun(json: HookRun["json"], extra: Partial<HookRun> = {}): HookRun {
  return { code: 0, stdout: "", stderr: "", timedOut: false, script: "x.py", json, ...extra }
}

test("parseHookJson берёт последний JSON-объект, а не первую строку", () => {
  const out = 'лог\n{"systemMessage":"старое"}\n{"decision":"block","reason":"новое"}\n'
  assert.deepEqual(parseHookJson(out), { decision: "block", reason: "новое" })
})

test("parseHookJson на мусоре возвращает null", () => {
  assert.equal(parseHookJson("просто текст\n{битый json"), null)
  assert.equal(parseHookJson(""), null)
})

test("parseHookJson видит многострочный JSON от jq", () => {
  const out =
    'лог\n{\n  "hookSpecificOutput": {\n    "permissionDecision": "deny",\n    "permissionDecisionReason": "нельзя"\n  }\n}\n'
  assert.equal(parseHookJson(out)?.hookSpecificOutput?.permissionDecision, "deny")
})

test("denyReason и additionalContext читают поля хука", () => {
  const run = hookRun({
    hookSpecificOutput: {
      permissionDecision: "deny",
      permissionDecisionReason: "нельзя",
      additionalContext: "заметка",
    },
  })
  assert.equal(denyReason(run), "нельзя")
  assert.equal(additionalContext(run), "заметка")
})

test("denyReason молчит, если это не отказ", () => {
  assert.equal(denyReason(hookRun({ hookSpecificOutput: { additionalContext: "x" } })), null)
  assert.equal(additionalContext(hookRun(null)), null)
})

test("crashNote называет скрипт, код и хвост stderr", () => {
  const note = crashNote(
    "scripts/x.py",
    hookRun(null, { code: 2, stderr: "Traceback: boom" }),
  )
  assert.match(note, /scripts\/x\.py/)
  assert.match(note, /код 2/)
  assert.match(note, /boom/)
})

test("runHook запускает .sh через bash и отдаёт JSON", async () => {
  writeFileSync(
    join(root, "hook.sh"),
    "#!/usr/bin/env bash\nprintf '%s\\n' '{\"hookSpecificOutput\":{\"additionalContext\":\"ok\"}}'\n",
  )
  chmodSync(join(root, "hook.sh"), 0o755)
  const run = await runHook(root, "hook.sh", { a: 1 }, 5000)
  assert.equal(run.code, 0)
  assert.equal(run.json?.hookSpecificOutput?.additionalContext, "ok")
})

test("runHook на отсутствующем скрипте возвращает ненулевой код", async () => {
  const run = await runHook(root, "nope.sh", {}, 5000)
  assert.notEqual(run.code, 0)
  assert.equal(run.json, null)
})
