import i18n from 'i18next';
import { errorMessage } from '../shared/ipc/errors';

// The catalog classifies the underlying error before it becomes a message.
const FULL = /The drive with this library is full: ([^\n]+)\n/;

export function libraryFullNotice(error: unknown) {
  const message = errorMessage(error);
  const full = FULL.exec(message);
  if (!full) return undefined;
  return {
    title: i18n.t('session.driveFull', { path: full[1] }),
    detail: message.slice(full.index + full[0].length)
  };
}
