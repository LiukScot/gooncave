import { useEffect, useRef, useState } from 'react';

import type { BooruDetectionResult } from '@/api';

/** How long typing must pause before the address is checked. */
const DETECT_DELAY_MS = 600;
/** How long a check may take before the form says to try again. */
const DETECT_TIMEOUT_MS = 8_000;

/**
 * Asks which engine runs at `baseUrl` once typing pauses. A newer address replaces the check of
 * an older one, so a slow answer never lands on the wrong address.
 */
export function useEngineDetection(
  baseUrl: string,
  onDetect: (baseUrl: string) => Promise<BooruDetectionResult>
) {
  const [detection, setDetection] = useState<BooruDetectionResult | null>(null);
  const [detecting, setDetecting] = useState(false);
  const [detectError, setDetectError] = useState<string | null>(null);
  const onDetectRef = useRef(onDetect);

  useEffect(() => {
    onDetectRef.current = onDetect;
  }, [onDetect]);

  useEffect(() => {
    setDetection(null);
    setDetecting(false);
    setDetectError(null);
    if (!baseUrl) return;
    let replaced = false;
    const timeoutId = window.setTimeout(async () => {
      setDetecting(true);
      try {
        const nextDetection = await new Promise<BooruDetectionResult>((resolve, reject) => {
          const failTimerId = window.setTimeout(
            () => reject(new Error('Engine detection timed out. Try again.')),
            DETECT_TIMEOUT_MS
          );
          onDetectRef
            .current(baseUrl)
            .then((result) => {
              window.clearTimeout(failTimerId);
              resolve(result);
            })
            .catch((error: unknown) => {
              window.clearTimeout(failTimerId);
              reject(error);
            });
        });
        if (!replaced) setDetection(nextDetection);
      } catch (error) {
        if (!replaced) setDetectError((error as Error).message);
      } finally {
        if (!replaced) setDetecting(false);
      }
    }, DETECT_DELAY_MS);

    return () => {
      replaced = true;
      window.clearTimeout(timeoutId);
    };
  }, [baseUrl]);

  return { detection, detecting, detectError };
}
