import type { BooruSite, SiteAccess, SiteAccessState } from '@/api';

export type AccessFacet = keyof SiteAccess;

export const ACCESS_FACETS: AccessFacet[] = ['read', 'favorites', 'login'];

export const ACCESS_LABELS: Record<AccessFacet, string> = {
  read: 'Read',
  favorites: 'Favorites',
  login: 'Login'
};

const STATE_WORDS: Record<SiteAccessState['state'], string> = {
  ok: 'works',
  missing: 'needs setup',
  refused: 'failed',
  unchecked: 'not checked'
};

/** The state in words, for a screen reader and for a badge without room for the message. */
export const stateWord = (state: SiteAccessState) => STATE_WORDS[state.state];

/**
 * What a site can do: its last check where there is one, else what its saved credentials show.
 * A credential saved as missing since the check wins, so clearing a key shows at once.
 */
export function siteAccess(site: BooruSite, checked: SiteAccess | undefined): SiteAccess {
  const pick = (facet: AccessFacet) => {
    const saved = site.access[facet];
    if (!saved || saved.state === 'missing' || !checked) return saved;
    return checked[facet] ?? saved;
  };
  return { read: pick('read')!, favorites: pick('favorites'), login: pick('login') };
}

/** What the person reads on the line of `facet`. */
export function accessText(facet: AccessFacet, state: SiteAccessState, username: string | null): string {
  if (state.state === 'ok') {
    if (facet === 'read') return 'Searches and reads posts.';
    if (facet === 'favorites') return 'Syncs, adds and removes favorites.';
    return username ? `Signed in as ${username}.` : 'Signed in.';
  }
  return state.message ?? 'Not checked yet.';
}

/** The first problem of a site, for the one line its row has room for. */
export function firstProblem(access: SiteAccess): string | null {
  for (const facet of ACCESS_FACETS) {
    const state = access[facet];
    if (state && (state.state === 'missing' || state.state === 'refused') && state.message) return state.message;
  }
  return null;
}

export type AccessFix = 'sign-in' | 'credentials' | 'key-page' | 'check';

/** The button beside a line that is not working, or null when there is nothing to do there. */
export function accessFix(
  facet: AccessFacet,
  state: SiteAccessState,
  site: Pick<BooruSite, 'engine' | 'browserSignIn' | 'hasApiKey' | 'username'>,
  canSignIn: boolean
): AccessFix | null {
  if (state.state === 'ok' || state.state === 'unchecked') return null;
  const signIn: AccessFix = canSignIn && site.browserSignIn !== null ? 'sign-in' : 'credentials';
  const credentials: AccessFix = site.engine === 'gelbooru' ? 'key-page' : 'credentials';
  if (facet === 'login') return signIn;
  if (facet === 'read') return state.state === 'refused' ? 'check' : credentials;
  // A Gelbooru site with its key still needs a sign-in to change favorites.
  const keySaved = site.hasApiKey && Boolean(site.username);
  if (state.state === 'refused' || site.engine === 'furaffinity' || (site.engine === 'gelbooru' && keySaved)) {
    return signIn;
  }
  return credentials;
}

/** The account page of a Gelbooru-engine site where its API key is made. */
export function keyPage(baseUrl: string): string {
  const url = new URL(baseUrl);
  url.hostname = url.hostname.replace(/^api\./, '');
  url.pathname = '/index.php';
  url.search = '?page=account&s=options';
  return url.toString();
}

/** "Read and favorites work" when every line the site has works, else null. */
export function allWork(access: SiteAccess): string | null {
  const facets = ACCESS_FACETS.filter((facet) => access[facet]);
  if (facets.some((facet) => access[facet]?.state !== 'ok')) return null;
  const words = facets.map((facet, index) => (index ? ACCESS_LABELS[facet].toLowerCase() : ACCESS_LABELS[facet]));
  const list = words.length > 1 ? `${words.slice(0, -1).join(', ')} and ${words.at(-1)}` : words[0];
  return `${list} work${words.length > 1 ? '' : 's'}`;
}
