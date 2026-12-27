import { describe, expect, it } from 'vitest';
import { isMacPlatform, isMacUserAgent } from './platform';

describe('platform', () => {
  it('распознаёт macOS по platform и userAgent', () => {
    expect(isMacUserAgent('MacIntel', '')).toBe(true);
    expect(isMacUserAgent('', 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)')).toBe(true);
  });

  it('не считает macOS Linux/Windows', () => {
    expect(isMacUserAgent('Linux x86_64', 'Mozilla/5.0 (X11; Linux x86_64)')).toBe(false);
    expect(isMacUserAgent('Win32', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)')).toBe(false);
  });

  it('isMacPlatform читает navigator текущего окружения', () => {
    expect(typeof isMacPlatform()).toBe('boolean');
  });
});
