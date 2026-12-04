import { useEffect, useRef } from 'react';

/**
 * The element at the end of a list that loads the next page as it comes within 400px of the
 * screen. Watches only while `enabled`; a new `onVisible` reconnects the observer.
 */
export function useLoadMoreSentinel(enabled: boolean, onVisible: () => void) {
  const ref = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    const target = ref.current;
    if (!enabled || !target) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting) onVisible();
      },
      { rootMargin: '400px' }
    );
    observer.observe(target);
    return () => observer.disconnect();
  }, [enabled, onVisible]);
  return ref;
}
