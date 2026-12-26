import type { ReactElement } from 'react';

import {
  Popover,
  PopoverContent,
  PopoverTrigger
} from '@/components/ui/popover';

export function HelpPopover({ text, interactive = false }: { text: string; interactive?: boolean }): ReactElement {
  return (
    <>
      {!interactive && <span
        className="favorites-help-dot favorites-help-desktop"
        role="img"
        title={text}
        aria-label={text}
      >
        ?
      </span>}
      <Popover>
        <PopoverTrigger asChild>
          <button
            type="button"
            className={interactive ? "favorites-help-dot" : "favorites-help-dot favorites-help-mobile"}
            title={interactive ? text : undefined}
            aria-label={text}
            onClick={(event) => event.stopPropagation()}
          >
            ?
          </button>
        </PopoverTrigger>
        <PopoverContent className="z-[10200] w-64 text-sm" sideOffset={4}>
          {text}
        </PopoverContent>
      </Popover>
    </>
  );
}
