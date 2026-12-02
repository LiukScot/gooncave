export type FetchState = {
  loading: boolean;
  error: string | null;
};

export type TagEntry = {
  /** What the pill shows: the tag every original in the group collapses to. */
  tag: string;
  /**
   * The stored tags behind the pill. More than one means an alias merged
   * them, and removing the pill has to take all of them.
   */
  originals: readonly string[];
  category: string;
  sources: ReadonlySet<string>;
  score: number | null;
  /**
   * The file gets this tag for free, from an implication of one it actually
   * carries. Nothing stored it, so there is nothing for the pen to remove.
   */
  implied?: boolean;
};

export type TagGroup = {
  category: string;
  tags: readonly TagEntry[];
};

export type ProviderHighlight = {
  id: string;
  provider: string;
  sourceUrl: string;
  sourceName: string;
  score: number | null;
  distance: number | null;
};

export type PreviewSections = {
  tagGroups: readonly TagGroup[];
  tagSourceSummary: string;
};

export type ProviderMeta = {
  hasRuns: boolean;
  missingProviders: readonly string[];
  latestRunAt: string | null;
};
