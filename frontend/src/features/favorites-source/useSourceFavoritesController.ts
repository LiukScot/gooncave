import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useMemo, useRef, useState } from 'react';

import {
  canonicalizeSourceKey,
  credentialPayload,
  favoritesErrorsOf,
  favoritesProgressOf,
  isCredentialReady,
  progressSegments,
  toggledKeys,
  tracked,
  type FetchState
} from './sourceFavorites';
import type { SourceFavoritesSettingsProps } from './SourceFavoritesSettings';

import type {
  DeviceProfile,
  CredentialProvider,
  CredentialSummary,
  FavoriteSyncStatus,
  SourceProgress,
  SourceSettings
} from '@/api';
import type { FavoritesAccountsSettingsProps } from '@/features/favorites-accounts/FavoritesAccountsSettings';
import { canTargetSource, mapSourcesWithSiteNames } from '@/features/favorites-source/sourceLabels';
import { useBooruSites } from '@/hooks/booru-sites';
import { useCredentials, useUpdateCredential } from '@/hooks/credentials';
import {
  useCancelFavoritesSync,
  useFavoritesSyncStatus,
  useSyncFavorites
} from '@/hooks/favorites';
import { useSearchSourcesAgain, useSources, useUpdateSourceSettings } from '@/hooks/sources';
import { queryKeys } from '@/lib/query-keys';
import { useSettingsUiStore } from '@/stores/settingsUiStore';

const emptySourceProgress: SourceProgress = {
  total: 0,
  matched: 0,
  failed: 0,
  pending: 0,
  queued: 0
};

export type SourceFavoritesControllerInput = {
  authUser: DeviceProfile | null;
  onFileSources: boolean;
};

export type SourceFavoritesControllerOutput = {
  sourceSettingsProps: SourceFavoritesSettingsProps;
  favoritesAccountsProps: FavoritesAccountsSettingsProps;
};

export function useSourceFavoritesController(
  input: SourceFavoritesControllerInput
): SourceFavoritesControllerOutput {
  const { authUser } = input;
  const enabled = Boolean(authUser) && authUser?.capabilities?.boorus !== false;
  const queryClient = useQueryClient();

  const sourcesQuery = useSources({ enabled: input.onFileSources && enabled && authUser?.capabilities?.sourceMatching !== false });
  const booruSitesQuery = useBooruSites({ enabled });
  const updateSourceSettingsMutation = useUpdateSourceSettings();
  const searchAgainMutation = useSearchSourcesAgain();


  const syncFavoritesMutation = useSyncFavorites();
  const cancelFavoritesMutation = useCancelFavoritesSync();

  const favoritesSyncStatusQuery = useFavoritesSyncStatus({
    enabled: enabled && authUser?.capabilities?.favorites !== false,
    refetchInterval: (query) => {
      const data = query.state.data as FavoriteSyncStatus | undefined;
      // Idle is read slowly too: a sync the core starts by itself would otherwise never show.
      return data?.status === 'running' ? 2000 : 30_000;
    }
  });
  const favoritesSyncStatus = favoritesSyncStatusQuery.data ?? null;
  const syncedAddedCount =
    favoritesSyncStatus?.progress?.providers.reduce(
      (sum, provider) => sum + provider.added,
      0
    ) ?? 0;
  const previousSyncedAddedCount = useRef(0);

  useEffect(() => {
    if (syncedAddedCount < previousSyncedAddedCount.current) {
      previousSyncedAddedCount.current = 0;
    }
    if (syncedAddedCount > previousSyncedAddedCount.current) {
      void queryClient.invalidateQueries({ queryKey: queryKeys.files.all });
    }
    previousSyncedAddedCount.current = syncedAddedCount;
  }, [queryClient, syncedAddedCount]);

  const credentialsQuery = useCredentials({ enabled });
  const updateCredentialMutation = useUpdateCredential();

  const [sourceState, setSourceState] = useState<FetchState>({
    loading: false,
    error: null
  });
  const [favoritesSyncState, setFavoritesSyncState] = useState<FetchState>({
    loading: false,
    error: null
  });
  const [credentialsState, setCredentialsState] = useState<FetchState>({
    loading: false,
    error: null
  });

  const credentialLastProvider = useSettingsUiStore(
    (state) => state.credentialLastProvider
  );
  const setCredentialLastProvider = useSettingsUiStore(
    (state) => state.setCredentialLastProvider
  );
  const credentialInputs = useSettingsUiStore(
    (state) => state.credentialInputs
  );
  const setCredentialInputs = useSettingsUiStore(
    (state) => state.setCredentialInputs
  );
  const credentialExpanded = useSettingsUiStore(
    (state) => state.credentialExpanded
  );
  const setCredentialExpanded = useSettingsUiStore(
    (state) => state.setCredentialExpanded
  );

  const sources = useMemo(
    () =>
      mapSourcesWithSiteNames(
        sourcesQuery.data?.sources ?? [],
        booruSitesQuery.data ?? []
      ),
    [booruSitesQuery.data, sourcesQuery.data?.sources]
  );
  const sourceSettings: SourceSettings = useMemo(
    () => ({
      automatic: sourcesQuery.data?.settings.automatic ?? false,
      targets: sourcesQuery.data?.settings.targets ?? []
    }),
    [sourcesQuery.data]
  );
  const sourceProgress: SourceProgress =
    sourcesQuery.data?.progress ?? emptySourceProgress;

  const credentials = useMemo(
    () => credentialsQuery.data ?? [],
    [credentialsQuery.data]
  );
  const credentialMap = useMemo(() => {
    const map = new Map<CredentialProvider, CredentialSummary>();
    credentials.forEach((entry) => map.set(entry.provider, entry));
    return map;
  }, [credentials]);

  const saucenaoReady = isCredentialReady(
    'SAUCENAO',
    credentialMap.get('SAUCENAO')
  );

  const targetSet = useMemo(
    () => new Set(sourceSettings.targets.map(canonicalizeSourceKey)),
    [sourceSettings.targets]
  );

  const sourceProgressSegments = useMemo(() => progressSegments(sourceProgress), [sourceProgress]);
  const favoritesErrors = useMemo(() => favoritesErrorsOf(favoritesSyncStatus), [favoritesSyncStatus]);
  const favoritesProgress = useMemo(() => favoritesProgressOf(favoritesSyncStatus), [favoritesSyncStatus]);

  const saveSourceSettings = (changes: Partial<SourceSettings>) =>
    tracked(setSourceState, () => updateSourceSettingsMutation.mutateAsync(changes));

  const toggleTargetSource = (key: string) => {
    if (canTargetSource(key)) void saveSourceSettings({ targets: toggledKeys(sourceSettings.targets, key) });
  };

  const searchAgain = (): Promise<void> =>
    tracked(setSourceState, () => searchAgainMutation.mutateAsync());

  const runFavoritesSync = (deleteMissing: boolean): Promise<void> =>
    tracked(setFavoritesSyncState, () => syncFavoritesMutation.mutateAsync({ deleteMissing }));

  const cancelFavoritesSync = (): Promise<void> =>
    tracked(setFavoritesSyncState, () => cancelFavoritesMutation.mutateAsync());

  const updateCredentialInput = (
    provider: CredentialProvider,
    field: 'username' | 'apiKey',
    value: string
  ) => {
    setCredentialInputs((prev) => ({
      ...prev,
      [provider]: { ...prev[provider], [field]: value }
    }));
  };

  const saveCredential = async (provider: CredentialProvider): Promise<void> => {
    setCredentialLastProvider(provider);
    const payload = credentialPayload(provider, credentialInputs[provider]);
    if (!payload) {
      setCredentialsState({ loading: false, error: null });
      return;
    }
    await tracked(setCredentialsState, async () => {
      const updated = await updateCredentialMutation.mutateAsync(payload);
      setCredentialInputs((prev) => ({
        ...prev,
        [provider]: {
          username: provider === 'SAUCENAO' ? '' : (updated.username ?? prev[provider].username),
          apiKey: ''
        }
      }));
      setCredentialExpanded((prev) => ({ ...prev, [provider]: false }));
    });
  };

  const logoutCredential = async (provider: CredentialProvider): Promise<void> => {
    setCredentialLastProvider(provider);
    await tracked(setCredentialsState, async () => {
      await updateCredentialMutation.mutateAsync({ provider, username: '', apiKey: '' });
      setCredentialInputs((prev) => ({ ...prev, [provider]: { username: '', apiKey: '' } }));
      setCredentialExpanded((prev) => ({ ...prev, [provider]: false }));
    });
  };

  const sourceSettingsProps: SourceFavoritesSettingsProps = {
    sources,
    sourceProgress,
    initialized: sourcesQuery.data !== undefined,
    sourceState: {
      loading: sourceState.loading || sourcesQuery.isPending || updateSourceSettingsMutation.isPending,
      error: sourceState.error ?? sourcesQuery.error?.message ?? null
    },
    sourceProgressSegments,
    targetSet,
    saucenaoReady,
    credentialsState,
    credentialLastProvider,
    credentialInputs,
    credentialExpanded,
    toggleTargetSource,
    automatic: sourceSettings.automatic === true,
    setAutomatic: (automatic) => void saveSourceSettings({ automatic }),
    chooseAnySite: () => void saveSourceSettings({ targets: [] }),
    searchAgain,
    logoutCredential,
    saveCredential,
    updateCredentialInput,
    setCredentialExpanded
  };

  const favoritesAccountsProps: FavoritesAccountsSettingsProps = {
    favoritesSyncState,
    favoritesSyncStatus,
    favoritesProgress,
    favoritesErrors,
    runFavoritesSync,
    cancelFavoritesSync
  };

  return {
    sourceSettingsProps,
    favoritesAccountsProps
  };
}
