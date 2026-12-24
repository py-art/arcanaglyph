// ПЕРЕНОСИМОСТЬ: переносимый хук (словари маркеров общие, порт из ArcanaCodex;
// под другой проект меняется только формулировка вердиктов).
// Ворота «кому это полезно?» для вопроса (порт
// scripts/agent_fork_ownership_reminder.py из ArcanaCodex).
//
// ЗАЧЕМ. Правило владельца: развилку в АГЕНТСКОЙ материи решает агент, а не
// человек. Текст правила читают ДО работы, а нарушают в конкретный момент —
// когда открывают вопрос. Хук стоит ровно в этом моменте.
//
// ПОЧЕМУ НЕ БЛОКИРУЕТ любые вопросы. Законные вопросы существуют (тарифы,
// тексты для людей, внешние обещания, порядок фаз), и отличить их от
// агентских по словам нельзя. Поэтому хук печатает тест и свою
// классификацию, а решение остаётся за агентом; блокируются только
// громкие вердикты 🔴 (агентская материя) и 🟡 (смешанная).

// Маркеры АГЕНТСКОЙ материи: артефакт читает агент, значит и выбор его.
// Список выведен из разобранных нарушений, а не из общих соображений.
export const AGENT_MARKERS = [
  "конверт",
  "envelope",
  "поле",
  "полей",
  "поля",
  "реестр",
  "гейт",
  "штамп",
  "детектор",
  "тул",
  "tool",
  "схем",
  "порог",
  "механизм",
  "модул",
  "рефактор",
  "структур",
  "сигнатур",
  "тип-обёртк",
  "единиц охраны",
  "единица охраны",
  "объём захода",
  "объём первого захода",
  "срез",
  "трекер",
  "issues.db",
  "автомат",
  "тест",
  "мутаци",
  "индекс",
  "граф",
  "кэп",
  "усечен",
] as const

// Маркеры ЧЕЛОВЕЧЕСКОЙ материи: потребитель — человек или внешний мир.
export const HUMAN_MARKERS = [
  "тариф",
  "цена",
  "деньг",
  "оплат",
  "подписк",
  "юрид",
  "политик обработки",
  "согласи",
  "текст для польз",
  "формулировк для польз",
  "название продукт",
  "внешн",
  "совместимост",
  "breaking",
  "контракт с платформ",
  "порядок фаз",
  "приоритет",
  "очеред",
  "что важнее",
  "зависимост",
  "crate",
  "библиотек",
] as const

const PREAMBLE =
  "🚦 ВОРОТА «КОМУ ЭТО ПОЛЕЗНО?» (действует во ВСЕХ командах и обычных " +
  "сессиях, не только в /roadmap). Прежде чем спрашивать: ответ улучшает " +
  "работу АГЕНТА или ЧЕЛОВЕКА? Агенту → решаю САМ, вопрос не задаётся. | " +
  "Потребитель АГЕНТ: имена тулов и полей конверта, состав детекторов, " +
  "схема хранения, пороги, форма выдачи, объём и швы правки. | " +
  "Потребитель ЧЕЛОВЕК: тарифы и деньги, тексты для людей, контракт с " +
  "платформой, порядок фаз, всё меняющее ритуалы и команды user'а."

/** Уровень «кому полезен ответ»: agent (🔴), mixed (🟡), human (🟢), unknown (⚪️). */
export type ForkLevel = "agent" | "mixed" | "human" | "unknown"

/** Вердикт ворот «кому это полезно?»: уровень, готовый текст и признак блокировки вопроса. */
export interface ForkVerdict {
  /** Вердикт: agent (🔴), mixed (🟡), human (🟢), unknown (⚪️). */
  level: ForkLevel
  /** Готовый текст для additionalContext: преамбула + вердикт. */
  text: string
  /** Блокировать ли вопрос: только 🔴 и 🟡. */
  blocking: boolean
}

function optionText(opt: unknown): string[] {
  if (!opt || typeof opt !== "object") return []
  const o = opt as Record<string, unknown>
  return [String(o.label ?? ""), String(o.description ?? "")]
}

function questionEntryText(q: unknown): string[] {
  if (!q || typeof q !== "object") return []
  const item = q as Record<string, unknown>
  const parts = [String(item.question ?? ""), String(item.header ?? "")]
  for (const opt of Array.isArray(item.options) ? item.options : []) {
    parts.push(...optionText(opt))
  }
  return parts
}

/** Весь человекочитаемый текст вопросов одной строкой, в нижнем регистре. */
export function questionsText(input: unknown): string {
  const questions = (input as { questions?: unknown } | null)?.questions
  const parts = (Array.isArray(questions) ? questions : []).flatMap(questionEntryText)
  return parts.join(" ").toLowerCase()
}

function hits(text: string, markers: readonly string[]): string[] {
  return [...new Set(markers.filter((m) => text.includes(m)))].sort()
}

/** Классифицирует вопрос по словарям материй и собирает текст вердикта. */
export function classifyForkOwnership(input: unknown): ForkVerdict {
  // Пунктуация склеивает слова с маркерами, а поиск идёт подстрокой.
  const text = questionsText(input).replace(/[«»"'(),.;:!?]+/g, " ")
  const agentHits = hits(text, AGENT_MARKERS)
  const humanHits = hits(text, HUMAN_MARKERS)

  let level: ForkLevel
  let verdict: string
  if (agentHits.length && !humanHits.length) {
    level = "agent"
    verdict =
      "🔴 ВЕРДИКТ ХУКА: вопрос(ы) несут маркеры АГЕНТСКОЙ материи " +
      `(${agentHits.slice(0, 6).join(", ")}) и ни одного маркера человеческой. ` +
      "Почти наверняка это ТВОЯ развилка — закрой её сам по четырём вопросам " +
      "(зачем нужно / что выигрываю / есть ли вариант ВНЕ моего списка / чем " +
      "это плохо), запиши выбор в файл и ПОКАЖИ user'у выбранное с доводом. " +
      "Показ вариантов допустим, голосование — нет."
  } else if (agentHits.length && humanHits.length) {
    level = "mixed"
    verdict =
      "🟡 ВЕРДИКТ ХУКА: в тексте есть маркеры обеих материй " +
      `(агентские: ${agentHits.slice(0, 4).join(", ")}; человеческие: ` +
      `${humanHits.slice(0, 4).join(", ")}). Разрежь вопрос: агентскую половину ` +
      "реши сам, человеку оставь только то, что меняет деньги, тексты для " +
      "людей, внешние обещания или порядок работ."
  } else if (humanHits.length) {
    level = "human"
    verdict =
      "🟢 ВЕРДИКТ ХУКА: маркеры ЧЕЛОВЕЧЕСКОЙ материи " +
      `(${humanHits.slice(0, 6).join(", ")}) и ни одного агентского — вопрос ` +
      "законен, спрашивай. Проверь только, что варианты различимы для " +
      "человека и термины раскрыты простыми словами."
  } else {
    level = "unknown"
    verdict =
      "⚪️ ВЕРДИКТ ХУКА: по словам материю не различить — реши тест сам, по " +
      "ПОТРЕБИТЕЛЮ артефакта, а не по слову «пользователь»."
  }

  return {
    level,
    text: `${PREAMBLE}\n\n${verdict}`,
    blocking: level === "agent" || level === "mixed",
  }
}
