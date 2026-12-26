import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import { z } from 'zod';


import type { DeviceProfile } from '@/api';
import { API_BASE, apiFetch, handle, jsonHeaders } from '@/apiHttp';
import { lockAvailable, useAppLockStore } from '@/features/app-lock/appLock';
import { useDeviceProfile } from '@/hooks/device';
import { queryKeys } from '@/lib/query-keys';

export const STATISTICS_HELP = 'With your permission, GoonCave sends the UTC date and a daily installation code to Cloudflare. ' +
  'Synced devices also send a matching daily code to count them together. ' +
  'Individual reports are removed from the live database within 48 hours. ' +
  'Cloudflare can restore earlier data for up to 7 days. Daily totals are kept. ' +
  'Change your choice in Settings → Extra → Privacy.';

export const STATISTICS_SAVE_ERROR = 'Could not save your choice. Check free disk space and try again.';

export function useStatistics() {
  const client = useQueryClient();
  const { data } = useDeviceProfile();
  const save = useMutation({
    networkMode: 'always',
    mutationFn: async (allowed: boolean) => {
      const response = await apiFetch(`${API_BASE}/activity`, {
        method: 'PUT', headers: jsonHeaders, body: JSON.stringify(allowed)
      });
      return z.boolean().parse(await handle<unknown>(response));
    },
    onSuccess: statistics => {
      client.setQueryData<DeviceProfile>(queryKeys.device, current => current && { ...current, statistics });
    }
  });
  return { allowed: data?.statistics ?? null, save };
}

const result = z.enum(['sent', 'pending', 'disabled', 'unconfigured']);
const RETRY_MS = 60_000;
const MAX_RETRIES = 2;
// The Worker closes yesterday at 00:05 UTC and pauses intake until that finishes.
const AFTER_CLEANUP_MINUTE = 6;

const blocked = (state: ReturnType<typeof useAppLockStore.getState>) =>
  state.locked || state.pendingChecks > 0 || (lockAvailable() && !state.known);

export function useActivity(allowed: boolean | null) {
  const locked = useAppLockStore(blocked);
  useEffect(() => {
    if (!allowed || locked || navigator.webdriver || import.meta.env.DEV) return;
    const controller = new AbortController();
    let timer: number | undefined;
    let busy = false;
    let retries = 0;
    const report = async () => {
      if (busy || blocked(useAppLockStore.getState()) || document.hidden || !navigator.onLine || controller.signal.aborted) return;
      busy = true;
      window.clearTimeout(timer);
      const midnight = new Date().setUTCHours(24, 0, 0, 0);
      try {
        const response = await apiFetch(`${API_BASE}/activity`, {
          method: 'POST', headers: jsonHeaders, body: 'true', signal: controller.signal
        });
        const status = result.parse(await handle<unknown>(response));
        if (controller.signal.aborted || status === 'disabled' || status === 'unconfigured') return;
        const now = Date.now();
        const cleanup = new Date(now).setUTCHours(0, AFTER_CLEANUP_MINUTE, 0, 0);
        const retryAt = Math.max(now + RETRY_MS, cleanup);
        if (status === 'pending' && retries < MAX_RETRIES && retryAt < midnight) {
          retries++;
          timer = window.setTimeout(start, retryAt - now);
        } else {
          timer = window.setTimeout(resume, Math.max(0, midnight - now));
        }
      } catch (error) {
        if (!controller.signal.aborted) console.warn('Daily statistics unavailable', error);
      } finally {
        busy = false;
      }
    };
    const start = () => void report();
    const resume = () => {
      retries = 0;
      start();
    };
    start();
    document.addEventListener('visibilitychange', resume);
    window.addEventListener('online', resume);
    return () => {
      controller.abort();
      window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', resume);
      window.removeEventListener('online', resume);
    };
  }, [allowed, locked]);
}
