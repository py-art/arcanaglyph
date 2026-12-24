// Тесты ворот «кому это полезно?»: по паре входов на каждый вердикт.

import assert from "node:assert/strict"
import { test } from "node:test"

import { classifyForkOwnership, questionsText } from "./fork-ownership.ts"

const question = (text: string, options: string[] = []) => ({
  questions: [
    {
      header: "Выбор",
      question: text,
      options: options.map((label) => ({ label, description: "" })),
    },
  ],
})

test("агентская материя без человеческой → 🔴 и блокировка", () => {
  const v = classifyForkOwnership(question("Какой порог у детектора и схема хранения?"))
  assert.equal(v.level, "agent")
  assert.equal(v.blocking, true)
  assert.match(v.text, /ВЕРДИКТ ХУКА: вопрос\(ы\) несут маркеры АГЕНТСКОЙ/)
})

test("человеческая материя → 🟢 без блокировки", () => {
  const v = classifyForkOwnership(question("Какую цену и тариф поставить клиентам?"))
  assert.equal(v.level, "human")
  assert.equal(v.blocking, false)
  assert.match(v.text, /ВЕРДИКТ ХУКА: маркеры ЧЕЛОВЕЧЕСКОЙ/)
})

test("обе материи → 🟡 и блокировка", () => {
  const v = classifyForkOwnership(question("Какой приоритет у теста: цена или срок?"))
  assert.equal(v.level, "mixed")
  assert.equal(v.blocking, true)
  assert.match(v.text, /маркеры обеих материй/)
})

test("без маркеров → ⚪️ без блокировки", () => {
  const v = classifyForkOwnership(question("Куда идём дальше?"))
  assert.equal(v.level, "unknown")
  assert.equal(v.blocking, false)
  assert.match(v.text, /материю не различить/)
})

test("пустой вход → ⚪️", () => {
  assert.equal(classifyForkOwnership({}).level, "unknown")
  assert.equal(classifyForkOwnership(null).level, "unknown")
})

test("текст собирается из вопроса, заголовка и вариантов", () => {
  const text = questionsText({
    questions: [{ question: "Вопрос", header: "Заголовок", options: [{ label: "Вариант", description: "Описание" }] }],
  })
  for (const part of ["вопрос", "заголовок", "вариант", "описание"]) {
    assert.ok(text.includes(part), `ожидали ${part} в тексте`)
  }
})

test("пунктуация не мешает маркеру", () => {
  const v = classifyForkOwnership(question("Реестр, гейт; тест!"))
  assert.equal(v.level, "agent")
})
