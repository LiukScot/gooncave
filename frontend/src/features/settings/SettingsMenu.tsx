import { Link } from '@tanstack/react-router';
import {
  Bug,
  ChevronRight,
  Copy,
  Download,
  EyeOff,
  FolderSync,
  Heart,
  Keyboard,
  Palette,
  Rss,
  ScanSearch,
  Settings,
  Sparkles,
  Trash2,
  UsersRound
} from 'lucide-react';
import type { LucideIcon } from 'lucide-react';

import { useUpdateNoticeStore } from '@/features/app-update/updateNoticeStore';
import { PageTitle } from '@/features/shell/PageTitle';
import { useAppUpdate, versionName } from '@/hooks/appUpdate';
import { isIos } from '@/lib/platform';


const SETTINGS_ITEMS: {
  to:
    | '/app/settings/file-sources'
    | '/app/settings/duplicates'
    | '/app/settings/accounts'
    | '/app/settings/subscriptions'
    | '/app/settings/shortcuts'
    | '/app/settings/blacklist'
    | '/app/settings/appearance'
    | '/app/settings/sync'
    | '/app/settings/trash'
    | '/app/settings/extra'
    | '/app/settings/report';
  label: string;
  description: string;
  icon: LucideIcon;
}[] = [
  {
    to: '/app/settings/appearance',
    label: 'Appearance',
    description: 'Pick light or dark, an accent colour and a style.',
    icon: Palette
  },
  {
    to: '/app/settings/shortcuts',
    label: 'Shortcuts',
    description: 'Change the keys that drive the detail view and dialogs.',
    icon: Keyboard
  },
  {
    to: '/app/settings/accounts',
    label: 'Accounts',
    description: 'Set up your accounts and sync favorites.',
    icon: UsersRound
  },
  {
    to: '/app/settings/subscriptions',
    label: 'Subscriptions',
    description: 'Follow searches, artists and pools across your sites.',
    icon: Rss
  },
  {
    to: '/app/settings/file-sources',
    label: 'File sources',
    description: 'Find the sources of your files.',
    icon: ScanSearch
  },
  {
    to: '/app/settings/duplicates',
    label: 'Matching images',
    description: 'Choose what happens when the same image is found more than once.',
    icon: Copy
  },
  {
    to: '/app/settings/blacklist',
    label: 'Blacklist',
    description: 'Hide files and booru results by tag.',
    icon: EyeOff
  },
  {
    to: '/app/settings/sync',
    label: 'Backup & sync',
    description: 'Share your library with your other devices or save a backup.',
    icon: FolderSync
  },
  {
    to: '/app/settings/trash',
    label: 'Trash',
    description: 'Restore deleted files before they go for good.',
    icon: Trash2
  },
  {
    to: '/app/settings/extra',
    label: 'Extra',
    description: 'Turn optional features on or off.',
    icon: Sparkles
  },
  {
    to: '/app/settings/report',
    label: 'Report issue',
    description: 'See the latest log and send it on GitHub.',
    icon: Bug
  }
];

export function SettingsMenu() {
  const update = useAppUpdate().data;
  const setNotesOpen = useUpdateNoticeStore((state) => state.setNotesOpen);

  return (
    <div className="page-chrome">
      <PageTitle icon={<Settings className="page-title-icon" aria-hidden="true" />}>
        Settings
      </PageTitle>
      {update?.newer && update.latest ? (
        <div className="list-group list-group-segmented mb-4">
          <button
            type="button"
            className="list-group-item flex w-full items-center gap-3 text-left text-foreground"
            onClick={() => setNotesOpen(true)}
          >
            <Download className="size-5 text-primary shrink-0" aria-hidden="true" />
            <span className="flex-1 min-w-0">
              <span className="block font-medium">GoonCave {versionName(update.latest)} is out</span>
              <span className="block text-muted-foreground text-xs">
                You have {update.current}. See what&apos;s new and get it.
              </span>
            </span>
          </button>
        </div>
      ) : null}
      <div className="list-group list-group-segmented">
        {/* An iPhone has no keyboard to drive. */}
        {SETTINGS_ITEMS.filter(({ to }) => !(to === '/app/settings/shortcuts' && isIos())).map(({ to, label, description, icon: Icon }) => (
          <Link
            key={to}
            to={to}
            className="list-group-item flex items-center gap-3"
          >
            <Icon
              className="size-5 text-muted-foreground shrink-0"
              aria-hidden="true"
            />
            <span className="flex-1 min-w-0">
              <span className="block font-medium">{label}</span>
              <span className="block text-muted-foreground text-xs">
                {description}
              </span>
            </span>
            <ChevronRight
              className="size-4 text-muted-foreground shrink-0"
              aria-hidden="true"
            />
          </Link>
        ))}
      </div>
      <footer className="mt-3 mb-4 text-center text-xs text-muted-foreground">
        <a
          href="https://lu-scot.github.io/gooncave/support.html"
          rel="noreferrer"
          className="inline-flex min-h-11 items-center gap-1"
        >
          <Heart className="size-3 shrink-0" aria-hidden="true" />
          Donate
        </a>
        <p>
          Logo by <a className="underline" href="https://www.instagram.com/laskystar/" rel="noreferrer">laskystar</a>.
          {' '}Inspired by <a className="underline" href="https://github.com/clynamic/e1547" rel="noreferrer">e1547</a>.
        </p>
      </footer>
    </div>
  );
}
