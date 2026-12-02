import { useCallback, useEffect, useState } from 'react';

import { explorePostKey } from './navSequence';

import type { ExplorePost, ExploreSort } from '@/api';
import { queueRead, rememberReadPosts } from '@/features/read-marks/readQueue';
import { readUnreadOnly, writeUnreadOnly } from '@/features/read-marks/unreadOnly';

/**
 * Explore's Unread only filter and the read marks behind it. `unreadOnly` is the filter in
 * effect: off while read tracking is off, and off on History, which is the read posts
 * themselves. Looking at a post marks it read even while the filter is off.
 */
export function useUnreadFilter({
  readTrackingEnabled,
  sort,
  posts,
  selectedPost
}: {
  readTrackingEnabled: boolean;
  sort: ExploreSort;
  posts: ExplorePost[];
  selectedPost: ExplorePost | null;
}) {
  // A lasting preference, not part of one search, so it is not in the snapshot.
  const [unreadOnly, setUnreadOnly] = useState(() => readUnreadOnly('explore'));

  const toggleUnreadOnly = useCallback(() => {
    if (!readTrackingEnabled) return;
    setUnreadOnly((previous) => {
      writeUnreadOnly('explore', !previous);
      return !previous;
    });
  }, [readTrackingEnabled]);

  useEffect(() => {
    if (readTrackingEnabled) rememberReadPosts(posts);
  }, [posts, readTrackingEnabled]);
  useEffect(() => {
    if (readTrackingEnabled && selectedPost) rememberReadPosts([selectedPost]);
  }, [readTrackingEnabled, selectedPost]);

  // The selection catches deep links, back, arrows and swipes, not only card clicks.
  const selectedPostKey = selectedPost ? explorePostKey(selectedPost) : null;
  useEffect(() => {
    if (!readTrackingEnabled || !selectedPostKey) return;
    queueRead('post', selectedPostKey);
  }, [readTrackingEnabled, selectedPostKey]);

  return {
    unreadOnly: readTrackingEnabled && unreadOnly && sort !== 'history',
    toggleUnreadOnly
  };
}
