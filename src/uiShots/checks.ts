// Automatic layout checks of one rendered UI state (docs/DEVELOPMENT.md "UI shots"). They run in
// the page, on the real DOM and its layout, and need no human: a defect is a row with the check
// name, a short description of the element and what is wrong.

export interface Issue {
  check: 'viewport-overflow' | 'container-overflow' | 'text-clipped' | 'overlap' | 'tiny-target' | 'untranslated';
  /** Where: tag, role/aria-label/test id and a short text, stable between runs. */
  where: string;
  detail: string;
}

const ENGLISH_WORDS =
  /\b(the|and|of|to|with|for|is|are|your|from|this|that|not|you|can|will|has|have|was|were|be|or|in|on)\b/g;

/** The smallest click target (CSS px) of a button, link or field a person has to hit (WCAG 2.2 AA
 * 2.5.8, with its spacing exception). */
export const MIN_TARGET = 24;

/** Distance from point (x, y) to the rectangle `r` (0 inside it). */
function distanceTo(r: DOMRect, x: number, y: number): number {
  const dx = Math.max(r.left - x, 0, x - r.right);
  const dy = Math.max(r.top - y, 0, y - r.bottom);
  return Math.hypot(dx, dy);
}

const INTERACTIVE =
  'button, a[href], input:not([type=hidden]), select, textarea, [role=button], [role=tab], [role=menuitem], [role=checkbox], [role=switch], [role=slider]';

function visible(el: Element): boolean {
  const style = getComputedStyle(el);
  if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) === 0) return false;
  const r = el.getBoundingClientRect();
  if (r.width === 0 || r.height === 0) return false;
  // Visually hidden text for screen readers (sr-only live regions, 1×1 px clipped boxes).
  if (r.width <= 1 && r.height <= 1) return false;
  if (style.clip === 'rect(0px, 0px, 0px, 0px)' || style.clipPath === 'inset(50%)') return false;
  // Inside a collapsed (clipped to nothing) or aria-hidden ancestor.
  for (let p: Element | null = el; p; p = p.parentElement) {
    if (p.getAttribute('aria-hidden') === 'true' && !p.matches('svg')) return false;
    if (p.hasAttribute('inert')) return false;
  }
  // The content of a closed <details> is not shown (its summary is).
  const closed = el.parentElement?.closest('details:not([open])');
  if (closed && !el.closest('summary')) return false;
  // Wholly outside a container that clips it: scrolled away or in a collapsed section.
  for (const p of clippingAncestors(el)) {
    const c = p.getBoundingClientRect();
    if (r.right <= c.left + 0.5 || r.left >= c.right - 0.5 || r.bottom <= c.top + 0.5 || r.top >= c.bottom - 0.5)
      return false;
  }
  return true;
}

function describe(el: Element): string {
  const label =
    el.getAttribute('aria-label') ||
    el.getAttribute('data-testid') ||
    el.getAttribute('title') ||
    (el.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 40);
  const role = el.getAttribute('role');
  return `${el.tagName.toLowerCase()}${role ? `[${role}]` : ''} "${label}"`;
}

const clips = (style: CSSStyleDeclaration, axis: 'x' | 'y') => {
  const v = axis === 'x' ? style.overflowX : style.overflowY;
  return v === 'hidden' || v === 'clip' || v === 'auto' || v === 'scroll';
};

/** The ancestors that clip `el`: for an absolutely positioned element those from its containing
 * block up (a scroller between it and that block does not clip it), else all; none for a fixed one. */
function clippingAncestors(el: Element): Element[] {
  const position = getComputedStyle(el).position;
  if (position === 'fixed') return [];
  const out: Element[] = [];
  let outside = position !== 'absolute';
  for (let p = el.parentElement; p && p !== document.body && p !== document.documentElement; p = p.parentElement) {
    const style = getComputedStyle(p);
    if (!outside && style.position !== 'static') outside = true;
    if (outside && (clips(style, 'x') || clips(style, 'y'))) out.push(p);
  }
  return out;
}

/** The nearest ancestor that clips or scrolls its content (null: the viewport). */
function clipper(el: Element): Element | null {
  return clippingAncestors(el)[0] ?? null;
}

/** Whether a clipping or scrolling ancestor hides the part of `r` that leaves the window. */
function clippedAway(el: Element, r: DOMRect): boolean {
  return clippingAncestors(el).some((p) => {
    const c = p.getBoundingClientRect();
    return r.right > c.right + 1 || r.bottom > c.bottom + 1 || r.left < c.left - 1 || r.top < c.top - 1;
  });
}

/** The part of `el` that its clipping and scrolling ancestors leave in sight. */
function shownRect(el: Element) {
  const r = el.getBoundingClientRect();
  const shown = { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
  for (const p of clippingAncestors(el)) {
    const c = p.getBoundingClientRect();
    const style = getComputedStyle(p);
    if (clips(style, 'x')) {
      shown.left = Math.max(shown.left, c.left);
      shown.right = Math.min(shown.right, c.right);
    }
    if (clips(style, 'y')) {
      shown.top = Math.max(shown.top, c.top);
      shown.bottom = Math.min(shown.bottom, c.bottom);
    }
  }
  return shown;
}

/** Whether another element (not its ancestor or descendant) covers the middle of `el`: a modal's
 * scrim over the page, a menu over the grid. What is behind a layer is not checked. */
function obscured(el: Element): boolean {
  const r = el.getBoundingClientRect();
  const x = Math.min(Math.max(r.left + r.width / 2, 0), innerWidth - 1);
  const y = Math.min(Math.max(r.top + r.height / 2, 0), innerHeight - 1);
  const top = document.elementFromPoint(x, y);
  return Boolean(top && !el.contains(top) && !top.contains(el) && getComputedStyle(top).pointerEvents !== 'none');
}

/** The layer an element belongs to: its nearest fixed or sticky positioned or dialog/menu ancestor
 * (a sticky footer covers the content that scrolls under it by design). */
function layerOf(el: Element): Element | null {
  for (let p: Element | null = el; p && p !== document.body; p = p.parentElement) {
    const placed: string = getComputedStyle(p).position;
    if (
      placed === 'fixed' ||
      placed === 'sticky' ||
      p.matches('[role=dialog],[role=menu],[role=listbox],[role=tooltip],[role=alertdialog],dialog')
    )
      return p;
  }
  return null;
}

export function runChecks(
  lang: string,
  strings: { en: Set<string>; known: Set<string> },
  fixtures: string[] = []
): Issue[] {
  const issues: Issue[] = [];
  const add = (check: Issue['check'], el: Element, detail: string) =>
    issues.push({ check, where: describe(el), detail });
  const vw = document.documentElement.clientWidth;
  const vh = document.documentElement.clientHeight;
  const root = document.body;
  const all = [...root.querySelectorAll('*')].filter((el) => visible(el) && !obscured(el));

  if (document.documentElement.scrollWidth > vw + 1)
    add(
      'viewport-overflow',
      document.documentElement,
      `page scrolls horizontally (${document.documentElement.scrollWidth} > ${vw})`
    );

  for (const el of all) {
    if (el.closest('svg') && el.tagName.toLowerCase() !== 'svg') continue;
    const r = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    const isText = [...el.childNodes].some((n) => n.nodeType === 3 && (n.textContent ?? '').trim());

    // Out of the window.
    if (el.matches(INTERACTIVE) || isText) {
      if (r.right > vw + 1 || r.bottom > vh + 1 || r.left < -1 || r.top < -1) {
        // Scrolled-away or clipped content of a scroll container is not an overflow of the window.
        if (!clippedAway(el, r) && !el.closest('[data-ui-shots-allow-offscreen]'))
          add(
            'viewport-overflow',
            el,
            `box ${Math.round(r.left)},${Math.round(r.top)}–${Math.round(r.right)},${Math.round(r.bottom)} leaves the ${vw}×${vh} window`
          );
      }
    }

    // Out of its container (not scrollable there).
    if (isText || el.matches(INTERACTIVE)) {
      const parent = el.parentElement;
      if (parent && parent !== document.body) {
        const pStyle = getComputedStyle(parent);
        const pr = parent.getBoundingClientRect();
        const hides = clips(pStyle, 'x') && pStyle.overflowX !== 'auto' && pStyle.overflowX !== 'scroll';
        if (
          !hides &&
          style.position !== 'absolute' &&
          style.position !== 'fixed' &&
          pr.width > 0 &&
          r.right > pr.right + 2 &&
          pStyle.display !== 'contents' &&
          !clipper(el)
        )
          add(
            'container-overflow',
            el,
            `sticks out ${Math.round(r.right - pr.right)} px to the right of ${describe(parent)}`
          );
      }
    }

    // Text cut off without an ellipsis.
    if (isText) {
      const ellipsis = style.textOverflow === 'ellipsis';
      const lineClamp =
        style.getPropertyValue('-webkit-line-clamp') && style.getPropertyValue('-webkit-line-clamp') !== 'none';
      const hidesX = style.overflowX === 'hidden' || style.overflowX === 'clip';
      const hidesY = style.overflowY === 'hidden' || style.overflowY === 'clip';
      if (hidesX && !ellipsis && el.scrollWidth > el.clientWidth + 1)
        add(
          'text-clipped',
          el,
          `text is ${el.scrollWidth} px wide in ${el.clientWidth} px, cut off without an ellipsis`
        );
      if (hidesY && !lineClamp && el.scrollHeight > el.clientHeight + 1)
        add('text-clipped', el, `text is ${el.scrollHeight} px high in ${el.clientHeight} px, cut off`);
      if (
        ellipsis &&
        el.scrollWidth > el.clientWidth + 1 &&
        !el.getAttribute('title') &&
        !el.closest('[title]') &&
        !el.getAttribute('aria-label')
      )
        add(
          'text-clipped',
          el,
          `ellipsized (${el.scrollWidth} px in ${el.clientWidth} px) and carries no title to read the rest`
        );
    }
  }

  // Overlap of interactive elements and small targets.
  const targets = all.filter(
    (el) =>
      el.matches(INTERACTIVE) &&
      !el.hasAttribute('disabled') &&
      !(
        el instanceof HTMLInputElement &&
        (el.type === 'range' || el.type === 'checkbox' || el.type === 'radio') &&
        el.className.includes('sr-only')
      ) &&
      getComputedStyle(el).pointerEvents !== 'none'
  );
  // WCAG 2.2 2.5.8: a target passes when it is MIN_TARGET × MIN_TARGET, or, spacing exception, when
  // a circle of MIN_TARGET diameter centred on its box meets no other target of its layer and no such
  // circle of another undersized target. (A hit area widened by an overlay needs no test of its own:
  // a free MIN_TARGET square around the centre already keeps that circle clear.)
  const hitOf = (el: Element) =>
    el instanceof HTMLInputElement && (el.type === 'checkbox' || el.type === 'radio')
      ? (el.closest('label') ?? el)
      : el;
  // A link inside a sentence is as high as its line (WCAG's inline exception).
  const measured = targets
    .filter((el) => !(el.tagName === 'A' && getComputedStyle(el).display === 'inline'))
    .map((el) => {
      const hit = hitOf(el);
      const r = hit.getBoundingClientRect();
      const small = r.width < MIN_TARGET || r.height < MIN_TARGET;
      return { el, hit, r, small, layer: layerOf(el), cx: r.left + r.width / 2, cy: r.top + r.height / 2 };
    });
  const radius = MIN_TARGET / 2;
  for (const t of measured) {
    if (!t.small || t.el.closest('[data-ui-shots-allow-small]')) continue;
    // A checkbox and its own label, or a control inside another, are one target; a popover or
    // toast is not crowded by the controls of the layer under it.
    const crowding = measured.find(
      (o) =>
        o !== t &&
        o.layer === t.layer &&
        !o.hit.contains(t.hit) &&
        !t.hit.contains(o.hit) &&
        (distanceTo(o.r, t.cx, t.cy) < radius - 0.5 ||
          (o.small && Math.hypot(o.cx - t.cx, o.cy - t.cy) < MIN_TARGET - 0.5))
    );
    if (crowding)
      add(
        'tiny-target',
        t.el,
        `${Math.round(t.r.width)}×${Math.round(t.r.height)} px, smaller than ${MIN_TARGET}, and its ${MIN_TARGET} px circle meets ${describe(crowding.el)}`
      );
  }
  // Overlap is looked for among everything that is shown, also what another control covers.
  const shown = [...root.querySelectorAll(INTERACTIVE)].filter(
    (el) => visible(el) && !el.hasAttribute('disabled') && getComputedStyle(el).pointerEvents !== 'none'
  );
  for (let i = 0; i < shown.length; i++) {
    for (let j = i + 1; j < shown.length; j++) {
      const a = shown[i];
      const b = shown[j];
      if (a.contains(b) || b.contains(a) || layerOf(a) !== layerOf(b)) continue;
      // Controls of one visual group that deliberately share an edge (a native label wraps both).
      // A field half scrolled away does not overlap what stands below its scroller.
      const ra = shownRect(a);
      const rb = shownRect(b);
      const w = Math.min(ra.right, rb.right) - Math.max(ra.left, rb.left);
      const h = Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top);
      if (w > 3 && h > 3) {
        // Only when both are really hit at the shared spot.
        const cx = Math.max(ra.left, rb.left) + w / 2;
        const cy = Math.max(ra.top, rb.top) + h / 2;
        const top = document.elementFromPoint(cx, cy);
        if (top && (a.contains(top) || b.contains(top)))
          add('overlap', a, `overlaps ${describe(b)} by ${Math.round(w)}×${Math.round(h)} px`);
      }
    }
  }

  // German shown in English: a visible text equal to an English interface string that is not
  // a loan word the German file keeps (strings.known), or English words with no key at all.
  if (lang !== 'en') {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const text = (n.textContent ?? '').trim().replace(/\s+/g, ' ');
      const el = n.parentElement;
      if (!el || text.length < 4 || !visible(el) || fixtures.some((f) => text.includes(f))) continue;
      if (strings.en.has(text) && !strings.known.has(text))
        issues.push({
          check: 'untranslated',
          where: describe(el),
          detail: `"${text}" is the English text of a string the German file translates`
        });
      else if (!strings.known.has(text) && (text.toLowerCase().match(ENGLISH_WORDS) ?? []).length >= 2)
        issues.push({
          check: 'untranslated',
          where: describe(el),
          detail: `"${text.slice(0, 80)}" looks like English with no translation key`
        });
    }
  }
  return issues;
}

/** Whether `el` shows a visible focus indication (outline, ring or border change). */
export function focusIndicated(el: Element): boolean {
  const s = getComputedStyle(el);
  const outline = s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) > 0;
  const shadow = s.boxShadow && s.boxShadow !== 'none';
  if (outline || shadow) return true;
  // A field of free text and tokens rings the whole field (`:focus-within` outline), not its inner
  // input. Only a near ancestor's outline that goes away when the control loses the focus counts: a
  // dialog's drop shadow or a permanent decorative outline is not a focus ring.
  const rings = (node: Element) => {
    const ps = getComputedStyle(node);
    return ps.outlineStyle !== 'none' && parseFloat(ps.outlineWidth) > 0;
  };
  let p = el.parentElement;
  for (let depth = 0; p && depth < 3; depth++, p = p.parentElement) {
    if (!p.matches(':focus-within') || !rings(p) || !(el instanceof HTMLElement)) continue;
    el.blur();
    const permanent = rings(p);
    el.focus({ preventScroll: true });
    if (!permanent) return true;
  }
  return false;
}
