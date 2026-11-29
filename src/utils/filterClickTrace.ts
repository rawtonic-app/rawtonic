import { performanceDiagnosticsEnabled, reportPerformance } from '../hooks/usePerformanceDiagnostics';
import { startRenderCensus, takeRenderCensus } from './renderCensus';

/**
 * Profiling builds: one click in the Library's metadata browser traced to
 * the settled grid (task METW1). Each step is the time since the click (the
 * event's own time stamp), the last time the step happened within the
 * window; the record is written once, `WINDOW_MS` after the click, with the
 * renders per component of those commits. In normal builds every function
 * returns at once.
 */
const WINDOW_MS = 1500;

interface Trace {
  started: number;
  field: string;
  steps: Record<string, number>;
  values: Record<string, number>;
}

let trace: Trace | null = null;

/** A value of `field` was clicked (`eventTime`: the click's time stamp). */
export function noteFilterClick(field: string, eventTime?: number) {
  if (!performanceDiagnosticsEnabled) return;
  const now = performance.now();
  const started = eventTime && eventTime > 0 && eventTime <= now && now - eventTime < 1000 ? eventTime : now;
  const mine: Trace = { started, field, steps: { handler: now - started }, values: {} };
  trace = mine;
  startRenderCensus();
  window.setTimeout(() => {
    if (trace !== mine) return;
    trace = null;
    const renders = takeRenderCensus();
    const round = (n: number) => Math.round(n * 10) / 10;
    reportPerformance('library_filter_click', {
      field: mine.field,
      ...Object.fromEntries(Object.entries(mine.steps).map(([k, v]) => [`${k}_ms`, round(v)])),
      ...mine.values,
      renders: JSON.stringify(renders)
    });
  }, WINDOW_MS);
}

/** `step` happened now (within a traced click). */
export function noteFilterStep(step: string, values?: Record<string, number>) {
  if (!performanceDiagnosticsEnabled || !trace) return;
  trace.steps[step] = performance.now() - trace.started;
  if (values) Object.assign(trace.values, values);
}

/** Counts `name` once more (within a traced click). */
export function noteFilterCount(name: string) {
  if (!performanceDiagnosticsEnabled || !trace) return;
  trace.values[name] = (trace.values[name] ?? 0) + 1;
}

/** `step` after the browser painted the frame of this commit (an animation
 * frame, then a task after it). */
export function noteFilterPaint(step: string) {
  if (!performanceDiagnosticsEnabled || !trace) return;
  const mine = trace;
  requestAnimationFrame(() =>
    window.setTimeout(() => {
      if (trace === mine) mine.steps[step] = performance.now() - mine.started;
    }, 0)
  );
}

/** Whether a click is being traced (to skip work measuring it). */
export const tracingFilterClick = () => performanceDiagnosticsEnabled && trace !== null;
