import { readdirSync } from 'node:fs';
import { join } from 'node:path';

import { expect, it } from 'vitest';

// macOS and Windows find files case-insensitively, so `./DetailLayer` can resolve to
// `detailLayer.ts` there and the iPhone build fails while Linux builds pass.
it('names no two modules of a folder alike but for their case', () => {
  const clashes: string[] = [];
  const visit = (dir: string) => {
    const entries = readdirSync(dir, { withFileTypes: true });
    const seen = new Map<string, string>();
    for (const entry of entries) {
      if (entry.isDirectory()) {
        visit(join(dir, entry.name));
        continue;
      }
      const module = entry.name.replace(/\.(ts|tsx)$/, '');
      if (module === entry.name) continue;
      const other = seen.get(module.toLowerCase());
      if (other && other !== module) clashes.push(`${join(dir, other)} / ${join(dir, module)}`);
      seen.set(module.toLowerCase(), module);
    }
  };
  visit(join(__dirname));
  expect(clashes).toEqual([]);
});
