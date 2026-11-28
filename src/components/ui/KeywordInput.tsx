// SPDX-License-Identifier: AGPL-3.0-or-later
import { useId, useMemo, type ComponentPropsWithoutRef } from 'react';
import { keywordSuggestionPrefix, typedKeyword } from '../../utils/keywordTree';

export default function KeywordInput({
  keywords,
  value,
  ...input
}: Omit<ComponentPropsWithoutRef<'input'>, 'list' | 'value'> & {
  keywords: readonly string[];
  value: string;
}) {
  const list = useId();
  const suggestions = useMemo(() => [...new Set(keywords.map(typedKeyword))].slice(0, 500), [keywords]);
  const prefix = keywordSuggestionPrefix(value);
  return (
    <>
      <input {...input} value={value} list={list} />
      <datalist id={list}>
        {suggestions.map((keyword) => (
          <option key={keyword} value={prefix + keyword} />
        ))}
      </datalist>
    </>
  );
}
