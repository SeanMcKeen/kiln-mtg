import { tick } from 'svelte';
import { sizes, type Case } from './fixtures';
export type Action = 'table-jump' | 'table-keyboard' | 'chart-toggle' | 'board-jump' | 'board-keyboard';
export type Sample = { case: Case; action: Action; milliseconds: number; at: string };
const maximum = 4096;
// Scheduling observations only. Hidden, timed-out and superseded actions are
// excluded instead of being presented as comparable foreground input samples.
export function inputToPaint(run: () => void | Promise<void>, start = performance.now()): Promise<number | null> {
  if (document.visibilityState !== 'visible') return Promise.resolve(null);
  return new Promise((resolve, reject) => {
    let frame = 0, settled = false;
    const timeout = setTimeout(() => finish(null), 2000);
    const hidden = () => { if (document.visibilityState !== 'visible') finish(null); };
    document.addEventListener('visibilitychange', hidden);
    function cleanup() {
      settled = true;
      clearTimeout(timeout);
      cancelAnimationFrame(frame);
      document.removeEventListener('visibilitychange', hidden);
    }
    function finish(value: number | null) {
      if (settled) return;
      cleanup(); resolve(value);
    }
    Promise.resolve().then(run).then(() => tick()).then(() => {
      if (settled) return;
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => finish(performance.now() - start));
      });
    }).catch((error: unknown) => {
      if (!settled) { cleanup(); reject(error); }
    });
  });
}
export function append(samples: Sample[], sample: Sample) { return [...samples.slice(-(maximum - 1)), sample]; }
export function percentile(values: number[], quantile: number): number | null {
  if (values.length < 20) return null;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.ceil(sorted.length * quantile) - 1)];
}
export function summarize(samples: Sample[]) {
  const groups = new Map<string, { case: Case; action: Action; values: number[] }>();
  for (const sample of samples) {
    const key = `${sample.case}:${sample.action}`;
    let group = groups.get(key);
    if (!group) { group = { case: sample.case, action: sample.action, values: [] }; groups.set(key, group); }
    group.values.push(sample.milliseconds);
  }
  return [...groups.values()].map((group) => ({
    case: group.case, action: group.action, sample_count: group.values.length,
    handler_to_frame_p95_ms: percentile(group.values, .95),
  }));
}
export function report(samples: Sample[], notes: { hardware: string; os: string; build: string; warm: string; accessibility: string }) {
  return { format: 'kiln-ui-measurement/2', toolkit: 'svelte-webview-prototype', recorded_at: new Date().toISOString(),
    fixtures: sizes, user_agent: navigator.userAgent, notes,
    samples, summaries: summarize(samples),
    method: 'Handler start through Svelte tick and two animation frames. Includes scheduling; not OS event latency or proof of GPU presentation.',
    frontend_rss_bytes: null, native_startup_ms: null, engine_throughput_overhead: null,
    accessibility_passed: null, gate: 'incomplete',
    limitations: ['No native RSS/startup sample is inferred from browser APIs.', 'No accessibility pass is inferred from rendering.',
      'Hidden, superseded instrumented actions and >2-second observations are excluded; this is not an unbiased tail-latency benchmark.',
      'Scroll, resize, filter and metadata changes are not instrumented; perform captures without concurrent interactions.',
      'Summaries require 20 samples per workload/action; different actions are never pooled.',
      'Compare release builds on the same machine/corpus; a browser run does not complete the Tauri/egui gate.'] };
}
export function download(samples: Sample[], notes: { hardware: string; os: string; build: string; warm: string; accessibility: string }) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(report(samples, notes), null, 2)], { type: 'application/json' }));
  const anchor = document.createElement('a'); anchor.href = url; anchor.download = `kiln-interface-lab-${Date.now()}.json`; anchor.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
