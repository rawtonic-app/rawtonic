import { memo, type CSSProperties, type ReactNode } from 'react';
import ReactCrop, { type Crop, type PercentCrop } from 'react-image-crop';
import 'react-image-crop/dist/ReactCrop.css';
import { useStore } from 'zustand';
import { useTranslation } from 'react-i18next';
import CompositionOverlays, { type OverlayMode } from './overlays/CompositionOverlays';
import type { CropSelection } from './cropSelection';

interface CropFrameProps {
  cropSelection: CropSelection;
  aspect: number | undefined;
  onChange(crop: Crop, percentCrop: PercentCrop): void;
  onComplete(crop: Crop, percentCrop: PercentCrop): void;
  /** A double click inside the frame: keep the crop and leave the tool. */
  onApply(): void;
  onDragStart(): void;
  onDragEnd(): void;
  shade: number;
  /** The crop box in layout pixels (the uncropped frame at this zoom). */
  boxWidth: number;
  boxHeight: number;
  /** The oriented photograph in pixels, for the size label. */
  photoWidth: number;
  photoHeight: number;
  overlayMode: OverlayMode;
  overlayRotation: number;
  denseGrid: boolean;
  dragging: boolean;
  children: ReactNode;
}

/** The crop tool's frame: the only part of the viewer that renders on each
 * drag step (it subscribes to the crop selection itself; CRP1). */
const CropFrame = memo(function CropFrame({
  cropSelection,
  aspect,
  onChange,
  onComplete,
  onApply,
  onDragStart,
  onDragEnd,
  shade,
  boxWidth,
  boxHeight,
  photoWidth,
  photoHeight,
  overlayMode,
  overlayRotation,
  denseGrid,
  dragging,
  children
}: CropFrameProps) {
  const { t } = useTranslation();
  const crop = useStore(cropSelection, (state) => state.crop);
  return (
    // display: contents keeps the layout; the handler only reacts to the frame.
    <div
      style={{ display: 'contents' }}
      onDoubleClick={(e) => {
        // Cmd/Ctrl-double-click resets the frame (Editor); the resize hit
        // areas reach past the frame, so the point must lie inside it.
        if (e.metaKey || e.ctrlKey) return;
        const selection = (e.target as Element).closest('.ReactCrop__crop-selection');
        if (!selection) return;
        const box = selection.getBoundingClientRect();
        if (e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom) return;
        onApply();
      }}
    >
      <ReactCrop
        ariaLabels={{
          cropArea: t('studio.crop.handles.cropArea'),
          nwDragHandle: t('studio.crop.handles.nwDragHandle'),
          nDragHandle: t('studio.crop.handles.nDragHandle'),
          neDragHandle: t('studio.crop.handles.neDragHandle'),
          eDragHandle: t('studio.crop.handles.eDragHandle'),
          seDragHandle: t('studio.crop.handles.seDragHandle'),
          sDragHandle: t('studio.crop.handles.sDragHandle'),
          swDragHandle: t('studio.crop.handles.swDragHandle'),
          wDragHandle: t('studio.crop.handles.wDragHandle')
        }}
        aspect={aspect}
        crop={crop ?? undefined}
        onChange={onChange}
        onComplete={onComplete}
        onDragStart={onDragStart}
        onDragEnd={onDragEnd}
        style={{ '--crop-shade': shade } as CSSProperties}
        ruleOfThirds={false}
        renderSelectionAddon={() => {
          if (!crop || !boxWidth || !boxHeight) return null;
          const percent = crop.unit === '%';
          const width = percent ? boxWidth * (crop.width / 100) : crop.width;
          const height = percent ? boxHeight * (crop.height / 100) : crop.height;
          if (width <= 0 || height <= 0) return null;
          const sizeLabel = percent
            ? `${Math.round((crop.width / 100) * photoWidth)} × ${Math.round((crop.height / 100) * photoHeight)}`
            : `${Math.round(crop.width)} × ${Math.round(crop.height)}`;
          return (
            <>
              <CompositionOverlays
                width={width}
                height={height}
                mode={overlayMode}
                rotation={overlayRotation}
                denseVisible={denseGrid}
              />
              {dragging && <div className="crop-size-label">{sizeLabel} px</div>}
            </>
          );
        }}
      >
        {children}
      </ReactCrop>
    </div>
  );
});

export default CropFrame;
