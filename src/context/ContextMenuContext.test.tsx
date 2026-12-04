import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { ContextMenuProvider, useContextMenu } from './ContextMenuContext';
import { OPTION_HEADER } from '../components/ui/AppProperties';

afterEach(() => {
  cleanup();
  document.querySelectorAll('dialog').forEach((dialog) => dialog.remove());
  vi.unstubAllGlobals();
});

let show: ReturnType<typeof useContextMenu>['showContextMenu'] = () => {};
function Opener() {
  show = useContextMenu().showContextMenu;
  return null;
}

it('renders the menu inside an open modal dialog so it stays on top and usable', () => {
  const dialog = document.createElement('dialog');
  document.body.append(dialog);
  dialog.setAttribute('open', '');
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  act(() => show(10, 10, [{ label: 'Add Radial', onClick: () => {} }]));
  expect(dialog.contains(screen.getByRole('menu'))).toBe(true);
});

it('keeps a long menu inside the window so its first entries stay reachable', () => {
  vi.stubGlobal('innerHeight', 600);
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  const options = Array.from({ length: 30 }, (_, i) => ({ label: `Entry ${i}`, onClick: () => {} }));
  act(() => show(10, 170, options));
  const top = parseFloat((screen.getByRole('menu').parentElement as HTMLElement).style.top);
  expect(top).toBeGreaterThanOrEqual(5);
});

it('renders the menu in the document body without a dialog', () => {
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  act(() => show(10, 10, [{ label: 'Add Radial', onClick: () => {} }]));
  const menu = screen.getByRole('menu');
  expect(menu.closest('dialog')).toBeNull();
  expect(document.body.contains(menu)).toBe(true);
});

it('closes on Escape without passing the key on to the app shortcuts', async () => {
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  act(() => show(10, 10, [{ label: 'Add Radial', onClick: () => {} }]));
  let reachedApp = false;
  const appShortcuts = () => (reachedApp = true);
  window.addEventListener('keydown', appShortcuts);
  act(() => {
    document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true }));
  });
  window.removeEventListener('keydown', appShortcuts);
  expect(reachedApp).toBe(false);
  await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
});

it('opens a submenu on a click as well as on hover', async () => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
  let built = false;
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  act(() =>
    show(10, 10, [
      { label: 'Previews', submenu: [{ label: 'Build Standard Previews', onClick: () => (built = true) }] }
    ])
  );
  expect(screen.queryByText('Build Standard Previews')).toBeNull();
  act(() => screen.getByText('Previews').click());
  act(() => screen.getByText('Build Standard Previews').click());
  expect(built).toBe(true);
  await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
});

it('shows group captions that are not selectable entries', () => {
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  act(() =>
    show(10, 10, [
      { type: OPTION_HEADER, label: 'Draw' },
      { label: 'Brush', onClick: () => {} }
    ])
  );
  const menu = screen.getByRole('menu');
  expect(screen.getAllByRole('menuitem').map((item) => item.textContent)).toEqual(['Brush']);
  expect(menu.querySelector('.rawtonic-menu-group')?.textContent).toBe('Draw');
});

it('walks the rows of a custom list with its own role="menu" (Open With, albums)', async () => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  const List = () => (
    <div role="menu" aria-label="Apps">
      <button role="menuitem">{'First app'}</button>
      <button role="menuitem">{'Second app'}</button>
    </div>
  );
  act(() => show(10, 10, [{ label: 'Open With', submenu: [{ customComponent: List }] }], { focusFirst: true }));
  expect(document.activeElement).toBe(screen.getByRole('menuitem', { name: 'Open With' }));
  act(() => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
  });
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole('menuitem', { name: 'First app' })));
  act(() => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
  });
  expect(document.activeElement).toBe(screen.getByRole('menuitem', { name: 'Second app' }));
  // ← closes the list and goes back to its row.
  act(() => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
  });
  expect(document.activeElement).toBe(screen.getByRole('menuitem', { name: 'Open With' }));
});

it('closes on Escape in a field inside the menu without the key reaching the app', async () => {
  const app = vi.fn();
  window.addEventListener('keydown', app);
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
  const Field = () => <input aria-label="Find keyword" />;
  act(() => show(10, 10, [{ label: 'Keywords', submenu: [{ customComponent: Field }] }], { focusFirst: true }));
  act(() => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
  });
  const field = await screen.findByLabelText('Find keyword');
  field.focus();
  act(() => {
    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
  });
  await waitFor(() => expect(screen.queryByLabelText('Find keyword')).toBeNull());
  expect(app).not.toHaveBeenCalled();
  window.removeEventListener('keydown', app);
});

it('shows text without icons and states as checks: choices as radio items, independent switches as checkboxes', () => {
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  const Icon = () => <svg data-testid="item-icon" />;
  act(() =>
    show(10, 10, [
      { label: 'Plain', icon: Icon as never, onClick: () => {} },
      { label: 'By name', checked: true, onClick: () => {} },
      { label: 'By date', checked: false, onClick: () => {} },
      { label: 'Invert', checked: true, toggle: true, onClick: () => {} }
    ])
  );
  expect(screen.queryByTestId('item-icon')).toBeNull();
  expect(screen.getByRole('menuitemradio', { name: 'By name' }).getAttribute('aria-checked')).toBe('true');
  expect(screen.getByRole('menuitemradio', { name: 'By date' }).getAttribute('aria-checked')).toBe('false');
  expect(screen.getByRole('menuitemcheckbox', { name: 'Invert' }).getAttribute('aria-checked')).toBe('true');
});

it('keeps a row’s own tooltip under the pointer, also while the row is greyed out', () => {
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  act(() =>
    show(10, 10, [
      { label: 'Add to library…', disabled: true, title: 'The library is busy', onClick: () => {} },
      { label: 'Export with Previous', title: 'Repeats JPEG and TIFF16', onClick: () => {} },
      { label: 'Plain', onClick: () => {} }
    ])
  );
  // The label's own (truncation) tooltip must not hide the row's reason.
  const greyed = screen.getByText('Add to library…');
  fireEvent.mouseEnter(greyed);
  expect(greyed.getAttribute('title')).toBe('The library is busy');
  const repeating = screen.getByText('Export with Previous');
  fireEvent.mouseEnter(repeating);
  expect(repeating.getAttribute('title')).toBe('Repeats JPEG and TIFF16');
  // A row without one stays without a tooltip.
  const plain = screen.getByText('Plain');
  fireEvent.mouseEnter(plain);
  expect(plain.getAttribute('title')).toBe('');
});

it('stays open when scrolling inside a tall menu and closes on outside scroll', async () => {
  render(
    <ContextMenuProvider>
      <Opener />
    </ContextMenuProvider>
  );
  act(() => show(10, 10, [{ label: 'Entry 1', onClick: () => {} }]));
  const menu = screen.getByRole('menu');
  act(() => {
    menu.dispatchEvent(new Event('scroll', { bubbles: false }));
  });
  expect(screen.getByRole('menu')).toBeTruthy();
  act(() => {
    document.body.dispatchEvent(new Event('scroll', { bubbles: false }));
  });
  await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
});
