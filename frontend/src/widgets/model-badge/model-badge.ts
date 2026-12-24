// widgets/model-badge/model-badge.ts
//
// Бейдж активной модели на главной странице (правый верхний угол под
// titlebar). Читает текущий конфиг через `load_config`, маппит filename
// модели в короткое display-имя.

import { invoke } from '../../shared/lib/tauri';
import { MODEL_SHORT_NAMES } from '../../entities/model/types';
import { modelPathFor } from '../../entities/model/model-path';
import type { CoreConfig } from '../../entities/config/types';

let badgeEl: HTMLElement | null = null;

/** Последний сегмент пути. Сплитит и по `/`, и по `\` — иначе на Windows
 *  (пути с обратными слешами) возвращался бы весь путь целиком. */
function basename(p: string): string {
  return p.split(/[/\\]/).pop() ?? p;
}

/**
 * Обновляет бейдж активной модели по текущему конфигу: путь модели →
 * короткое display-имя. Сбой `load_config` логируется, бейдж остаётся прежним.
 */
export async function updateModelBadge(): Promise<void> {
  if (!badgeEl) return;
  try {
    const cfg = await invoke<CoreConfig>('load_config');
    const modelPath = modelPathFor(cfg);
    const modelName = modelPath ? basename(modelPath) : cfg.transcriber;
    if (modelName) {
      badgeEl.textContent = MODEL_SHORT_NAMES[modelName] || modelName;
    }
  } catch (err) {
    // бейдж оставляем прежним, но сбой load_config не должен теряться молча
    console.warn('model-badge: load_config failed:', err);
  }
}

/** Запоминает DOM-элемент бейджа; дальнейшие обновления идут через `updateModelBadge`. */
export function mountModelBadge(): void {
  badgeEl = document.getElementById('model-badge');
}
