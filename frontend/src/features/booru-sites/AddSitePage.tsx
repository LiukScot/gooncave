import { Link, useNavigate } from '@tanstack/react-router';
import { Eye, Heart, KeyRound, LogIn, Plus } from 'lucide-react';
import { useState, type ReactNode } from 'react';

import { SUGGESTION_PRESETS, type SuggestionPreset } from './BooruSitesPanelText';
import { ENGINE_LABELS, credentialFieldsForSchema, engineFeatures } from './shared';
import { SiteSuggestions } from './SiteSuggestions';
import { useEngineDetection } from './useEngineDetection';
import { useSiteActions, useSiteFeatures } from './useSiteActions';

import type { BooruEngineCatalog, BooruEngineType, BooruSite } from '@/api';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import { useBooruEngineCatalog, useBooruSites, useCreateBooruSite, useDetectBooruEngine } from '@/hooks/booru-sites';
import { ensureHttps } from '@/urlUtils';

type Engine = BooruEngineCatalog['engines'][number];

const host = (url: string) => {
  try {
    return new URL(url).host;
  } catch {
    return '';
  }
};

/** The suggested sites not added yet. */
export const presetsToOffer = (sites: readonly BooruSite[], catalog: BooruEngineCatalog | undefined) =>
  SUGGESTION_PRESETS.filter(
    (preset) =>
      catalog?.presets.some((known) => known.key === preset.key) &&
      !sites.some((site) => site.presetKey === preset.key || host(site.baseUrl) === host(preset.baseUrl))
  );

/** What adding a site gives, in the words of the confirmation before it is added. */
export function siteOffers(engine: Engine | undefined, name: string, canSignIn: boolean): { icon: ReactNode; text: string }[] {
  const features = engineFeatures(engine);
  const lines = [
    {
      icon: <Eye />,
      text: features.length ? `Browse in Explore · ${features.join(' · ')}` : 'Browse in Explore'
    }
  ];
  if (!engine?.defaultCapabilities.favorites) return lines;
  if (engine.type === 'furaffinity') {
    lines.push(
      canSignIn
        ? { icon: <LogIn />, text: `Favorites after you sign in to ${name}` }
        : {
            icon: <KeyRound />,
            text: 'Favorites need cookies a and b from your browser'
          }
    );
    return lines;
  }
  const fields = credentialFieldsForSchema(engine.credentialSchema);
  const needed = [fields.username && fields.usernameLabel, fields.apiKey && fields.apiKeyLabel].filter(Boolean);
  if (needed.length)
    lines.push({
      icon: <KeyRound />,
      text: `Favorites need your ${needed.join(' and ')}`
    });
  if (engine.type === 'gelbooru' && engine.supportsSessionCookie) {
    lines.push({
      icon: <Heart />,
      text: 'Adding and removing favorites also needs a sign-in'
    });
  }
  return lines;
}

/** Adds a site, signs in where the site has no other way in, then opens its page. */
function useAddSite() {
  const navigate = useNavigate();
  const create = useCreateBooruSite();
  const actions = useSiteActions();
  const { signIn: canSignIn } = useSiteFeatures();
  const [error, setError] = useState<string | null>(null);
  const add = async (payload: { name: string; engine: BooruEngineType; baseUrl: string }) => {
    setError(null);
    try {
      const site = await create.mutateAsync({ ...payload, enabled: true });
      if (site.engine === 'furaffinity' && canSignIn) await actions.signIn(site);
      await navigate({
        to: '/app/settings/accounts/$siteId',
        params: { siteId: site.id }
      });
    } catch (err) {
      setError((err as Error).message);
    }
  };
  return {
    add,
    busy: create.isPending || actions.signingInId !== null,
    error: error ?? actions.error
  };
}

/** A field for any address, then the suggested sites to pick from. */
export function AddSitePicker() {
  const navigate = useNavigate();
  const sites = useBooruSites().data ?? [];
  const catalog = useBooruEngineCatalog().data;
  const presets = presetsToOffer(sites, catalog);
  const open = (choice: string) => navigate({ to: '/app/settings/accounts/add/$choice', params: { choice } });
  return (
    <>
      <OtherSite />
      <SiteSuggestions
        presets={presets}
        engines={catalog?.engines ?? []}
        onPick={(preset) => void open(preset.key.toLowerCase())}
      />
    </>
  );
}

/** The suggested site an address of the add step names, as `rule34` names RULE34. */
export const presetByChoice = (choice: string) => SUGGESTION_PRESETS.find((entry) => entry.key.toLowerCase() === choice);

/** The step after picking a suggested site: what it gives, then Add. */
export function AddSiteStep({ choice }: { choice: string }) {
  const preset = presetByChoice(choice);
  if (!preset) {
    return (
      <p className="text-sm">
        This site is not offered. <Link to="/app/settings/accounts/add">Pick another one</Link>
      </p>
    );
  }
  return <PresetSite preset={preset} />;
}

function SiteHead({ url, name, detail }: { url: string; name: string; detail: string }) {
  return (
    <div className="flex items-center gap-3">
      <SiteLogo url={url} className="site-head-logo" />
      <span className="min-w-0">
        <span className="block text-lg font-medium truncate">{name}</span>
        <span className="block text-muted-foreground text-sm [overflow-wrap:anywhere]">{detail}</span>
      </span>
    </div>
  );
}

function Offers({ lines }: { lines: { icon: ReactNode; text: string }[] }) {
  return (
    <div className="list-group list-group-segmented">
      {lines.map((line) => (
        <div key={line.text} className="list-group-item flex items-center gap-3 text-sm site-offer">
          {line.icon}
          <span>{line.text}</span>
        </div>
      ))}
    </div>
  );
}

function PresetSite({ preset }: { preset: SuggestionPreset }) {
  const engine = useBooruEngineCatalog().data?.engines.find((entry) => entry.type === preset.engine);
  const { signIn: canSignIn } = useSiteFeatures();
  const { add, busy, error } = useAddSite();
  const signsIn = preset.engine === 'furaffinity' && canSignIn;
  return (
    <div className="flex flex-col gap-4">
      <SiteHead url={preset.baseUrl} name={preset.name} detail={`${host(preset.baseUrl)} · ${ENGINE_LABELS[preset.engine]}`} />
      <Offers lines={siteOffers(engine, preset.name, canSignIn)} />
      <p className="text-muted-foreground text-sm m-0">Your credentials go on the site's page, which opens next.</p>
      {error ? (
        <p className="text-destructive text-sm m-0" role="alert">
          {error}
        </p>
      ) : null}
      <div>
        <button
          type="button"
          className="btn btn-outline-light"
          disabled={busy}
          onClick={() =>
            void add({
              name: preset.name,
              engine: preset.engine,
              baseUrl: preset.baseUrl
            })
          }
        >
          <Plus className="size-4" aria-hidden="true" />
          {busy ? 'Adding…' : signsIn ? `Add and sign in to ${preset.name}` : `Add ${preset.name}`}
        </button>
      </div>
    </div>
  );
}

/** Any address: GoonCave finds the engine as the address is typed, or the person picks it. */
function OtherSite() {
  const catalog = useBooruEngineCatalog().data;
  const detect = useDetectBooruEngine();
  const { signIn: canSignIn } = useSiteFeatures();
  const { add, busy, error } = useAddSite();
  const [address, setAddress] = useState('');
  // The engine counts only for the address it was picked for.
  const [picked, setPicked] = useState<{ baseUrl: string; engine: BooruEngineType | '' }>({ baseUrl: '', engine: '' });
  const baseUrl = ensureHttps(address.trim());
  const { detection, detecting, detectError } = useEngineDetection(baseUrl, detect.mutateAsync);
  const found = detection && 'engine' in detection ? detection.engine : null;
  const failure = detection && 'error' in detection ? detection : null;
  const pickedEngine = picked.baseUrl === baseUrl ? picked.engine : '';
  const engineType = found ?? (failure?.error === 'unknown' ? pickedEngine || null : null);
  const engine = catalog?.engines.find((entry) => entry.type === engineType);
  const siteName = host(baseUrl);

  return (
    <form
      className="flex flex-col gap-3 mb-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (engineType && siteName) void add({ name: siteName, engine: engineType, baseUrl });
      }}
    >
      <label htmlFor="add-site-address" className="visually-hidden">
        Address of any other site
      </label>
      <div className="flex gap-2">
        <input
          id="add-site-address"
          name="address"
          // Text, not url: a url field refuses an address typed without https://, as people type it.
          type="text"
          inputMode="url"
          autoComplete="url"
          className="form-control bg-background text-foreground border-secondary flex-1 min-w-0"
          placeholder="Any booru address"
          value={address}
          onChange={(event) => setAddress(event.target.value)}
        />
        <button type="submit" className="btn btn-outline-light shrink-0" disabled={busy || !engineType || !siteName}>
          <Plus className="size-4" aria-hidden="true" />
          {busy ? 'Adding…' : 'Add'}
        </button>
      </div>
      {/* Hidden while empty, so it adds no gap of its own. */}
      <div role="status" className="text-sm empty:hidden">
        {detecting ? <span className="text-muted-foreground">Looking for the site…</span> : null}
        {found && engine ? (
          <SiteHead
            url={baseUrl}
            name={ENGINE_LABELS[found]}
            detail={engineFeatures(engine).join(' · ') || 'Browse in Explore'}
          />
        ) : null}
        {failure?.error === 'unreachable' ? (
          <span className="text-destructive">The site did not answer. {failure.message}</span>
        ) : null}
        {detectError ? <span className="text-destructive">{detectError}</span> : null}
      </div>

      {failure?.error === 'unknown' ? (
        <div>
          <label htmlFor="add-site-engine" className="form-label text-sm mb-1 text-muted-foreground">
            GoonCave did not recognize this site. Which engine does it run?
          </label>
          <select
            id="add-site-engine"
            name="engine"
            className="form-select form-select-sm"
            value={pickedEngine}
            onChange={(event) => setPicked({ baseUrl, engine: event.target.value as BooruEngineType | '' })}
          >
            <option value="">Choose an engine</option>
            {catalog?.engines.map((entry) => (
              <option key={entry.type} value={entry.type}>
                {ENGINE_LABELS[entry.type]}
              </option>
            ))}
          </select>
        </div>
      ) : null}

      {engine ? <Offers lines={siteOffers(engine, siteName, canSignIn).slice(1)} /> : null}

      {error ? (
        <p className="text-destructive text-sm m-0" role="alert">
          {error}
        </p>
      ) : null}
    </form>
  );
}
