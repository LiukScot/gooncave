import { expect, it } from 'vitest';

// macOS and Windows find files case-insensitively, so `./DetailLayer` can resolve to
// `detailLayer.ts` there and the iPhone build fails while Linux builds pass.
it('names no two modules of a folder alike but for their case', () => {
  const modules = Object.keys(import.meta.glob('./**/*.{ts,tsx}')).map((path) =>
    path.replace(/\.tsx?$/, '')
  );
  const seen = new Map<string, string>();
  const clashes: string[] = [];
  for (const module of modules) {
    const other = seen.get(module.toLowerCase());
    if (other && other !== module) clashes.push(`${other} / ${module}`);
    seen.set(module.toLowerCase(), module);
  }
  expect(clashes).toEqual([]);
});
