import React from 'react';
import { createRoot } from 'react-dom/client';
import App from '../App';
import ErrorBoundary from '../components/ui/ErrorBoundary';
import { registerAppWrites } from '../utils/appWrites';
import { handlers, unmocked, calls } from './mockIpc';
import { installDefaultHandlers } from './defaultHandlers';
import { SELFTEST, STATES } from './states';
import { runChecks, focusIndicated } from './checks';
import { wait, waitFor } from './ctx';
import enLocale from '../i18n/locales/en.json';
import deLocale from '../i18n/locales/de.json';
import '../styles.css';

const params = new URLSearchParams(location.search);
const lang = params.get('lang') ?? 'en';
const state =
  params.get('state') === 'selftest' ? SELFTEST : (STATES.find((s) => s.id === params.get('state')) ?? STATES[0]);

type Tree = { [key: string]: string | Tree };
const leaves = (tree: Tree, out: Map<string, string> = new Map(), prefix = ''): Map<string, string> => {
  for (const [k, v] of Object.entries(tree)) {
    if (typeof v === 'string') out.set(prefix + k, v);
    else leaves(v, out, `${prefix}${k}.`);
  }
  return out;
};
const en = leaves(enLocale as Tree);
const de = leaves(deLocale as Tree);
const strings = {
  // English texts the German file translates (so seeing one is a missing translation) ...
  en: new Set([...en].filter(([k, v]) => de.get(k) !== v && v.length >= 4 && !v.includes('{{')).map(([, v]) => v)),
  // ... minus words both languages spell alike.
  known: new Set([...de.values()])
};

installDefaultHandlers(
  { language: lang, ...(state.settings ?? {}) },
  state.library === undefined ? { mode: 'session', photos: 48 } : state.library
);
state.prepare?.();
registerAppWrites();
const api = {
  handlers,
  unmocked,
  calls,
  ready: false,
  error: null as string | null,
  runChecks: () => runChecks(lang, strings, state.fixtures),
  focusIndicated
};
Object.assign(window, { __uiShots: api });
window.addEventListener('error', (e) => (api.error ??= String(e.message)));
createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <ErrorBoundary name="Rawtonic" fullScreen>
      <App />
    </ErrorBoundary>
  </React.StrictMode>
);

void (async () => {
  try {
    await waitFor(
      () => api.calls.some((c) => c.cmd === 'load_settings') && document.querySelector('.studio-app'),
      'the app'
    );
    await wait(700);
    await state.setup();
    await wait(400);
  } catch (e) {
    api.error = String(e);
  }
  api.ready = true;
})();
