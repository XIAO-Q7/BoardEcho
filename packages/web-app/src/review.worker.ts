import {
  runExperiment,
  prepareExperimentParts,
  type ExperimentPlan,
  type ExperimentReport,
} from '@boardecho/protocol';
import { WasiKernelBrowser } from '@boardecho/protocol/browser';

export type Run = {
  format: 'twinbench.run';
  version: 1;
  engine: { backend: 'wasm' | 'native'; sha256: string; processors: Record<string, string> };
  plan: ExperimentPlan;
  digest: string;
  result: ExperimentReport;
};
async function sha(bytes: ArrayBuffer) {
  if (!crypto.subtle) throw Error('Use localhost or HTTPS for SHA-256 verification.');
  return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), (n) =>
    n.toString(16).padStart(2, '0'),
  ).join('');
}
const encode = (data: unknown) => new TextEncoder().encode(JSON.stringify(data));
const digestOf = (plan: ExperimentPlan, result: ExperimentReport) => sha(encode({ plan, result }).buffer);
async function review(base: string, text: string, firmware: File | ArrayBuffer, modules: File[]) {
  const doc = JSON.parse(text);
  const prior: Run | undefined = doc?.format === 'twinbench.run' ? doc : undefined;
  const spec: ExperimentPlan = prior ? prior.plan : doc;
  if (
    prior &&
    (prior.version !== 1 ||
      !prior.engine?.processors ||
      !['native', 'wasm'].includes(prior.engine.backend) ||
      !/^[a-f0-9]{64}$/.test(prior.engine.sha256) ||
      prior.result?.version !== 1 ||
      !['passed', 'failed'].includes(prior.result.status) ||
      !spec?.firmwareSha256 ||
      prior.result.firmwareSha256 !== spec.firmwareSha256 ||
      (await digestOf(spec, prior.result)) !== prior.digest)
  )
    throw Error('Invalid or incomplete report. Check the original digest.');
  if (!spec || Array.isArray(spec) || typeof spec !== 'object')
    throw Error('Select Automation v1 case.json or report.json.');
  const bytes = firmware instanceof File ? await firmware.arrayBuffer() : firmware;
  const firmwareSha256 = await sha(bytes);
  if (spec.firmwareSha256 !== undefined && spec.firmwareSha256 !== firmwareSha256)
    throw Error('Firmware SHA-256 mismatch. Select the original image.');
  const plan = { ...spec, firmwareSha256 };

  const engine: Run['engine'] = { backend: 'wasm', sha256: '', processors: {} };
  const core = await WasiKernelBrowser.create(new URL(base), async (name, response) => {
    const hash = await sha(await response.arrayBuffer());
    if (name === 'core.wasm') engine.sha256 = hash;
    else engine.processors[name] = hash;
    if (
      prior &&
      (name === 'core.wasm'
        ? prior.engine.backend === 'wasm' && prior.engine.sha256 !== hash
        : prior.engine.processors[name] !== hash)
    )
      throw Error(
        'Build mismatch: ' + name + '. Open the original build or use the case for a new baseline.',
      );
  });
  // The owner terminates the private worker on result, cancellation or error.
  const parts = await Promise.all(
    modules.map(async (file) => {
      if (file.size > 8 * 1024 * 1024) throw Error('Part module exceeds 8 MiB');
      return new Uint8Array(await file.arrayBuffer());
    }),
  );
  await prepareExperimentParts(core, plan, parts);
  if (new Blob([JSON.stringify(plan, null, 2) + '\n']).size > 2 * 1024 * 1024)
    throw Error('Replay case exceeds 2 MiB.');
  const result = runExperiment(core, plan, new Uint8Array(bytes));
  if (result.status === 'error') throw Error(result.failure?.message ?? 'Incomplete run.');
  const run: Run = {
    format: 'twinbench.run',
    version: 1,
    engine,
    digest: await digestOf(plan, result),
    plan,
    result,
  };
  if (new Blob([JSON.stringify(run, null, 2)]).size > 24 * 1024 * 1024)
    throw Error('Report exceeds 24 MiB. Shorten the experiment.');
  return { run, previous: prior?.digest, backend: prior?.engine.backend };
}
onmessage = async ({ data }) => {
  try {
    postMessage(await review(data.base, data.text, data.firmware, data.modules));
  } catch (e) {
    postMessage({ error: e instanceof Error ? e.message : String(e) });
  }
};
