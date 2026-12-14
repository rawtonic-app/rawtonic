import { useState, useEffect, useLayoutEffect, useRef } from 'react';
import { createPortal } from 'react-dom';
import { AnimatePresence, motion } from 'framer-motion';
import Text from './Text';
import { TextColors, TextVariants, TextWeights } from '../../types/typography';

const TOOLTIP_DELAY = 500;
const OFFSET = 8;
const TOOLTIP_VIEWPORT_MARGIN = 12;

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(value, max));

interface TooltipData {
  content: string;
  centerX: number;
  targetTop: number;
  targetBottom: number;
}

export default function GlobalTooltip() {
  const [tooltip, setTooltip] = useState<TooltipData | null>(null);
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const targetRef = useRef<HTMLElement | null>(null);
  const rafRef = useRef<number>(0);
  const tooltipRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const clearTimer = () => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };

    const stopWatch = () => {
      if (rafRef.current) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = 0;
      }
    };

    const hide = () => {
      clearTimer();
      stopWatch();
      targetRef.current = null;
      setTooltip(null);
    };

    const computePosition = (el: HTMLElement): TooltipData | null => {
      const content = el.getAttribute('data-tooltip');
      if (!content) return null;

      const rect = el.getBoundingClientRect();
      return {
        content,
        centerX: rect.left + rect.width / 2,
        targetTop: rect.top,
        targetBottom: rect.bottom
      };
    };

    const watchTarget = () => {
      const tick = () => {
        const el = targetRef.current;
        if (!el || !document.contains(el) || !el.getAttribute('data-tooltip')) {
          hide();
          return;
        }
        rafRef.current = requestAnimationFrame(tick);
      };
      rafRef.current = requestAnimationFrame(tick);
    };

    const handleMouseOver = (e: MouseEvent) => {
      const el = (e.target as HTMLElement).closest?.('[data-tooltip]');
      if (!el || !(el instanceof HTMLElement)) return;
      if (el === targetRef.current) return;

      hide();

      if (!el.getAttribute('data-tooltip')) return;

      targetRef.current = el;

      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        const current = targetRef.current;
        if (!current || !document.contains(current)) {
          hide();
          return;
        }

        const data = computePosition(current);
        if (!data) {
          hide();
          return;
        }

        setPosition(null);
        setTooltip(data);
        watchTarget();
      }, TOOLTIP_DELAY);
    };

    const handleMouseOut = (e: MouseEvent) => {
      const current = targetRef.current;
      if (!current) return;

      const from = e.target as HTMLElement;
      const to = e.relatedTarget as HTMLElement | null;

      const leaving = from === current || current.contains(from);
      const staying = to !== null && current.contains(to);

      if (leaving && !staying) {
        hide();
      }
    };

    const dismiss = () => hide();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') hide();
    };

    document.addEventListener('mouseover', handleMouseOver);
    document.addEventListener('mouseout', handleMouseOut);
    document.addEventListener('mousedown', dismiss);
    document.addEventListener('scroll', dismiss, true);
    document.addEventListener('keydown', onKey);
    window.addEventListener('resize', dismiss);

    return () => {
      document.removeEventListener('mouseover', handleMouseOver);
      document.removeEventListener('mouseout', handleMouseOut);
      document.removeEventListener('mousedown', dismiss);
      document.removeEventListener('scroll', dismiss, true);
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', dismiss);
      clearTimer();
      stopWatch();
    };
  }, []);

  useLayoutEffect(() => {
    const el = tooltipRef.current;
    if (!tooltip || !el) return;

    const width = el.offsetWidth;
    const height = el.offsetHeight;
    const margin = TOOLTIP_VIEWPORT_MARGIN;
    const below = tooltip.targetBottom + OFFSET;
    const above = tooltip.targetTop - OFFSET - height;
    const bottomLimit = window.innerHeight - margin - height;
    setPosition({
      left: clamp(tooltip.centerX - width / 2, margin, window.innerWidth - margin - width),
      top: clamp(below <= bottomLimit ? below : above, margin, bottomLimit)
    });
  }, [tooltip]);

  return createPortal(
    <AnimatePresence mode="wait">
      {tooltip && (
        <motion.div
          ref={tooltipRef}
          key={tooltip.content}
          initial={{ opacity: 0, scale: 0.9 }}
          animate={{ opacity: 1, scale: 1 }}
          exit={{ opacity: 0, scale: 0.9 }}
          transition={{ duration: 0.15, ease: 'easeOut' }}
          style={position ?? { visibility: 'hidden' }}
          className="pointer-events-none fixed z-10000 w-max max-w-[calc(100vw-24px)] rounded-md border border-text-secondary/10 bg-surface/80 px-2.5 py-1.5 wrap-anywhere shadow-xl backdrop-blur-xs"
        >
          <Text variant={TextVariants.small} color={TextColors.primary} weight={TextWeights.medium}>
            {tooltip.content}
          </Text>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body
  );
}
