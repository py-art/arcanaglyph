// ПЕРЕНОСИМОСТЬ: переносимый хук (заменить заголовок уведомления на имя проекта).
// Системные уведомления: только всплывающий пузырь, БЕЗ звука.
//
// Решение владельца: уведомления нужны, звук раздражает. Штатный
// attention-канал OpenCode в этой среде пузырь не показывает, поэтому
// пузырь ведём сами через notify-send. Ошибка уведомления никогда не
// должна ломать ход агента.

import { spawn } from "node:child_process"
import { existsSync } from "node:fs"
import { fileURLToPath } from "node:url"

/** Вид уведомления; задаёт срочность пузыря (critical для всех, кроме done). */
export type NotifyKind = "question" | "permission" | "done" | "error" | "block"

// Иконка сервиса для пузыря: синяя иконка приложения (128×128, ~2 КБ).
// Тема hicolor не годится: её 32×32 прозрачный, и GNOME выбирает именно его.
const ICON_PATH = fileURLToPath(
  new URL("../../../crates/arcanaglyph-app/icons/128x128.png", import.meta.url),
)

const URGENCY: Record<NotifyKind, string> = {
  question: "critical",
  permission: "critical",
  block: "critical",
  error: "critical",
  done: "normal",
}

/** Показывает системное уведомление `body` с заголовком `title`; ошибки уведомления игнорируются. */
export function notify(
  body: string,
  kind: NotifyKind = "done",
  title = "ArcanaGlyph",
): void {
  send(body, title, URGENCY[kind])
}

function send(body: string, title: string, urgency: string): void {
  try {
    // Отправитель остаётся OpenCode (это харнесс), а заголовок и иконка — наши.
    const args = ["-u", urgency, "-a", "OpenCode"]
    if (existsSync(ICON_PATH)) args.push("-i", ICON_PATH)
    args.push(title, body)
    const child = spawn("notify-send", args, { stdio: "ignore", detached: true })
    child.on("error", () => {
      // notify-send недоступен — молча продолжаем: это удобство, не гейт.
    })
    child.unref()
  } catch {
    // Уведомление не участвует в вердикте: его сбой не должен ломать ход.
  }
}
