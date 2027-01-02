import { Injectable, signal } from '@angular/core';

export interface ContextMenuItem {
  /**
  Display label. Use `---` as a divider.
  */
  label: string;
  action?: () => void | Promise<void>;
  /**
  Render the item as a destructive variant (red-ish accent).
  */
  destructive?: boolean;
  /**
  Disabled items are visible but not clickable.
  */
  disabled?: boolean;
  /**
  Show a leading checkmark (column toggles and the like).
  */
  checked?: boolean;
  /**
  Submenu items (one level). An item with children ignores `action`;
  hovering or clicking it opens the flyout instead.
  */
  children?: ContextMenuItem[];
}

export interface ContextMenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

@Injectable({ providedIn: 'root' })
export class ContextMenuService {
  /**
  Currently-open menu, or null when nothing is shown.
  */
  readonly open = signal<ContextMenuState | null>(null);

  /**
  What had focus when the menu opened, so Escape/selection can hand it
  back. Captured in `show()`, before the menu is inserted and takes
  focus itself.
  */
  private restoreFocusTo: HTMLElement | null = null;

  /**
  Show the menu at the event's screen position. The caller passes the
  action items; the service handles geometry, dismissal, and ESC.
  
  Propagation must stop here: the same contextmenu event would
  otherwise bubble on to ContextMenuComponent's document-level
  dismiss handler and close the menu in the very dispatch that
  opened it. It also keeps an ancestor's area menu from replacing a
  row's menu.
  */
  show(event: MouseEvent, items: ContextMenuItem[]): void {
    event.preventDefault();
    event.stopPropagation();
    // Keep the menu on screen. The app shell is overflow-hidden, so an
    // off-viewport menu is simply unreachable. Estimated dimensions
    // (min-width 200px, ~30px per row) err slightly large, which only
    // pulls the menu a few px further from the edge.
    const width = 220;
    const height = items.length * 30 + 10;
    const x = Math.max(0, Math.min(event.clientX, window.innerWidth - width));
    const y = Math.max(0, Math.min(event.clientY, window.innerHeight - height));
    const active = document.activeElement;
    this.restoreFocusTo = active instanceof HTMLElement && active !== document.body ? active : null;
    this.open.set({ x, y, items });
  }

  hide(): void {
    this.open.set(null);
    const target = this.restoreFocusTo;
    this.restoreFocusTo = null;
    if (target === null) return;
    // Deferred: the menu subtree is removed after this call, and tearing
    // down the focused node would otherwise drop focus to <body>.
    // Conditional: `run()` hides the menu and then the item action may
    // open a modal, which moves focus into itself — restoring here would
    // yank focus back out from behind it.
    queueMicrotask(() => {
      if (
        document.activeElement !== document.body ||
        !target.isConnected ||
        target.closest('[inert]') !== null
      )
        return;
      target.focus();
    });
  }

  async run(item: ContextMenuItem): Promise<void> {
    this.hide();
    if (item.disabled) return;
    if (item.action) await item.action();
  }
}
