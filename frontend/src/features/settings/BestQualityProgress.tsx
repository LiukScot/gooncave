import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';

import { api, type BestQualityStatus } from '@/api';
import { formatBytes } from '@/lib/format';

const STATUS_KEY = ['best-quality', 'status'] as const;
const time = new Intl.DateTimeFormat(undefined, { dateStyle: 'short', timeStyle: 'short' });

type Copy = BestQualityStatus['recent'][number]['before'];

const describe = (copy: Copy) =>
  copy ? `${copy.width}×${copy.height} ${copy.extension.toUpperCase()} ${formatBytes(copy.bytes)}` : 'unknown';

function stateText(value: BestQualityStatus) {
  if (value.state === 'checking') return 'Comparing a post now.';
  if (value.state === 'idle' && value.waitingForWifi) return 'Videos and GIFs wait for Wi-Fi.';
  if (value.state === 'waiting') return 'Waits until the app is not in use, then compares.';
  if (value.nextRoundAt) return `All compared. Looks for new posts ${time.format(new Date(value.nextRoundAt))}.`;
  return 'Starting.';
}

export function BestQualityProgress() {
  const status = useQuery({ queryKey: STATUS_KEY, queryFn: api.getBestQualityStatus, refetchInterval: 2000 });
  const value = status.data;
  if (status.isError) {
    return (
      <div className="mt-2 text-destructive text-xs" role="alert">
        Cannot read the progress: {status.error.message}
      </div>
    );
  }
  if (!value) return null;
  const { outcomes } = value;
  return (
    <section className="mt-3 text-xs" aria-labelledby="best-quality-progress-heading">
      <h3 className="font-medium text-sm" id="best-quality-progress-heading">Best quality progress</h3>
      <div className="text-muted-foreground mt-1" role="status" aria-live="polite">
        {stateText(value)} {value.compared} of {value.pictures} files compared at least once.
      </div>
      {value.pictures > 0 ? (
        <progress className="progress mt-2" aria-label="Files compared" max={value.pictures} value={value.compared} />
      ) : null}
      <dl className="grid grid-cols-2 gap-x-3 mt-2 tabular-nums">
        <dt>Replaced</dt><dd>{outcomes.replaced}</dd>
        <dt>Not better</dt><dd>{outcomes['not-better']}</dd>
        <dt>Another picture</dt><dd>{outcomes['other-picture']}</dd>
        <dt>Another format</dt><dd>{outcomes['other-format']}</dd>
        <dt>Another length</dt><dd>{outcomes['other-length']}</dd>
        <dt>Another sound</dt><dd>{outcomes['other-sound']}</dd>
        <dt>Post unavailable</dt><dd>{outcomes.unavailable}</dd>
        <dt>Site gives no size</dt><dd>{outcomes['no-size']}</dd>
        <dt>Better copy waiting to download</dt><dd>{outcomes.queued}</dd>
        <dt>Failed, retried after a day</dt><dd>{outcomes.failed}</dd>
      </dl>
      {value.recent.length > 0 ? (
        <>
          <h4 className="font-medium mt-3">Latest replacements</h4>
          <ul className="mt-1 flex flex-col gap-1">
            {value.recent.map((item) => (
              <li key={`${item.replacedAt}-${item.fileId ?? ''}`} className="text-muted-foreground">
                {describe(item.before)} → {describe(item.after)}
                {item.provider ? `, from ${item.provider}` : ''}, {time.format(new Date(item.replacedAt))}.{' '}
                {item.fileId ? (
                  <Link to="/app/gallery" search={{ fileId: item.fileId, fs: undefined }}>Open</Link>
                ) : null}
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </section>
  );
}
