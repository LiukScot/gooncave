import { useNavigate } from '@tanstack/react-router';
import { ChartNoAxesColumn, Check, Compass, Palette } from 'lucide-react';
import { type ReactNode, useRef, useState } from 'react';

import appIcon from '../../../../desktop/icons/app-icon-512.png';

import { STATISTICS_HELP, STATISTICS_SAVE_ERROR, useActivity, useStatistics } from './activity';

import { HelpPopover } from '@/components/HelpPopover';
import { AppearanceColours } from '@/features/settings/AppearanceSettings';

function Statistics({ choice, choose }: { choice: boolean | null; choose: (value: boolean) => void }) {
  return (
    <>
      <h2>
        <ChartNoAxesColumn aria-hidden="true" />
        Help improve GoonCave
        <HelpPopover interactive text={STATISTICS_HELP} />
      </h2>
      <p>Share anonymous usage statistics to help us understand how many people use GoonCave and on which devices.</p>
      <p>Your searches, favorites, accounts and media are never shared.</p>
      <div className="welcome-buttons" role="group" aria-label="Daily statistics">
        {[true, false].map(value => (
          <button type="button" key={String(value)} aria-pressed={choice === value}
            className={choice === value ? 'btn btn-primary' : 'btn btn-outline-light'}
            onClick={() => choose(value)}>
            {choice === value && <Check aria-hidden="true" className="size-4" />}
            {value ? 'Allow statistics' : 'No thanks'}
          </button>
        ))}
      </div>
    </>
  );
}

export function Welcome({ children }: { children: ReactNode }) {
  const { allowed } = useStatistics();
  useActivity(allowed);
  return allowed === null ? <WelcomeForm /> : children;
}

function WelcomeForm() {
  const navigate = useNavigate();
  const { save } = useStatistics();
  const [choice, choose] = useState<boolean | null>(null);
  const [error, setError] = useState('');
  const panel = useRef<HTMLElement>(null);


  const proceed = (accounts: boolean) => {
    if (choice === null) {
      setError('Choose an option to continue.');
      panel.current?.querySelector<HTMLButtonElement>('button[aria-pressed]')?.focus();
      return;
    }
    if (save.isPending) return;
    save.mutate(choice, {
      onSuccess: () => {
        if (accounts) void navigate({ to: '/app/settings/accounts', replace: true });
        else void navigate({ to: '/app/gallery', search: { fileId: undefined, fs: undefined }, replace: true });
      },
      onError: () => setError(STATISTICS_SAVE_ERROR)
    });
  };

  return (
    <main className="welcome">
      <header>
        <img src={appIcon} alt="" width="64" height="64" />
        <h1 className="page-title">Welcome to <span>GoonCave</span></h1>
        <p>Make yourself at home, gooner :3</p>
      </header>
      <section className="welcome-panel welcome-colours">
        <h2><Palette aria-hidden="true" />Make it yours</h2>
        <AppearanceColours />
      </section>
      <section className="welcome-panel" ref={panel}>
        <Statistics choice={choice} choose={value => { choose(value); setError(''); }} />
        {error && <p role="alert">{error}</p>}
      </section>
      <section className="welcome-panel">
        <h2><Compass aria-hidden="true" />Next steps</h2>
        <p>Connect your accounts to bring your favorites and subscriptions into GoonCave.</p>
        <div className="welcome-buttons">
          <button type="button" className="btn btn-primary" onClick={() => proceed(true)}>Connect an account</button>
          <button type="button" className="btn btn-outline-light" onClick={() => proceed(false)}>Explore GoonCave</button>
        </div>
      </section>
    </main>
  );
}
