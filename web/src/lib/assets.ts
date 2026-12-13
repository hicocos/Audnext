/** Public files live alongside the compiled entry in each immutable release. */
export function publicAsset(file: string): string {
  const release = document.querySelector<HTMLMetaElement>('meta[name="app-release"]')?.content;
  return release && /^[a-f0-9]{32}$/.test(release) ? `/assets/${release}/${file}` : `/${file}`;
}

/** Reuse the whole import including Vite's stylesheet readiness promise.
 * A second dynamic import can see an existing, still-loading stylesheet
 * and otherwise render the component before its CSS is available. */
export function loadModuleOnce<T>(load: () => Promise<T>) {
  let pending: Promise<T> | undefined;
  return () => (pending ??= load());
}
