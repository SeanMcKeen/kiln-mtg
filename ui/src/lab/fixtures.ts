/** Synthetic, deterministic fixtures only. No card data or service access. */
export const sizes = { logs: 100_000, games: 1_000_000, series: 24, objects: 1_000 } as const;
export type Case = 'games' | 'logs' | 'charts' | 'board';
export function game(index: number) {
  const seed = ((BigInt(index) + 1n) * 11400714819323198485n) & 18446744073709551615n;
  return { index: index.toString(), seed: seed.toString(),
    configuration: index % 5 === 0 ? 'Base' : `Variant ${index % 5}`,
    outcome: index % 31 === 0 ? 'Capped' : index % 13 === 0 ? 'Draw' : 'Win',
    winner: index % 31 === 0 || index % 13 === 0 ? '—' : `Fixture deck ${index % 4 + 1}`,
    turns: 12 + index % 29, decisions: (120 + index % 800).toString() };
}
export function log(index: number) {
  const kinds = ['Priority passed', 'Land played', 'Spell cast', 'Ability activated', 'Stack resolved', 'Decision recorded'];
  return { index: index.toString(), turn: Math.floor(index / 48) + 1,
    kind: kinds[index % kinds.length], text: `Seat ${index % 4 + 1} · synthetic choice ${(BigInt(index) * 137n).toString()} · fixture object #${index % 64}g0`,
    rule: index % 2 ? 'CR 117' : 'CR 400.7' };
}
export function chart(series: number) {
  return Array.from({ length: 32 }, (_, bin) => ({
    x: bin, y: Math.max(0, Math.round(70 * Math.exp(-((bin - 9 - series % 8) ** 2) / (18 + series % 5)) + (bin * (series + 3)) % 11)),
  }));
}
export function boardObject(index: number) {
  return { name: `Fixture object ${index + 1}`, controller: index % 4,
    tapped: index % 7 === 0, token: index % 3 === 0, power: index % 9 + 1, toughness: index % 7 + 1 };
}
export const colors = ['#70a4f4', '#c79af5', '#64c8aa', '#e2ae67', '#ee879b', '#8fb8cc'];
