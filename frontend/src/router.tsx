import type { QueryClient } from '@tanstack/react-query';
import {
  Outlet,
  RouterProvider,
  createRootRouteWithContext,
  createRoute,
  createRouter,
  redirect
} from '@tanstack/react-router';

import type { ExploreFeed } from '@/api';
import {
  ExploreRouteView,
  GalleryRouteView,
  GamesRouteView,
  PoolRouteView,
  SettingsAccountsRouteView,
  SettingsAccountSiteRouteView,
  SettingsAddSiteRouteView,
  SettingsAddSiteStepRouteView,
  SettingsAppearanceRouteView,
  SettingsBlacklistRouteView,
  SettingsDuplicatesRouteView,
  SettingsExtraRouteView,
  SettingsFileSourcesRouteView,
  SettingsIndexRouteView,
  SettingsReportRouteView,
  SettingsRouteView,
  SettingsShortcutsRouteView,
  SettingsSubscriptionsRouteView,
  SettingsSyncRouteView,
  SettingsTrashRouteView,
} from '@/features/shell/AppRoutes';
import { AppShell } from '@/features/shell/AppShell';

type RouterContext = {
  queryClient: QueryClient;
};

const rootRoute = createRootRouteWithContext<RouterContext>()({
  component: () => <Outlet />
});

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/',
  beforeLoad: () => {
    throw redirect({ to: '/app/gallery', search: { fileId: undefined, fs: undefined } });
  }
});

const appRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/app',
  component: AppShell
});

const appIndexRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/',
  beforeLoad: () => {
    throw redirect({
      to: '/app/gallery',
      search: { fileId: undefined, fs: undefined }
    });
  }
});

const galleryRoute = createRoute({
  getParentRoute: () => appRoute,
  path: 'gallery',
  validateSearch: (search: Record<string, unknown>) => ({
    fileId: typeof search.fileId === 'string' ? search.fileId : undefined,
    // Fullscreen lives in the URL so the phone's back gesture exits it
    // instead of leaving the file altogether.
    fs: search.fs === true || search.fs === 'true' ? true : undefined
  }),
  component: GalleryRouteView
});

const exploreRoute = createRoute({
  getParentRoute: () => appRoute,
  path: 'explore',
  // The open post lives in the URL for the same reason the gallery's file
  // does: without it the browser's back button leaves the page entirely
  // instead of returning to the results. Subscriptions and History are pages
  // of the menu with results of their own, and Back returns from them the same way.
  validateSearch: (
    search: Record<string, unknown>
  ): { post?: string; feed?: ExploreFeed } => ({
    post: typeof search.post === 'string' ? search.post : undefined,
    feed:
      search.feed === 'subscribed' || search.feed === 'history'
        ? search.feed
        : undefined
  }),
  component: ExploreRouteView
});

// A pool is remote data, but it is not explore: no sorts, no site merge, no
// tag search — one set of posts in the booru's own order.
const poolRoute = createRoute({
  getParentRoute: () => appRoute,
  path: 'pool',
  validateSearch: (search: Record<string, unknown>) => ({
    site: typeof search.site === 'string' ? search.site : '',
    pool: typeof search.pool === 'string' ? search.pool : ''
  }),
  component: PoolRouteView
});

const gamesRoute = createRoute({
  getParentRoute: () => appRoute,
  path: 'games',
  component: GamesRouteView
});

// Layout route: owns the /app/settings/* URL space and renders whichever
// child matched into its own <Outlet/>, so each subgroup below is a real,
// independently-linkable page instead of one long scrolling settings view.
const settingsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: 'settings',
  component: SettingsRouteView
});

const settingsIndexRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: '/',
  component: SettingsIndexRouteView
});

const settingsFileSourcesRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'file-sources',
  component: SettingsFileSourcesRouteView
});

const settingsDuplicatesRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'duplicates',
  component: SettingsDuplicatesRouteView
});

const settingsAccountsRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'accounts',
  component: SettingsAccountsRouteView
});

const settingsAddSiteRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'accounts/add',
  component: SettingsAddSiteRouteView
});

const settingsAddSiteStepRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'accounts/add/$choice',
  component: SettingsAddSiteStepRouteView
});

const settingsAccountSiteRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'accounts/$siteId',
  component: SettingsAccountSiteRouteView
});

const settingsSubscriptionsRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'subscriptions',
  component: SettingsSubscriptionsRouteView
});

const settingsShortcutsRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'shortcuts',
  component: SettingsShortcutsRouteView
});

const settingsBlacklistRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'blacklist',
  component: SettingsBlacklistRouteView
});

const settingsAppearanceRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'appearance',
  component: SettingsAppearanceRouteView
});

const settingsSyncRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'sync',
  component: SettingsSyncRouteView
});

const settingsTrashRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'trash',
  component: SettingsTrashRouteView
});

const settingsExtraRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'extra',
  component: SettingsExtraRouteView
});

const settingsReportRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: 'report',
  component: SettingsReportRouteView
});

const routeTree = rootRoute.addChildren([
  indexRoute,
  appRoute.addChildren([
    appIndexRoute,
    galleryRoute,
    exploreRoute,
    poolRoute,
    gamesRoute,
    settingsRoute.addChildren([
      settingsIndexRoute,
      settingsFileSourcesRoute,
      settingsDuplicatesRoute,
      settingsAccountsRoute,
      settingsAddSiteRoute,
      settingsAddSiteStepRoute,
      settingsAccountSiteRoute,
      settingsSubscriptionsRoute,
      settingsShortcutsRoute,
      settingsBlacklistRoute,
      settingsAppearanceRoute,
      settingsSyncRoute,
      settingsExtraRoute,
      settingsReportRoute,
      settingsTrashRoute
    ])
  ])
]);

export const router = createRouter({
  routeTree,
  context: {
    queryClient: undefined!
  }
});

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}

export function AppRouter({ queryClient }: { queryClient: QueryClient }) {
  return <RouterProvider router={router} context={{ queryClient }} />;
}
