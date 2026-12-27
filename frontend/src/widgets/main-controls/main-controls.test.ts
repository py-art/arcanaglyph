import { describe, expect, it, vi } from 'vitest';
import { mountMainControls } from './main-controls';
import type { ModelRecommendation } from '../../entities/model/types';

type InvokeMock = ReturnType<typeof vi.fn>;
type ListenHandler = (event: { payload: unknown }) => void;

const invokeMock = (globalThis as Record<string, unknown>).__invokeMock as InvokeMock;
const listenMock = (globalThis as Record<string, unknown>).__listenMock as InvokeMock;

const REC: ModelRecommendation = {
  recommendation_id: 'gigaam-v4-upgrade',
  model_id: 'gigaam-v4-e2e-rnnt',
  transcriber_type: 'gigaam-v4-rnnt',
  display_name: 'GigaAM v4 E2E RNN-T',
  provider: 'SberDevices',
  family: 'gigaam',
  description: 'Новое поколение GigaAM: русский и английский',
  size: '~253 МБ',
  installed: false,
};

describe('mountMainControls', () => {
  const IDS = [
    'status', 'result-wrap', 'result', 'copy-btn', 'mic-btn', 'mic-glow',
    'timer', 'level-bar', 'level-fill', 'controls', 'stop-btn', 'pause-btn',
    'engine-error', 'engine-error-text', 'engine-error-retry', 'toast',
    'model-recommendation', 'model-rec-text', 'model-rec-detail', 'model-rec-error',
    'model-rec-apply', 'model-rec-dismiss',
  ];
  const BUTTON_IDS = ['engine-error-retry', 'model-rec-apply', 'model-rec-dismiss'];
  const HIDDEN_IDS = ['engine-error', 'model-recommendation', 'model-rec-error'];

  let handlers: Record<string, ListenHandler> = {};

  function buildDom(): void {
    for (const id of IDS) {
      const el = document.createElement(BUTTON_IDS.includes(id) ? 'button' : 'div');
      el.id = id;
      // Как в index.html: блоки ошибки/рекомендации изначально скрыты.
      if (HIDDEN_IDS.includes(id)) (el as HTMLElement).hidden = true;
      document.body.appendChild(el);
    }
  }

  function byId<T extends HTMLElement = HTMLElement>(id: string): T {
    return document.getElementById(id) as T;
  }

  function recommendationCalls(): unknown[][] {
    return invokeMock.mock.calls.filter(call => call[0] === 'get_model_recommendation');
  }

  function captureListeners(): void {
    handlers = {};
    listenMock.mockImplementation(async (event: string, handler: ListenHandler) => {
      handlers[event] = handler;
      return () => {};
    });
  }

  function mockInvoke(byCommand: Record<string, (args?: unknown) => unknown>): void {
    invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
      const handler = byCommand[cmd];
      return handler ? handler(args) : undefined;
    });
  }

  // Прогоняем микротаски и таймер 0: подписки(listen) → get_engine_status / retry.
  const settle = (): Promise<void> => new Promise(resolve => setTimeout(resolve, 0));

  it('стартовый status=error показывает компактную ошибку и кнопку повтора', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({
        state: 'error',
        error: { kind: 'network', message: 'Нет соединения', hint: 'Проверьте интернет или VPN' },
      }),
    });

    mountMainControls();
    await settle();

    const errEl = document.getElementById('engine-error') as HTMLElement;
    expect(errEl.hidden).toBe(false);
    const errText = document.getElementById('engine-error-text')!.textContent ?? '';
    expect(errText).toContain('Нет соединения');
    expect(errText).toContain('Проверьте интернет или VPN');
    expect((document.getElementById('status') as HTMLElement).hidden).toBe(true);
    expect((document.getElementById('engine-error-retry') as HTMLButtonElement).disabled).toBe(false);
    expect((document.getElementById('mic-btn') as HTMLElement).style.cursor).toBe('default');
  });

  it('клик «Повторить загрузку» вызывает retry_engine_start и переводит статус в loading', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'error', error: { kind: 'network', message: 'Нет сети' } }),
      retry_engine_start: () => ({ state: 'loading' }),
    });

    mountMainControls();
    await settle();

    (document.getElementById('engine-error-retry') as HTMLButtonElement).click();
    await settle();

    const retryCalls = invokeMock.mock.calls.filter(call => call[0] === 'retry_engine_start');
    expect(retryCalls.length).toBe(1);
    expect((document.getElementById('engine-error') as HTMLElement).hidden).toBe(true);
    const status = document.getElementById('status') as HTMLElement;
    expect(status.hidden).toBe(false);
    expect(status.textContent).toBe('status.loading');
  });

  it('повторная ошибка после retry снова показывает блок ошибки', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'error', error: { kind: 'network', message: 'Нет сети' } }),
      retry_engine_start: () => ({
        state: 'error',
        error: { kind: 'network', message: 'Снова нет сети', hint: 'Проверьте VPN' },
      }),
    });

    mountMainControls();
    await settle();
    (document.getElementById('engine-error-retry') as HTMLButtonElement).click();
    await settle();

    expect((document.getElementById('engine-error') as HTMLElement).hidden).toBe(false);
    const errText = document.getElementById('engine-error-text')!.textContent ?? '';
    expect(errText).toContain('Снова нет сети');
    expect(errText).toContain('Проверьте VPN');
    expect((document.getElementById('engine-error-retry') as HTMLButtonElement).disabled).toBe(false);
  });

  it('status=ready после retry снимает ошибку и активирует микрофон', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'error', error: { kind: 'network', message: 'Нет сети' } }),
      retry_engine_start: () => ({ state: 'ready' }),
    });

    mountMainControls();
    await settle();
    (document.getElementById('engine-error-retry') as HTMLButtonElement).click();
    await settle();

    expect((document.getElementById('engine-error') as HTMLElement).hidden).toBe(true);
    const status = document.getElementById('status') as HTMLElement;
    expect(status.hidden).toBe(false);
    expect(status.textContent).toBe('status.ready');
    expect((document.getElementById('mic-btn') as HTMLElement).style.cursor).toBe('pointer');
  });

  it('engine://model-loaded снимает ошибку запуска', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'error', error: { kind: 'network', message: 'Нет сети' } }),
    });

    mountMainControls();
    await settle();
    expect((document.getElementById('engine-error') as HTMLElement).hidden).toBe(false);

    expect(typeof handlers['engine://model-loaded']).toBe('function');
    handlers['engine://model-loaded']({ payload: {} });

    expect((document.getElementById('engine-error') as HTMLElement).hidden).toBe(true);
    expect(document.getElementById('status')!.textContent).toBe('status.ready');
    expect((document.getElementById('mic-btn') as HTMLElement).style.cursor).toBe('pointer');
  });

  it('engine://error после готовности движка идёт в result-блок, а не в блок запуска', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'ready' }),
    });

    mountMainControls();
    await settle();

    handlers['engine://error']({
      payload: { kind: 'modelLoad', message: 'Сбой распознавания', hint: 'Попробуйте ещё раз' },
    });

    const result = document.getElementById('result') as HTMLElement;
    const resultWrap = document.getElementById('result-wrap') as HTMLElement;
    expect(result.classList.contains('error')).toBe(true);
    expect(result.textContent).toContain('Сбой распознавания');
    expect(result.textContent).toContain('Попробуйте ещё раз');
    expect(resultWrap.classList.contains('visible')).toBe(true);
    expect((document.getElementById('engine-error') as HTMLElement).hidden).toBe(true);
  });

  it('engine://model-fallback показывает toast о запасной модели', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'loading' }),
    });

    mountMainControls();
    await settle();

    expect(typeof handlers['engine://model-fallback']).toBe('function');
    handlers['engine://model-fallback']({
      payload: { original: 'gigaam-v3-e2e-rnnt', fallback: 'gigaam-v3-e2e-ctc' },
    });

    const toast = document.getElementById('toast') as HTMLElement;
    expect(toast.classList.contains('visible')).toBe(true);
    expect(toast.textContent).toContain('toast.model_fallback');
    expect(toast.textContent).toContain('gigaam-v3-e2e-rnnt');
    expect(toast.textContent).toContain('gigaam-v3-e2e-ctc');
  });

  it('ready + рекомендация → баннер показан с названием, поставщиком и описанием', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'ready' }),
      get_model_recommendation: () => ({ ...REC }),
    });

    mountMainControls();
    await settle();

    expect(recommendationCalls().length).toBe(1);
    expect(byId('model-recommendation').hidden).toBe(false);
    expect(byId('model-rec-text').textContent).toContain('model_rec.title');
    expect(byId('model-rec-text').textContent).toContain('GigaAM v4 E2E RNN-T');
    const detail = byId('model-rec-detail').textContent ?? '';
    expect(detail).toContain('SberDevices');
    expect(detail).toContain('Новое поколение GigaAM');
    expect(detail).toContain('model_rec.download');
    expect(detail).toContain('~253 МБ');
    expect(byId('model-rec-error').hidden).toBe(true);
    expect(byId<HTMLButtonElement>('model-rec-apply').disabled).toBe(false);
    expect(byId<HTMLButtonElement>('model-rec-dismiss').disabled).toBe(false);
  });

  it('установленная рекомендация не показывает пометку о скачивании', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'ready' }),
      get_model_recommendation: () => ({ ...REC, installed: true }),
    });

    mountMainControls();
    await settle();

    expect(byId('model-recommendation').hidden).toBe(false);
    expect(byId('model-rec-detail').textContent).not.toContain('model_rec.download');
  });

  it('null от get_model_recommendation скрывает баннер', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'ready' }),
      get_model_recommendation: () => null,
    });

    mountMainControls();
    await settle();

    expect(recommendationCalls().length).toBe(1);
    expect(byId('model-recommendation').hidden).toBe(true);
  });

  it('«Не сейчас» вызывает dismiss_model_recommendation и скрывает баннер', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'ready' }),
      get_model_recommendation: () => ({ ...REC }),
      dismiss_model_recommendation: () => null,
    });

    mountMainControls();
    await settle();
    expect(byId('model-recommendation').hidden).toBe(false);

    byId<HTMLButtonElement>('model-rec-dismiss').click();
    await settle();

    const calls = invokeMock.mock.calls.filter(call => call[0] === 'dismiss_model_recommendation');
    expect(calls.length).toBe(1);
    expect(calls[0][1]).toEqual({ recommendationId: 'gigaam-v4-upgrade' });
    expect(byId('model-recommendation').hidden).toBe(true);
  });

  it('ошибка «Не сейчас» оставляет баннер и разблокирует кнопки', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      buildDom();
      captureListeners();
      mockInvoke({
        get_engine_status: () => ({ state: 'ready' }),
        get_model_recommendation: () => ({ ...REC }),
        dismiss_model_recommendation: () => Promise.reject(new Error('Нет доступа к истории')),
      });

      mountMainControls();
      await settle();
      byId<HTMLButtonElement>('model-rec-dismiss').click();
      await settle();

      expect(byId('model-recommendation').hidden).toBe(false);
      expect(byId<HTMLButtonElement>('model-rec-apply').disabled).toBe(false);
      expect(byId<HTMLButtonElement>('model-rec-dismiss').disabled).toBe(false);
    } finally {
      warn.mockRestore();
    }
  });

  it('«Переключиться» блокирует кнопки и при успехе скрывает баннер', async () => {
    buildDom();
    captureListeners();
    let resolveApply!: () => void;
    mockInvoke({
      get_engine_status: () => ({ state: 'ready' }),
      get_model_recommendation: () => ({ ...REC }),
      apply_model_recommendation: () =>
        new Promise<void>(resolve => {
          resolveApply = resolve;
        }),
    });

    mountMainControls();
    await settle();

    const applyBtn = byId<HTMLButtonElement>('model-rec-apply');
    const dismissBtn = byId<HTMLButtonElement>('model-rec-dismiss');
    applyBtn.click();
    await settle();

    expect(applyBtn.disabled).toBe(true);
    expect(dismissBtn.disabled).toBe(true);
    expect(applyBtn.textContent).toBe('model_rec.applying');

    // Повторный клик во время операции игнорируется.
    applyBtn.click();
    const calls = invokeMock.mock.calls.filter(call => call[0] === 'apply_model_recommendation');
    expect(calls.length).toBe(1);
    expect(calls[0][1]).toEqual({ recommendationId: 'gigaam-v4-upgrade' });

    resolveApply();
    await settle();

    expect(byId('model-recommendation').hidden).toBe(true);
    expect(applyBtn.disabled).toBe(false);
    expect(dismissBtn.disabled).toBe(false);
    expect(applyBtn.textContent).toBe('model_rec.apply');
  });

  it('ошибка «Переключиться» восстанавливает статус, показывает ошибку и оставляет баннер', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      buildDom();
      captureListeners();
      let rejectApply!: (err: unknown) => void;
      mockInvoke({
        get_engine_status: () => ({ state: 'ready' }),
        get_model_recommendation: () => ({ ...REC }),
        apply_model_recommendation: () =>
          new Promise<void>((_resolve, reject) => {
            rejectApply = reject;
          }),
      });

      mountMainControls();
      await settle();
      const applyBtn = byId<HTMLButtonElement>('model-rec-apply');
      applyBtn.click();
      await settle();

      // Backend начал загрузку новой модели и упал — откат на прежнюю.
      handlers['engine://model-loading']({ payload: { model: 'GigaAM v4 E2E RNN-T' } });
      expect(byId('status').textContent).toBe('status.loading_model');
      expect(byId('model-recommendation').hidden).toBe(true);

      rejectApply('Не удалось загрузить модель — оставлена прежняя модель');
      await settle();

      expect(byId('model-recommendation').hidden).toBe(false);
      expect(byId('model-rec-text').textContent).toContain('GigaAM v4 E2E RNN-T');
      expect(byId('model-rec-error').hidden).toBe(false);
      expect(byId('model-rec-error').textContent).toContain('model_rec.error');
      expect(byId('model-rec-error').textContent).toContain('Не удалось загрузить модель');
      expect(byId('status').hidden).toBe(false);
      expect(byId('status').textContent).toBe('status.ready');
      expect(byId('mic-btn').style.cursor).toBe('pointer');
      expect(applyBtn.disabled).toBe(false);
      expect(byId<HTMLButtonElement>('model-rec-dismiss').disabled).toBe(false);
    } finally {
      warn.mockRestore();
    }
  });

  it('после engine://model-loaded рекомендация запрашивается повторно', async () => {
    buildDom();
    captureListeners();
    let rec: ModelRecommendation | null = null;
    mockInvoke({
      get_engine_status: () => ({ state: 'ready' }),
      get_model_recommendation: () => (rec ? { ...rec } : null),
    });

    mountMainControls();
    await settle();
    expect(recommendationCalls().length).toBe(1);
    expect(byId('model-recommendation').hidden).toBe(true);

    rec = REC;
    handlers['engine://model-loaded']({ payload: {} });
    await settle();

    expect(recommendationCalls().length).toBe(2);
    expect(byId('model-recommendation').hidden).toBe(false);
  });

  it('при status=loading рекомендация не запрашивается и баннер скрыт', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'loading' }),
      get_model_recommendation: () => ({ ...REC }),
    });

    mountMainControls();
    await settle();

    expect(recommendationCalls().length).toBe(0);
    expect(byId('model-recommendation').hidden).toBe(true);
  });

  it('при status=error рекомендация не запрашивается и баннер скрыт', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({
        state: 'error',
        error: { kind: 'network', message: 'Нет сети' },
      }),
      get_model_recommendation: () => ({ ...REC }),
    });

    mountMainControls();
    await settle();

    expect(recommendationCalls().length).toBe(0);
    expect(byId('model-recommendation').hidden).toBe(true);
    expect(byId('engine-error').hidden).toBe(false);
  });

  it('после успешного retry движка рекомендация запрашивается', async () => {
    buildDom();
    captureListeners();
    mockInvoke({
      get_engine_status: () => ({ state: 'error', error: { kind: 'network', message: 'Нет сети' } }),
      retry_engine_start: () => ({ state: 'ready' }),
      get_model_recommendation: () => ({ ...REC }),
    });

    mountMainControls();
    await settle();
    expect(recommendationCalls().length).toBe(0);
    expect(byId('model-recommendation').hidden).toBe(true);

    byId<HTMLButtonElement>('engine-error-retry').click();
    await settle();

    expect(recommendationCalls().length).toBe(1);
    expect(byId('model-recommendation').hidden).toBe(false);
    expect(byId('engine-error').hidden).toBe(true);
  });
});
