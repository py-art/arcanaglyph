// shared/lib/platform.ts
//
// Определение платформы во фронтенде: нужно для macOS-специфичных подсказок
// (символы модификаторов ⌃⌥⇧⌘, пресеты горячих клавиш, подсказка при первом
// запуске). Бэкенд-команды разрешений сами возвращают null на не-macOS, но
// визуальные элементы хоткеев должны быть правильными до ответа backend'а.

/** Возвращает true, если пользовательский агент/платформа указывает на macOS. */
export function isMacUserAgent(platform: string, userAgent: string): boolean {
  return /Mac/i.test(platform) || /Mac OS X/i.test(userAgent);
}

/** Текущая платформа — macOS? Работает и в браузерном тесте (jsdom). */
export function isMacPlatform(): boolean {
  if (typeof navigator === 'undefined') return false;
  return isMacUserAgent(navigator.platform || '', navigator.userAgent || '');
}
