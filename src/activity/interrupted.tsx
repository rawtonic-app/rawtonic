// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * What the start says about file operations the last run broke off
 * (`interrupted_operations.rs`): one notice for all of them, kept in the
 * activity centre until dismissed, and a toast. Asked for once per start.
 */
import { invoke } from '@tauri-apps/api/core';
import i18n from 'i18next';
import { useTranslation } from 'react-i18next';
import { Invokes } from '../components/ui/AppProperties';
import { useSettingsStore } from '../store/useSettingsStore';
import { fileManagerLabelKey } from '../utils/platformLabels';
import { notify } from './notify';

export interface InterruptedNotice {
  what: 'move' | 'moveFolder' | 'moveFiles' | 'rename' | 'trash' | 'emptyTrash' | 'undo' | 'redo' | 'copy';
  outcome:
    | 'restored'
    | 'stillInTrash'
    | 'partRestored'
    | 'undone'
    | 'moved'
    | 'copied'
    | 'deleted'
    | 'nothingDeleted'
    | 'problems';
  count: number;
  done: number;
  incomplete: boolean;
  missing: number;
  name: string | null;
  folder: string | null;
  leftPhotos: number;
  leftFiles: number;
  leftFolder: string | null;
  show: string | null;
  leftShow: string | null;
  detail: string | null;
}

/** "Moving 60 photos to X was interrupted." */
export function whatSentence(notice: InterruptedNotice): string {
  const name = notice.name ?? '';
  const values = { count: notice.count, name };
  switch (notice.what) {
    case 'move':
      return i18n.t('interrupted.what.move', values);
    case 'moveFolder':
      return i18n.t('interrupted.what.moveFolder', { name });
    case 'moveFiles':
      return i18n.t('interrupted.what.moveFiles', { name });
    case 'rename':
      return i18n.t('interrupted.what.rename');
    case 'trash':
      return i18n.t('interrupted.what.trash');
    case 'emptyTrash':
      return i18n.t('interrupted.what.emptyTrash');
    case 'undo':
      return i18n.t('interrupted.what.undo');
    case 'redo':
      return i18n.t('interrupted.what.redo');
    case 'copy':
      return i18n.t('interrupted.what.copy', values);
  }
}

interface Where {
  text: string;
  /** The folder it names, and what to reveal to show that folder. */
  folder: string | null;
  show: string | null;
}

/** Where things are now: sentences, each with the folder it is about. */
export function whereSentences(notice: InterruptedNotice): Where[] {
  const folder = notice.folder ?? '';
  const said = (text: string, about: string | null = notice.folder, show: string | null = notice.show): Where => ({
    text,
    folder: about,
    show: about === null ? null : show
  });
  switch (notice.outcome) {
    case 'restored':
      return [said(i18n.t('interrupted.where.restored'), null)];
    case 'stillInTrash':
      return [said(i18n.t('interrupted.where.stillInTrash', { name: notice.name ?? '' }), null)];
    case 'partRestored':
      return [said(i18n.t('interrupted.where.partRestored', { folder }))];
    case 'undone':
      return [said(i18n.t('interrupted.where.undone'), null)];
    case 'deleted':
      return [said(i18n.t('interrupted.where.deleted'), null)];
    case 'nothingDeleted':
      return [said(i18n.t('interrupted.where.nothingDeleted'), null)];
    case 'copied': {
      const copied = [said(i18n.t('interrupted.where.copied', { done: notice.done, count: notice.count, folder }))];
      if (notice.incomplete) copied.push(said(i18n.t('interrupted.where.copiedIncomplete'), null));
      return copied;
    }
    case 'problems':
      return [
        said(
          notice.folder
            ? i18n.t('interrupted.where.problems', { folder })
            : i18n.t('interrupted.where.problemsNoFolder')
        )
      ];
    case 'moved': {
      const sentences = [];
      const photos = notice.what === 'moveFolder' || notice.what === 'moveFiles' ? 0 : notice.count - notice.missing;
      if (photos > 0) sentences.push(said(i18n.t('interrupted.where.photos', { count: photos, folder })));
      else if (notice.missing === 0)
        sentences.push(
          said(
            notice.what === 'moveFolder'
              ? i18n.t('interrupted.where.folder', { folder })
              : i18n.t('interrupted.where.files', { folder })
          )
        );
      if (notice.missing > 0)
        sentences.push(said(i18n.t('interrupted.where.missing', { number: notice.missing, folder })));
      const left = { folder: notice.leftFolder ?? '' };
      const also = (text: string) => sentences.push(said(text, notice.leftFolder, notice.leftShow));
      if (notice.what === 'moveFolder') {
        if (notice.leftFiles + notice.leftPhotos > 0) also(i18n.t('interrupted.where.leftFolder', left));
      } else if (notice.leftPhotos > 0) {
        const values = { ...left, count: notice.leftPhotos };
        also(
          notice.what === 'undo'
            ? i18n.t('interrupted.where.leftCopies', values)
            : i18n.t('interrupted.where.leftOriginals', values)
        );
      } else if (notice.leftFiles > 0) {
        also(i18n.t('interrupted.where.leftFiles', { ...left, count: notice.leftFiles }));
      }
      return sentences;
    }
  }
}

function Body({ notices }: { notices: InterruptedNotice[] }) {
  const { t } = useTranslation();
  const platform = useSettingsStore((state) => state.osPlatform);
  const show = (path: string) =>
    void invoke(Invokes.ShowInFinder, { path }).catch((err) =>
      notify.error(t('contextMenus.toasts.couldNotShowExplorer', { err }))
    );
  return (
    <div>
      {notices.length > 1 && <p>{t('interrupted.title', { count: notices.length })}</p>}
      <ul className="max-h-60 overflow-y-auto">
        {notices.map((notice, index) => (
          <li key={index} className={index > 0 ? 'mt-2' : undefined}>
            <p>{whatSentence(notice)}</p>
            {whereSentences(notice).map(({ text, folder, show: reveal }) => (
              <p key={text} className="break-words">
                {text}
                {folder && reveal && (
                  <button type="button" className="ml-2 underline" title={folder} onClick={() => show(reveal)}>
                    {t(fileManagerLabelKey(platform))}
                  </button>
                )}
              </p>
            ))}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Shows the notices, once the interface speaks the user's language. */
export function showInterrupted(notices: InterruptedNotice[]) {
  if (notices.length === 0) return;
  const lines = (notice: InterruptedNotice) =>
    [whatSentence(notice), ...whereSentences(notice).map((where) => where.text)].join(' ');
  const title =
    notices.length === 1
      ? lines(notices[0])
      : [i18n.t('interrupted.title', { count: notices.length }), ...notices.map(whatSentence)].join(' ');
  const detail = notices.flatMap((notice) => notice.detail ?? []).join('\n') || undefined;
  notify.warn(<Body notices={notices} />, {
    toastId: 'interrupted-operations',
    source: 'files',
    title,
    detail,
    announce: true
  });
}

export async function reportInterrupted() {
  try {
    const notices = await invoke<InterruptedNotice[]>(Invokes.TakeInterruptedOperations);
    if (Array.isArray(notices)) showInterrupted(notices);
  } catch (err) {
    console.error('Cannot ask about interrupted file operations:', err);
  }
}
