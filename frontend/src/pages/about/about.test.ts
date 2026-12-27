import { describe, expect, it } from 'vitest';
import { mountAboutPage } from './about';

const invokeMock = (globalThis as Record<string, unknown>).__invokeMock as {
  mockResolvedValue: (v: unknown) => void;
  mockImplementation: (fn: (cmd: string) => Promise<unknown>) => void;
};

describe('mountAboutPage', () => {
  function buildDom(): void {
    const v = document.createElement('div');
    v.id = 'about-version';
    v.textContent = '—';
    document.body.append(v);
  }

  it('подставляет версию из get_app_version', async () => {
    buildDom();
    invokeMock.mockResolvedValue('1.7.5');
    await mountAboutPage();
    expect(document.getElementById('about-version')!.textContent).toBe('v1.7.5');
  });

  it('не вызывает ручную проверку обновлений при монтировании', async () => {
    buildDom();
    const calls: string[] = [];
    invokeMock.mockImplementation((cmd: string) => {
      calls.push(cmd);
      if (cmd === 'get_app_version') return Promise.resolve('1.7.5');
      return Promise.resolve(null);
    });
    await mountAboutPage();
    expect(calls).toEqual(['get_app_version']);
    expect(calls).not.toContain('check_updates_now');
  });
});
