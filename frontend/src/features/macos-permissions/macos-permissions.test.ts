import { describe, expect, it } from 'vitest';
import { mountMacosPermissions } from './macos-permissions';

const invokeMock = (globalThis as Record<string, unknown>).__invokeMock as {
  mock: { calls: unknown[][] };
  mockImplementation: (fn: (cmd: string, args?: unknown) => Promise<unknown>) => void;
};

describe('macos-permissions', () => {
  function buildDom(): void {
    for (const id of [
      'macos-perm-banner', 'macos-perm-banner-text', 'macos-perm-banner-open',
      'macos-perm-banner-recheck', 's-macos-permissions', 'macos-perm-acc-status',
      'macos-perm-im-status', 'macos-perm-settings-recheck', 'macos-perm-open-acc',
      'macos-perm-open-im', 'macos-perm-open-mic',
    ]) {
      const el = document.createElement('div');
      el.id = id;
      el.hidden = true;
      document.body.appendChild(el);
    }
  }

  it('на не-macOS (null) скрывает баннер и блок настроек', async () => {
    buildDom();
    invokeMock.mockImplementation(async () => null);
    mountMacosPermissions();
    await Promise.resolve();
    await Promise.resolve();
    expect((document.getElementById('macos-perm-banner') as HTMLElement).hidden).toBe(true);
    expect((document.getElementById('s-macos-permissions') as HTMLElement).hidden).toBe(true);
  });

  it('на macOS показывает статусы и кнопку открытия нужной панели', async () => {
    buildDom();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_macos_permissions') return { accessibility: false, input_monitoring: true };
      return undefined;
    });
    mountMacosPermissions();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect((document.getElementById('macos-perm-banner') as HTMLElement).hidden).toBe(false);
    expect((document.getElementById('s-macos-permissions') as HTMLElement).hidden).toBe(false);
    expect(document.getElementById('macos-perm-acc-status')!.textContent).toBe(
      'settings.macos_perm_denied',
    );
    expect(document.getElementById('macos-perm-im-status')!.textContent).toBe(
      'settings.macos_perm_granted',
    );

    (document.getElementById('macos-perm-banner-open') as HTMLElement).click();
    await Promise.resolve();
    const call = invokeMock.mock.calls.find(c => c[0] === 'open_macos_permission_settings');
    expect(call?.[1]).toEqual({ kind: 'accessibility' });
  });

  it('сообщение баннера перечисляет оба недостающих разрешения', async () => {
    buildDom();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_macos_permissions') return { accessibility: false, input_monitoring: false };
      return undefined;
    });
    mountMacosPermissions();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    const text = document.getElementById('macos-perm-banner-text')!.textContent ?? '';
    expect(text).toContain('settings.macos_perm_accessibility');
    expect(text).toContain('settings.macos_perm_input_monitoring');
  });
});
