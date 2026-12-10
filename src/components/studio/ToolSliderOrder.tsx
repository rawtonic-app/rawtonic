import {
  Children,
  cloneElement,
  createContext,
  Fragment,
  isValidElement,
  useContext,
  type ReactElement,
  type ReactNode
} from 'react';
import { useSettingsStore } from '../../store/useSettingsStore';
import AdjustmentControl from './AdjustmentControl';
import { moveInOrder, orderDropTarget, ToolOrderButtons } from './ToolOrderButtons';
import { keepAbsentTools, mergeToolOrder, saveLayout, useToolArrangement } from './toolLayout';

const EXPOSURE_SCOPE = JSON.stringify(['Exposure', null]);
const DYNAMIC_RANGE_SCOPE = JSON.stringify(['Dynamic range', null]);
const DYNAMIC_RANGE_SLIDERS = new Set(['highlights', 'shadows', 'whites', 'blacks']);

/** Stable tool id, shared by the same tool in the photo and layer tabs. */
export const ToolSliderScope = createContext<string | null>(null);

/** A nested component that supplies its own ToolSliderOrder groups. */
export function ToolSliderContent({ children }: { children: ReactNode }) {
  return children;
}

function isSlider(node: ReactNode): node is ReactElement<React.ComponentProps<typeof AdjustmentControl>> {
  return isValidElement(node) && node.type === AdjustmentControl && node.key !== null;
}

function toolRows(children: ReactNode, parent = ''): ReactNode[] {
  const rows: ReactNode[] = [];
  Children.forEach(children, (node, index) => {
    if (node == null) return;
    const path = `${parent}/${index}`;
    if (isValidElement<{ children: ReactNode }>(node) && node.type === Fragment && node.key === null)
      rows.push(...toolRows(node.props.children, path));
    else if (isValidElement(node) && !isSlider(node))
      rows.push(cloneElement(node, { key: node.key === null ? path : `${parent}/${node.key}` }));
    else rows.push(node);
  });
  return rows;
}

function isNestedOrder(node: ReactNode) {
  return isValidElement(node) && (node.type === ToolSliderOrder || node.type === ToolSliderContent);
}

export function hasToolSliderOrder(children: ReactNode) {
  return toolRows(children).some((node) => isSlider(node) || isNestedOrder(node));
}

/** Order keyed controls within one semantic group. Other controls keep their slots. */
export function ToolSliderOrder({
  children,
  group,
  className,
  style
}: {
  children: ReactNode;
  group?: string;
  className?: string;
  style?: React.CSSProperties;
}) {
  const tool = useContext(ToolSliderScope);
  const { arranging } = useToolArrangement();
  const scope = JSON.stringify([tool, group ?? null]);
  const stored = useSettingsStore((s) => {
    const orders = s.appSettings?.toolLayout?.sliderOrder;
    // Merge only the controls in this section. The old Exposure order also
    // supplied Dynamic range until the user first reorders that section.
    return orders?.[scope] ?? (scope === DYNAMIC_RANGE_SCOPE ? orders?.[EXPOSURE_SCOPE] : undefined);
  });
  const display = (content: ReactNode) =>
    className ? (
      <div className={className} style={style}>
        {content}
      </div>
    ) : (
      content
    );
  if (!tool || (!stored && !arranging)) return display(children);

  const nodes = toolRows(children);
  const sliders = new Map(nodes.filter(isSlider).map((node) => [String(node.key), node]));
  const order = mergeToolOrder([...sliders.keys()], stored);
  const move = (id: string, index: number) => {
    const next = moveInOrder(order, id, index);
    if (next === order) return;
    saveLayout((layout) => {
      const orders = { ...layout.sliderOrder };
      const oldExposure = orders[EXPOSURE_SCOPE];
      if (scope === EXPOSURE_SCOPE && oldExposure && orders[DYNAMIC_RANGE_SCOPE] === undefined)
        orders[DYNAMIC_RANGE_SCOPE] = oldExposure.filter((key) => DYNAMIC_RANGE_SLIDERS.has(key));
      orders[scope] = keepAbsentTools(next, orders[scope]);
      return { ...layout, sliderOrder: orders };
    });
  };
  let index = 0;
  return display(
    nodes.map((node) => {
      if (!isSlider(node)) {
        if (!arranging || isNestedOrder(node)) return node;
        return null;
      }
      const at = index++;
      const id = order[at];
      const slider = sliders.get(id)!;
      if (!arranging) return slider;
      const label = slider.props.ariaLabel ?? slider.props.label;
      return (
        <div key={id} className="studio-arrange-row studio-arrange-slider" {...orderDropTarget(scope, at, move)}>
          <span>{label}</span>
          {order.length > 1 && (
            <ToolOrderButtons list={scope} id={id} label={label} index={at} order={order} move={move} />
          )}
        </div>
      );
    })
  );
}
