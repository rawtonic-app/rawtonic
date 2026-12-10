import { ArrowDown, ArrowUp, GripVertical } from 'lucide-react';
import type { DragEvent } from 'react';
import { useTranslation } from 'react-i18next';

interface ToolOrderButtonsProps {
  list: string;
  id: string;
  label: string;
  index: number;
  order: string[];
  move(id: string, index: number): void;
}

const dragType = 'application/x-rawtonic-tool-order-';

function orderType(list: string) {
  return dragType + encodeURIComponent(list).toLowerCase();
}

export function ToolOrderButtons({ list, id, label, index, order, move }: ToolOrderButtonsProps) {
  const { t } = useTranslation();
  return (
    <div className="studio-arrange-buttons">
      <span
        className="studio-arrange-handle"
        aria-hidden
        draggable
        onDragStart={(event) => {
          event.dataTransfer.effectAllowed = 'move';
          event.dataTransfer.setData(orderType(list), id);
        }}
      >
        <GripVertical size={14} />
      </span>
      <button
        type="button"
        aria-label={`${t('studio.develop.layout.moveUp')}: ${label}`}
        aria-disabled={index === 0}
        onClick={() => {
          if (index > 0) move(id, index - 1);
        }}
      >
        <ArrowUp size={14} />
      </button>
      <button
        type="button"
        aria-label={`${t('studio.develop.layout.moveDown')}: ${label}`}
        aria-disabled={index === order.length - 1}
        onClick={() => {
          if (index < order.length - 1) move(id, index + 1);
        }}
      >
        <ArrowDown size={14} />
      </button>
    </div>
  );
}

export function orderDropTarget(list: string, index: number, move: ToolOrderButtonsProps['move']) {
  const type = orderType(list);
  return {
    onDragOver(event: DragEvent) {
      if (!event.dataTransfer.types.includes(type)) return;
      event.preventDefault();
      event.stopPropagation();
      event.dataTransfer.dropEffect = 'move';
    },
    onDrop(event: DragEvent) {
      const id = event.dataTransfer.getData(type);
      if (!id) return;
      event.preventDefault();
      event.stopPropagation();
      move(id, index);
    }
  };
}

export function moveInOrder(order: string[], id: string, index: number) {
  const from = order.indexOf(id);
  if (from < 0 || from === index) return order;
  const next = [...order];
  next.splice(from, 1);
  next.splice(index, 0, id);
  return next;
}
