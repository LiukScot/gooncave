import { useMutation } from '@tanstack/react-query';
import { useEffect, useMemo, useState } from 'react';

import type { DeviceProfile, DuplicateSettings } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import type { DuplicateChoice, DuplicatesViewProps } from '@/features/duplicates/DuplicatesView';
import { useBooruSites } from '@/hooks/booru-sites';
import {
  useConfirmDuplicatePolicy,
  useDuplicatePolicyStatus,
  useDuplicateSettings,
  usePreviewDuplicatePolicy,
  useRetryDuplicatePolicy,
  useUpdateDuplicateSettings
} from '@/hooks/duplicates';

export type DuplicatesControllerInput = { authUser: DeviceProfile | null };
export type DuplicatesControllerOutput = { viewProps: DuplicatesViewProps };

const count = (n: number, noun: string) => `${n} ${noun}${n === 1 ? '' : 's'}`;

const sameSites = (a: string[], b: string[]) =>
  a.length === b.length && a.every((site) => b.includes(site));

export function useDuplicatesController(
  input: DuplicatesControllerInput
): DuplicatesControllerOutput {
  const authenticated = input.authUser !== null && input.authUser.capabilities?.duplicates !== false;
  const confirm = useConfirm();
  const settingsQuery = useDuplicateSettings({ enabled: authenticated });
  const sitesQuery = useBooruSites({ enabled: authenticated });
  const turnOff = useUpdateDuplicateSettings();
  const previewPolicy = usePreviewDuplicatePolicy();
  const confirmPolicy = useConfirmDuplicatePolicy();
  const retry = useRetryDuplicatePolicy();
  const settings = useMemo<DuplicateSettings>(
    () => settingsQuery.data ?? { enabled: false, style: null, preferredProviders: [] },
    [settingsQuery.data]
  );
  const statusQuery = useDuplicatePolicyStatus({ enabled: authenticated, watch: settings.enabled });
  const saved: DuplicateChoice = settings.enabled && settings.style ? settings.style : 'off';
  // A choice not yet saved: picking chosen sites waits for at least one site.
  const [draft, setDraft] = useState<DuplicateChoice | null>(null);
  const [draftSites, setDraftSites] = useState<string[] | null>(null);
  const choice = draft ?? saved;
  const chosenSites = draftSites ?? settings.preferredProviders;

  useEffect(() => {
    setDraft(null);
    setDraftSites(null);
  }, [settingsQuery.data]);

  const providers = useMemo(
    () =>
      (sitesQuery.data ?? []).map((site) => ({
        key: site.presetKey ?? site.id,
        label: site.name,
        url: site.baseUrl
      })),
    [sitesQuery.data]
  );

  // The core plans the change first; removing favorites waits for a yes with the planned count.
  const apply = useMutation({
    mutationFn: async (policy: { style: NonNullable<DuplicateSettings['style']>; preferredProviders: string[] }) => {
      const plan = await previewPolicy.mutateAsync(policy);
      if (plan.status !== 'ready') throw new Error(plan.error ?? 'GoonCave could not look for copies.');
      const { removed, deleted } = plan.counts;
      const losses = [
        removed > 0 ? `removes ${count(removed, 'favorite')} on the sites you did not choose` : null,
        deleted > 0 ? `deletes ${count(deleted, 'extra file')}, keeping one file for each picture` : null
      ].filter(Boolean);
      if (losses.length > 0 && !(await confirm(
        `GoonCave ${losses.join(' and ')}.`,
        { title: 'Apply this choice?', confirmLabel: 'Apply' }
      ))) {
        setDraft(null);
        setDraftSites(null);
        return;
      }
      await confirmPolicy.mutateAsync(plan.id);
    }
  });

  const choose = (next: DuplicateChoice) => {
    if (next === choice) return;
    setDraft(next);
    if (next === 'off') turnOff.mutate({ enabled: false });
    if (next === 'favorite_all') apply.mutate({ style: next, preferredProviders: [] });
  };

  const toggleSite = (site: string) =>
    setDraftSites(chosenSites.includes(site)
      ? chosenSites.filter((item) => item !== site)
      : [...chosenSites, site]);

  const latestRun = statusQuery.data?.latestRun ?? null;
  return {
    viewProps: {
      loading: settingsQuery.isLoading,
      error:
        (settingsQuery.error as Error | null)?.message ??
        (turnOff.error as Error | null)?.message ??
        (apply.error as Error | null)?.message ??
        null,
      providers,
      choice,
      chosenSites,
      sitesUnsaved: choice === 'preferred_only' &&
        (saved !== 'preferred_only' || !sameSites(chosenSites, settings.preferredProviders)),
      saving: apply.isPending || turnOff.isPending,
      running: settings.enabled && (statusQuery.data?.queued === true || latestRun?.status === 'running'),
      runError: settings.enabled ? latestRun?.error ?? null : null,
      choose,
      toggleSite,
      saveSites: () => apply.mutate({ style: 'preferred_only', preferredProviders: chosenSites }),
      retry: () => retry.mutate(),
      retryPending: retry.isPending
    }
  };
}
