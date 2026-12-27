import { describe, expect, it } from 'vitest';
import { mountHotkeyHint } from './hotkey-hint';

const invokeMock = (globalThis as Record<string, unknown>).__invokeMock as {
  mockImplementation: (fn: (cmd: string) => Promise<unknown>) => void;
};

describe('hotkey-hint', () => {
  function buildDom(): void {
    for (const id of ['hotkey-hint', 'hotkey-hint-text', 'hotkey-hint-change', 'hotkey-hint-ok']) {
      const el = document.createElement('div');
      el.id = id;
      el.hidden = true;
      document.body.appendChild(el);
    }
  }

  it('на не-macOS ничего не запрашивает и не показывает', async () => {
    buildDom();
    await mountHotkeyHint();
    expect((document.getElementById('hotkey-hint') as HTMLElement).hidden).toBe(true);
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
