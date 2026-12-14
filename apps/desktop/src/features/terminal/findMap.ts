interface Matches {
  readonly length: number;
  start(index: number): number;
  lowerBound(cell: number): number;
}

export interface FindMap {
  marks: readonly number[];
  active: number;
}

// Find is 360px wide. Draw at most one tick per two pixels, even for
// a single-character search in hundreds of thousands of rows.
const MAX_MARKS = 180;

export function findMap(matches: Matches, current: number, origin: number, cells: number): FindMap {
  const step = Math.ceil(cells / MAX_MARKS);
  const marks: number[] = [];
  let index = matches.lowerBound(origin);
  while (index < matches.length) {
    const offset = matches.start(index) - origin;
    marks.push(offset / cells);
    const next = origin + (Math.floor(offset / step) + 1) * step;
    index = matches.lowerBound(next);
  }
  return { marks, active: (matches.start(current) - origin) / cells };
}

export function sameFindMap(a?: FindMap, b?: FindMap): boolean {
  if (!a || !b) return a === b;
  return a.active === b.active && a.marks.length === b.marks.length &&
    a.marks.every((mark, index) => mark === b.marks[index]);
}

export function nearestMatch(matches: Matches, cell: number): number {
  const next = matches.lowerBound(cell);
  if (next === 0) return 0;
  if (next === matches.length || cell - matches.start(next - 1) <= matches.start(next) - cell)
    return next - 1;
  return next;
}
