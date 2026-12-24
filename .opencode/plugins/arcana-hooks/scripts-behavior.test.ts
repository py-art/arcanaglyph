// Поведение перенесённых хуков как чёрного ящика: плагин запускает те же
// Python-скрипты, что и в бою, и судит по их JSON-ответу.

import assert from "node:assert/strict"
import { execSync } from "node:child_process"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { after, test } from "node:test"

import { notify } from "./notify.ts"
import { runHook } from "./hook-runner.ts"

const pluginDir = import.meta.dirname
const scratch = mkdtempSync(join(tmpdir(), "arcana-hooks-behavior-"))
after(() => rmSync(scratch, { recursive: true, force: true }))

const bashPayload = (command: string, background = false) => ({
  hook_event_name: "PreToolUse",
  session_id: "ses_test",
  cwd: "/tmp",
  tool_name: "Bash",
  tool_input: { command, run_in_background: background },
})

test("фоновая команда с хвостовой печатью отвергается", async () => {
  const run = await runHook(
    pluginDir,
    "scripts/background_exit_status_guard.py",
    bashPayload("sleep 1; echo done", true),
    5000,
  )
  assert.equal(run.code, 0)
  assert.equal(run.json?.hookSpecificOutput?.permissionDecision, "deny")
})

test("фоновая команда, сохраняющая статус, проходит", async () => {
  const run = await runHook(
    pluginDir,
    "scripts/background_exit_status_guard.py",
    bashPayload("sleep 1; rc=$?; echo EXIT=$rc; exit $rc", true),
    5000,
  )
  assert.equal(run.code, 0)
  assert.equal(run.json, null)
})

test("убийство по имени отвергается", async () => {
  const run = await runHook(
    pluginDir,
    "scripts/name_based_kill_guard.py",
    bashPayload("pkill -f node"),
    5000,
  )
  assert.equal(run.json?.hookSpecificOutput?.permissionDecision, "deny")
})

test("убийство по PID и поиск по имени проходят", async () => {
  for (const command of ["kill 12345", "pgrep -f node"]) {
    const run = await runHook(
      pluginDir,
      "scripts/name_based_kill_guard.py",
      bashPayload(command),
      5000,
    )
    assert.equal(run.json, null, `команда должна проходить: ${command}`)
  }
})

test("commit явными путями предупреждает о потерянном staged-удалении", async () => {
  const repo = join(scratch, "repo")
  mkdirSync(repo, { recursive: true })
  execSync("git init -q && git config user.email t@t && git config user.name t", {
    cwd: repo,
  })
  writeFileSync(join(repo, "keep.txt"), "a\n")
  writeFileSync(join(repo, "gone.txt"), "b\n")
  execSync("git add . && git commit -qm init", { cwd: repo })
  execSync("git rm -q gone.txt", { cwd: repo })
  writeFileSync(join(repo, "keep.txt"), "a\nc\n")
  execSync("git add keep.txt", { cwd: repo })

  const run = await runHook(
    repo,
    join(pluginDir, "scripts/commit_named_paths_gate.py"),
    {
      hook_event_name: "PostToolUse",
      session_id: "ses_test",
      cwd: repo,
      tool_name: "Bash",
      tool_input: { command: "git commit -m test -- keep.txt" },
    },
    10000,
  )
  assert.equal(run.code, 0)
  assert.match(
    run.json?.hookSpecificOutput?.additionalContext ?? "",
    /STAGED-УДАЛЕНИЕ/,
  )
})

test("notify не бросает, когда notify-send недоступен", () => {
  const oldPath = process.env.PATH
  process.env.PATH = ""
  try {
    assert.doesNotThrow(() => notify("проверка", "done"))
  } finally {
    process.env.PATH = oldPath
  }
})
