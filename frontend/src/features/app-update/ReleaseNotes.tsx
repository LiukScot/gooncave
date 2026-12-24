import { Fragment, type ReactNode } from 'react';

import { MarkdownText } from '@/features/file-detail/MarkdownText';

const ITEM = /^[-*]\s+/;
/** `MarkdownText` has no code spans: a file name in backticks reads as plain text. */
const CODE = /`([^`]+)`/g;

/** The notes of a GitHub release: paragraphs and flat lists, with the inline Markdown of `MarkdownText`. */
export function ReleaseNotes({ text }: { text: string }) {
  const blocks: ReactNode[] = [];
  const lines = text.replace(CODE, '$1').split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    const start = index;
    if (!lines[index].trim()) continue;
    if (!ITEM.test(lines[index])) {
      blocks.push(<p key={start}><MarkdownText text={lines[index]} /></p>);
      continue;
    }
    while (index + 1 < lines.length && ITEM.test(lines[index + 1])) index += 1;
    blocks.push(
      <ul key={start}>
        {lines.slice(start, index + 1).map((line, item) => (
          <li key={item}><MarkdownText text={line.replace(ITEM, '')} /></li>
        ))}
      </ul>
    );
  }
  return <Fragment>{blocks}</Fragment>;
}
