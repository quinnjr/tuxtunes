import { describe, expect, it, vi } from 'vitest';
import { ContextMenuService } from './context-menu.service';

function fakeMouseEvent(x: number, y: number): MouseEvent {
  return {
    clientX: x,
    clientY: y,
    preventDefault: vi.fn(),
    stopPropagation: vi.fn(),
  } as unknown as MouseEvent;
}

describe('ContextMenuService', () => {
  it('starts with no open menu', () => {
    const svc = new ContextMenuService();
    expect(svc.open()).toBeNull();
  });

  it('show() captures position and items, and calls preventDefault', () => {
    const svc = new ContextMenuService();
    const evt = fakeMouseEvent(120, 80);
    svc.show(evt, [{ label: 'Play' }]);
    expect(evt.preventDefault).toHaveBeenCalled();
    const state = svc.open();
    expect(state).not.toBeNull();
    expect(state?.x).toBe(120);
    expect(state?.y).toBe(80);
    expect(state?.items).toEqual([{ label: 'Play' }]);
  });

  it('show() stops propagation so the opening event cannot reach the document-level dismiss handler', () => {
    const svc = new ContextMenuService();
    const evt = fakeMouseEvent(0, 0);
    svc.show(evt, [{ label: 'Play' }]);
    expect(evt.stopPropagation).toHaveBeenCalled();
  });

  it('show() clamps the position so the menu stays inside the viewport', () => {
    // jsdom default viewport: 1024x768.
    const svc = new ContextMenuService();
    const many = Array.from({ length: 20 }, (_, i) => ({ label: `Item ${i}` }));
    svc.show(fakeMouseEvent(1010, 760), many);
    const state = svc.open()!;
    expect(state.x).toBeLessThanOrEqual(1024 - 200);
    expect(state.y).toBeLessThanOrEqual(768 - 20 * 30);
    expect(state.x).toBeGreaterThanOrEqual(0);
    expect(state.y).toBeGreaterThanOrEqual(0);
  });

  it('hide() returns to null', () => {
    const svc = new ContextMenuService();
    svc.show(fakeMouseEvent(0, 0), [{ label: 'X' }]);
    svc.hide();
    expect(svc.open()).toBeNull();
  });

  it('run() hides the menu and invokes the item action', async () => {
    const svc = new ContextMenuService();
    svc.show(fakeMouseEvent(0, 0), [{ label: 'X' }]);
    const action = vi.fn();
    await svc.run({ label: 'Do', action });
    expect(action).toHaveBeenCalledTimes(1);
    expect(svc.open()).toBeNull();
  });

  it('run() awaits async actions', async () => {
    const svc = new ContextMenuService();
    let isResolved = false;
    await svc.run({
      label: 'Async',
      action: async () => {
        await new Promise((r) => setTimeout(r, 1));
        isResolved = true;
      },
    });
    expect(isResolved).toBe(true);
  });

  it('run() skips the action when disabled', async () => {
    const svc = new ContextMenuService();
    const action = vi.fn();
    await svc.run({ label: 'Nope', action, disabled: true });
    expect(action).not.toHaveBeenCalled();
  });

  it('run() is a no-op when the item has no action', async () => {
    const svc = new ContextMenuService();
    await svc.run({ label: 'Nothing' });
    // No throw, no state change. open() is null since we never opened.
    expect(svc.open()).toBeNull();
  });
});
