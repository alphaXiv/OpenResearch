import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import test from 'node:test';

const script = readFileSync(new URL('./desktop_zoom.js', import.meta.url), 'utf8');

type Environment = { mac?: boolean, frame?: boolean }
type Listener = (event: unknown) => void

function harness({ mac = false, frame = false }: Environment = {}) {
  const messages: unknown[] = [];
  const forwarded: unknown[][] = [];
  const commands: unknown[][] = [];
  const listeners = new Map<string, Listener>();
  let ready: (() => void) | undefined;
  const window: Record<string, unknown> = {
    addEventListener(type: string, handler: Listener, capture: boolean) {
      if (type === 'keydown') assert.equal(capture, true);
      listeners.set(type, handler);
    },
    dispatchEvent: (event: { type: string, detail: unknown }) => commands.push([event.type, event.detail]),
    ipc: { postMessage: (message: unknown) => messages.push(message) },
  };
  window.top = frame ? { postMessage: (...args: unknown[]) => forwarded.push(args) } : window;
  runInNewContext(script.replace('__ORX_ZOOM_PLATFORM__', mac ? 'macos' : 'windows'), {
    window,
    CustomEvent: class { constructor(type: string, { detail }: { detail: unknown }) { Object.assign(this, { type, detail }); } },
    document: { addEventListener(type: string, handler: () => void, options: { once: boolean }) {
      assert.equal(type, 'DOMContentLoaded');
      assert.equal(options.once, true);
      ready = handler;
    } },
  });
  return { messages, forwarded, listeners, ready, commands };
}

function press(key: string, options: Record<string, unknown> = {}, environment: Environment = {}) {
  const context = harness(environment);
  let prevented = false;
  let stopped = false;
  context.listeners.get('keydown')!({ key, ctrlKey: true, ...options,
    preventDefault() { prevented = true; },
    stopImmediatePropagation() { stopped = true; },
  });
  return { messages: context.messages, forwarded: context.forwarded, prevented, stopped };
}

test('main-frame zoom keys are left to TanStack Hotkeys', () => {
  for (const key of ['=', '+', '-', '0']) {
    assert.deepEqual(press(key), { messages: [], forwarded: [], prevented: false, stopped: false });
  }
});

test('unrelated input and macOS menu accelerators are left alone', () => {
  const ignored = { messages: [], forwarded: [], prevented: false, stopped: false };
  for (const options of [{ ctrlKey: false }, { altKey: true }, { metaKey: true }, { isComposing: true }]) {
    assert.deepEqual(press('=', options), ignored);
  }
  assert.deepEqual(press('0', { shiftKey: true }), ignored);
  assert.deepEqual(press('x'), ignored);
  assert.deepEqual(press('=', {}, { mac: true }), ignored);
  assert.deepEqual(press('=', {}, { mac: true, frame: true }), ignored);
});

test('sandboxed preview shortcuts reach the main frame without using frame IPC', () => {
  const main = harness();
  for (const [key, action] of [['=', 'in'], ['-', 'out'], ['0', 'reset']]) {
    const result = press(key, {}, { frame: true });
    assert.deepEqual(result.messages, []);
    assert.deepEqual(result.forwarded, [[`page-zoom:${action}`, '*']]);
    main.listeners.get('message')!({ data: result.forwarded[0][0] });
  }
  assert.deepEqual(main.messages, ['page-zoom:in', 'page-zoom:out', 'page-zoom:reset']);
  for (const data of ['page-zoom:sync', 'titlebar:close', null, { action: 'page-zoom:in' }]) {
    main.listeners.get('message')!({ data });
  }
  assert.equal(main.messages.length, 3);
  assert.equal(harness({ frame: true }).ready, undefined);
});

test('a reloaded document requests the current host zoom instead of replaying a startup value', () => {
  const { ready, messages } = harness();
  assert.deepEqual(messages, []);
  ready!();
  assert.deepEqual(messages, ['page-zoom:sync']);
});

test('Close Tab reaches the page registry from a sandboxed preview', () => {
  const main = harness();
  const close = press('w', {}, { frame: true });
  assert.deepEqual(close.forwarded, [['orx:command:tab.close', '*']]);
  assert.equal(close.prevented, true);
  assert.equal(close.stopped, true);
  main.listeners.get('message')!({ data: close.forwarded[0][0] });
  assert.deepEqual(main.commands, [['orx:command', 'tab.close']]);
  assert.deepEqual(main.messages, []);
  assert.equal(press('w', { shiftKey: true }, { frame: true }).prevented, false);
  assert.equal(press('w', {}, { frame: true, mac: true }).prevented, false);
});
