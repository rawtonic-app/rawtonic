import { swallowDragClick } from '../../utils/swallowClick';
import {
  Children,
  createContext,
  isValidElement,
  memo,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactElement,
  type ReactNode
} from 'react';
import { ArrowDown, ArrowUp, ChevronsDownUp, ChevronsUpDown, RotateCcw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { useEditorStore } from '../../store/useEditorStore';
import { useContextMenu } from '../../context/ContextMenuContext';
import { OPTION_SEPARATOR, type Option, type ToolLayout } from '../ui/AppProperties';
import { moveInOrder, orderDropTarget, ToolOrderButtons } from './ToolOrderButtons';
import { createDragGhost } from './dragGhost';

/** The tool column a tool group belongs to ("library", "develop:color", …);
 * open state and order are remembered per column. */
const ToolColumnContext = createContext<{
  scope: string;
  arranging?: boolean;
  develop?: boolean;
  /** `extra`: the tool's own entries after its reset (its develop defaults). */
  menu?(e: React.MouseEvent | React.KeyboardEvent, resetThis?: () => void, extra?: Option[]): void;
  /** One tool open at a time in this column. */
  solo?: boolean;
  /** Opens `title` and closes the column's other tools. */
  openOnly?(title: string): void;
}>({ scope: 'tools' });

/** The tool slot (`scope/id`) a press went down in, until it is released. */
let pressedSlot: string | null = null;
const releasePress = () => {
  pressedSlot = null;
};
// Releases end the press wherever they happen, and a new press anywhere
// forgets the last one first: a press outside any tool (the photo, a
// shortcut) freezes nothing. One registration shared by all columns.
const PRESS_EVENTS = ['pointerup', 'pointercancel', 'pointerdown'] as const;
let pressWatchers = 0;
function watchPresses() {
  if (pressWatchers++ === 0) for (const type of PRESS_EVENTS) window.addEventListener(type, releasePress, true);
  return () => {
    if (--pressWatchers === 0) for (const type of PRESS_EVENTS) window.removeEventListener(type, releasePress, true);
  };
}

/** A tool's content. While a slider drag that started in another tool is in
 * progress it keeps its last render: the drag's commits (every 250 ms,
 * utils/sliderDraft.ts) then reach only the dragged tool, which holds the
 * displays linked to the dragged value. It renders again when the drag ends.
 * Components that subscribe to the editor store themselves still render on
 * their own; those in Develop's tools select only the values they show
 * (lens correction, face retouch and the people mask still take the whole
 * recipe). */
const ToolSlotContent = memo(
  function ToolSlotContent({ children }: { children: ReactNode; frozen: boolean }) {
    return <>{children}</>;
  },
  (_, next) => next.frozen
);

/** Pointer travel before a press on a tool header becomes a drag. */
const DRAG_THRESHOLD = 5;

export function saveLayout(update: (layout: ToolLayout) => ToolLayout) {
  const { appSettings, handleSettingsChange } = useSettingsStore.getState();
  if (!appSettings) return;
  void handleSettingsChange({ ...appSettings, toolLayout: update(appSettings.toolLayout ?? {}) });
}

const SectionOrderContext = createContext<Omit<React.ComponentProps<typeof ToolOrderButtons>, 'label'> | null>(null);

export function useToolArrangement() {
  return {
    arranging: useContext(ToolColumnContext).arranging ?? false,
    develop: useContext(ToolColumnContext).develop ?? false,
    section: useContext(SectionOrderContext)
  };
}

export function restoreDevelopOrder() {
  saveLayout((layout) => ({
    ...layout,
    order: Object.fromEntries(Object.entries(layout.order ?? {}).filter(([scope]) => !scope.startsWith('develop:'))),
    sliderOrder: {}
  }));
}

/** Whether a tool is open: the remembered state of this column, else
 * `defaultOpen`. Remembered across Library/Develop switches and restarts. */
export function useToolOpen(title: string, defaultOpen: boolean) {
  const { scope, solo, openOnly } = useContext(ToolColumnContext);
  const key = `${scope}/${title}`;
  const stored = useSettingsStore((s) => {
    const open = s.appSettings?.toolLayout?.open;
    return open?.[key] ?? (!solo && title === 'Dynamic range' ? open?.[`${scope}/Exposure`] : undefined);
  });
  // Without settings (not loaded yet) the choice still holds for this view.
  const [local, setLocal] = useState<boolean | null>(null);
  // With one tool open at a time, a tool never opened or closed starts closed
  // (it may mount later, e.g. after switching photos).
  const open = stored ?? local ?? (solo ? false : defaultOpen);
  const setOpen = (next: boolean) => {
    setLocal(next);
    if (next && solo && openOnly) openOnly(title);
    else
      saveLayout((layout) => {
        const open = { ...layout.open };
        // Save the inherited state once, before the first Exposure toggle changes it.
        const dynamicRange = `${scope}/Dynamic range`;
        if (!solo && title === 'Exposure' && scope.startsWith('develop:') && open[dynamicRange] === undefined)
          open[dynamicRange] = open[key] ?? defaultOpen;
        return { ...layout, open: { ...open, [key]: next } };
      });
  };
  return [open, setOpen] as const;
}

/** Opens one tool of the column and closes the others (Option-click on a
 * tool header); undefined outside a tool column. */
export function useToolOpenOnly() {
  return useContext(ToolColumnContext).openOnly;
}

/** Context menu for a tool header in a column (move, open/close all). */
export function useToolMenu() {
  return useContext(ToolColumnContext).menu;
}

/** `defaults` in the user's `stored` order; tools the stored order does not
 * know keep their default place after their default predecessor. */
export function mergeToolOrder(defaults: string[], stored?: string[]) {
  if (!stored?.length) return defaults;
  const present = new Set(defaults);
  const result = [...new Set(stored)].filter((id) => present.has(id));
  defaults.forEach((id, i) => {
    if (result.includes(id)) return;
    let at = 0;
    for (let j = i - 1; j >= 0; j--) {
      const k = result.indexOf(defaults[j]);
      if (k >= 0) {
        at = k + 1;
        break;
      }
    }
    result.splice(at, 0, id);
  });
  return result;
}

/** `order` with the stored tools that are not shown right now kept after
 * their stored predecessor, so hiding a tool does not forget its place. */
export function keepAbsentTools(order: string[], stored?: string[]) {
  if (!stored?.length) return order;
  const result = [...order];
  stored.forEach((id, i) => {
    if (result.includes(id)) return;
    let at = 0;
    for (let j = i - 1; j >= 0; j--) {
      const k = result.indexOf(stored[j]);
      if (k >= 0) {
        at = k + 1;
        break;
      }
    }
    result.splice(at, 0, id);
  });
  return result;
}

const toolId = (child: ReactElement) => String(child.key).replace(/^\.\$/, '');

/** A column of tool groups (keyed children) the user can reorder by dragging
 * a tool header or from its context menu, as in Capture One's tool tabs.
 * Open state and order are saved in the app settings per `scope`. */
export function ToolColumn({
  scope,
  className,
  children,
  arrangeable = false
}: {
  scope: string;
  className?: string;
  children: ReactNode;
  arrangeable?: boolean;
}) {
  const { t } = useTranslation();
  const develop = arrangeable;
  const arranging = useUIStore((state) => arrangeable && state.arrangingDevelop);
  const items = Children.toArray(children).filter(isValidElement) as ReactElement[];
  const byId = new Map(items.map((child) => [toolId(child), child]));
  const stored = useSettingsStore((s) => s.appSettings?.toolLayout?.order?.[scope]);
  const order = mergeToolOrder([...byId.keys()], stored);
  const ref = useRef<HTMLDivElement>(null);
  const [drag, setDrag] = useState<{ id: string; before: string | null } | null>(null);
  const { showContextMenu } = useContextMenu();
  const sliderDragging = useEditorStore((s) => s.isSliderDragging);
  useEffect(watchPresses, []);
  const frozen = (id: string) => sliderDragging && pressedSlot !== null && pressedSlot !== `${scope}/${id}`;

  const saveOrder = (next: string[] | null) =>
    saveLayout((layout) => {
      const all = { ...layout.order };
      if (next) all[scope] = keepAbsentTools(next, layout.order?.[scope]);
      else delete all[scope];
      return { ...layout, order: all };
    });
  const move = (id: string, to: number) => {
    const next = order.filter((other) => other !== id);
    next.splice(Math.max(0, Math.min(to, next.length)), 0, id);
    saveOrder(next);
  };
  const moveSection = (id: string, index: number) => {
    const next = moveInOrder(order, id, index);
    if (next !== order) saveOrder(next);
  };
  const solo = useSettingsStore((s) => !!s.appSettings?.toolLayout?.solo?.[scope]);
  const columnTitles = () =>
    [...(ref.current?.querySelectorAll<HTMLElement>('[data-tool-title]') ?? [])]
      .filter((el) => el.closest('[data-tool-column]') === ref.current)
      .map((el) => el.dataset.toolTitle!);
  /** Change this column, including remembered tools that might reappear. */
  const withOpenTools = (layout: ToolLayout, open: boolean, only?: string): ToolLayout => {
    const next = { ...layout.open };
    if (!open || only !== undefined) {
      for (const key of Object.keys(next)) {
        if (key.startsWith(`${scope}/`)) next[key] = false;
      }
    }
    for (const title of columnTitles()) next[`${scope}/${title}`] = only === undefined ? open : title === only;
    return { ...layout, open: next };
  };
  const setAllOpen = (open: boolean, only?: string) => saveLayout((layout) => withOpenTools(layout, open, only));
  const setSolo = (on: boolean, title?: string) =>
    saveLayout((layout) => ({
      ...(on && title ? withOpenTools(layout, true, title) : layout),
      solo: { ...layout.solo, [scope]: on }
    }));

  const slotOf = (el: Element | null) => {
    const slot = el?.closest<HTMLElement>('[data-tool-slot]');
    return slot && slot.parentElement === ref.current ? slot : null;
  };
  const menu = (e: React.MouseEvent | React.KeyboardEvent, resetThis?: () => void, extra: Option[] = []) => {
    const id = slotOf(e.currentTarget as Element)?.dataset.toolSlot;
    if (!id || !showContextMenu) return;
    e.preventDefault();
    const at = order.indexOf(id);
    const title = (e.currentTarget as Element).closest<HTMLElement>('[data-tool-title]')?.dataset.toolTitle;
    const rect = e.currentTarget.getBoundingClientRect();
    const keyboard = !('clientX' in e);
    const options: Option[] = [
      ...(resetThis
        ? [
            { label: t('studio.develop.toolGroup.resetGroup'), icon: RotateCcw, onClick: resetThis },
            { type: OPTION_SEPARATOR }
          ]
        : []),
      ...extra,
      ...(!develop
        ? [
            {
              label: t('studio.develop.layout.moveUp'),
              icon: ArrowUp,
              disabled: at <= 0,
              onClick: () => move(id, at - 1)
            },
            {
              label: t('studio.develop.layout.moveDown'),
              icon: ArrowDown,
              disabled: at >= order.length - 1,
              onClick: () => move(id, at + 1)
            },
            { type: OPTION_SEPARATOR }
          ]
        : []),
      {
        label: t('studio.develop.layout.expandAll'),
        icon: ChevronsUpDown,
        onClick: () => setAllOpen(true)
      },
      {
        label: t('studio.develop.layout.collapseAll'),
        icon: ChevronsDownUp,
        onClick: () => setAllOpen(false)
      },
      {
        label: t('studio.develop.layout.oneOpen'),
        checked: solo,
        onClick: () => setSolo(!solo, title)
      },
      ...(!develop
        ? [
            { type: OPTION_SEPARATOR },
            {
              label: t('studio.develop.layout.restoreOrderMenu'),
              icon: RotateCcw,
              disabled: !stored,
              onClick: () => saveOrder(null)
            }
          ]
        : [])
    ];
    showContextMenu(keyboard ? rect.left : e.clientX, keyboard ? rect.bottom : e.clientY, options, {
      focusFirst: keyboard
    });
  };

  // Drop position: before the first slot whose middle is below the pointer.
  const beforeAt = (y: number, dragged: string) => {
    const slots = [...(ref.current?.children ?? [])] as HTMLElement[];
    for (const slot of slots) {
      const id = slot.dataset.toolSlot;
      if (!id || id === dragged) continue;
      const rect = slot.getBoundingClientRect();
      if (y < rect.top + rect.height / 2) return id;
    }
    return null;
  };
  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || e.altKey) return;
    const target = e.target as Element;
    const summary = target.closest('summary');
    if (!summary || target.closest('button, input, select, textarea')) return;
    const slot = slotOf(summary);
    const id = slot?.dataset.toolSlot;
    if (!slot || !id || slot.querySelector('summary') !== summary) return;
    const pointer = e.pointerId;
    const start = { x: e.clientX, y: e.clientY };
    let ghost: ReturnType<typeof createDragGhost> | null = null;
    let before: string | null = null;
    const moveTo = (ev: PointerEvent) => {
      if (ev.pointerId !== pointer) return;
      if (!ghost) {
        if (Math.hypot(ev.clientX - start.x, ev.clientY - start.y) < DRAG_THRESHOLD) return;
        ghost = createDragGhost({ label: summary.querySelector('span')?.textContent ?? id, kind: 'tool' });
      }
      ghost.move(ev.clientX, ev.clientY);
      before = beforeAt(ev.clientY, id);
      setDrag({ id, before });
    };
    const end = (ev: PointerEvent) => {
      if (ev.pointerId !== pointer) return;
      document.removeEventListener('pointermove', moveTo, true);
      document.removeEventListener('pointerup', end, true);
      document.removeEventListener('pointercancel', end, true);
      if (!ghost) return;
      ghost.remove();
      setDrag(null);
      // The press ended a drag, not a click that opens or closes the tool.
      swallowDragClick();
      if (ev.type !== 'pointerup') return;
      const rest = order.filter((other) => other !== id);
      const at = before === null ? rest.length : rest.indexOf(before);
      rest.splice(at, 0, id);
      if (rest.some((other, i) => other !== order[i])) saveOrder(rest);
    };
    document.addEventListener('pointermove', moveTo, true);
    document.addEventListener('pointerup', end, true);
    document.addEventListener('pointercancel', end, true);
  };

  // While dragging, the tools already take their new places, so the column
  // shows the result before the drop (the dragged tool is outlined).
  const shown = drag
    ? (() => {
        const rest = order.filter((id) => id !== drag.id);
        rest.splice(drag.before === null ? rest.length : rest.indexOf(drag.before), 0, drag.id);
        return rest;
      })()
    : order;
  // One context value per column: a new one would re-render every tool,
  // frozen ones included.
  const menuRef = useRef(menu);
  menuRef.current = menu;
  const openOnlyRef = useRef((title: string) => setAllOpen(true, title));
  openOnlyRef.current = (title: string) => setAllOpen(true, title);
  const context = useMemo(
    () => ({
      scope,
      arranging,
      develop,
      menu: (e: React.MouseEvent | React.KeyboardEvent, resetThis?: () => void, extra?: Option[]) =>
        menuRef.current(e, resetThis, extra),
      solo,
      openOnly: (title: string) => openOnlyRef.current(title)
    }),
    [scope, solo, arranging, develop]
  );
  return (
    <ToolColumnContext.Provider value={context}>
      <div
        ref={ref}
        className={`studio-tool-column ${className ?? ''} ${drag ? 'is-sorting' : ''}`}
        data-tool-column={scope}
        onPointerDown={develop ? undefined : onPointerDown}
        onPointerDownCapture={(e) => {
          const id = slotOf(e.target as Element)?.dataset.toolSlot;
          if (id) pressedSlot = `${scope}/${id}`;
        }}
      >
        {shown.map((id, index) => (
          <div
            key={id}
            data-tool-slot={id}
            className={`studio-tool-slot ${drag?.id === id ? 'is-dragged' : ''}`}
            {...(arranging ? orderDropTarget(scope, index, moveSection) : {})}
          >
            <SectionOrderContext.Provider
              value={arranging ? { list: scope, id, index, order, move: moveSection } : null}
            >
              <ToolSlotContent frozen={!arranging && frozen(id)}>{byId.get(id)}</ToolSlotContent>
            </SectionOrderContext.Provider>
          </div>
        ))}
        {!develop && stored && (
          <button
            type="button"
            className="studio-text-button studio-tool-order-reset"
            title={t('studio.develop.layout.restoreOrderTitle')}
            onClick={() => saveOrder(null)}
          >
            <RotateCcw size={11} />
            {t('studio.develop.layout.restoreOrder')}
          </button>
        )}
      </div>
    </ToolColumnContext.Provider>
  );
}
